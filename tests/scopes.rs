//! Central and tenant records side by side: one shared database and a database per tenant, on
//! every backend, with laravel-rust-tenants.

#![cfg(all(feature = "tenancy", feature = "cart"))]

mod common;

use common::Backend;
use common::tenancy_app::{provision, run};
use money::cart::{Cart, CartStore, DatabaseCartStore};
use money::discount::{Coupon, CouponRedemptions, DatabaseRedemptions, Discount};
use money::fx::{DatabaseRates, ExchangeRate, RateProvider};
use money::ledger::{AccountKey, DatabaseLedger, Ledger, Posting};
use money::{Currency, Money, MoneyError, Scope};
use tenancy::{Tenancy, Tenant};

laravel::db::migrations!(fn legacy_migrations = "tests/fixtures/legacy_migrations");

fn wallet() -> AccountKey {
    AccountKey::new("user:1", "wallet", Currency::EGP)
}

fn welcome() -> Coupon {
    Coupon::new("welcome", Discount::free("f"))
        .usage_limit(1)
        .per_customer_limit(1)
}

/// Write one owner's records: a wallet credit of `n` EGP, a coupon redemption (limited to one
/// use per owner), a cart for customer `c<n>`, and a USD rate of `n`.
async fn write(scope: &Scope, n: i64) {
    DatabaseLedger::new()
        .scope(scope.clone())
        .credit(
            &wallet(),
            Posting::new(Money::from_minor(n * 100, Currency::EGP)),
        )
        .await
        .unwrap();
    DatabaseRedemptions::new()
        .scope(scope.clone())
        .redeem(&welcome(), Some("buyer"), "order-1")
        .await
        .unwrap();
    let mut cart = Cart::new("cart-1", Currency::EGP);
    cart.customer(format!("c{n}"), false);
    DatabaseCartStore::new()
        .scope(scope.clone())
        .save(&cart)
        .await
        .unwrap();
    DatabaseRates::new()
        .scope(scope.clone())
        .put(&ExchangeRate::new(Currency::USD, Currency::EGP, &n.to_string()).unwrap())
        .await
        .unwrap();
}

/// What `scope` sees: (wallet balance in minor units, coupon uses, cart customer, USD rate).
async fn read(scope: &Scope) -> (i64, u64, Option<String>, String) {
    let balance = DatabaseLedger::new()
        .scope(scope.clone())
        .balance(&wallet())
        .await
        .unwrap()
        .minor();
    let (uses, _) = DatabaseRedemptions::new()
        .scope(scope.clone())
        .uses("welcome", None)
        .await
        .unwrap();
    let customer = DatabaseCartStore::new()
        .scope(scope.clone())
        .load("cart-1")
        .await
        .unwrap()
        .and_then(|cart| cart.customer);
    let rate = DatabaseRates::new()
        .scope(scope.clone())
        .rate(Currency::USD, Currency::EGP, None)
        .await
        .unwrap()
        .value(0)
        .to_string();
    (balance, uses, customer, rate)
}

fn expected(n: i64) -> (i64, u64, Option<String>, String) {
    (n * 100, 1, Some(format!("c{n}")), n.to_string())
}

/// How many rows of each money table in the central database belong to tenants.
async fn tenant_rows_in_central_database() -> i64 {
    Scope::Central
        .run(async {
            let mut total = 0;
            for table in [
                "money_exchange_rates",
                "money_coupon_usages",
                "money_coupon_redemptions",
                "money_carts",
                "money_ledger_accounts",
                "money_ledger_entries",
            ] {
                total += laravel::db::default_connection()
                    .unwrap()
                    .query(laravel::db::AssertSqlSafe(format!(
                        "SELECT COUNT(*) FROM {table} WHERE tenant_id <> ''"
                    )))
                    .scalar::<i64>()
                    .await
                    .unwrap()
                    .unwrap_or(0);
            }
            total
        })
        .await
        .unwrap()
}

