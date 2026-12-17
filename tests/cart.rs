//! Cart stores through the framework: session, cache and database; display in another currency.

#![cfg(all(feature = "cart", feature = "database"))]

mod common;

use std::time::Duration;

use laravel::session::Session;
use laravel::testing::MakesHttpRequests;
use money::cart::{CacheCartStore, Cart, CartStore, DatabaseCartStore, SessionCartStore};
use money::fx::{Converter, ExchangeRate, StaticRates};
use money::pricing::LineItem;
use money::{Currency, Money, Pricer, Rounding};

fn cart(id: &str) -> Cart {
    let mut cart = Cart::new(id, Currency::EGP);
    cart.add(LineItem::new(
        "book",
        "Book",
        Money::of("150", "EGP").unwrap(),
        2,
    ))
    .unwrap();
    cart
}

#[laravel::test]
async fn carts_persist_in_the_database() {
    common::each_backend(|_| async {
        let store = DatabaseCartStore::new();
        let mut first = cart("c-1");
        first.customer("user:7", false);
        store.save(&first).await.unwrap();
        first
            .add(LineItem::new(
                "pen",
                "Pen",
                Money::of("5", "EGP").unwrap(),
                1,
            ))
            .unwrap();
        store.save(&first).await.unwrap();
        assert_eq!(store.load("c-1").await.unwrap(), Some(first.clone()));
        assert_eq!(
            store.latest_for("user:7").await.unwrap(),
            Some(first.clone())
        );
        assert_eq!(store.load("missing").await.unwrap(), None);

        let short = DatabaseCartStore::new().ttl(Duration::from_secs(0));
        short.save(&cart("c-2")).await.unwrap();
        assert_eq!(store.load("c-2").await.unwrap(), None, "expired");
        assert_eq!(store.prune().await.unwrap(), 1);

        store.forget("c-1").await.unwrap();
        assert_eq!(store.load("c-1").await.unwrap(), None);
    })
    .await;
}

#[laravel::test]
async fn carts_persist_in_the_cache() {
    let app = common::plain(&[("CACHE_STORE", "memory")]).create();
    app.scope(async || {
        let store = CacheCartStore::new().ttl(Duration::from_secs(60));
        let cart = cart("c-1");
        store.save(&cart).await.unwrap();
        assert_eq!(store.load("c-1").await.unwrap(), Some(cart));
        store.forget("c-1").await.unwrap();
        assert_eq!(store.load("c-1").await.unwrap(), None);
    })
    .await;
}

#[laravel::test]
async fn carts_persist_in_the_session() {
    let app = common::plain(&[("SESSION_DRIVER", "memory")])
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/add", |session: Session| async move {
                    let store = SessionCartStore::new(session);
                    let mut cart = store
                        .load("guest.1")
                        .await
                        .unwrap()
                        .unwrap_or_else(|| Cart::new("guest.1", Currency::EGP));
                    cart.add(LineItem::new(
                        "book",
                        "Book",
                        Money::of("150", "EGP").unwrap(),
                        1,
                    ))
                    .unwrap();
                    store.save(&cart).await.unwrap();
                    cart.units().to_string()
                });
            });
        })
        .create();
    let response = app.get("/add").await;
    response.assert_ok().assert_see("1");
    assert!(response.session("money_cart_guest_1").is_some());
    let stored = response.session("money_cart_guest_1").unwrap().clone();
    app.get("/add")
        .with_session(serde_json::json!({ "money_cart_guest_1": stored }))
        .await
        .assert_ok()
        .assert_see("2");
}

#[laravel::test]
async fn carts_show_in_another_currency() {
    let app = common::plain(&[]).create();
    app.scope(async || {
        let converter = Converter::new(
            StaticRates::new().with(ExchangeRate::new(Currency::USD, Currency::EGP, "50").unwrap()),
        );
        let (shown, rate) = cart("c")
            .display_in(
                &Pricer::new(Currency::EGP),
                &converter,
                Currency::USD,
                Rounding::HalfUp,
            )
            .await
            .unwrap();
        assert_eq!(shown.currency, Currency::USD);
        assert_eq!(shown.total, Money::of("6", "USD").unwrap());
        assert_eq!(rate.from, Currency::EGP);
    })
    .await;
}
