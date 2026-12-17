//! The database stores: coupon redemptions and exchange rates, on every backend.

#![cfg(feature = "database")]

mod common;

use money::discount::{Coupon, CouponRedemptions, CouponRejection, DatabaseRedemptions, Discount};
use money::fx::{DatabaseRates, ExchangeRate, RateProvider};
use money::{Currency, Money, MoneyError, Rounding};

#[laravel::test]
async fn coupon_redemptions_enforce_limits_in_the_database() {
    common::each_backend(|_| async {
        let store = DatabaseRedemptions::new();
        let coupon = Coupon::new("spring", Discount::free("f"))
            .usage_limit(2)
            .per_customer_limit(1);

        let first = store.redeem(&coupon, Some("a"), "order-1").await.unwrap();
        assert_eq!(first.code, "SPRING");
        let again = store.redeem(&coupon, Some("a"), "order-1").await.unwrap();
        assert_eq!(again.reference, "order-1");
        assert_eq!(store.uses("spring", Some("a")).await.unwrap(), (1, 1));

        let error = store
            .redeem(&coupon, Some("a"), "order-2")
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                MoneyError::Coupon {
                    reason: CouponRejection::CustomerLimitReached,
                    ..
                }
            ),
            "{error:?}"
        );
        let error = store.redeem(&coupon, None, "order-3").await.unwrap_err();
        assert!(matches!(
            error,
            MoneyError::Coupon {
                reason: CouponRejection::CustomerNotEligible,
                ..
            }
        ));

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
        assert_eq!(store.uses("SPRING", None).await.unwrap(), (2, 0));

        // The counter matches the redemptions after refusals.
        let uses: i64 =
            laravel::db::query!("SELECT uses FROM money_coupon_usages WHERE code = 'SPRING'")
                .scalar::<i64>()
                .await
                .unwrap()
                .unwrap();
        assert_eq!(uses, 2);

        assert!(store.release("spring", "order-1").await.unwrap());
        assert!(!store.release("spring", "order-1").await.unwrap());
        store.redeem(&coupon, Some("c"), "order-5").await.unwrap();

        let unlimited = Coupon::new("open", Discount::free("f"));
        for index in 0..5 {
            store
                .redeem(&unlimited, None, &format!("o{index}"))
                .await
                .unwrap();
        }
        assert_eq!(store.uses("open", None).await.unwrap().0, 5);
    })
    .await;
}

#[laravel::test]
async fn database_rates_are_dated_and_invertible() {
    common::each_backend(|_| async {
        let day = |text: &str| text.parse::<laravel::time::civil::Date>().unwrap();
        let usd_egp = |rate: &str, on: &str| {
            ExchangeRate::new(Currency::USD, Currency::EGP, rate)
                .unwrap()
                .on(day(on))
                .provider("cbe")
        };
        DatabaseRates::store_all(&[
            usd_egp("47.10", "2026-11-01"),
            usd_egp("48.255", "2026-12-01"),
            ExchangeRate::new(Currency::EUR, Currency::USD, "1.0812345678901234")
                .unwrap()
                .on(day("2026-12-01")),
        ])
        .await
        .unwrap();
        // Replacing the same pair, day and provider keeps one row.
        DatabaseRates::store(&usd_egp("48.25", "2026-12-01"))
            .await
            .unwrap();

        let rates = DatabaseRates::new();
        let latest = rates
            .rate(Currency::USD, Currency::EGP, None)
            .await
            .unwrap();
        assert_eq!(latest.rate.to_string(), "48.25");
        assert_eq!(latest.on, Some(day("2026-12-01")));
        assert_eq!(latest.provider, "cbe");
        let november = rates
            .rate(Currency::USD, Currency::EGP, Some(day("2026-11-20")))
            .await
            .unwrap();
        assert_eq!(november.rate.to_string(), "47.1");
        assert!(matches!(
            rates
                .rate(Currency::USD, Currency::EGP, Some(day("2026-01-01")))
                .await,
            Err(MoneyError::RateNotFound { .. })
        ));
        let inverse = rates
            .rate(Currency::EGP, Currency::USD, None)
            .await
            .unwrap();
        let back = inverse
            .convert(&Money::of("48.25", "EGP").unwrap(), Rounding::Unnecessary)
            .unwrap();
        assert_eq!(back, Money::of("1", "USD").unwrap());
        let precise = rates
            .rate(Currency::EUR, Currency::USD, None)
            .await
            .unwrap();
        assert_eq!(
            precise.rate.to_string(),
            "1.0812345678901234",
            "every digit survives"
        );
        assert_eq!(
            DatabaseRates::from_provider("other")
                .rate(Currency::USD, Currency::EGP, None)
                .await
                .ok(),
            None
        );
        assert_eq!(
            rates
                .rate(Currency::EGP, Currency::EGP, None)
                .await
                .unwrap()
                .rate
                .to_string(),
            "1"
        );
        let count: i64 = laravel::db::query!("SELECT COUNT(*) FROM money_exchange_rates")
            .scalar::<i64>()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(count, 3);
    })
    .await;
}
