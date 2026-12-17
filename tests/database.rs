//! Money in models: two embedded columns, a numeric column pair, and JSON.

#![cfg(feature = "database")]

mod common;

use laravel::db;
use laravel::model::{create, model, update};
use money::db::{MajorMoney, from_columns, to_columns};
use money::{Currency, Money, Rounding};

#[model]
pub struct Order {
    pub id: i64,
    #[embed]
    pub total: Money,
    #[embed]
    pub refunded: Money,
    #[embed]
    pub price: MajorMoney,
    pub snapshot: Money,
    pub created_at: laravel::time::Timestamp,
    pub updated_at: laravel::time::Timestamp,
}

#[laravel::test]
async fn money_round_trips_through_a_model() {
    common::each_backend(|_| async {
        let total = Money::of("1500.25", "EGP").unwrap();
        let price = MajorMoney::from(Money::of("1.250", "KWD").unwrap());
        let snapshot = Money::of("19.99", "USD").unwrap();
        let mut order = create!(Order {
            total: total,
            refunded: (Money::zero(Currency::EGP)),
            price: price,
            snapshot: snapshot,
        })
        .await
        .unwrap();

        let found = Order::query().find(order.id).await.unwrap().unwrap();
        assert_eq!(found.total, total);
        assert!(found.refunded.is_zero());
        assert_eq!(
            found.price.to_money(Rounding::Unnecessary).unwrap(),
            Money::of("1.25", "KWD").unwrap()
        );
        assert_eq!(found.snapshot, snapshot);

        let refund = Money::of("100", "EGP").unwrap();
        update!(order { refunded: refund }).await.unwrap();
        let big = Order::query()
            .filter(Order::total.amount.gt(100_000) & Order::total.currency.eq(Currency::EGP))
            .get()
            .await
            .unwrap();
        assert_eq!(big.len(), 1);
        assert_eq!(big[0].refunded, refund);

        let row = db::query!("SELECT total_amount, total_currency FROM orders")
            .select_one()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("total_amount").unwrap(), 150_025);
        assert_eq!(row.try_get::<String>("total_currency").unwrap(), "EGP");
    })
    .await;
}

#[test]
fn legacy_column_pairs() {
    let amount: laravel::numeric::Decimal = "150.250".parse().unwrap();
    let money = from_columns(&amount, "جنية مصري", Currency::USD, Rounding::Unnecessary).unwrap();
    assert_eq!(money, Money::of("150.25", "EGP").unwrap());
    let defaulted = from_columns(&amount, " ", Currency::EGP, Rounding::Unnecessary).unwrap();
    assert_eq!(defaulted.currency(), Currency::EGP);
    let (decimal, code) = to_columns(&money);
    assert_eq!(
        (decimal.to_string().as_str(), code.as_str()),
        ("150.25", "EGP")
    );
    let three: laravel::numeric::Decimal = "1.005".parse().unwrap();
    assert!(from_columns(&three, "EGP", Currency::EGP, Rounding::Unnecessary).is_err());
    assert_eq!(
        from_columns(&three, "EGP", Currency::EGP, Rounding::HalfEven)
            .unwrap()
            .minor(),
        100
    );
}
