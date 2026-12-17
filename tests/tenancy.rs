//! Per-tenant money settings through laravel-rust-tenants.

#![cfg(feature = "tenancy")]

use laravel::Application;
use money::format::Locale;
use money::{Currency, MoneySettings};
use serde_json::json;
use tenancy::{TenancyServiceProvider, Tenant};

#[laravel::test]
async fn a_tenant_overrides_the_configured_settings() {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("MONEY_CURRENCY", "EGP")
        .with_env("TENANCY_ISOLATION", "none")
        .with_providers(|providers| {
            providers.add(money::MoneyServiceProvider::new().without_migrations());
            providers.add(TenancyServiceProvider::new().without_migrations());
        })
        .create();
    app.scope(async || {
        assert_eq!(MoneySettings::current().currency, Currency::EGP);

        let mut saudi = Tenant::new(1_i64);
        saudi.data.insert(
            "money".into(),
            json!({"currency": "SAR", "locale": "ar", "tax_preset": "sa_vat", "tax_region": "SA", "prices_include_tax": true}),
        );
        let settings = tenancy::run(saudi, async { MoneySettings::current() }).await.unwrap();
        assert_eq!(settings.currency, Currency::SAR);
        assert_eq!(settings.locale, Locale::Ar);
        assert!(settings.prices_include_tax);

        let mut broken = Tenant::new(2_i64);
        broken.data.insert("money".into(), json!({"currency": "nope"}));
        let settings = tenancy::run(broken, async { MoneySettings::current() }).await.unwrap();
        assert_eq!(settings.currency, Currency::EGP, "an invalid override is ignored");

        let plain = tenancy::run(Tenant::new(3_i64), async { MoneySettings::current() }).await.unwrap();
        assert_eq!(plain.currency, Currency::EGP);
    })
    .await;
}
