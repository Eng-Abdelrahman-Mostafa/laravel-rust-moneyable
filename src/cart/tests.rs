use super::*;
use crate::discount::{Coupon, CouponRejection, MemoryRedemptions, Scope};
use crate::fee::Fee;
use crate::pricing::FeeCharge;
use crate::tax::presets;
use crate::{Currency, Percent};

fn egp(text: &str) -> Money {
    Money::of(text, "EGP").unwrap()
}

fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

fn pricer() -> Pricer {
    Pricer::new(Currency::EGP)
        .taxes(presets::egypt_vat())
        .region("EG")
}

fn cart() -> Cart {
    let mut cart = Cart::new("c1", Currency::EGP);
    cart.add(LineItem::new("book", "Book", egp("100"), 2).weight_grams(400))
        .unwrap();
    cart.add(
        LineItem::new("pen", "Pen", egp("10"), 3)
            .category("stationery")
            .weight_grams(20),
    )
    .unwrap();
    cart
}

#[test]
fn items_are_added_merged_updated_and_removed() {
    let mut cart = cart();
    cart.add(LineItem::new("book", "Book", egp("100"), 1))
        .unwrap();
    assert_eq!(cart.items.len(), 2);
    assert_eq!(cart.units(), 6);
    cart.add(LineItem::new("book", "Book", egp("100"), 1).attribute("cover", "hard"))
        .unwrap();
    assert_eq!(cart.items.len(), 3, "other attributes make another line");
    cart.update("pen", 1).unwrap();
    cart.update("pen", 0).unwrap();
    assert!(cart.update("pen", 1).is_err());
    assert!(cart.remove("book"));
    assert!(!cart.remove("book"));
    assert!(cart.is_empty());
    assert!(
        cart.add(LineItem::new("x", "X", Money::of("1", "USD").unwrap(), 1))
            .is_err()
    );
    assert!(cart.add(LineItem::new("x", "X", egp("1"), 0)).is_err());
    assert!(cart.add(LineItem::new("x", "X", egp("-1"), 1)).is_err());
}

#[test]
fn the_cheapest_matching_shipping_rule_wins() {
    let mut cart = cart(); // 230 EGP, 860 g, 5 units
    cart.shipping_rule(ShippingRule::flat("flat", "Courier", egp("50")))
        .shipping_rule(ShippingRule::per_item(
            "per",
            "Per item",
            egp("10"),
            egp("5"),
        ))
        .shipping_rule(ShippingRule::weight_tiers(
            "weight",
            "By weight",
            vec![
                WeightTier::up_to(500, egp("20")),
                WeightTier::up_to(1000, egp("35")),
                WeightTier::any(egp("60")),
            ],
        ))
        .shipping_rule(ShippingRule::free_over("free", "Free", egp("250")))
        .shipping_rule(ShippingRule::flat("abroad", "Abroad", egp("1")).regions(["SA"]));
    cart.region("EG");
    let quote = cart.shipping(&pricer()).unwrap().unwrap();
    assert_eq!((quote.id.as_str(), quote.amount), ("per", egp("30")));
    cart.choose_shipping(Some("weight"));
    assert_eq!(cart.shipping(&pricer()).unwrap().unwrap().amount, egp("35"));
    cart.choose_shipping(Some("abroad"));
    assert!(cart.shipping(&pricer()).is_err());
    cart.choose_shipping(None);
    cart.add(LineItem::new("pen", "Pen", egp("10"), 3)).unwrap(); // 260
    assert_eq!(cart.shipping(&pricer()).unwrap().unwrap().id, "free");

    // Free-over looks at the subtotal after discounts.
    cart.discount(Discount::fixed("promo", egp("20")));
    assert_eq!(cart.shipping(&pricer()).unwrap().unwrap().id, "weight");
}

#[test]
fn the_cart_prices_with_taxable_shipping_and_fees() {
    let mut cart = cart(); // 230
    cart.shipping_rule(ShippingRule::flat("flat", "Courier", egp("50")).taxable(None));
    cart.fee(FeeCharge::new(
        "cod",
        "Cash on delivery",
        Fee::fixed_amount(egp("5")),
    ));
    let breakdown = cart.price(&pricer()).unwrap();
    // (230 + 50) × 1.14 + 5
    assert_eq!(breakdown.total, egp("324.20"));
    assert_eq!(breakdown.shipping_amount(), egp("50"));
    assert!(cart.price(&Pricer::new(Currency::USD)).is_err());
}

