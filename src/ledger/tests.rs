use super::*;
use crate::pricing::{LineItem, Pricer};
use crate::tax::presets;

fn egp(text: &str) -> Money {
    Money::of(text, "EGP").unwrap()
}

fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn credits_debits_and_overdrafts() {
    run(async {
        let ledger = MemoryLedger::new();
        let wallet = AccountKey::new("student:1", "wallet", Currency::EGP);
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("0"));
        ledger
            .credit(&wallet, Posting::new(egp("100")))
            .await
            .unwrap();
        let error = ledger
            .debit(&wallet, Posting::new(egp("100.01")))
            .await
            .unwrap_err();
        assert!(
            matches!(error, MoneyError::InsufficientFunds { .. }),
            "{error:?}"
        );
        ledger
            .debit(&wallet, Posting::new(egp("100")))
            .await
            .unwrap();

        ledger
            .set_overdraft(&wallet, Overdraft::Limit { limit: egp("50") })
            .await
            .unwrap();
        ledger
            .debit(&wallet, Posting::new(egp("50")))
            .await
            .unwrap();
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("-50"));
        assert!(
            ledger
                .debit(&wallet, Posting::new(egp("0.01")))
                .await
                .is_err()
        );
        ledger
            .set_overdraft(&wallet, Overdraft::Unlimited)
            .await
            .unwrap();
        ledger
            .debit(&wallet, Posting::new(egp("1000")))
            .await
            .unwrap();
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("-1050"));
        ledger.verify(&wallet).await.unwrap();

        assert!(matches!(
            ledger
                .credit(&wallet, Posting::new(Money::of("1", "USD").unwrap()))
                .await,
            Err(MoneyError::CurrencyMismatch { .. })
        ));
        assert!(matches!(
            ledger.credit(&wallet, Posting::new(egp("0"))).await,
            Err(MoneyError::Invalid(_))
        ));
        assert!(matches!(
            ledger
                .set_overdraft(
                    &wallet,
                    Overdraft::Limit {
                        limit: Money::of("1", "USD").unwrap()
                    }
                )
                .await,
            Err(MoneyError::CurrencyMismatch { .. })
        ));
    });
}

#[test]
fn idempotent_postings() {
    run(async {
        let ledger = MemoryLedger::new();
        let wallet = AccountKey::new("student:1", "wallet", Currency::EGP);
        let first = ledger
            .credit(&wallet, Posting::new(egp("500")).idempotency_key("topup-1"))
            .await
            .unwrap();
        let again = ledger
            .credit(&wallet, Posting::new(egp("500")).idempotency_key("topup-1"))
            .await
            .unwrap();
        assert_eq!(first, again);
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("500"));
        assert!(matches!(
            ledger
                .credit(&wallet, Posting::new(egp("400")).idempotency_key("topup-1"))
                .await,
            Err(MoneyError::IdempotencyConflict(key)) if key == "topup-1"
        ));
        assert!(matches!(
            ledger
                .debit(&wallet, Posting::new(egp("500")).idempotency_key("topup-1"))
                .await,
            Err(MoneyError::IdempotencyConflict(_))
        ));
        // Keys are per account.
        let other = AccountKey::new("student:2", "wallet", Currency::EGP);
        ledger
            .credit(&other, Posting::new(egp("1")).idempotency_key("topup-1"))
            .await
            .unwrap();
    });
}

