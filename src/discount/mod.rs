//! Discounts, coupons and sale prices.
//!
//! A [`Discount`] says *what* is taken off (its [`DiscountKind`]), *from what* (its [`Scope`]) and
//! *when* in the calculation ([`Stage`]). A [`Coupon`] is a discount behind a code, with rules
//! ([`CouponRules`]) checked against a [`CouponContext`]. The [`crate::pricing::Pricer`] applies
//! discounts to lines; a discount never takes more than what it applies to.
//!
//! ```
//! use money::{Money, Percent};
//! use money::discount::{Discount, Scope};
//!
//! let ten_percent = Discount::percentage("spring", Percent::from_int(10)).label("Spring sale");
//! let books_only = Discount::fixed("books", Money::of("20", "EGP")?).scope(Scope::categories(["books"]));
//! # let _ = (ten_percent, books_only);
//! # Ok::<_, money::MoneyError>(())
//! ```

mod coupon;
mod redemptions;
mod rejection;
mod sale;

use serde::{Deserialize, Serialize};

pub use coupon::{Coupon, CouponContext, CouponRules, Eligibility, StackingPolicy};
pub use redemptions::{CouponRedemptions, MemoryRedemptions, Redemption};
pub use rejection::CouponRejection;
pub use sale::{SaleKind, SalePrice};

#[cfg(feature = "database")]
pub use redemptions::DatabaseRedemptions;

use crate::precise::PreciseMoney;
use crate::{Currency, Money, MoneyError, Percent, Result, Rounding};

/// What a discount takes off.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[non_exhaustive]
pub enum DiscountKind {
    /// A percentage of what it applies to.
    Percentage {
        /// The rate (100 % at most takes everything).
        percent: Percent,
    },
    /// A fixed amount off what it applies to, spread over the lines by their amounts.
    Fixed {
        /// The amount.
        amount: Money,
    },
    /// A percentage, but never more than a cap.
    CappedPercentage {
        /// The rate.
        percent: Percent,
        /// The most it takes off.
        cap: Money,
    },
    /// Each unit costs this price ("custom price"); lines already cheaper are left alone.
    FixedPrice {
        /// The unit price.
        price: Money,
    },
    /// Everything it applies to is free.
    Free,
    /// Buy `buy` units, get `get` more at `percent` off (100 % = free). The discounted units are
    /// the cheapest ones unless `cheapest_first` is `false`.
    BuyXGetY {
        /// Units to pay for.
        buy: u32,
        /// Units discounted per group.
        get: u32,
        /// The discount on those units.
        #[serde(default = "Percent::hundred")]
        percent: Percent,
        /// Discount the cheapest units (the usual rule) or the most expensive ones.
        #[serde(default = "yes")]
        cheapest_first: bool,
    },
    /// Volume pricing: the tier that saves the most among those reached applies.
    Tiered {
        /// The tiers.
        tiers: Vec<Tier>,
    },
}

fn yes() -> bool {
    true
}

/// A volume tier: reached at a quantity and/or an amount of what the discount applies to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Tier {
    /// Reached at this many units.
    #[serde(default)]
    pub min_quantity: Option<u64>,
    /// Reached at this amount.
    #[serde(default)]
    pub min_amount: Option<Money>,
    /// What the tier gives.
    pub reward: Reward,
}

impl Tier {
    /// A tier reached at a quantity.
    #[must_use]
    pub fn quantity(min_quantity: u64, reward: Reward) -> Tier {
        Tier {
            min_quantity: Some(min_quantity),
            min_amount: None,
            reward,
        }
    }

    /// A tier reached at an amount.
    #[must_use]
    pub fn amount(min_amount: Money, reward: Reward) -> Tier {
        Tier {
            min_quantity: None,
            min_amount: Some(min_amount),
            reward,
        }
    }
}

/// What a tier gives.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[non_exhaustive]
pub enum Reward {
    /// A percentage off.
    Percent {
        /// The rate.
        percent: Percent,
    },
    /// An amount off the whole.
    AmountOff {
        /// The amount.
        amount: Money,
    },
    /// A unit price.
    UnitPrice {
        /// The unit price.
        price: Money,
    },
}

