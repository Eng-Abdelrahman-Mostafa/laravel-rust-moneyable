//! The spatie-compatible settings table on every backend.

#![cfg(feature = "database")]

mod common;

use money::Owner;
use money::overrides::{DatabaseSettings, SettingsProvider, SettingsProviders, TenantRows};
use serde_json::json;

#[laravel::test]
async fn the_settings_table_holds_central_and_tenant_values() {
    for backend in common::Backend::available() {
        let app = common::configure(backend)
            .with_migrations(DatabaseSettings::migrations())
            .create();
        app.scope(async || {
            let settings = DatabaseSettings::new().tenant_rows(TenantRows::CentralTable);
            let seven = Owner::Tenant("7".into());
            settings
                .put(&Owner::Central, "money", "currency", &json!("EGP"), false)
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
                .put(
                    &Owner::Central,
                    "money",
                    "prices_include_tax",
                    &json!(true),
                    false,
                )
                .await
                .unwrap();
            settings
                .put(&seven, "money", "currency", &json!("SAR"), false)
                .await
                .unwrap();
            settings
                .put(&seven, "money", "tax_preset", &json!("none"), false)
                .await
                .unwrap();
            settings
                .put(&seven, "money", "currency", &json!("AED"), false)
                .await
                .unwrap();

            let central = settings.load(&Owner::Central, "money").await.unwrap();
            assert_eq!(central["currency"].value, json!("EGP"));
            assert!(central["tax_preset"].locked);
            assert_eq!(central["prices_include_tax"].value, json!(true));

            let rows = settings.load(&seven, "money").await.unwrap();
            assert_eq!(
                rows["currency"].value,
                json!("AED"),
                "replaced, not duplicated"
            );

            let merged = SettingsProviders::new()
                .with(settings.clone())
                .resolve(&seven, "money")
                .await
                .unwrap();
            assert_eq!(merged["currency"], json!("AED"));
            assert_eq!(merged["tax_preset"], json!("eg_vat"), "locked centrally");

            settings.forget(&seven, "money", "currency").await.unwrap();
            assert!(
                !settings
                    .load(&seven, "money")
                    .await
                    .unwrap()
                    .contains_key("currency")
            );
            assert!(
                settings
                    .load(&Owner::Tenant("8".into()), "money")
                    .await
                    .unwrap()
                    .is_empty()
            );
        })
        .await;
    }
}
