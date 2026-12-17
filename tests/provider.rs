//! The service provider: configuration, custom currencies, the converter, HTTP rates and the
//! commands.

mod common;

use std::time::Duration;

use laravel::http::client;
use laravel::testing::MakesConsoleRequests;
use money::fx::{CachedRates, Converter, HttpRates, RateProvider};
use money::{Currency, Money, MoneyError, MoneySettings};
use serde_json::json;

fn usd_table() -> serde_json::Value {
    json!({"result": "success", "base_code": "USD", "time_last_update_utc": "Thu, 17 Dec 2026 00:00:01 +0000",
           "rates": {"USD": 1, "EGP": 48.25, "SAR": 3.75}})
}

#[laravel::test]
async fn configuration_comes_from_the_environment() {
    let app = common::plain(&[
        ("MONEY_CURRENCY", "SAR"),
        ("MONEY_LOCALE", "ar"),
        ("MONEY_CURRENCIES", "PTS:0:Points"),
        ("MONEY_TAX_PRESET", "sa_vat"),
        ("MONEY_TAX_REGION", "SA"),
    ])
    .create();
    app.scope(async || {
        let settings = MoneySettings::current();
        assert_eq!(settings.currency, Currency::SAR);
        assert_eq!(settings.locale, money::format::Locale::Ar);
        let breakdown = settings
            .pricer()
            .price(&[money::LineItem::new(
                "a",
                "A",
                Money::of("100", "SAR").unwrap(),
                1,
            )])
            .unwrap();
        assert_eq!(breakdown.tax_total, Money::of("15", "SAR").unwrap());
    })
    .await;
    app.command("money:currencies points")
        .await
        .assert_successful()
        .assert_output_contains("PTS");
    assert_eq!(Currency::of("PTS").unwrap().exponent(), 0);
}

#[laravel::test]
async fn the_currency_list() {
    let app = common::plain(&[]).create();
    app.command("money:currencies")
        .await
        .assert_successful()
        .assert_output_contains("EGP")
        .assert_output_contains("ج.م")
        .assert_output_contains("KWD");
}

#[laravel::test]
async fn an_invalid_configuration_stops_the_boot() {
    let app = common::plain(&[("MONEY_ROUNDING", "sideways")]).create();
    app.command("money:currencies").await.assert_failed();
}

#[laravel::test]
async fn http_rates_are_fetched_cached_and_served_stale() {
    let app = common::plain(&[("MONEY_FX_DRIVER", "http")]).create();
    app.scope(async || {
        let http = client::fake().with(
            "open.er-api.com/*",
            client::sequence()
                .push(usd_table())
                .push(500)
                .when_empty(500),
        );
        let converter = laravel::container::resolve::<Converter>().await.unwrap();
        let ten = Money::of("10", "USD").unwrap();
        let conversion = converter.convert(&ten, Currency::EGP, None).await.unwrap();
        assert_eq!(conversion.converted, Money::of("482.50", "EGP").unwrap());
        assert_eq!(conversion.rate.provider, "open.er-api.com");
        // Cached: no second request.
        converter.convert(&ten, Currency::EGP, None).await.unwrap();
        http.assert_sent_count(1);
        http.assert_sent(|request| request.url() == "https://open.er-api.com/v6/latest/USD");

        // The fresh copy expires; the API fails; the stale copy answers.
        laravel::cache::forget("money:fx:open.er-api.com:USD:EGP:latest")
            .await
            .unwrap();
        let stale = converter.convert(&ten, Currency::EGP, None).await.unwrap();
        assert_eq!(stale.converted, conversion.converted);
        http.assert_sent_count(2);

        // Without a stale copy the failure surfaces.
        let strict = CachedRates::new(HttpRates::new("https://open.er-api.com/v6/latest/{base}"))
            .stale_for(None)
            .ttl(Duration::from_secs(60))
            .prefix("strict");
        let error = strict
            .rate(Currency::USD, Currency::SAR, None)
            .await
            .unwrap_err();
        assert!(matches!(error, MoneyError::Provider { .. }), "{error:?}");
        // A missing pair is "not found", not a failure.
        let missing = client::fake().with("open.er-api.com/*", usd_table());
        let error = strict
            .rate(Currency::USD, Currency::KWD, None)
            .await
            .unwrap_err();
        assert!(
            matches!(error, MoneyError::RateNotFound { .. }),
            "{error:?}"
        );
        drop(missing);
    })
    .await;
}

#[laravel::test]
async fn historical_tables_use_the_date_in_the_url() {
    let app = common::plain(&[]).create();
    app.scope(async || {
        let http = client::fake().with(
            "api.frankfurter.app/*",
            json!({"base": "EUR", "date": "2026-06-30", "rates": {"USD": 1.0712}}),
        );
        let rates =
            HttpRates::new("https://api.frankfurter.app/{date}?from={base}").token("secret");
        let rate = rates
            .rate(
                Currency::EUR,
                Currency::USD,
                Some("2026-06-30".parse().unwrap()),
            )
            .await
            .unwrap();
        assert_eq!(rate.rate.to_string(), "1.0712");
        assert_eq!(rate.on, Some("2026-06-30".parse().unwrap()));
        http.assert_sent(|request| {
            request.url() == "https://api.frankfurter.app/2026-06-30?from=EUR"
                && request.header("authorization") == Some("Bearer secret")
        });
        let _down = client::fake().with("api.frankfurter.app/*", 503);
        assert!(matches!(
            rates.rate(Currency::EUR, Currency::GBP, None).await,
            Err(MoneyError::Provider { .. })
        ));
    })
    .await;
}

#[laravel::test]
async fn the_rates_command_prints_rates() {
    let app = common::plain(&[("MONEY_FX_DRIVER", "http"), ("MONEY_CURRENCY", "USD")]).create();
    app.scope(async || {
        let _http = client::fake().with("open.er-api.com/*", usd_table());
        app.command("money:rates --to EGP,SAR,KWD")
            .await
            .assert_successful()
            .assert_output_contains("USD/EGP")
            .assert_output_contains("48.25")
            .assert_output_contains("USD/SAR")
            .assert_error_output_contains("USD/KWD");
    })
    .await;
}