impl Reward {
    fn kind(&self) -> DiscountKind {
        match self {
            Reward::Percent { percent } => DiscountKind::Percentage {
                percent: percent.clone(),
            },
            Reward::AmountOff { amount } => DiscountKind::Fixed { amount: *amount },
            Reward::UnitPrice { price } => DiscountKind::FixedPrice { price: *price },
        }
    }
}

/// What a discount applies to. Lines marked not discountable are never covered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[non_exhaustive]
pub enum Scope {
    /// Every line.
    #[default]
    Order,
    /// Lines with these ids.
    Items {
        /// The ids.
        ids: Vec<String>,
    },
    /// Lines in these categories.
    Categories {
        /// The categories.
        categories: Vec<String>,
    },
    /// Every line except these ids and categories.
    Except {
        /// Excluded ids.
        #[serde(default)]
        items: Vec<String>,
        /// Excluded categories.
        #[serde(default)]
        categories: Vec<String>,
    },
    /// Shipping only.
    Shipping,
    /// Every line and shipping.
    OrderAndShipping,
}

impl Scope {
    /// Lines with these ids.
    #[must_use]
    pub fn items<I: IntoIterator<Item = S>, S: Into<String>>(ids: I) -> Scope {
        Scope::Items {
            ids: ids.into_iter().map(Into::into).collect(),
        }
    }

    /// Lines in these categories.
    #[must_use]
    pub fn categories<I: IntoIterator<Item = S>, S: Into<String>>(categories: I) -> Scope {
        Scope::Categories {
            categories: categories.into_iter().map(Into::into).collect(),
        }
    }

    /// Every line except these ids.
    #[must_use]
    pub fn except_items<I: IntoIterator<Item = S>, S: Into<String>>(ids: I) -> Scope {
        Scope::Except {
            items: ids.into_iter().map(Into::into).collect(),
            categories: Vec::new(),
        }
    }

    /// Every line except these categories.
    #[must_use]
    pub fn except_categories<I: IntoIterator<Item = S>, S: Into<String>>(categories: I) -> Scope {
        Scope::Except {
            items: Vec::new(),
            categories: categories.into_iter().map(Into::into).collect(),
        }
    }

    /// Whether a line is covered.
    #[must_use]
    pub fn covers(&self, id: &str, category: Option<&str>) -> bool {
        let in_list = |list: &[String], value: Option<&str>| {
            value.is_some_and(|value| list.iter().any(|item| item == value))
        };
        match self {
            Scope::Order | Scope::OrderAndShipping => true,
            Scope::Items { ids } => in_list(ids, Some(id)),
            Scope::Categories { categories } => in_list(categories, category),
            Scope::Except { items, categories } => {
                !in_list(items, Some(id)) && !in_list(categories, category)
            }
            Scope::Shipping => false,
        }
    }

    /// Whether shipping is covered.
    #[must_use]
    pub fn covers_shipping(&self) -> bool {
        matches!(self, Scope::Shipping | Scope::OrderAndShipping)
    }
}

/// When a discount is taken.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Stage {
    /// From the price before tax is computed, so tax is charged on the discounted amount (the
    /// usual case).
    #[default]
    BeforeTax,
    /// From the taxed total; the tax stays what it was (a voucher, a manual invoice adjustment).
    AfterTax,
}

/// A discount.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Discount {
    /// A stable id.
    pub id: String,
    /// The text shown to the customer.
    #[serde(default)]
    pub label: String,
    /// What it takes off.
    pub kind: DiscountKind,
    /// What it applies to.
    #[serde(default)]
    pub scope: Scope,
    /// When it is taken.
    #[serde(default)]
    pub stage: Stage,
    /// Higher priorities are applied first; each discount applies to what the ones before it
    /// left.
    #[serde(default)]
    pub priority: i32,
    /// Applies alone: the pricer compares each exclusive discount on its own with all the others
    /// together and keeps whichever saves the customer more.
    #[serde(default)]
    pub exclusive: bool,
    /// The coupon code it came from.
    #[serde(default)]
    pub coupon: Option<String>,
}

