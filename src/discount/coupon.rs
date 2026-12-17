//! Coupons: a discount behind a code, with rules.

use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use super::{CouponRejection, Discount};
use crate::{Currency, Money};

/// Who may use a coupon.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[non_exhaustive]
pub enum Eligibility {
    /// Anyone, signed in or not.
    #[default]
    Everyone,
    /// Customers who haven't ordered before.
    NewCustomers,
    /// These customers only.
    Customers {
        /// Their ids.
        ids: Vec<String>,
    },
}

/// The conditions of a coupon.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CouponRules {
    /// Switched on.
    #[serde(default = "yes")]
    pub active: bool,
    /// Valid from.
    #[serde(default)]
    pub starts_at: Option<Timestamp>,
    /// Valid until (exclusive).
    #[serde(default)]
    pub ends_at: Option<Timestamp>,
    /// The smallest order subtotal it applies to.
    #[serde(default)]
    pub minimum_order: Option<Money>,
    /// Orders in this currency only (a fixed-amount coupon is always limited to its currency).
    #[serde(default)]
    pub currency: Option<Currency>,
    /// Who may use it.
    #[serde(default)]
    pub eligibility: Eligibility,
    /// Redemptions allowed in total.
    #[serde(default)]
    pub usage_limit: Option<u64>,
    /// Redemptions allowed per customer.
    #[serde(default)]
    pub per_customer_limit: Option<u64>,
    /// May be combined with other coupons (when the [`StackingPolicy`] allows more than one).
    #[serde(default)]
    pub stackable: bool,
}

fn yes() -> bool {
    true
}

impl Default for CouponRules {
    fn default() -> Self {
        CouponRules {
            active: true,
            starts_at: None,
            ends_at: None,
            minimum_order: None,
            currency: None,
            eligibility: Eligibility::Everyone,
            usage_limit: None,
            per_customer_limit: None,
            stackable: false,
        }
    }
}

/// A coupon.
///
/// ```
/// use money::{Money, Percent};
/// use money::discount::{Coupon, CouponContext, CouponRejection, Discount};
///
/// let coupon = Coupon::new("WELCOME10", Discount::percentage("welcome", Percent::from_int(10)))
///     .minimum_order(Money::of("200", "EGP")?)
///     .usage_limit(100);
///
/// let small = CouponContext::new(Money::of("150", "EGP")?);
/// assert!(matches!(coupon.check(&small), Err(CouponRejection::BelowMinimum { .. })));
/// assert!(coupon.check(&CouponContext::new(Money::of("250", "EGP")?)).is_ok());
/// # Ok::<_, money::MoneyError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Coupon {
    /// The code, as entered (compared case-insensitively, see [`Coupon::normalize`]).
    pub code: String,
    /// What it gives.
    pub discount: Discount,
    /// Its conditions.
    #[serde(default)]
    pub rules: CouponRules,
}

impl Coupon {
    /// A coupon with no conditions.
    #[must_use]
    pub fn new(code: impl Into<String>, discount: Discount) -> Coupon {
        let code = Coupon::normalize(&code.into());
        let discount = discount.coupon(code.clone());
        Coupon {
            code,
            discount,
            rules: CouponRules::default(),
        }
    }

    /// The canonical form of a code: trimmed and upper-cased.
    #[must_use]
    pub fn normalize(code: &str) -> String {
        code.trim().to_uppercase()
    }

    /// Whether `code` is this coupon's code.
    #[must_use]
    pub fn matches(&self, code: &str) -> bool {
        Coupon::normalize(code) == Coupon::normalize(&self.code)
    }

    /// Replace the rules.
    #[must_use]
    pub fn rules(mut self, rules: CouponRules) -> Self {
        self.rules = rules;
        self
    }

    /// Switch it on or off.
    #[must_use]
    pub fn active(mut self, active: bool) -> Self {
        self.rules.active = active;
        self
    }

    /// Set the validity window.
    #[must_use]
    pub fn between(mut self, starts_at: Option<Timestamp>, ends_at: Option<Timestamp>) -> Self {
        self.rules.starts_at = starts_at;
        self.rules.ends_at = ends_at;
        self
    }

    /// Set the minimum order.
    #[must_use]
    pub fn minimum_order(mut self, minimum: Money) -> Self {
        self.rules.minimum_order = Some(minimum);
        self
    }

    /// Limit to a currency.
    #[must_use]
    pub fn currency(mut self, currency: Currency) -> Self {
        self.rules.currency = Some(currency);
        self
    }

    /// Set who may use it.
    #[must_use]
    pub fn eligibility(mut self, eligibility: Eligibility) -> Self {
        self.rules.eligibility = eligibility;
        self
    }

    /// Limit total redemptions.
    #[must_use]
    pub fn usage_limit(mut self, limit: u64) -> Self {
        self.rules.usage_limit = Some(limit);
        self
    }

    /// Limit redemptions per customer.
    #[must_use]
    pub fn per_customer_limit(mut self, limit: u64) -> Self {
        self.rules.per_customer_limit = Some(limit);
        self
    }

