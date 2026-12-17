use super::*;
use crate::discount::{Scope, Tier};
use crate::tax::{TaxRule, presets};
use crate::{Percent, Rounding};

fn egp(text: &str) -> Money {
    Money::of(text, "EGP").unwrap()
}

fn vat() -> Pricer {
    Pricer::new(Currency::EGP)
        .taxes(presets::egypt_vat())
        .region("EG")
}

fn reconcile(breakdown: &PriceBreakdown) {
    let currency = breakdown.currency;
    let lines = Money::sum(breakdown.lines.iter().map(|line| &line.total), currency).unwrap();
    let shipping = breakdown
        .shipping
        .as_ref()
        .map_or(Money::zero(currency), |shipping| shipping.total);
    let by_parts = lines
        .add(&shipping)
        .unwrap()
        .add(&breakdown.fee_total)
        .unwrap()
        .add(&breakdown.rounding)
        .unwrap();
    assert_eq!(
        by_parts, breakdown.total,
        "lines + shipping + fees + rounding"
    );
    let mut by_totals = breakdown
        .subtotal
        .add(&breakdown.shipping_amount())
        .unwrap()
        .sub(&breakdown.discount_total)
        .unwrap()
        .add(&breakdown.fee_total)
        .unwrap()
        .add(&breakdown.rounding)
        .unwrap();
    if !breakdown.prices_include_tax {
        by_totals = by_totals.add(&breakdown.tax_total).unwrap();
    }
    assert_eq!(by_totals, breakdown.total, "subtotal identity");
    for line in &breakdown.lines {
        assert!(!line.total.is_negative(), "{line:?}");
        let line_discounts = Money::sum(
            line.discounts.iter().map(|discount| &discount.amount),
            currency,
        )
        .unwrap();
        assert_eq!(line_discounts, line.discount_total);
        let line_taxes = Money::sum(line.taxes.iter().map(|tax| &tax.amount), currency).unwrap();
        assert_eq!(line_taxes, line.tax_total);
    }
    let applied = Money::sum(
        breakdown.discounts.iter().map(|discount| &discount.amount),
        currency,
    )
    .unwrap();
    assert_eq!(applied, breakdown.discount_total);
    assert_eq!(breakdown.steps.last().unwrap().amount, breakdown.total);
}

#[test]
fn exclusive_prices_with_vat_and_an_order_discount() {
    let breakdown = vat()
        .discount(Discount::percentage("launch", Percent::from_int(10)))
        .price(&[
            LineItem::new("a", "A", egp("1000"), 1),
            LineItem::new("b", "B", egp("150"), 2),
        ])
        .unwrap();
    assert_eq!(breakdown.subtotal, egp("1300"));
    assert_eq!(breakdown.discount_total, egp("130"));
    assert_eq!(breakdown.lines[0].discount_total, egp("100"));
    assert_eq!(breakdown.lines[1].discount_total, egp("30"));
    assert_eq!(breakdown.tax_total, egp("163.80"));
    assert_eq!(breakdown.total, egp("1333.80"));
    assert_eq!(breakdown.taxes.len(), 1);
    assert_eq!(breakdown.taxes[0].base, egp("1170"));
    reconcile(&breakdown);
    let kinds: Vec<StepKind> = breakdown.steps.iter().map(|step| step.kind).collect();
    assert_eq!(
        kinds,
        vec![
            StepKind::Subtotal,
            StepKind::Discount,
            StepKind::Tax,
            StepKind::Total
        ]
    );
}

#[test]
fn inclusive_prices_extract_the_tax() {
    let breakdown = vat()
        .prices_include_tax(true)
        .price(&[
            LineItem::new("a", "A", egp("114"), 1),
            LineItem::new("b", "B", egp("99.99"), 1),
        ])
        .unwrap();
    assert_eq!(breakdown.total, egp("213.99"));
    assert_eq!(breakdown.lines[0].net, egp("100"));
    assert_eq!(breakdown.lines[0].tax_total, egp("14"));
    assert_eq!(breakdown.lines[1].tax_total, egp("12.28"));
    assert_eq!(breakdown.tax_total, egp("26.28"));
    assert!(
        breakdown
            .steps
            .iter()
            .any(|step| step.kind == StepKind::IncludedTax)
    );
    reconcile(&breakdown);
}