impl Discount {
    /// A discount of any kind.
    #[must_use]
    pub fn new(id: impl Into<String>, kind: DiscountKind) -> Discount {
        let id = id.into();
        Discount {
            label: id.clone(),
            id,
            kind,
            scope: Scope::Order,
            stage: Stage::BeforeTax,
            priority: 0,
            exclusive: false,
            coupon: None,
        }
    }

    /// A percentage off.
    #[must_use]
    pub fn percentage(id: impl Into<String>, percent: Percent) -> Discount {
        Discount::new(id, DiscountKind::Percentage { percent })
    }

    /// An amount off.
    #[must_use]
    pub fn fixed(id: impl Into<String>, amount: Money) -> Discount {
        Discount::new(id, DiscountKind::Fixed { amount })
    }

    /// A percentage off, capped.
    #[must_use]
    pub fn capped(id: impl Into<String>, percent: Percent, cap: Money) -> Discount {
        Discount::new(id, DiscountKind::CappedPercentage { percent, cap })
    }

    /// A unit price.
    #[must_use]
    pub fn fixed_price(id: impl Into<String>, price: Money) -> Discount {
        Discount::new(id, DiscountKind::FixedPrice { price })
    }

    /// Free.
    #[must_use]
    pub fn free(id: impl Into<String>) -> Discount {
        Discount::new(id, DiscountKind::Free)
    }

    /// Buy `buy`, get `get` free (cheapest units).
    #[must_use]
    pub fn buy_x_get_y(id: impl Into<String>, buy: u32, get: u32) -> Discount {
        Discount::new(
            id,
            DiscountKind::BuyXGetY {
                buy,
                get,
                percent: Percent::hundred(),
                cheapest_first: true,
            },
        )
    }

    /// Volume tiers.
    #[must_use]
    pub fn tiered(id: impl Into<String>, tiers: Vec<Tier>) -> Discount {
        Discount::new(id, DiscountKind::Tiered { tiers })
    }

    /// Set the label.
    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// Set the scope.
    #[must_use]
    pub fn scope(mut self, scope: Scope) -> Self {
        self.scope = scope;
        self
    }

    /// Set the stage.
    #[must_use]
    pub fn stage(mut self, stage: Stage) -> Self {
        self.stage = stage;
        self
    }

    /// Take it after tax.
    #[must_use]
    pub fn after_tax(self) -> Self {
        self.stage(Stage::AfterTax)
    }

    /// Set the priority.
    #[must_use]
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Make it exclusive.
    #[must_use]
    pub fn exclusive(mut self) -> Self {
        self.exclusive = true;
        self
    }

    /// Record the coupon code it came from.
    #[must_use]
    pub fn coupon(mut self, code: impl Into<String>) -> Self {
        self.coupon = Some(code.into());
        self
    }

    /// The currency the discount is stated in, when it holds an amount.
    #[must_use]
    pub fn currency(&self) -> Option<Currency> {
        let of = |money: &Money| Some(money.currency());
        match &self.kind {
            DiscountKind::Fixed { amount } => of(amount),
            DiscountKind::CappedPercentage { cap, .. } => of(cap),
            DiscountKind::FixedPrice { price } => of(price),
            DiscountKind::Tiered { tiers } => tiers.iter().find_map(|tier| {
                tier.min_amount
                    .as_ref()
                    .and_then(of)
                    .or(match &tier.reward {
                        Reward::AmountOff { amount } => of(amount),
                        Reward::UnitPrice { price } => of(price),
                        Reward::Percent { .. } => None,
                    })
            }),
            _ => None,
        }
    }

    /// The discount on each slot (a line's current amount and quantity), each at most the slot's
    /// amount.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] for an amount in another currency,
    /// [`MoneyError::Invalid`] for a negative rate or amount.
    pub fn apply(&self, slots: &[Slot], mode: Rounding) -> Result<Vec<Money>> {
        let Some(first) = slots.first() else {
            return Ok(Vec::new());
        };
        let currency = first.amount.currency();
        apply_kind(&self.kind, slots, currency, mode)
    }
}

/// What a discount applies to: one line's (or shipping's) current amount and quantity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Slot {
    /// The amount left after earlier discounts.
    pub amount: Money,
    /// The units in it (1 for shipping).
    pub quantity: u64,
    /// Whether this is the shipping charge (unit-based kinds skip it).
    pub shipping: bool,
}