async fn exercise(tenancy: Tenancy, per_tenant: bool) {
    let a = provision(&tenancy, Tenant::new(0_i64)).await;
    let b = provision(&tenancy, Tenant::new(0_i64)).await;
    let (sa, sb) = (Scope::tenant(&a.id), Scope::tenant(&b.id));

    // Write from central context, for every owner.
    write(&Scope::Central, 100).await;
    write(&sa, 200).await;
    write(&sb, 300).await;

    // Each owner sees only its own records, read from central context.
    assert_eq!(read(&Scope::Central).await, expected(100));
    assert_eq!(
        read(&Scope::Current).await,
        expected(100),
        "central context"
    );
    assert_eq!(read(&sa).await, expected(200));
    assert_eq!(read(&sb).await, expected(300));

    // Where the rows physically are: in their tenant's database with database-per-tenant, in the
    // shared one otherwise.
    let in_central = tenant_rows_in_central_database().await;
    if per_tenant {
        assert_eq!(
            in_central, 0,
            "tenant rows leaked into the central database"
        );
    } else {
        assert!(in_central > 0);
    }

    // A per-owner coupon limit: the central redemption didn't use up the tenants'.
    let refused = DatabaseRedemptions::new()
        .scope(sa.clone())
        .redeem(&welcome(), Some("other"), "order-2")
        .await
        .unwrap_err();
    assert!(matches!(refused, MoneyError::Coupon { .. }));

    // Inside tenant A: the current scope is A, central and B are still reachable explicitly.
    let inside = tenancy
        .run(a.clone(), {
            let sb = sb.clone();
            async move {
                (
                    read(&Scope::Current).await,
                    read(&Scope::Central).await,
                    read(&sb).await,
                )
            }
        })
        .await
        .unwrap();
    assert_eq!(inside.0, expected(200));
    assert_eq!(inside.1, expected(100), "central from a tenant scope");
    assert_eq!(
        inside.2,
        expected(300),
        "another tenant from a tenant scope"
    );

    // Tenant rates fall back to the central ones, unless told not to.
    DatabaseRates::new()
        .scope(Scope::Central)
        .put(&ExchangeRate::new(Currency::USD, Currency::SAR, "3.75").unwrap())
        .await
        .unwrap();
    let fallback = DatabaseRates::new()
        .scope(sa.clone())
        .rate(Currency::USD, Currency::SAR, None)
        .await
        .unwrap();
    assert_eq!(fallback.value(2).to_string(), "3.75");
    assert!(
        DatabaseRates::new()
            .scope(sa.clone())
            .without_central_fallback()
            .rate(Currency::USD, Currency::SAR, None)
            .await
            .is_err()
    );
    assert!(
        DatabaseRates::new()
            .scope(Scope::Central)
            .rate(Currency::USD, Currency::AED, None)
            .await
            .is_err()
    );

    // An unknown tenant is an error, not the central database.
    let missing = DatabaseLedger::new()
        .scope(Scope::tenant(987_654))
        .balance(&wallet())
        .await
        .unwrap_err();
    assert!(matches!(missing, MoneyError::NotFound(_)), "{missing:?}");

    // Concurrent scopes on one task: central, A (from inside its scope) and B.
    let credit = |scope: Scope, n: i64| async move {
        let ledger = DatabaseLedger::new().scope(scope);
        ledger
            .credit(&wallet(), Posting::new(Money::from_minor(n, Currency::EGP)))
            .await
            .unwrap();
        ledger.balance(&wallet()).await.unwrap().minor()
    };
    let (central, in_a, in_b) = tokio::join!(
        credit(Scope::Central, 1),
        tenancy.run(a.clone(), credit(Scope::Current, 2)),
        credit(sb.clone(), 3),
    );
    assert_eq!(central, 10_001);
    assert_eq!(in_a.unwrap(), 20_002);
    assert_eq!(in_b, 30_003);

    // A spawned task keeps its tenant.
    let spawned = tenancy
        .run(a.clone(), async {
            tenancy::spawn(async { read(&Scope::Current).await.0 })
                .await
                .unwrap()
        })
        .await
        .unwrap();
    assert_eq!(spawned, 20_002);
}