#[test]
fn a_scoped_coupon_discounts_only_its_lines() {
    let breakdown = Pricer::new(Currency::EGP)
        .discount(Discount::fixed("books20", egp("20")).scope(Scope::categories(["books"])))
        .price(&[
            LineItem::new("course", "Course", egp("500"), 1).category("courses"),
            LineItem::new("book", "Book", egp("100"), 1).category("books"),
            LineItem::new("gift", "Gift", egp("50"), 1)
                .category("books")
                .not_discountable(),
        ])
        .unwrap();
    assert!(breakdown.lines[0].discounts.is_empty());
    assert_eq!(breakdown.lines[1].discount_total, egp("20"));
    assert!(breakdown.lines[2].discounts.is_empty());
    assert_eq!(breakdown.total, egp("630"));
    reconcile(&breakdown);
}

#[test]
fn after_tax_discounts_leave_the_tax() {
    let breakdown = vat()
        .discount(Discount::fixed("voucher", egp("14")).after_tax())
        .price(&[LineItem::new("a", "A", egp("100"), 1)])
        .unwrap();
    assert_eq!(breakdown.tax_total, egp("14"));
    assert_eq!(breakdown.total, egp("100"));
    reconcile(&breakdown);
    let kinds: Vec<StepKind> = breakdown.steps.iter().map(|step| step.kind).collect();
    assert_eq!(
        kinds,
        vec![
            StepKind::Subtotal,
            StepKind::Tax,
            StepKind::Discount,
            StepKind::Total
        ]
    );
}

#[test]
fn shipping_can_be_taxed_and_discounted() {
    let breakdown = vat()
        .shipping(ShippingCharge::new("Courier", egp("50")).taxable(None))
        .discount(Discount::percentage("free-ship", Percent::from_int(50)).scope(Scope::Shipping))
        .price(&[LineItem::new("a", "A", egp("100"), 1)])
        .unwrap();
    let shipping = breakdown.shipping.as_ref().unwrap();
    assert_eq!(shipping.discount_total, egp("25"));
    assert_eq!(shipping.tax_total, egp("3.50"));
    assert_eq!(shipping.total, egp("28.50"));
    assert_eq!(breakdown.total, egp("142.50"));
    reconcile(&breakdown);

    let both = vat()
        .shipping(ShippingCharge::new("Courier", egp("50")))
        .discount(
            Discount::fixed("all", egp("15"))
                .scope(Scope::OrderAndShipping)
                .after_tax(),
        )
        .price(&[LineItem::new("a", "A", egp("100"), 1)])
        .unwrap();
    assert_eq!(both.total, egp("149"));
    reconcile(&both);
}

#[test]
fn the_best_exclusive_choice_wins() {
    let lines = [LineItem::new("a", "A", egp("200"), 1)];
    let breakdown = Pricer::new(Currency::EGP)
        .discount(Discount::percentage("ten", Percent::from_int(10)))
        .discount(Discount::percentage("five", Percent::from_int(5)))
        .discount(Discount::fixed("big", egp("50")).exclusive())
        .discount(Discount::fixed("small", egp("5")).exclusive())
        .price(&lines)
        .unwrap();
    assert_eq!(breakdown.total, egp("150"));
    let skipped: Vec<&str> = breakdown
        .skipped
        .iter()
        .map(|skip| skip.id.as_str())
        .collect();
    assert_eq!(skipped, vec!["ten", "five", "small"]);
    // Stacked: 10 % then 5 % of what is left = 200 − 20 − 9 = 171 beats 195.
    let stacked = Pricer::new(Currency::EGP)
        .discount(Discount::percentage("ten", Percent::from_int(10)).priority(2))
        .discount(Discount::percentage("five", Percent::from_int(5)).priority(1))
        .discount(Discount::fixed("small", egp("5")).exclusive())
        .price(&lines)
        .unwrap();
    assert_eq!(stacked.total, egp("171"));
    assert_eq!(stacked.skipped.len(), 1);
    reconcile(&stacked);
}