impl Slot {
    /// A line slot.
    #[must_use]
    pub fn line(amount: Money, quantity: u64) -> Slot {
        Slot {
            amount,
            quantity,
            shipping: false,
        }
    }

    /// A shipping slot.
    #[must_use]
    pub fn shipping(amount: Money) -> Slot {
        Slot {
            amount,
            quantity: 1,
            shipping: true,
        }
    }
}

fn same(currency: Currency, money: &Money) -> Result<()> {
    if money.currency() == currency {
        Ok(())
    } else {
        Err(MoneyError::mismatch(currency, money.currency()))
    }
}

fn not_negative_percent(percent: &Percent) -> Result<()> {
    if percent.is_negative() {
        Err(MoneyError::invalid("a discount rate cannot be negative"))
    } else {
        Ok(())
    }
}

fn not_negative(money: &Money) -> Result<()> {
    if money.is_negative() {
        Err(MoneyError::invalid("a discount amount cannot be negative"))
    } else {
        Ok(())
    }
}

/// Spread `total` (at most the base) over the slots by their amounts.
fn spread(total: Money, slots: &[Slot]) -> Result<Vec<Money>> {
    let amounts: Vec<Money> = slots
        .iter()
        .map(|slot| slot.amount.max(&Money::zero(slot.amount.currency())))
        .collect::<Result<_>>()?;
    if total.is_zero() || amounts.iter().all(Money::is_zero) {
        return Ok(slots
            .iter()
            .map(|slot| Money::zero(slot.amount.currency()))
            .collect());
    }
    total.allocate_by(&amounts)
}

fn apply_kind(
    kind: &DiscountKind,
    slots: &[Slot],
    currency: Currency,
    mode: Rounding,
) -> Result<Vec<Money>> {
    let positive: Vec<Money> = slots
        .iter()
        .map(|slot| slot.amount.max(&Money::zero(currency)))
        .collect::<Result<_>>()?;
    let base = Money::sum(&positive, currency)?;
    match kind {
        DiscountKind::Percentage { percent } => {
            not_negative_percent(percent)?;
            spread(base.percentage(percent, mode)?.min(&base)?, slots)
        }
        DiscountKind::Fixed { amount } => {
            same(currency, amount)?;
            not_negative(amount)?;
            spread(amount.min(&base)?, slots)
        }
        DiscountKind::CappedPercentage { percent, cap } => {
            same(currency, cap)?;
            not_negative_percent(percent)?;
            not_negative(cap)?;
            spread(base.percentage(percent, mode)?.min(cap)?.min(&base)?, slots)
        }
        DiscountKind::Free => Ok(positive),
        DiscountKind::FixedPrice { price } => {
            same(currency, price)?;
            not_negative(price)?;
            slots
                .iter()
                .zip(&positive)
                .map(|(slot, amount)| {
                    let quantity =
                        i64::try_from(slot.quantity).map_err(|_| MoneyError::Overflow)?;
                    let target = price.times(quantity)?;
                    amount.saturating_sub_to_zero(&target)
                })
                .collect()
        }
        DiscountKind::BuyXGetY {
            buy,
            get,
            percent,
            cheapest_first,
        } => {
            not_negative_percent(percent)?;
            let group = u64::from(*buy) + u64::from(*get);
            let zero = || Money::zero(currency);
            if group == 0 || *get == 0 {
                return Ok(slots.iter().map(|_| zero()).collect());
            }
            let units: u64 = slots
                .iter()
                .filter(|slot| !slot.shipping)
                .map(|slot| slot.quantity)
                .sum();
            let mut free = units / group * u64::from(*get);
            // Unit prices, exact.
            let mut order: Vec<(usize, PreciseMoney)> = slots
                .iter()
                .enumerate()
                .filter(|(_, slot)| !slot.shipping && slot.quantity > 0)
                .map(|(index, slot)| {
                    let quantity =
                        i64::try_from(slot.quantity).map_err(|_| MoneyError::Overflow)?;
                    Ok((
                        index,
                        PreciseMoney::from(positive[index]).divided_by(quantity)?,
                    ))
                })
                .collect::<Result<_>>()?;
            order.sort_by(|a, b| {
                let ordering = a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal);
                if *cheapest_first {
                    ordering
                } else {
                    ordering.reverse()
                }
            });
            let mut out: Vec<Money> = slots.iter().map(|_| zero()).collect();
            for (index, unit) in order {
                if free == 0 {
                    break;
                }
                let taken = free.min(slots[index].quantity);
                free -= taken;
                let taken = i64::try_from(taken).map_err(|_| MoneyError::Overflow)?;
                let off = unit.times(taken).percentage(percent).round(mode)?;
                out[index] = off.min(&positive[index])?;
            }
            Ok(out)
        }
        DiscountKind::Tiered { tiers } => {
            let units: u64 = slots
                .iter()
                .filter(|slot| !slot.shipping)
                .map(|slot| slot.quantity)
                .sum();
            let mut best: Option<Vec<Money>> = None;
            let mut best_total = zero_minor();
            for tier in tiers {
                if let Some(minimum) = &tier.min_amount {
                    same(currency, minimum)?;
                }
                let reached = tier.min_quantity.is_none_or(|minimum| units >= minimum)
                    && tier
                        .min_amount
                        .as_ref()
                        .is_none_or(|minimum| base.minor() >= minimum.minor());
                if !reached {
                    continue;
                }
                let amounts = apply_kind(&tier.reward.kind(), slots, currency, mode)?;
                let total: i64 = amounts.iter().map(Money::minor).sum();
                if best.is_none() || total > best_total {
                    best_total = total;
                    best = Some(amounts);
                }
            }
            Ok(best.unwrap_or_else(|| slots.iter().map(|_| Money::zero(currency)).collect()))
        }
    }
}