#[laravel::test]
async fn one_shared_database_keeps_owners_apart() {
    for backend in Backend::available() {
        run(backend, "none", "mshared", None, None, |tenancy| {
            exercise(tenancy, false)
        })
        .await;
    }
}

#[laravel::test]
async fn a_database_per_tenant_keeps_owners_apart() {
    for backend in Backend::available() {
        run(backend, "database", "mpertenant", None, None, |tenancy| {
            exercise(tenancy, true)
        })
        .await;
    }
}

#[laravel::test]
async fn upgrading_a_tenant_database_marks_its_rows() {
    for backend in Backend::available() {
        run(
            backend,
            "database",
            "mupgrade",
            None,
            Some(legacy_migrations),
            |tenancy| async move {
                let tenant = provision(&tenancy, Tenant::new(0_i64)).await;
                let id = tenant.id.to_string();
                let backfilled = tenancy
                    .run(tenant.clone(), async {
                        // A row written by 0.1.2, before the owner column.
                        let now = laravel::now().timestamp();
                        laravel::db::query!(
                            "INSERT INTO money_ledger_accounts (owner, purse, currency, balance, overdraft, created_at, updated_at) VALUES ('user:1', 'wallet', 'EGP', 4200, 'none', {now}, {now})"
                        )
                        .insert()
                        .await
                        .unwrap();
                        let migrations = money::migrations::tenant();
                        laravel_database::db::migrations::Migrator {
                            connection: laravel::db::default_connection().unwrap(),
                            migrations: &migrations,
                        }
                        .migrate(|_| {})
                        .await
                        .unwrap();
                        laravel::db::query!("SELECT tenant_id FROM money_ledger_accounts")
                            .scalar::<String>()
                            .await
                            .unwrap()
                    })
                    .await
                    .unwrap();
                assert_eq!(backfilled.as_deref(), Some(id.as_str()));
                let balance = DatabaseLedger::new()
                    .scope(Scope::Tenant(id))
                    .balance(&wallet())
                    .await
                    .unwrap();
                assert_eq!(balance.minor(), 4200, "the old row stays the tenant's");
            },
        )
        .await;
    }
}

#[laravel::test]
async fn upgrading_a_shared_database_keeps_its_rows_central() {
    for backend in Backend::available() {
        run(
            backend,
            "none",
            "mupshared",
            None,
            Some(legacy_migrations),
            |tenancy| async move {
                let tenant = provision(&tenancy, Tenant::new(0_i64)).await;
                let now = laravel::now().timestamp();
                laravel::db::query!(
                    "INSERT INTO money_ledger_accounts (owner, purse, currency, balance, overdraft, created_at, updated_at) VALUES ('user:1', 'wallet', 'EGP', 4200, 'none', {now}, {now})"
                )
                .insert()
                .await
                .unwrap();
                // Migrated from inside a tenant scope, on the shared connection.
                tenancy
                    .run(tenant.clone(), async {
                        let migrations = money::migrations::tenant();
                        laravel_database::db::migrations::Migrator {
                            connection: laravel::db::default_connection().unwrap(),
                            migrations: &migrations,
                        }
                        .migrate(|_| {})
                        .await
                        .unwrap();
                    })
                    .await
                    .unwrap();
                let owner = laravel::db::query!("SELECT tenant_id FROM money_ledger_accounts")
                    .scalar::<String>()
                    .await
                    .unwrap();
                assert_eq!(owner.as_deref(), Some(""), "the old row stays central");
                let balance = DatabaseLedger::new()
                    .scope(Scope::Central)
                    .balance(&wallet())
                    .await
                    .unwrap();
                assert_eq!(balance.minor(), 4200);
            },
        )
        .await;
    }
}