#[test]
fn fees_rounding_and_sales() {
    let chf = |text: &str| Money::of(text, "CHF").unwrap();
    let breakdown = Pricer::new(Currency::CHF)
        .at("2026-12-17T12:00:00Z".parse().unwrap())
        .fee(FeeCharge::new(
            "card",
            "Card surcharge",
            Fee::percentage(Percent::new("2.9").unwrap()),
        ))
        .cash_rounding(true)
        .price(&[LineItem::new("a", "A", chf("10.33"), 1).sale(SalePrice::amount_off(chf("0.10")))])
        .unwrap();
    assert_eq!(breakdown.lines[0].unit_price, chf("10.23"));
    assert_eq!(breakdown.lines[0].regular_unit_price, Some(chf("10.33")));
    assert_eq!(breakdown.fee_total, chf("0.30"));
    assert_eq!(breakdown.total, chf("10.55"));
    assert_eq!(breakdown.rounding, chf("0.02"));
    reconcile(&breakdown);
    let items = Pricer::new(Currency::EGP)
        .shipping(ShippingCharge::new("Courier", egp("100")))
        .fee(
            FeeCharge::new("svc", "Service", Fee::percentage(Percent::from_int(10)))
                .on(FeeBase::Items),
        )
        .price(&[LineItem::new("a", "A", egp("50"), 1)])
        .unwrap();
    assert_eq!(items.fee_total, egp("5"));
}

#[test]
fn per_total_rounding_rounds_each_tax_once() {
    let lines: Vec<LineItem> = (0..3)
        .map(|i| LineItem::new(format!("l{i}"), "L", egp("0.05"), 1))
        .collect();
    let per_line = vat().price(&lines).unwrap();
    assert_eq!(per_line.tax_total, egp("0.03"));
    let per_total = vat()
        .policy(TaxPolicy::exclusive().rounding(TaxRounding::PerTotal))
        .price(&lines)
        .unwrap();
    assert_eq!(per_total.tax_total, egp("0.02"));
    reconcile(&per_total);
    let inclusive = vat()
        .policy(TaxPolicy::inclusive().rounding(TaxRounding::PerTotal))
        .price(&lines)
        .unwrap();
    assert_eq!(inclusive.total, egp("0.15"));
    assert_eq!(inclusive.tax_total, egp("0.02"));
    reconcile(&inclusive);
}

#[test]
fn exempt_lines_policies_and_errors() {
    let breakdown = vat()
        .price(&[LineItem::new("a", "A", egp("100"), 1).tax_exempt()])
        .unwrap();
    assert!(breakdown.tax_total.is_zero());
    let unregistered = vat()
        .policy(
            TaxPolicy::exclusive()
                .charge(crate::tax::TaxCharge::WhenRegistered { registered: false }),
        )
        .price(&[LineItem::new("a", "A", egp("100"), 1)])
        .unwrap();
    assert!(unregistered.tax_total.is_zero());
    assert!(
        vat()
            .price(&[LineItem::new("a", "A", Money::of("1", "USD").unwrap(), 1)])
            .is_err()
    );
    assert!(
        vat()
            .price(&[LineItem::new("a", "A", egp("-1"), 1)])
            .is_err()
    );
    let empty = vat().price(&[]).unwrap();
    assert!(empty.total.is_zero());
    let nothing = vat()
        .discount(
            Discount::percentage("books", Percent::from_int(10))
                .scope(Scope::categories(["books"])),
        )
        .price(&[LineItem::new("a", "A", egp("100"), 1)])
        .unwrap();
    assert_eq!(nothing.skipped[0].reason, "nothing_to_discount");
    let categorised = Pricer::new(Currency::EGP)
        .taxes(
            TaxRules::new()
                .with(TaxRule::new(Tax::new("vat", "VAT", "14").unwrap()).exempt(["books"])),
        )
        .price(&[LineItem::new("b", "Book", egp("100"), 1).category("books")])
        .unwrap();
    assert!(categorised.tax_total.is_zero());
}