fn zero_minor() -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn egp(text: &str) -> Money {
        Money::of(text, "EGP").unwrap()
    }

    fn minors(amounts: &[Money]) -> Vec<i64> {
        amounts.iter().map(Money::minor).collect()
    }

    fn slots() -> Vec<Slot> {
        vec![
            Slot::line(egp("100"), 2),
            Slot::line(egp("50"), 1),
            Slot::line(egp("30"), 3),
        ]
    }

    #[test]
    fn simple_kinds_never_exceed_the_base() {
        let mode = Rounding::HalfUp;
        let ten = Discount::percentage("p", Percent::from_int(10));
        assert_eq!(
            minors(&ten.apply(&slots(), mode).unwrap()),
            vec![1000, 500, 300]
        );
        let huge = Discount::percentage("p", Percent::from_int(250));
        assert_eq!(
            minors(&huge.apply(&slots(), mode).unwrap()),
            vec![10000, 5000, 3000]
        );
        let fixed = Discount::fixed("f", egp("10"));
        let amounts = fixed.apply(&slots(), mode).unwrap();
        assert_eq!(amounts.iter().map(Money::minor).sum::<i64>(), 1000);
        let too_much = Discount::fixed("f", egp("1000"));
        assert_eq!(
            minors(&too_much.apply(&slots(), mode).unwrap()),
            vec![10000, 5000, 3000]
        );
        let capped = Discount::capped("c", Percent::from_int(50), egp("20"));
        assert_eq!(
            capped
                .apply(&slots(), mode)
                .unwrap()
                .iter()
                .map(Money::minor)
                .sum::<i64>(),
            2000
        );
        assert_eq!(
            minors(&Discount::free("x").apply(&slots(), mode).unwrap()),
            vec![10000, 5000, 3000]
        );
        let price = Discount::fixed_price("u", egp("20"));
        assert_eq!(
            minors(&price.apply(&slots(), mode).unwrap()),
            vec![6000, 3000, 0]
        );
        let usd = Discount::fixed("f", Money::of("1", "USD").unwrap());
        assert!(usd.apply(&slots(), mode).is_err());
        assert!(
            Discount::percentage("n", Percent::from_int(-5))
                .apply(&slots(), mode)
                .is_err()
        );
        assert!(
            Discount::fixed("n", egp("-5"))
                .apply(&slots(), mode)
                .is_err()
        );
        assert!(Discount::free("x").apply(&[], mode).unwrap().is_empty());
    }

    #[test]
    fn buy_x_get_y_discounts_the_cheapest_units() {
        let mode = Rounding::HalfUp;
        // 6 units: 2×50, 1×50, 3×10 → buy 2 get 1 → 2 free units, the two cheapest (10 each).
        let deal = Discount::buy_x_get_y("b2g1", 2, 1);
        assert_eq!(
            minors(&deal.apply(&slots(), mode).unwrap()),
            vec![0, 0, 2000]
        );
        let generous = Discount::new(
            "b2g1",
            DiscountKind::BuyXGetY {
                buy: 2,
                get: 1,
                percent: Percent::from_int(50),
                cheapest_first: false,
            },
        );
        // The two dearest units (50 each) at half price.
        assert_eq!(
            minors(&generous.apply(&slots(), mode).unwrap()),
            vec![5000, 0, 0]
        );
        let none = Discount::buy_x_get_y("b", 0, 0);
        assert_eq!(minors(&none.apply(&slots(), mode).unwrap()), vec![0, 0, 0]);
        let with_shipping = [Slot::line(egp("10"), 1), Slot::shipping(egp("5"))];
        assert_eq!(
            minors(
                &Discount::buy_x_get_y("b", 1, 1)
                    .apply(&with_shipping, mode)
                    .unwrap()
            ),
            vec![0, 0]
        );
    }

    #[test]
    fn tiers_pick_the_best_reached() {
        let mode = Rounding::HalfUp;
        let tiers = Discount::tiered(
            "volume",
            vec![
                Tier::quantity(
                    3,
                    Reward::Percent {
                        percent: Percent::from_int(5),
                    },
                ),
                Tier::quantity(
                    6,
                    Reward::Percent {
                        percent: Percent::from_int(10),
                    },
                ),
                Tier::quantity(
                    10,
                    Reward::Percent {
                        percent: Percent::from_int(20),
                    },
                ),
                Tier::amount(egp("150"), Reward::AmountOff { amount: egp("12") }),
            ],
        );
        // 6 units, 180 EGP: 10 % = 18 beats 12 off.
        let amounts = tiers.apply(&slots(), mode).unwrap();
        assert_eq!(amounts.iter().map(Money::minor).sum::<i64>(), 1800);
        let few = [Slot::line(egp("10"), 1)];
        assert_eq!(minors(&tiers.apply(&few, mode).unwrap()), vec![0]);
        let unit = Discount::tiered(
            "u",
            vec![Tier::quantity(2, Reward::UnitPrice { price: egp("40") })],
        );
        assert_eq!(
            minors(&unit.apply(&slots(), mode).unwrap()),
            vec![2000, 1000, 0]
        );
        assert_eq!(unit.currency(), Some(Currency::EGP));
    }

    #[test]
    fn scopes() {
        assert!(Scope::Order.covers("a", None));
        assert!(!Scope::Order.covers_shipping());
        assert!(Scope::OrderAndShipping.covers_shipping());
        assert!(Scope::items(["a"]).covers("a", None));
        assert!(!Scope::items(["a"]).covers("b", Some("a")));
        assert!(Scope::categories(["books"]).covers("x", Some("books")));
        assert!(!Scope::categories(["books"]).covers("x", None));
        assert!(!Scope::except_categories(["gift"]).covers("x", Some("gift")));
        assert!(Scope::except_items(["x"]).covers("y", Some("gift")));
        assert!(!Scope::Shipping.covers("x", None));
        let discount = Discount::percentage("d", Percent::from_int(5))
            .scope(Scope::categories(["books"]))
            .after_tax()
            .priority(3)
            .exclusive()
            .coupon("SAVE5");
        let json = serde_json::to_value(&discount).unwrap();
        assert_eq!(json["kind"]["type"], "percentage");
        assert_eq!(json["kind"]["percent"], "5");
        assert_eq!(json["scope"]["type"], "categories");
        assert_eq!(json["stage"], "after_tax");
        assert_eq!(serde_json::from_value::<Discount>(json).unwrap(), discount);
    }
}