    /// Allow combining with other coupons.
    #[must_use]
    pub fn stackable(mut self) -> Self {
        self.rules.stackable = true;
        self
    }

    /// Check the rules. Pure: the usage counts come in the context, so the result can be shown
    /// before checkout; [`super::CouponRedemptions::redeem`] repeats the limit check atomically.
    ///
    /// # Errors
    ///
    /// The first rule that fails, in this order: inactive, not started, expired, currency,
    /// eligibility, usage limit, customer limit, minimum order, no eligible items.
    pub fn check(&self, context: &CouponContext) -> Result<(), CouponRejection> {
        let rules = &self.rules;
        if !rules.active {
            return Err(CouponRejection::Inactive);
        }
        let now = context.now.unwrap_or_else(Timestamp::now);
        if rules.starts_at.is_some_and(|start| now < start) {
            return Err(CouponRejection::NotStarted);
        }
        if rules.ends_at.is_some_and(|end| now >= end) {
            return Err(CouponRejection::Expired);
        }
        let order = context.subtotal.currency();
        if let Some(currency) = rules.currency.or_else(|| self.discount.currency())
            && currency != order
        {
            return Err(CouponRejection::CurrencyMismatch {
                coupon: currency.to_string(),
                order: order.to_string(),
            });
        }
        match &rules.eligibility {
            Eligibility::Everyone => {}
            Eligibility::NewCustomers => {
                if context.customer.is_none() || !context.new_customer {
                    return Err(CouponRejection::NewCustomersOnly);
                }
            }
            Eligibility::Customers { ids } => {
                if !context
                    .customer
                    .as_ref()
                    .is_some_and(|customer| ids.iter().any(|id| id == customer))
                {
                    return Err(CouponRejection::CustomerNotEligible);
                }
            }
        }
        if rules.usage_limit.is_some_and(|limit| context.uses >= limit) {
            return Err(CouponRejection::UsageLimitReached);
        }
        if let Some(limit) = rules.per_customer_limit {
            if context.customer.is_none() {
                return Err(CouponRejection::CustomerNotEligible);
            }
            if context.customer_uses >= limit {
                return Err(CouponRejection::CustomerLimitReached);
            }
        }
        if let Some(minimum) = rules.minimum_order
            && (minimum.currency() != order || context.subtotal.minor() < minimum.minor())
        {
            return Err(CouponRejection::BelowMinimum { minimum });
        }
        if !context.has_eligible_items {
            return Err(CouponRejection::NoEligibleItems);
        }
        Ok(())
    }
}

/// What a coupon is checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CouponContext {
    /// The order subtotal (its currency is the order's).
    pub subtotal: Money,
    /// The time of the check; `None` for the system clock (pass `laravel::now().timestamp()` in
    /// the application so tests can move the clock).
    pub now: Option<Timestamp>,
    /// The customer, when signed in.
    pub customer: Option<String>,
    /// Whether the customer has no previous orders.
    pub new_customer: bool,
    /// Redemptions so far.
    pub uses: u64,
    /// This customer's redemptions so far.
    pub customer_uses: u64,
    /// Whether any line is in the coupon's scope.
    pub has_eligible_items: bool,
}

impl CouponContext {
    /// A context for an order with this subtotal, an anonymous customer and no previous use.
    #[must_use]
    pub fn new(subtotal: Money) -> CouponContext {
        CouponContext {
            subtotal,
            now: None,
            customer: None,
            new_customer: false,
            uses: 0,
            customer_uses: 0,
            has_eligible_items: true,
        }
    }

    /// Set the time.
    #[must_use]
    pub fn at(mut self, now: Timestamp) -> Self {
        self.now = Some(now);
        self
    }

    /// Set the customer.
    #[must_use]
    pub fn customer(mut self, customer: impl Into<String>, new_customer: bool) -> Self {
        self.customer = Some(customer.into());
        self.new_customer = new_customer;
        self
    }

    /// Set the usage counts.
    #[must_use]
    pub fn uses(mut self, uses: u64, customer_uses: u64) -> Self {
        self.uses = uses;
        self.customer_uses = customer_uses;
        self
    }

    /// Say whether any line is in scope.
    #[must_use]
    pub fn eligible_items(mut self, any: bool) -> Self {
        self.has_eligible_items = any;
        self
    }
}

/// How many coupons an order may combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StackingPolicy {
    /// The most coupons per order (1 by default: one coupon per order).
    pub max_coupons: usize,
}

impl Default for StackingPolicy {
    fn default() -> Self {
        StackingPolicy { max_coupons: 1 }
    }
}

impl StackingPolicy {
    /// Allow up to `max` coupons.
    #[must_use]
    pub fn max_coupons(max: usize) -> StackingPolicy {
        StackingPolicy { max_coupons: max }
    }

