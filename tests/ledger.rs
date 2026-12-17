//! The database ledger on every backend.

#![cfg(feature = "database")]

mod common;

use money::ledger::{AccountKey, DatabaseLedger, Direction, Ledger, Overdraft, Posting};
use money::{Currency, Money, MoneyError};
use serde_json::json;

fn egp(text: &str) -> Money {
    Money::of(text, "EGP").unwrap()
}

#[laravel::test]
async fn the_database_ledger_posts_reverses_and_transfers() {
    common::each_backend(|_| async {
        let ledger = DatabaseLedger::new();
        let wallet = AccountKey::new("student:1", "wallet", Currency::EGP);
        let school = AccountKey::new("tenant:1", "revenue", Currency::EGP);

        let topup = ledger
            .credit(
                &wallet,
                Posting::new(egp("300"))
                    .idempotency_key("topup-1")
                    .reference("invoice-7")
                    .description("Fawry top-up")
                    .metadata(json!({"gateway": "fawry"})),
            )
            .await
            .unwrap();
        let again = ledger
            .credit(&wallet, Posting::new(egp("300")).idempotency_key("topup-1"))
            .await
            .unwrap();
        assert_eq!(again.id, topup.id);
        assert_eq!(again.metadata, Some(json!({"gateway": "fawry"})));
        assert!(matches!(
            ledger
                .credit(&wallet, Posting::new(egp("301")).idempotency_key("topup-1"))
                .await,
            Err(MoneyError::IdempotencyConflict(_))
        ));

        let error = ledger
            .debit(&wallet, Posting::new(egp("300.01")))
            .await
            .unwrap_err();
        assert!(
            matches!(error, MoneyError::InsufficientFunds { .. }),
            "{error:?}"
        );

        let (debit, credit) = ledger
            .transfer(
                &wallet,
                &school,
                Posting::new(egp("200")).reference("order-1"),
            )
            .await
            .unwrap();
        assert_eq!(debit.direction, Direction::Debit);
        assert_eq!(credit.balance_after, egp("200"));
        assert!(
            ledger
                .transfer(&wallet, &school, Posting::new(egp("101")))
                .await
                .is_err()
        );
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("100"));

        let partial = ledger
            .reverse(credit.id, Some(egp("50")), None)
            .await
            .unwrap();
        assert_eq!(partial.reverses, Some(credit.id));
        assert_eq!(partial.reference.as_deref(), Some("order-1"));
        assert!(matches!(
            ledger.reverse(credit.id, Some(egp("150.01")), None).await,
            Err(MoneyError::Invalid(_))
        ));
        ledger.reverse(credit.id, None, None).await.unwrap();
        assert_eq!(ledger.balance(&school).await.unwrap(), egp("0"));
        assert!(matches!(
            ledger.reverse(424_242, None, None).await,
            Err(MoneyError::NotFound(_))
        ));

        ledger
            .set_overdraft(&wallet, Overdraft::Limit { limit: egp("25") })
            .await
            .unwrap();
        ledger
            .debit(&wallet, Posting::new(egp("125")))
            .await
            .unwrap();
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("-25"));
        assert!(
            ledger
                .debit(&wallet, Posting::new(egp("0.01")))
                .await
                .is_err()
        );
        let account = ledger.account(&wallet).await.unwrap().unwrap();
        assert_eq!(account.overdraft, Overdraft::Limit { limit: egp("25") });

        let entries = ledger.entries(&school).await.unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].reversed, egp("200"));
        ledger.verify(&wallet).await.unwrap();
        ledger.verify(&school).await.unwrap();
        assert!(matches!(
            ledger
                .transfer(&school, &school, Posting::new(egp("1")))
                .await,
            Err(MoneyError::Invalid(_))
        ));
        // A refused credit leg rolls the debit back.
        ledger
            .credit(&school, Posting::new(egp("1")).idempotency_key("t-9"))
            .await
            .unwrap();
        let before = ledger.balance(&school).await.unwrap();
        let payer = AccountKey::new("student:2", "wallet", Currency::EGP);
        ledger
            .credit(&payer, Posting::new(egp("10")))
            .await
            .unwrap();
        assert!(
            ledger
                .transfer(
                    &payer,
                    &school,
                    Posting::new(egp("5")).idempotency_key("t-9")
                )
                .await
                .is_err()
        );
        assert_eq!(ledger.balance(&payer).await.unwrap(), egp("10"));
        assert_eq!(ledger.balance(&school).await.unwrap(), before);
        ledger.verify(&payer).await.unwrap();
        ledger.verify(&school).await.unwrap();
        assert_eq!(
            ledger
                .balance(&AccountKey::new("nobody", "wallet", Currency::EGP))
                .await
                .unwrap(),
            egp("0")
        );
    })
    .await;
}

#[laravel::test]
async fn concurrent_debits_never_overdraw() {
    common::each_backend(|_| async {
        let ledger = DatabaseLedger::new();
        let wallet = AccountKey::new("student:9", "wallet", Currency::EGP);
        ledger
            .credit(&wallet, Posting::new(egp("100")))
            .await
            .unwrap();
        let attempts = (0..8).map(|index| {
            let wallet = wallet.clone();
            async move {
                DatabaseLedger::new()
                    .debit(
                        &wallet,
                        Posting::new(egp("30")).idempotency_key(format!("spend-{index}")),
                    )
                    .await
            }
        });
        let results = futures_join(attempts).await;
        let spent = results.iter().filter(|result| result.is_ok()).count();
        assert_eq!(spent, 3, "{results:?}");
        assert_eq!(ledger.balance(&wallet).await.unwrap(), egp("10"));
        ledger.verify(&wallet).await.unwrap();
    })
    .await;
}

async fn futures_join<F: std::future::Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut outputs = Vec::new();
    let handles: Vec<_> = futures.collect();
    // Interleave by polling them together.
    let mut pinned: Vec<_> = handles.into_iter().map(Box::pin).collect();
    let mut done: Vec<Option<F::Output>> = (0..pinned.len()).map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (index, future) in pinned.iter_mut().enumerate() {
            if done[index].is_none() {
                match future.as_mut().poll(cx) {
                    std::task::Poll::Ready(output) => done[index] = Some(output),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    outputs.extend(done.into_iter().map(Option::unwrap));
    outputs
}