#[test]
fn coupons_are_checked_stacked_and_redeemed_at_checkout() {
    run(async {
        let redemptions = MemoryRedemptions::new();
        let mut cart = cart();
        cart.customer("u1", true);
        let ten = Coupon::new(
            "ten",
            Discount::percentage("ten", "10".parse::<Percent>().unwrap()),
        )
        .minimum_order(egp("200"))
        .usage_limit(1)
        .stackable();
        let pens = Coupon::new(
            "pens",
            Discount::percentage("pens", "50".parse::<Percent>().unwrap()).scope(
                Scope::Categories {
                    categories: vec!["stationery".into()],
                },
            ),
        )
        .stackable();
        let books_only = Coupon::new(
            "ghost",
            Discount::fixed("ghost", egp("5")).scope(Scope::Items {
                ids: vec!["ghost".into()],
            }),
        );

        let error = cart
            .apply_coupon(books_only, &pricer(), &redemptions)
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                MoneyError::Coupon {
                    reason: CouponRejection::NoEligibleItems,
                    ..
                }
            ),
            "{error:?}"
        );
        cart.apply_coupon(ten.clone(), &pricer(), &redemptions)
            .await
            .unwrap();
        cart.apply_coupon(ten.clone(), &pricer(), &redemptions)
            .await
            .unwrap();
        assert_eq!(cart.coupons.len(), 1);
        let error = cart
            .apply_coupon(pens.clone(), &pricer(), &redemptions)
            .await
            .unwrap_err();
        assert!(
            matches!(error, MoneyError::Coupon { .. }),
            "one coupon per order by default: {error:?}"
        );
        cart.stacking(StackingPolicy::max_coupons(2));
        cart.apply_coupon(pens, &pricer(), &redemptions)
            .await
            .unwrap();

        let checkout = cart
            .checkout(
                &pricer(),
                &redemptions,
                &MinimumCharge::new().with(egp("5")),
                "order-1",
            )
            .await
            .unwrap();
        assert_eq!(checkout.coupons.len(), 2);
        assert_eq!(checkout.lines, cart.items);
        assert_eq!(checkout.total(), checkout.breakdown.total);
        assert_eq!(redemptions.uses("TEN", Some("u1")).await.unwrap(), (1, 1));
        let json = serde_json::to_value(&checkout).unwrap();
        let back: Checkout = serde_json::from_value(json).unwrap();
        assert_eq!(back, checkout);

        // The same cart again: TEN is used up, so checkout refuses and releases PENS.
        let error = cart
            .checkout(&pricer(), &redemptions, &MinimumCharge::new(), "order-2")
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                MoneyError::Coupon {
                    reason: CouponRejection::UsageLimitReached,
                    ..
                }
            ),
            "{error:?}"
        );
        assert_eq!(redemptions.uses("PENS", None).await.unwrap().0, 1);

        // Retrying the first order's checkout keeps its own redemption.
        cart.checkout(&pricer(), &redemptions, &MinimumCharge::new(), "order-1")
            .await
            .unwrap();
        assert_eq!(redemptions.uses("TEN", None).await.unwrap().0, 1);

        checkout.release(&redemptions).await.unwrap();
        assert_eq!(redemptions.uses("TEN", None).await.unwrap().0, 0);

        // A coupon whose minimum the cart no longer reaches is refused at checkout.
        cart.update("book", 1).unwrap();
        let error = cart
            .checkout(&pricer(), &redemptions, &MinimumCharge::new(), "order-3")
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                MoneyError::Coupon {
                    reason: CouponRejection::BelowMinimum { .. },
                    ..
                }
            ),
            "{error:?}"
        );
        assert!(cart.remove_coupon("ten"));
        cart.checkout(&pricer(), &redemptions, &MinimumCharge::new(), "order-3")
            .await
            .unwrap();
    });
}

#[test]
fn checkout_refuses_empty_carts_and_tiny_totals() {
    run(async {
        let redemptions = MemoryRedemptions::new();
        let empty = Cart::new("e", Currency::EGP);
        assert!(matches!(
            empty
                .checkout(&pricer(), &redemptions, &MinimumCharge::new(), "r")
                .await,
            Err(MoneyError::Invalid(_))
        ));
        let mut tiny = Cart::new("t", Currency::EGP);
        tiny.add(LineItem::new("gum", "Gum", egp("2"), 1)).unwrap();
        assert!(
            tiny.checkout(
                &pricer(),
                &redemptions,
                &MinimumCharge::new().with(egp("5")),
                "r"
            )
            .await
            .is_err()
        );
    });
}

