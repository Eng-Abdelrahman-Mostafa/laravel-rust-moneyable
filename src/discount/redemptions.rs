//! Recording coupon redemptions atomically against their limits.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use super::{Coupon, CouponRejection};
use crate::{MoneyError, Result};

/// One use of a coupon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Redemption {
    /// The coupon code (normalized).
    pub code: String,
    /// The customer, when known.
    pub customer: Option<String>,
    /// What it was used for (an order or invoice number); one redemption per code and reference.
    pub reference: String,
    /// When.
    pub redeemed_at: Timestamp,
}

/// Where redemptions are counted. `redeem` checks the limits and records the use in one atomic
/// step, so two checkouts can't both take the last use.
#[async_trait]
pub trait CouponRedemptions: Send + Sync {
    /// Uses of `code` in total and by `customer`.
    ///
    /// # Errors
    ///
    /// The store's errors.
    async fn uses(&self, code: &str, customer: Option<&str>) -> Result<(u64, u64)>;

    /// Record a use of `coupon` for `reference`. Redeeming the same code for the same reference
    /// again returns the first redemption (safe to retry).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Coupon`] with [`CouponRejection::UsageLimitReached`] or
    /// [`CouponRejection::CustomerLimitReached`], and the store's errors.
    async fn redeem(
        &self,
        coupon: &Coupon,
        customer: Option<&str>,
        reference: &str,
    ) -> Result<Redemption>;

    /// Give a use back (a cancelled order). Returns whether there was one.
    ///
    /// # Errors
    ///
    /// The store's errors.
    async fn release(&self, code: &str, reference: &str) -> Result<bool>;
}

fn rejected(code: &str, reason: CouponRejection) -> MoneyError {
    MoneyError::Coupon {
        code: code.to_owned(),
        reason,
    }
}

/// Redemptions in memory, for tests and single-process tools.
#[derive(Debug, Default)]
pub struct MemoryRedemptions {
    redemptions: Mutex<HashMap<String, Vec<Redemption>>>,
}