#[test]
fn json_shape_is_stable() {
    let breakdown = vat()
        .discount(Discount::percentage("launch", Percent::from_int(10)).label("Launch"))
        .price(&[LineItem::new("a", "A", egp("100"), 2)])
        .unwrap();
    let json = serde_json::to_value(&breakdown).unwrap();
    for key in [
        "currency",
        "prices_include_tax",
        "lines",
        "subtotal",
        "shipping",
        "discount_total",
        "discounts",
        "skipped",
        "tax_total",
        "taxes",
        "fee_total",
        "fees",
        "rounding",
        "total",
        "steps",
    ] {
        assert!(json.get(key).is_some(), "{key}");
    }
    assert_eq!(json["total"]["amount"], "205.20");
    assert_eq!(json["total"]["minor"], 20520);
    assert_eq!(json["lines"][0]["taxes"][0]["rate"], "14");
    assert_eq!(json["discounts"][0]["stage"], "before_tax");
    assert_eq!(json["steps"][1]["kind"], "discount");
    assert_eq!(json["steps"][1]["amount"]["amount"], "-20.00");
    let back: PriceBreakdown = serde_json::from_value(json).unwrap();
    assert_eq!(back, breakdown);
}

#[test]
fn display_conversion() {
    let breakdown = vat()
        .price(&[LineItem::new("a", "A", egp("482.50"), 1)])
        .unwrap();
    let rate = crate::fx::ExchangeRate::new(Currency::USD, Currency::EGP, "48.25")
        .unwrap()
        .inverse();
    let usd = breakdown.converted(&rate, Rounding::HalfUp).unwrap();
    assert_eq!(usd.currency, Currency::USD);
    assert_eq!(usd.subtotal, Money::of("10", "USD").unwrap());
    assert_eq!(usd.total, Money::of("11.40", "USD").unwrap());
    assert!(
        breakdown
            .converted(&rate.inverse(), Rounding::HalfUp)
            .is_err()
    );
}

#[test]
fn tiers_and_buy_x_get_y_through_the_pricer() {
    let breakdown = Pricer::new(Currency::EGP)
        .discount(Discount::buy_x_get_y("b2g1", 2, 1).scope(Scope::categories(["books"])))
        .discount(Discount::tiered(
            "bulk",
            vec![Tier::quantity(
                5,
                crate::discount::Reward::Percent {
                    percent: Percent::from_int(10),
                },
            )],
        ))
        .price(&[
            LineItem::new("a", "A", egp("100"), 2).category("books"),
            LineItem::new("b", "B", egp("40"), 1).category("books"),
            LineItem::new("c", "C", egp("10"), 3),
        ])
        .unwrap();
    // b2g1: 3 book units → the 40 one is free; bulk: 6 units → 10 % of what is left (230 − 0).
    assert_eq!(breakdown.discounts[0].amount, egp("40"));
    assert_eq!(breakdown.discounts[1].amount, egp("23"));
    assert_eq!(breakdown.total, egp("207"));
    reconcile(&breakdown);
}

/// A small deterministic generator, so the property test needs no extra dependency.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }
}