#[test]
fn reversals_and_transfers() {
    run(async {
        let ledger = MemoryLedger::new();
        let wallet = AccountKey::new("student:1", "wallet", Currency::EGP);
        let school = AccountKey::new("tenant:1", "revenue", Currency::EGP);
        let topup = ledger
            .credit(&wallet, Posting::new(egp("300")).reference("invoice-7"))
            .await
            .unwrap();
        let (debit, credit) = ledger
            .transfer(
                &wallet,
                &school,
                Posting::new(egp("200")).reference("order-1"),
            )
            .await
            .unwrap();
        assert_eq!(debit.balance_after, egp("100"));
        assert_eq!(credit.balance_after, egp("200"));
        // The top-up can only be reversed while the money is there.
        assert!(matches!(
            ledger.reverse(topup.id, None, None).await,
            Err(MoneyError::InsufficientFunds { .. })
        ));
        // Partial refund of the order: school pays back 50.
        let refund = ledger
            .reverse(credit.id, Some(egp("50")), None)
            .await
            .unwrap();
        assert_eq!(refund.direction, Direction::Debit);
        assert_eq!(refund.reverses, Some(credit.id));
        assert_eq!(refund.reference.as_deref(), Some("order-1"));
        ledger
            .credit(&wallet, Posting::new(egp("50")).reference("order-1 refund"))
            .await
            .unwrap();
        assert!(
            ledger
                .reverse(credit.id, Some(egp("150.01")), None)
                .await
                .is_err()
        );
        ledger.reverse(credit.id, None, None).await.unwrap();
        assert!(
            ledger.reverse(credit.id, None, None).await.is_err(),
            "nothing left"
        );
        assert_eq!(ledger.balance(&school).await.unwrap(), egp("0"));
        let entries = ledger.entries(&school).await.unwrap();
        assert_eq!(entries[0].reversed, egp("200"));
        // A failed transfer changes nothing.
        assert!(
            ledger
                .transfer(&wallet, &school, Posting::new(egp("1000")))
                .await
                .is_err()
        );
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("150"));
        assert_eq!(ledger.entries(&school).await.unwrap().len(), 3);
        // Idempotent reversals.
        let posting = Posting::new(egp("10")).idempotency_key("rev-1");
        let once = ledger
            .reverse(topup.id, Some(egp("10")), Some(posting.clone()))
            .await
            .unwrap();
        let twice = ledger
            .reverse(topup.id, Some(egp("10")), Some(posting))
            .await
            .unwrap();
        assert_eq!(once, twice);
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("140"));
        assert!(matches!(
            ledger.reverse(999, None, None).await,
            Err(MoneyError::NotFound(_))
        ));
        ledger.verify(&wallet).await.unwrap();
        ledger.verify(&school).await.unwrap();
        assert!(matches!(
            ledger
                .transfer(&wallet, &wallet, Posting::new(egp("1")))
                .await,
            Err(MoneyError::Invalid(_))
        ));
        // A credit leg that is refused (its key was used for another posting) undoes the debit.
        ledger
            .credit(&school, Posting::new(egp("1")).idempotency_key("t-9"))
            .await
            .unwrap();
        assert!(
            ledger
                .transfer(
                    &wallet,
                    &school,
                    Posting::new(egp("5")).idempotency_key("t-9")
                )
                .await
                .is_err()
        );
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("140"));
        ledger.verify(&wallet).await.unwrap();
        assert!(matches!(
            ledger
                .transfer(
                    &wallet,
                    &AccountKey::new("x", "y", Currency::USD),
                    Posting::new(egp("1"))
                )
                .await,
            Err(MoneyError::CurrencyMismatch { .. })
        ));
    });
}

#[test]
fn refunds_never_exceed_the_payment() {
    let breakdown = Pricer::new(Currency::EGP)
        .taxes(presets::egypt_vat())
        .region("EG")
        .shipping(crate::pricing::ShippingCharge::new("Courier", egp("30")))
        .price(&[
            LineItem::new("book", "Book", egp("33.33"), 3),
            LineItem::new("pen", "Pen", egp("10"), 1),
        ])
        .unwrap();
    let mut order = Refundable::from_breakdown(&breakdown).unwrap();
    assert_eq!(order.paid, breakdown.total);
    let first = order
        .refund_lines(&[("book", 1)], false, Some("damaged"))
        .unwrap();
    let second = order.refund_lines(&[("book", 2)], true, None).unwrap();
    let book = &breakdown.lines[0].total;
    assert_eq!(
        first.amount.minor() + second.amount.minor() - second.shipping.minor(),
        book.minor()
    );
    assert!(order.refund_lines(&[("book", 1)], false, None).is_err());
    assert!(
        order.refund_lines(&[("pen", 1)], true, None).is_err(),
        "shipping twice"
    );
    assert!(order.refund_lines(&[("nope", 1)], false, None).is_err());
    order.refund_amount(egp("1"), None).unwrap();
    let rest = order.refund_all(Some("cancelled")).unwrap();
    assert!(order.is_fully_refunded());
    assert_eq!(order.refunded(), breakdown.total);
    assert_eq!(rest.lines.len(), 1);
    assert!(order.refund_all(None).is_err());
    assert!(order.refund_amount(egp("0.01"), None).is_err());

    // A partial refund spread over the lines adds up exactly.
    let mut spread = Refundable::from_breakdown(&breakdown).unwrap();
    let refund = spread.refund_spread(egp("10"), Some("delay")).unwrap();
    assert_eq!(refund.lines.len(), 2);
    assert_eq!(
        refund
            .lines
            .iter()
            .map(|line| line.amount.minor())
            .sum::<i64>(),
        1000
    );
    assert!(spread.refund_spread(spread.paid, None).is_err());
    assert!(spread.refund_spread(egp("0"), None).is_err());

    // Amount refunds first, then everything: the itemized parts shrink to what is left.
    let mut order = Refundable::from_breakdown(&breakdown).unwrap();
    order
        .refund_amount(order.paid.sub(&egp("5")).unwrap(), None)
        .unwrap();
    let rest = order.refund_all(None).unwrap();
    assert_eq!(rest.amount, egp("5"));
    let parts: i64 = rest
        .lines
        .iter()
        .map(|line| line.amount.minor())
        .sum::<i64>()
        + rest.shipping.minor()
        + rest.other.minor();
    assert_eq!(parts, rest.amount.minor());
}