#[test]
fn carts_merge_and_round_trip() {
    run(async {
        let mut user = cart();
        let mut guest = Cart::new("guest", Currency::EGP);
        guest
            .add(LineItem::new("book", "Book", egp("100"), 1))
            .unwrap();
        guest
            .add(LineItem::new("bag", "Bag", egp("80"), 1))
            .unwrap();
        user.merge(guest).unwrap();
        assert_eq!(
            user.items
                .iter()
                .find(|item| item.id == "book")
                .unwrap()
                .quantity,
            3
        );
        assert_eq!(user.items.len(), 3);

        user.meta("source", serde_json::json!("app"));
        let store = MemoryCartStore::new();
        store.save(&user).await.unwrap();
        assert_eq!(store.load("c1").await.unwrap(), Some(user.clone()));
        store.forget("c1").await.unwrap();
        assert_eq!(store.load("c1").await.unwrap(), None);
        let json = serde_json::to_string(&user).unwrap();
        assert_eq!(serde_json::from_str::<Cart>(&json).unwrap(), user);
    });
}

#[test]
fn order_and_shipping_coupons_apply_without_shipping() {
    run(async {
        let redemptions = MemoryRedemptions::new();
        let mut digital = cart();
        let both = Coupon::new(
            "both",
            Discount::fixed("both", egp("10")).scope(Scope::OrderAndShipping),
        );
        digital
            .apply_coupon(both, &pricer(), &redemptions)
            .await
            .unwrap();
        let shipping_only = Coupon::new("ship", Discount::free("ship").scope(Scope::Shipping));
        let mut digital = cart();
        let error = digital
            .apply_coupon(shipping_only.clone(), &pricer(), &redemptions)
            .await
            .unwrap_err();
        assert!(matches!(error, MoneyError::Coupon { .. }), "{error:?}");
        let mut shipped = cart();
        shipped.shipping_rule(ShippingRule::flat("flat", "Courier", egp("30")));
        shipped
            .apply_coupon(shipping_only, &pricer(), &redemptions)
            .await
            .unwrap();
        let breakdown = shipped.price(&pricer()).unwrap();
        assert_eq!(breakdown.shipping_amount(), egp("30"));
        assert_eq!(
            breakdown.shipping.as_ref().unwrap().total,
            egp("0"),
            "free shipping"
        );
    });
}

#[test]
fn lines_with_the_same_id_but_other_attributes_price_and_reconcile() {
    let mut cart = Cart::new("c", Currency::EGP);
    cart.add(LineItem::new("shirt", "Shirt", egp("100"), 1).attribute("size", "M"))
        .unwrap();
    cart.add(LineItem::new("shirt", "Shirt", egp("100"), 2).attribute("size", "L"))
        .unwrap();
    cart.discount(
        Discount::percentage("shirts", "10".parse::<Percent>().unwrap()).scope(Scope::Items {
            ids: vec!["shirt".into()],
        }),
    );
    let breakdown = cart.price(&pricer()).unwrap();
    assert_eq!(breakdown.lines.len(), 2);
    assert_eq!(breakdown.discount_total, egp("30"));
    let lines: i64 = breakdown.lines.iter().map(|line| line.total.minor()).sum();
    assert_eq!(lines, breakdown.total.minor());
    // A shared id doesn't name one line: `update` refuses it instead of picking the first.
    assert!(matches!(
        cart.update("shirt", 3),
        Err(crate::MoneyError::Invalid(_))
    ));
    assert_eq!(cart.units(), 3);
    // An id the lines share removes every variant.
    assert!(cart.remove("shirt"));
    assert!(cart.is_empty());
}