#[test]
fn every_combination_reconciles() {
    let mut random = Lcg(17);
    for round in 0..400 {
        let inclusive = random.next(2) == 0;
        let per_total = random.next(2) == 0;
        let mode = [
            Rounding::HalfUp,
            Rounding::HalfEven,
            Rounding::Down,
            Rounding::Up,
        ][random.next(4) as usize];
        let mut policy = if inclusive {
            TaxPolicy::inclusive()
        } else {
            TaxPolicy::exclusive()
        };
        policy = policy.mode(mode);
        if per_total {
            policy = policy.rounding(TaxRounding::PerTotal);
        }
        let mut pricer = Pricer::new(Currency::EGP)
            .policy(policy)
            .taxes(
                TaxRules::new()
                    .with(TaxRule::new(Tax::new("vat", "VAT", "14").unwrap()))
                    .with(
                        TaxRule::new(Tax::new("x", "X", "1.5").unwrap().compound())
                            .categories(["c1"]),
                    ),
            )
            .cash_rounding(random.next(3) == 0);
        if random.next(2) == 0 {
            pricer = pricer.shipping(
                ShippingCharge::new(
                    "s",
                    Money::from_minor(random.next(5_000) as i64, Currency::EGP),
                )
                .taxable(None),
            );
        }
        for index in 0..random.next(4) {
            let scope = match random.next(4) {
                0 => Scope::Order,
                1 => Scope::categories(["c1"]),
                2 => Scope::Shipping,
                _ => Scope::OrderAndShipping,
            };
            let discount = match random.next(5) {
                0 => Discount::percentage(
                    format!("d{index}"),
                    Percent::from_int(random.next(120) as i64),
                ),
                1 => Discount::fixed(
                    format!("d{index}"),
                    Money::from_minor(random.next(20_000) as i64, Currency::EGP),
                ),
                2 => Discount::buy_x_get_y(format!("d{index}"), 1 + random.next(3) as u32, 1),
                3 => Discount::capped(
                    format!("d{index}"),
                    Percent::from_int(30),
                    Money::from_minor(random.next(3_000) as i64, Currency::EGP),
                ),
                _ => Discount::fixed_price(
                    format!("d{index}"),
                    Money::from_minor(random.next(5_000) as i64, Currency::EGP),
                ),
            }
            .scope(scope)
            .priority(random.next(3) as i32);
            let discount = if random.next(3) == 0 {
                discount.after_tax()
            } else {
                discount
            };
            let discount = if random.next(5) == 0 {
                discount.exclusive()
            } else {
                discount
            };
            pricer = pricer.discount(discount);
        }
        if random.next(3) == 0 {
            pricer = pricer.fee(FeeCharge::new(
                "f",
                "Fee",
                Fee::range(Percent::new("2.5").unwrap()).fixed(egp("1")),
            ));
        }
        let lines: Vec<LineItem> = (0..1 + random.next(4))
            .map(|index| {
                let line = LineItem::new(
                    format!("l{index}"),
                    "L",
                    Money::from_minor(random.next(100_000) as i64, Currency::EGP),
                    random.next(4),
                );
                if random.next(2) == 0 {
                    line.category("c1")
                } else {
                    line
                }
            })
            .collect();
        let breakdown = pricer
            .price(&lines)
            .unwrap_or_else(|error| panic!("round {round}: {error}"));
        reconcile(&breakdown);
        assert!(!breakdown.total.is_negative());
    }
}

#[test]
fn priceable_models_become_lines() {
    struct Plan;
    impl Priceable for Plan {
        fn price_key(&self) -> String {
            "plan:pro".into()
        }
        fn price(&self) -> Money {
            Money::of("300", "EGP").unwrap()
        }
        fn sale_price(&self) -> Option<SalePrice> {
            Some(SalePrice::percent_off(Percent::from_int(50)))
        }
        fn discountable(&self) -> bool {
            false
        }
    }
    let line = LineItem::of(&Plan, 2);
    assert_eq!(line.id, "plan:pro");
    assert_eq!(line.name, "plan:pro");
    assert!(!line.discountable);
    let breakdown = Pricer::new(Currency::EGP)
        .discount(Discount::free("all"))
        .price(&[line])
        .unwrap();
    assert_eq!(breakdown.total, egp("300"));
}
