//! Per-owner money settings from the spatie-style table: central values, tenant values, locked
//! keys, the synchronous view inside a tenant scope, on both tenancy layouts and every backend.

#![cfg(feature = "tenancy")]

mod common;

use common::Backend;
use common::tenancy_app::{provision, run};
use money::format::Locale;
use money::overrides::DatabaseSettings;
use money::{Currency, MoneySettings, Owner, Scope};
use serde_json::json;
use tenancy::{Tenancy, Tenant};

async fn exercise(tenancy: Tenancy, per_tenant: bool) {
    let settings = DatabaseSettings::new();
    let a = provision(&tenancy, Tenant::new(0_i64)).await;
    let mut b = Tenant::new(0_i64);
    b.data.insert("money".into(), json!({"locale": "ar"}));
    let b = provision(&tenancy, b).await;
    let (oa, ob) = (
        Owner::Tenant(a.id.to_string()),
        Owner::Tenant(b.id.to_string()),
    );

    settings
        .put(&Owner::Central, "money", "currency", &json!("USD"), false)
        .await
        .unwrap();
    settings
        .put(
            &Owner::Central,
            "money",
            "tax_preset",
            &json!("eg_vat"),
            true,
        )
        .await
        .unwrap();
    settings
        .put(&oa, "money", "currency", &json!("SAR"), false)
        .await
        .unwrap();
    settings
        .put(&oa, "money", "tax_preset", &json!("none"), false)
        .await
        .unwrap();
    settings
        .put(
            &ob,
            "money",
            "tax_rules",
            &json!([{"tax": {"id": "gst", "name": "GST", "rate": "5"}, "regions": []}]),
            false,
        )
        .await
        .unwrap();

    // Tenant rows sit in each tenant's own table with a database per tenant, under
    // `tenant:<id>:money` in the central table otherwise.
    let prefixed = Scope::Central
        .run(async {
            laravel::db::query!("SELECT COUNT(*) FROM settings WHERE name = 'currency'")
                .scalar::<i64>()
                .await
                .unwrap()
                .unwrap_or(0)
        })
        .await
        .unwrap();
    assert_eq!(prefixed, if per_tenant { 1 } else { 2 });

    let central = MoneySettings::resolve(&Scope::Central).await.unwrap();
    assert_eq!(central.currency, Currency::USD);
    assert_eq!(central.tax_preset, "eg_vat");

    let in_a = MoneySettings::resolve(&Scope::tenant(&a.id)).await.unwrap();
    assert_eq!(in_a.currency, Currency::SAR);
    assert_eq!(in_a.tax_preset, "eg_vat", "locked centrally");

    let in_b = MoneySettings::resolve(&Scope::tenant(&b.id)).await.unwrap();
    assert_eq!(in_b.currency, Currency::USD, "inherits the central value");
    assert_eq!(in_b.locale, Locale::Ar, "from the tenant's data");
    assert_eq!(in_b.tax_rules().rules().len(), 1);
    assert_eq!(in_b.tax_rules().rules()[0].tax.id, "gst");

    // The synchronous view: what the bootstrapper resolved when the scope started.
    let current = tenancy
        .run(a.clone(), async { MoneySettings::current() })
        .await
        .unwrap();
    assert_eq!(current.currency, Currency::SAR);
    let current_b = tenancy
        .run(b.clone(), async {
            (
                MoneySettings::current(),
                MoneySettings::resolve(&Scope::Current).await.unwrap(),
            )
        })
        .await
        .unwrap();
    assert_eq!(current_b.0, current_b.1);
    assert_eq!(
        MoneySettings::current().currency,
        Currency::EGP,
        "central: the configuration"
    );

    // A stored value that doesn't parse is an error naming the key.
    settings
        .put(&oa, "money", "rounding", &json!("sideways"), false)
        .await
        .unwrap();
    let error = MoneySettings::resolve(&Scope::tenant(&a.id))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("money.rounding"), "{error}");
    // ... and the scope still starts, with the configuration.
    let fallback = tenancy
        .run(a.clone(), async { MoneySettings::current() })
        .await
        .unwrap();
    assert_eq!(fallback.currency, Currency::EGP);
}

#[laravel::test]
async fn settings_on_one_shared_database() {
    for backend in Backend::available() {
        run(
            backend,
            "none",
            "msetshared",
            Some(DatabaseSettings::new()),
            None,
            |t| exercise(t, false),
        )
        .await;
    }
}

#[laravel::test]
async fn settings_in_each_tenant_database() {
    for backend in Backend::available() {
        run(
            backend,
            "database",
            "msetpertenant",
            Some(DatabaseSettings::new()),
            None,
            |t| exercise(t, true),
        )
        .await;
    }
}