#[test]
fn lines_are_keyed_by_id_and_attributes() {
    let mut cart = Cart::new("c", Currency::EGP);
    cart.add(LineItem::new("shirt", "Shirt", egp("100"), 1).attribute("size", "M"))
        .unwrap();
    cart.add(
        LineItem::new("shirt", "Shirt", egp("100"), 2)
            .attribute("size", "L")
            .attribute("colour", "red"),
    )
    .unwrap();
    cart.add(LineItem::new("shirt", "Shirt", egp("100"), 1).attribute("size", "M"))
        .unwrap();
    let keys: Vec<String> = cart.items.iter().map(LineItem::key).collect();
    assert_eq!(keys, ["shirt?size=M", "shirt?colour=red&size=L"]);
    assert_eq!(cart.items[0].quantity, 2, "same id and attributes merge");

    // Each operation reaches the line its key names, whatever its position.
    cart.update("shirt?colour=red&size=L", 5).unwrap();
    assert_eq!(cart.items[0].quantity, 2);
    assert_eq!(cart.items[1].quantity, 5);
    assert_eq!(cart.line("shirt?size=M").unwrap().quantity, 2);
    assert!(cart.line("shirt").is_none(), "ambiguous ids name no line");
    assert!(matches!(
        cart.update("shirt?size=S", 1),
        Err(crate::MoneyError::NotFound(_))
    ));
    cart.update("shirt?size=M", 0).unwrap();
    assert_eq!(cart.items.len(), 1);
    // With one line left the id names it again.
    cart.update("shirt", 7).unwrap();
    assert_eq!(cart.items[0].quantity, 7);
    assert_eq!(cart.line("shirt").unwrap().key(), "shirt?colour=red&size=L");

    // `remove` takes a key too and leaves the other variants alone.
    cart.add(LineItem::new("shirt", "Shirt", egp("100"), 1))
        .unwrap();
    cart.add(LineItem::new("shirt", "Shirt", egp("100"), 1).attribute("size", "S"))
        .unwrap();
    assert!(cart.remove("shirt?size=S"));
    assert!(!cart.remove("shirt?size=S"));
    assert_eq!(cart.items.len(), 2);
    // The attribute-less line's key is its id: `update` reaches exactly it, `remove` every
    // variant.
    cart.update("shirt", 0).unwrap();
    assert_eq!(cart.items.len(), 1);
    assert_eq!(cart.items[0].key(), "shirt?colour=red&size=L");
    cart.add(LineItem::new("shirt", "Shirt", egp("100"), 1))
        .unwrap();
    assert!(cart.remove("shirt"));
    assert!(cart.is_empty());

    // Separators inside ids and attributes can't forge another line's key.
    let tricky = LineItem::new("a?b", "A", egp("1"), 1).attribute("k&x", "v=1%");
    assert_eq!(tricky.key(), "a%3Fb?k%26x=v%3D1%25");
    cart.add(tricky).unwrap();
    cart.add(LineItem::new("a", "A", egp("1"), 1).attribute("b", ""))
        .unwrap();
    assert!(cart.line("a%3Fb?k%26x=v%3D1%25").is_some());
    assert_eq!(cart.line("a?b=").unwrap().id, "a");
    assert!(cart.line("a?b").is_some(), "the only line with that id");
}

#[test]
fn checkout_lines_keep_their_attributes_and_refund_by_key() {
    use crate::ledger::Refundable;

    let mut cart = Cart::new("c", Currency::EGP);
    cart.add(LineItem::new("shirt", "Shirt", egp("100"), 1).attribute("size", "M"))
        .unwrap();
    cart.add(LineItem::new("shirt", "Shirt", egp("200"), 2).attribute("size", "L"))
        .unwrap();
    let breakdown = cart.price(&pricer()).unwrap();
    let keys: Vec<String> = breakdown.lines.iter().map(|line| line.key()).collect();
    assert_eq!(keys, ["shirt?size=M", "shirt?size=L"]);
    let json = serde_json::to_value(&breakdown).unwrap();
    assert_eq!(json["lines"][1]["attributes"]["size"], "L");

    let mut order = Refundable::from_breakdown(&breakdown).unwrap();
    assert!(matches!(
        order.refund_lines(&[("shirt", 1)], false, None),
        Err(crate::MoneyError::Invalid(_))
    ));
    let refund = order
        .refund_lines(&[("shirt?size=L", 1)], false, None)
        .unwrap();
    assert_eq!(refund.lines[0].id, "shirt");
    assert_eq!(refund.lines[0].attributes["size"], "L");
    assert_eq!(refund.amount, breakdown.lines[1].total.split(2).unwrap()[0]);
    assert_eq!(order.lines[0].refunded_quantity, 0);
    assert_eq!(order.lines[1].refunded_quantity, 1);
}