    /// Whether `candidate` may join the coupons already applied.
    ///
    /// # Errors
    ///
    /// [`CouponRejection::AlreadyApplied`], [`CouponRejection::TooManyCoupons`], or
    /// [`CouponRejection::NotStackable`] when either side can't be combined.
    pub fn admit(&self, applied: &[Coupon], candidate: &Coupon) -> Result<(), CouponRejection> {
        if applied.iter().any(|coupon| coupon.matches(&candidate.code)) {
            return Err(CouponRejection::AlreadyApplied);
        }
        if applied.len() >= self.max_coupons {
            return Err(CouponRejection::TooManyCoupons);
        }
        if !applied.is_empty()
            && (!candidate.rules.stackable || applied.iter().any(|coupon| !coupon.rules.stackable))
        {
            return Err(CouponRejection::NotStackable);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Percent;

    fn egp(text: &str) -> Money {
        Money::of(text, "EGP").unwrap()
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn rules_in_order() {
        let coupon = Coupon::new(" save10 ", Discount::percentage("s", Percent::from_int(10)))
            .between(
                Some(at("2026-12-01T00:00:00Z")),
                Some(at("2027-01-01T00:00:00Z")),
            )
            .minimum_order(egp("100"))
            .usage_limit(2)
            .per_customer_limit(1);
        assert_eq!(coupon.code, "SAVE10");
        assert!(coupon.matches("Save10"));
        assert_eq!(coupon.discount.coupon.as_deref(), Some("SAVE10"));
        let context = CouponContext::new(egp("150"))
            .at(at("2026-12-17T10:00:00Z"))
            .customer("42", false);
        assert_eq!(coupon.check(&context), Ok(()));
        assert_eq!(
            coupon.clone().active(false).check(&context),
            Err(CouponRejection::Inactive)
        );
        assert_eq!(
            coupon.check(&context.clone().at(at("2026-11-01T00:00:00Z"))),
            Err(CouponRejection::NotStarted)
        );
        assert_eq!(
            coupon.check(&context.clone().at(at("2027-01-01T00:00:00Z"))),
            Err(CouponRejection::Expired)
        );
        assert_eq!(
            coupon.check(&context.clone().uses(2, 0)),
            Err(CouponRejection::UsageLimitReached)
        );
        assert_eq!(
            coupon.check(&context.clone().uses(1, 1)),
            Err(CouponRejection::CustomerLimitReached)
        );
        let mut anonymous = context.clone();
        anonymous.customer = None;
        assert_eq!(
            coupon.check(&anonymous),
            Err(CouponRejection::CustomerNotEligible)
        );
        assert_eq!(
            coupon.check(&CouponContext {
                subtotal: egp("99.99"),
                ..context.clone()
            }),
            Err(CouponRejection::BelowMinimum {
                minimum: egp("100")
            })
        );
        assert_eq!(
            coupon.check(&context.clone().eligible_items(false)),
            Err(CouponRejection::NoEligibleItems)
        );
    }

    #[test]
    fn currency_and_eligibility() {
        let fixed = Coupon::new("TEN", Discount::fixed("t", Money::of("10", "USD").unwrap()));
        let rejection = fixed.check(&CouponContext::new(egp("100"))).unwrap_err();
        assert_eq!(rejection.code(), "currency_mismatch");
        let pinned = Coupon::new("P", Discount::percentage("p", Percent::from_int(5)))
            .currency(Currency::SAR);
        assert!(pinned.check(&CouponContext::new(egp("100"))).is_err());
        let new_only =
            Coupon::new("NEW", Discount::free("f")).eligibility(Eligibility::NewCustomers);
        assert_eq!(
            new_only.check(&CouponContext::new(egp("1")).customer("1", false)),
            Err(CouponRejection::NewCustomersOnly)
        );
        assert_eq!(
            new_only.check(&CouponContext::new(egp("1")).customer("1", true)),
            Ok(())
        );
        let listed = Coupon::new("VIP", Discount::free("f")).eligibility(Eligibility::Customers {
            ids: vec!["7".into()],
        });
        assert_eq!(
            listed.check(&CouponContext::new(egp("1")).customer("8", false)),
            Err(CouponRejection::CustomerNotEligible)
        );
        assert_eq!(
            listed.check(&CouponContext::new(egp("1")).customer("7", false)),
            Ok(())
        );
        let json = serde_json::to_value(&listed).unwrap();
        assert_eq!(json["rules"]["eligibility"]["type"], "customers");
        assert_eq!(serde_json::from_value::<Coupon>(json).unwrap(), listed);
    }

    #[test]
    fn stacking() {
        let a = Coupon::new("A", Discount::free("a"));
        let b = Coupon::new("B", Discount::free("b"));
        let one = StackingPolicy::default();
        assert_eq!(one.admit(&[], &a), Ok(()));
        assert_eq!(
            one.admit(std::slice::from_ref(&a), &a),
            Err(CouponRejection::AlreadyApplied)
        );
        assert_eq!(
            one.admit(std::slice::from_ref(&a), &b),
            Err(CouponRejection::TooManyCoupons)
        );
        let two = StackingPolicy::max_coupons(2);
        assert_eq!(
            two.admit(std::slice::from_ref(&a), &b),
            Err(CouponRejection::NotStackable)
        );
        let (a, b) = (a.stackable(), b.stackable());
        assert_eq!(two.admit(std::slice::from_ref(&a), &b), Ok(()));
    }
}