impl MemoryRedemptions {
    /// An empty store.
    #[must_use]
    pub fn new() -> MemoryRedemptions {
        MemoryRedemptions::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<Redemption>>> {
        self.redemptions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[async_trait]
impl CouponRedemptions for MemoryRedemptions {
    async fn uses(&self, code: &str, customer: Option<&str>) -> Result<(u64, u64)> {
        let code = Coupon::normalize(code);
        let all = self.lock();
        let list = all.get(&code).map(Vec::as_slice).unwrap_or_default();
        let by_customer = customer.map_or(0, |customer| {
            list.iter()
                .filter(|redemption| redemption.customer.as_deref() == Some(customer))
                .count()
        });
        Ok((list.len() as u64, by_customer as u64))
    }

    async fn redeem(
        &self,
        coupon: &Coupon,
        customer: Option<&str>,
        reference: &str,
    ) -> Result<Redemption> {
        let code = Coupon::normalize(&coupon.code);
        let mut all = self.lock();
        let list = all.entry(code.clone()).or_default();
        if let Some(existing) = list
            .iter()
            .find(|redemption| redemption.reference == reference)
        {
            return Ok(existing.clone());
        }
        if coupon
            .rules
            .usage_limit
            .is_some_and(|limit| list.len() as u64 >= limit)
        {
            return Err(rejected(&code, CouponRejection::UsageLimitReached));
        }
        if let Some(limit) = coupon.rules.per_customer_limit {
            let Some(customer) = customer else {
                return Err(rejected(&code, CouponRejection::CustomerNotEligible));
            };
            let used = list
                .iter()
                .filter(|redemption| redemption.customer.as_deref() == Some(customer))
                .count() as u64;
            if used >= limit {
                return Err(rejected(&code, CouponRejection::CustomerLimitReached));
            }
        }
        let redemption = Redemption {
            code,
            customer: customer.map(str::to_owned),
            reference: reference.to_owned(),
            redeemed_at: crate::clock::now(),
        };
        list.push(redemption.clone());
        Ok(redemption)
    }

    async fn release(&self, code: &str, reference: &str) -> Result<bool> {
        let code = Coupon::normalize(code);
        let mut all = self.lock();
        let Some(list) = all.get_mut(&code) else {
            return Ok(false);
        };
        let before = list.len();
        list.retain(|redemption| redemption.reference != reference);
        Ok(list.len() != before)
    }
}

#[cfg(feature = "database")]
pub use database::DatabaseRedemptions;

#[cfg(feature = "database")]
mod database {
    use async_trait::async_trait;
    use laravel::db::{self, Transaction};

    use super::{Coupon, CouponRedemptions, CouponRejection, Redemption, rejected};
    use crate::Result;
    use crate::scope::Scope;

    /// Redemptions in the `money_coupon_usages` (one counter row per code) and
    /// `money_coupon_redemptions` tables.
    ///
    /// A redemption first increments the code's counter row with a conditional `UPDATE`
    /// (`uses < limit`): the update both enforces the total limit and holds the row's lock until
    /// the transaction ends (PostgreSQL and MySQL lock the row, SQLite the database), so the
    /// per-customer count and the insert that follow can't race another checkout.
    ///
    /// Redemptions belong to an owner ([`Scope`]): the central application's coupons and each
    /// tenant's own count apart, even with the same code, also in one shared database.
    #[derive(Debug, Clone, Default)]
    pub struct DatabaseRedemptions {
        scope: Scope,
    }

    impl DatabaseRedemptions {
        /// The store of the current owner (the current tenant, or central outside one).
        #[must_use]
        pub fn new() -> DatabaseRedemptions {
            DatabaseRedemptions::default()
        }

        /// Whose redemptions: [`Scope::Current`] (default), [`Scope::Central`] or a tenant's.
        #[must_use]
        pub fn scope(mut self, scope: Scope) -> DatabaseRedemptions {
            self.scope = scope;
            self
        }
    }

    async fn count_customer(
        tx: &mut Transaction<'_>,
        tenant: &str,
        code: &str,
        customer: &str,
    ) -> laravel::Result<u64> {
        let (tenant, code, customer) = (tenant.to_owned(), code.to_owned(), customer.to_owned());
        let count: i64 = db::query!(
            tx,
            "SELECT COUNT(*) FROM money_coupon_redemptions WHERE tenant_id = {tenant} AND code = {code} AND customer = {customer}"
        )
        .scalar::<i64>()
        .await?
        .unwrap_or(0);
        Ok(u64::try_from(count).unwrap_or(0))
    }

    #[async_trait]
    impl CouponRedemptions for DatabaseRedemptions {
        async fn uses(&self, code: &str, customer: Option<&str>) -> Result<(u64, u64)> {
            let code = Coupon::normalize(code);
            let tenant = self.scope.owner().key().to_owned();
            let customer = customer.map(str::to_owned);
            self.scope.run(async move {
            let total: i64 =
                db::query!("SELECT COUNT(*) FROM money_coupon_redemptions WHERE tenant_id = {tenant} AND code = {code}")
                    .scalar::<i64>()
                    .await?
                    .unwrap_or(0);
            let by_customer: i64 = match customer {
                Some(customer) => {
                    db::query!(
                        "SELECT COUNT(*) FROM money_coupon_redemptions WHERE tenant_id = {tenant} AND code = {code} AND customer = {customer}"
                    )
                    .scalar::<i64>()
                    .await?
                    .unwrap_or(0)
                }
                None => 0,
            };
            Ok((
                u64::try_from(total).unwrap_or(0),
                u64::try_from(by_customer).unwrap_or(0),
            ))
            })
            .await?
        }

        async fn redeem(
            &self,
            coupon: &Coupon,
            customer: Option<&str>,
            reference: &str,
        ) -> Result<Redemption> {
            let code = Coupon::normalize(&coupon.code);
            let customer = customer.map(str::to_owned);
            let reference = reference.to_owned();
            let limit = coupon
                .rules
                .usage_limit
                .map(|limit| i64::try_from(limit).unwrap_or(i64::MAX));
            let per_customer = coupon.rules.per_customer_limit;
            let tenant = self.scope.owner().key().to_owned();
            self.scope.run(async move {
            db::transaction(async move |tx: &mut Transaction<'_>| -> laravel::Result<std::result::Result<Redemption, crate::MoneyError>> {
                let now = laravel::now().timestamp();
                // The counter row exists once; a concurrent insert of the same code loses on the
                // primary key and is ignored.
                let exists = db::query!(tx, "SELECT uses FROM money_coupon_usages WHERE tenant_id = {tenant} AND code = {code}")
                    .scalar::<i64>()
                    .await?
                    .is_some();
                if !exists {
                    let zero = 0_i64;
                    let inserted = db::query!(
                        tx,
                        "INSERT INTO money_coupon_usages (tenant_id, code, uses, updated_at) SELECT {tenant}, {code}, {zero}, {now} WHERE NOT EXISTS (SELECT 1 FROM money_coupon_usages WHERE tenant_id = {tenant} AND code = {code})"
                    )
                    .statement()
                    .await;
                    if let Err(error) = inserted {
                        tracing::debug!(%error, "coupon counter row raced; using the existing one");
                    }
                }
                // Lock the counter (and enforce the total limit) before anything else.
                let locked = match limit {
                    Some(limit) => db::query!(
                        tx,
                        "UPDATE money_coupon_usages SET uses = uses + 1, updated_at = {now} WHERE tenant_id = {tenant} AND code = {code} AND uses < {limit}"
                    )
                    .update()
                    .await?,
                    None => db::query!(
                        tx,
                        "UPDATE money_coupon_usages SET uses = uses + 1, updated_at = {now} WHERE tenant_id = {tenant} AND code = {code}"
                    )
                    .update()
                    .await?,
                };
                // Every refusal after the increment gives it back.
                let undo = async |tx: &mut Transaction<'_>| -> laravel::Result<()> {
                    if locked > 0 {
                        db::query!(tx, "UPDATE money_coupon_usages SET uses = uses - 1 WHERE tenant_id = {tenant} AND code = {code}")
                            .update()
                            .await?;
                    }
                    Ok(())
                };
                // A retry of the same reference returns the first redemption.
                let existing = db::query!(
                    tx,
                    "SELECT customer, created_at FROM money_coupon_redemptions WHERE tenant_id = {tenant} AND code = {code} AND reference = {reference}"
                )
                .select_one()
                .await?;
                if let Some(row) = existing {
                    undo(tx).await?;
                    return Ok(Ok(Redemption {
                        code: code.clone(),
                        customer: row.try_get::<Option<String>>("customer")?,
                        reference: reference.clone(),
                        redeemed_at: row.try_get("created_at")?,
                    }));
                }
                if locked == 0 {
                    return Ok(Err(rejected(&code, CouponRejection::UsageLimitReached)));
                }
                if let Some(limit) = per_customer {
                    let Some(customer) = &customer else {
                        undo(tx).await?;
                        return Ok(Err(rejected(&code, CouponRejection::CustomerNotEligible)));
                    };
                    if count_customer(tx, &tenant, &code, customer).await? >= limit {
                        undo(tx).await?;
                        return Ok(Err(rejected(&code, CouponRejection::CustomerLimitReached)));
                    }
                }
                db::query!(
                    tx,
                    "INSERT INTO money_coupon_redemptions (tenant_id, code, customer, reference, created_at) VALUES ({tenant}, {code}, {customer}, {reference}, {now})"
                )
                .insert()
                .await?;
                Ok(Ok(Redemption {
                    code: code.clone(),
                    customer: customer.clone(),
                    reference: reference.clone(),
                    redeemed_at: now,
                }))
            }).await
            })
            .await??
        }

        async fn release(&self, code: &str, reference: &str) -> Result<bool> {
            let code = Coupon::normalize(code);
            let reference = reference.to_owned();
            let tenant = self.scope.owner().key().to_owned();
            let released = self.scope.run(async move { db::transaction(async move |tx: &mut Transaction<'_>| {
                let deleted = db::query!(
                    tx,
                    "DELETE FROM money_coupon_redemptions WHERE tenant_id = {tenant} AND code = {code} AND reference = {reference}"
                )
                .delete()
                .await?;
                if deleted > 0 {
                    db::query!(tx, "UPDATE money_coupon_usages SET uses = uses - 1 WHERE tenant_id = {tenant} AND code = {code} AND uses > 0")
                        .update()
                        .await?;
                }
                Ok(deleted > 0)
            }).await })
            .await??;
            Ok(released)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discount::Discount;

    fn block<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn memory_store_enforces_limits_and_is_idempotent() {
        block(async {
            let store = MemoryRedemptions::new();
            let coupon = Coupon::new("two", Discount::free("f"))
                .usage_limit(2)
                .per_customer_limit(1);
            let first = store.redeem(&coupon, Some("a"), "order-1").await.unwrap();
            assert_eq!(first.code, "TWO");
            let again = store.redeem(&coupon, Some("a"), "order-1").await.unwrap();
            assert_eq!(again, first);
            let error = store
                .redeem(&coupon, Some("a"), "order-2")
                .await
                .unwrap_err();
            assert!(matches!(
                error,
                MoneyError::Coupon {
                    reason: CouponRejection::CustomerLimitReached,
                    ..
                }
            ));
            assert!(store.redeem(&coupon, None, "order-3").await.is_err());
            store.redeem(&coupon, Some("b"), "order-4").await.unwrap();
            let error = store
                .redeem(&coupon, Some("c"), "order-5")
                .await
                .unwrap_err();
            assert!(matches!(
                error,
                MoneyError::Coupon {
                    reason: CouponRejection::UsageLimitReached,
                    ..
                }
            ));
            assert_eq!(store.uses("two", Some("a")).await.unwrap(), (2, 1));
            assert!(store.release("TWO", "order-1").await.unwrap());
            assert!(!store.release("TWO", "order-1").await.unwrap());
            assert!(!store.release("NONE", "x").await.unwrap());
            store.redeem(&coupon, Some("c"), "order-5").await.unwrap();
        });
    }
}
