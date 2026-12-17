//! Pricing: lines, sale prices, discounts, taxes, shipping and fees into one [`PriceBreakdown`].
//!
//! ```
//! use money::{Money, Percent};
//! use money::discount::Discount;
//! use money::pricing::{LineItem, Pricer};
//! use money::tax::presets;
//!
//! let pricer = Pricer::new(money::Currency::EGP)
//!     .taxes(presets::egypt_vat())
//!     .region("EG")
//!     .discount(Discount::percentage("launch", Percent::from_int(10)));
//!
//! let breakdown = pricer.price(&[
//!     LineItem::new("course-1", "Rust course", Money::of("1000", "EGP")?, 1),
//!     LineItem::new("book-1", "Book", Money::of("150", "EGP")?, 2),
//! ])?;
//!
//! assert_eq!(breakdown.subtotal.to_string(), "1300.00 EGP");
//! assert_eq!(breakdown.discount_total.to_string(), "130.00 EGP");
//! assert_eq!(breakdown.tax_total.to_string(), "163.80 EGP"); // 14 % of 1170
//! assert_eq!(breakdown.total.to_string(), "1333.80 EGP");
//! # Ok::<_, money::MoneyError>(())
//! ```

mod breakdown;
mod priceable;

use std::collections::BTreeMap;

use laravel::time::Timestamp;
use laravel::time::civil::Date;
use serde::{Deserialize, Serialize};

pub use breakdown::{
    AppliedDiscount, AppliedFee, LineDiscount, LineTax, PriceBreakdown, PricedLine, PricedShipping,
    SkippedDiscount, Step, StepKind, TaxSummary,
};
pub use priceable::Priceable;

use crate::discount::{Discount, SalePrice, Slot, Stage};
use crate::fee::Fee;
use crate::precise::PreciseMoney;
use crate::tax::{self, Tax, TaxPolicy, TaxQuery, TaxRounding, TaxRules};
use crate::{Currency, Money, MoneyError, Result};

/// One line to price.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LineItem {
    /// The line id (a SKU, a model's price key); discounts scope by it.
    pub id: String,
    /// The name shown.
    pub name: String,
    /// The regular unit price (tax included when the pricer's prices include tax).
    pub unit_price: Money,
    /// Units.
    pub quantity: u64,
    /// The category discounts scope by.
    #[serde(default)]
    pub category: Option<String>,
    /// The category taxes are chosen by.
    #[serde(default)]
    pub tax_category: Option<String>,
    /// Whether discounts may apply.
    #[serde(default = "yes")]
    pub discountable: bool,
    /// Not taxed at all.
    #[serde(default)]
    pub tax_exempt: bool,
    /// A sale on the unit price.
    #[serde(default)]
    pub sale: Option<SalePrice>,
    /// The weight of one unit in grams (for shipping rules).
    #[serde(default)]
    pub weight_grams: Option<u64>,
    /// Free-form attributes (size, colour, the model it came from).
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
}

fn yes() -> bool {
    true
}

impl LineItem {
    /// A line.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        unit_price: Money,
        quantity: u64,
    ) -> LineItem {
        LineItem {
            id: id.into(),
            name: name.into(),
            unit_price,
            quantity,
            category: None,
            tax_category: None,
            discountable: true,
            tax_exempt: false,
            sale: None,
            weight_grams: None,
            attributes: BTreeMap::new(),
        }
    }

    /// A line for a [`Priceable`] model.
    #[must_use]
    pub fn of(item: &(impl Priceable + ?Sized), quantity: u64) -> LineItem {
        LineItem {
            category: item.category(),
            tax_category: item.tax_category(),
            discountable: item.discountable(),
            sale: item.sale_price(),
            ..LineItem::new(item.price_key(), item.price_name(), item.price(), quantity)
        }
    }

    /// Set the category (for discounts and, unless set apart, for taxes).
    #[must_use]
    pub fn category(mut self, category: impl Into<String>) -> Self {
        let category = category.into();
        if self.tax_category.is_none() {
            self.tax_category = Some(category.clone());
        }
        self.category = Some(category);
        self
    }

    /// Set the tax category.
    #[must_use]
    pub fn tax_category(mut self, category: impl Into<String>) -> Self {
        self.tax_category = Some(category.into());
        self
    }

    /// Keep discounts off this line.
    #[must_use]
    pub fn not_discountable(mut self) -> Self {
        self.discountable = false;
        self
    }

    /// Make the line tax exempt.
    #[must_use]
    pub fn tax_exempt(mut self) -> Self {
        self.tax_exempt = true;
        self
    }

    /// Put the line on sale.
    #[must_use]
    pub fn sale(mut self, sale: SalePrice) -> Self {
        self.sale = Some(sale);
        self
    }

    /// Set the unit weight.
    #[must_use]
    pub fn weight_grams(mut self, grams: u64) -> Self {
        self.weight_grams = Some(grams);
        self
    }

    /// Set an attribute.
    #[must_use]
    pub fn attribute(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes.insert(key.into(), value.into());
        self
    }

    /// The line key: what tells this line apart from others with the same id. See [`line_key`].
    #[must_use]
    pub fn key(&self) -> String {
        line_key(&self.id, &self.attributes)
    }
}

/// The key of a line: its id when it has no attributes, otherwise the id followed by the sorted
/// attributes, `shirt?colour=red&size=L` (`%`, `?`, `&` and `=` inside the parts are
/// percent-encoded). Two lines with the same id but other attributes are different lines; carts
/// and refunds address them by this key.
///
/// ```
/// use money::pricing::{LineItem, line_key};
/// use money::Money;
///
/// let shirt = LineItem::new("shirt", "Shirt", Money::of("100", "EGP")?, 1)
///     .attribute("size", "L")
///     .attribute("colour", "red");
/// assert_eq!(shirt.key(), "shirt?colour=red&size=L");
/// assert_eq!(line_key("book", &Default::default()), "book");
/// # Ok::<_, money::MoneyError>(())
/// ```
#[must_use]
pub fn line_key(id: &str, attributes: &BTreeMap<String, String>) -> String {
    fn escape(part: &str, out: &mut String) {
        for c in part.chars() {
            match c {
                '%' => out.push_str("%25"),
                '?' => out.push_str("%3F"),
                '&' => out.push_str("%26"),
                '=' => out.push_str("%3D"),
                c => out.push(c),
            }
        }
    }
    let mut key = String::with_capacity(id.len());
    escape(id, &mut key);
    for (index, (name, value)) in attributes.iter().enumerate() {
        key.push(if index == 0 { '?' } else { '&' });
        escape(name, &mut key);
        key.push('=');
        escape(value, &mut key);
    }
    key
}

/// Find the line `target` names: the line whose [`line_key`] is `target`, otherwise the only
/// line whose id is `target`.
///
/// # Errors
///
/// [`MoneyError::NotFound`] when nothing matches, [`MoneyError::Invalid`] when `target` is an id
/// several lines share (they differ in attributes; address one by its key).
pub(crate) fn find_line<'a, T>(
    lines: impl IntoIterator<Item = &'a T>,
    target: &str,
    what: &str,
    parts: impl Fn(&T) -> (&str, &BTreeMap<String, String>),
) -> Result<usize>
where
    T: 'a,
{
    let mut by_id = Vec::new();
    for (index, line) in lines.into_iter().enumerate() {
        let (id, attributes) = parts(line);
        if line_key(id, attributes) == target {
            return Ok(index);
        }
        if id == target {
            by_id.push(index);
        }
    }
    match by_id.as_slice() {
        [] => Err(MoneyError::NotFound(format!("{what} `{target}`"))),
        [index] => Ok(*index),
        _ => Err(MoneyError::invalid(format!(
            "{} {what}s have the id `{target}` with other attributes; address one by its line key",
            by_id.len()
        ))),
    }
}

/// A shipping charge to price with the lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ShippingCharge {
    /// The label.
    pub label: String,
    /// The amount (tax included when the prices include tax).
    pub amount: Money,
    /// Whether shipping is taxed.
    #[serde(default)]
    pub taxable: bool,
    /// The tax category shipping is taxed under.
    #[serde(default)]
    pub tax_category: Option<String>,
}

impl ShippingCharge {
    /// An untaxed charge.
    #[must_use]
    pub fn new(label: impl Into<String>, amount: Money) -> ShippingCharge {
        ShippingCharge {
            label: label.into(),
            amount,
            taxable: false,
            tax_category: None,
        }
    }

    /// Tax shipping, under an optional category.
    #[must_use]
    pub fn taxable(mut self, tax_category: Option<String>) -> Self {
        self.taxable = true;
        self.tax_category = tax_category;
        self
    }
}

/// What a fee is computed on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FeeBase {
    /// The lines' total after discounts and taxes.
    Items,
    /// Everything before fees: lines and shipping.
    #[default]
    Total,
}

/// A fee charged with the order (a payment surcharge, a service fee). Fees are not taxed or
/// discounted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FeeCharge {
    /// A stable id.
    pub id: String,
    /// The label.
    pub label: String,
    /// The fee.
    pub fee: Fee,
    /// What it is computed on.
    #[serde(default)]
    pub base: FeeBase,
}

impl FeeCharge {
    /// A fee on the total.
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>, fee: Fee) -> FeeCharge {
        FeeCharge {
            id: id.into(),
            label: label.into(),
            fee,
            base: FeeBase::Total,
        }
    }

    /// Compute it on another base.
    #[must_use]
    pub fn on(mut self, base: FeeBase) -> Self {
        self.base = base;
        self
    }
}

/// The pricing engine used by carts, invoices and subscriptions.
///
/// 1. Each line's unit price is its sale price while a sale runs; `subtotal = Σ unit × quantity`.
/// 2. Before-tax discounts, by priority, each on what the ones before it left of the lines it
///    covers (and shipping), spread over those lines by largest remainders.
/// 3. Taxes per line by region and tax category, inclusive or exclusive, per line or per total.
/// 4. After-tax discounts on the taxed amounts (the tax stays).
/// 5. Fees on the items or on the total.
/// 6. Optional cash rounding of the total.
///
/// Exclusive discounts are compared: each one alone against every non-exclusive one together;
/// the lowest total wins and the others are reported as skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pricer {
    currency: Currency,
    rules: TaxRules,
    policy: TaxPolicy,
    region: Option<String>,
    at: Option<Timestamp>,
    on: Option<Date>,
    discounts: Vec<Discount>,
    shipping: Option<ShippingCharge>,
    fees: Vec<FeeCharge>,
    cash_rounding: bool,
}

impl Pricer {
    /// A pricer in `currency` with no taxes, discounts, shipping or fees.
    #[must_use]
    pub fn new(currency: Currency) -> Pricer {
        Pricer {
            currency,
            rules: TaxRules::new(),
            policy: TaxPolicy::default(),
            region: None,
            at: None,
            on: None,
            discounts: Vec::new(),
            shipping: None,
            fees: Vec::new(),
            cash_rounding: false,
        }
    }

    /// The currency.
    #[must_use]
    pub fn currency(&self) -> Currency {
        self.currency
    }

    /// Set the tax rules.
    #[must_use]
    pub fn taxes(mut self, rules: TaxRules) -> Self {
        self.rules = rules;
        self
    }

    /// Tax every line with these taxes, whatever its region or category.
    #[must_use]
    pub fn tax(mut self, tax: Tax) -> Self {
        self.rules.push(tax::TaxRule::new(tax));
        self
    }

    /// Set the tax policy.
    #[must_use]
    pub fn policy(mut self, policy: TaxPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Prices include tax.
    #[must_use]
    pub fn prices_include_tax(mut self, include: bool) -> Self {
        self.policy.prices_include_tax = include;
        self
    }

    /// Set the region taxes are chosen for.
    #[must_use]
    pub fn region(mut self, region: impl Into<String>) -> Self {
        self.region = Some(region.into());
        self
    }

    /// Price at this moment (sale windows). Defaults to now: `laravel::now()` inside the
    /// application, the system clock outside.
    #[must_use]
    pub fn at(mut self, at: Timestamp) -> Self {
        self.at = Some(at);
        self
    }

    /// The day dated tax rules are chosen for (defaults to the day of [`Pricer::at`] in UTC).
    #[must_use]
    pub fn on(mut self, day: Date) -> Self {
        self.on = Some(day);
        self
    }

    /// Add a discount.
    #[must_use]
    pub fn discount(mut self, discount: Discount) -> Self {
        self.discounts.push(discount);
        self
    }

    /// Add discounts.
    #[must_use]
    pub fn discounts(mut self, discounts: impl IntoIterator<Item = Discount>) -> Self {
        self.discounts.extend(discounts);
        self
    }

    /// Set shipping.
    #[must_use]
    pub fn shipping(mut self, shipping: ShippingCharge) -> Self {
        self.shipping = Some(shipping);
        self
    }

    /// Add a fee.
    #[must_use]
    pub fn fee(mut self, fee: FeeCharge) -> Self {
        self.fees.push(fee);
        self
    }

    /// Round the total to the currency's cash increment (CHF to 0.05).
    #[must_use]
    pub fn cash_rounding(mut self, enabled: bool) -> Self {
        self.cash_rounding = enabled;
        self
    }

    /// Price the lines.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] for a line, discount, shipping or fee in another
    /// currency, [`MoneyError::Invalid`] for negative prices, rates or amounts,
    /// [`MoneyError::Overflow`].
    pub fn price(&self, lines: &[LineItem]) -> Result<PriceBreakdown> {
        for line in lines {
            self.check(&line.unit_price)?;
            if line.unit_price.is_negative() {
                return Err(MoneyError::invalid(format!(
                    "the line `{}` has a negative price",
                    line.id
                )));
            }
        }
        if let Some(shipping) = &self.shipping {
            self.check(&shipping.amount)?;
            if shipping.amount.is_negative() {
                return Err(MoneyError::invalid("shipping cannot be negative"));
            }
        }
        let mut regular: Vec<&Discount> = Vec::new();
        let mut exclusive: Vec<&Discount> = Vec::new();
        for discount in &self.discounts {
            if discount.exclusive {
                exclusive.push(discount);
            } else {
                regular.push(discount);
            }
        }
        let mut best = self.run(lines, &regular)?;
        let mut chosen: Option<&Discount> = None;
        for candidate in &exclusive {
            let priced = self.run(lines, &[*candidate])?;
            if priced.total.minor() < best.total.minor() {
                best = priced;
                chosen = Some(candidate);
            }
        }
        let skipped: Vec<&Discount> = match chosen {
            Some(chosen) => self
                .discounts
                .iter()
                .filter(|discount| !std::ptr::eq(*discount, chosen))
                .collect(),
            None => exclusive,
        };
        for discount in skipped {
            best.skipped.push(SkippedDiscount {
                id: discount.id.clone(),
                coupon: discount.coupon.clone(),
                reason: "exclusive".into(),
            });
        }
        Ok(best)
    }

    fn check(&self, money: &Money) -> Result<()> {
        if money.currency() == self.currency {
            Ok(())
        } else {
            Err(MoneyError::mismatch(self.currency, money.currency()))
        }
    }

    fn now(&self) -> Timestamp {
        self.at.unwrap_or_else(crate::clock::now)
    }

    fn day(&self) -> Date {
        self.on.unwrap_or_else(|| {
            self.now()
                .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
                .date()
        })
    }

    #[allow(clippy::too_many_lines)]
    fn run(&self, lines: &[LineItem], discounts: &[&Discount]) -> Result<PriceBreakdown> {
        let currency = self.currency;
        let mode = self.policy.mode;
        let zero = Money::zero(currency);
        let now = self.now();
        let day = self.day();

        // 1. Unit prices and subtotals.
        let mut priced: Vec<PricedLine> = Vec::with_capacity(lines.len());
        for line in lines {
            let sale = match &line.sale {
                Some(sale) => sale.apply(&line.unit_price, Some(now), mode)?,
                None => None,
            };
            let unit_price = sale.unwrap_or(line.unit_price);
            let quantity = i64::try_from(line.quantity).map_err(|_| MoneyError::Overflow)?;
            let subtotal = unit_price.times(quantity)?;
            priced.push(PricedLine {
                id: line.id.clone(),
                attributes: line.attributes.clone(),
                name: line.name.clone(),
                quantity: line.quantity,
                unit_price,
                regular_unit_price: sale.map(|_| line.unit_price),
                subtotal,
                discounts: Vec::new(),
                discount_total: zero,
                net: subtotal,
                taxes: Vec::new(),
                tax_total: zero,
                total: subtotal,
            });
        }
        let subtotal = Money::sum(priced.iter().map(|line| &line.subtotal), currency)?;
        let mut shipping = self.shipping.as_ref().map(|charge| PricedShipping {
            label: charge.label.clone(),
            amount: charge.amount,
            discount_total: zero,
            net: charge.amount,
            taxes: Vec::new(),
            tax_total: zero,
            total: charge.amount,
        });

        let mut ordered: Vec<&Discount> = discounts.to_vec();
        ordered.sort_by_key(|discount| std::cmp::Reverse(discount.priority));
        let mut applied: Vec<AppliedDiscount> = Vec::new();
        let mut skipped: Vec<SkippedDiscount> = Vec::new();

        // `amounts` are what each line (and shipping) currently costs at the given stage.
        let mut run_stage = |stage: Stage,
                             priced: &mut [PricedLine],
                             shipping: &mut Option<PricedShipping>,
                             current: &dyn Fn(&PricedLine) -> Money,
                             current_shipping: &dyn Fn(&PricedShipping) -> Money|
         -> Result<()> {
            for discount in ordered.iter().filter(|discount| discount.stage == stage) {
                let covered: Vec<usize> = lines
                    .iter()
                    .enumerate()
                    .filter(|(_, line)| {
                        line.discountable
                            && discount.scope.covers(&line.id, line.category.as_deref())
                    })
                    .map(|(index, _)| index)
                    .collect();
                let with_shipping = discount.scope.covers_shipping() && shipping.is_some();
                let mut slots: Vec<Slot> = covered
                    .iter()
                    .map(|index| Slot::line(current(&priced[*index]), priced[*index].quantity))
                    .collect();
                if with_shipping && let Some(shipping) = shipping.as_ref() {
                    slots.push(Slot::shipping(current_shipping(shipping)));
                }
                let amounts = discount.apply(&slots, mode)?;
                let total = Money::sum(&amounts, currency)?;
                if total.is_zero() {
                    skipped.push(SkippedDiscount {
                        id: discount.id.clone(),
                        coupon: discount.coupon.clone(),
                        reason: "nothing_to_discount".into(),
                    });
                    continue;
                }
                for (slot, amount) in covered.iter().zip(&amounts) {
                    if amount.is_zero() {
                        continue;
                    }
                    let line = &mut priced[*slot];
                    line.discounts.push(LineDiscount {
                        id: discount.id.clone(),
                        stage,
                        amount: *amount,
                    });
                    line.discount_total = line.discount_total.add(amount)?;
                }
                if with_shipping
                    && let (Some(shipping), Some(amount)) = (shipping.as_mut(), amounts.last())
                {
                    shipping.discount_total = shipping.discount_total.add(amount)?;
                }
                applied.push(AppliedDiscount {
                    id: discount.id.clone(),
                    label: discount.label.clone(),
                    coupon: discount.coupon.clone(),
                    stage,
                    amount: total,
                });
            }
            Ok(())
        };

        // 2. Before-tax discounts, on the subtotal less earlier discounts.
        run_stage(
            Stage::BeforeTax,
            &mut priced,
            &mut shipping,
            &|line| {
                line.subtotal
                    .sub(&line.discount_total)
                    .unwrap_or(line.subtotal)
            },
            &|shipping| {
                shipping
                    .amount
                    .sub(&shipping.discount_total)
                    .unwrap_or(shipping.amount)
            },
        )?;
        for line in &mut priced {
            line.net = line.subtotal.sub(&line.discount_total)?;
        }
        if let Some(shipping) = shipping.as_mut() {
            shipping.net = shipping.amount.sub(&shipping.discount_total)?;
        }

        // 3. Taxes. Units: every line, then shipping.
        let inclusive = self.policy.prices_include_tax;
        let charges = self.policy.charges();
        let taxes_of = |category: Option<&str>, exempt: bool| -> Vec<Tax> {
            if !charges || exempt {
                return Vec::new();
            }
            self.rules.taxes_for(&TaxQuery {
                region: self.region.as_deref(),
                category,
                on: Some(day),
            })
        };
        let mut units: Vec<(Money, Vec<Tax>)> = lines
            .iter()
            .zip(&priced)
            .map(|(line, priced)| {
                (
                    priced.net,
                    taxes_of(line.tax_category.as_deref(), line.tax_exempt),
                )
            })
            .collect();
        if let (Some(charge), Some(shipping)) = (&self.shipping, &shipping) {
            let taxes = if charge.taxable {
                taxes_of(charge.tax_category.as_deref(), false)
            } else {
                Vec::new()
            };
            units.push((shipping.net, taxes));
        }
        let results = match self.policy.rounding {
            TaxRounding::PerLine => units
                .iter()
                .map(|(amount, taxes)| tax::compute(amount, taxes, inclusive, mode))
                .collect::<Result<Vec<_>>>()?,
            TaxRounding::PerTotal => per_total(&units, inclusive, mode)?,
        };
        for (index, result) in results.iter().enumerate() {
            let taxes: Vec<LineTax> = result
                .taxes
                .iter()
                .map(|line| LineTax {
                    id: line.tax.id.clone(),
                    name: line.tax.name.clone(),
                    rate: line.tax.rate.clone(),
                    base: line.base,
                    amount: line.amount,
                })
                .collect();
            let tax_total = result.total_tax()?;
            if let Some(line) = priced.get_mut(index) {
                line.net = result.net;
                line.taxes = taxes;
                line.tax_total = tax_total;
                line.total = result.gross;
            } else if let Some(shipping) = shipping.as_mut() {
                shipping.net = result.net;
                shipping.taxes = taxes;
                shipping.tax_total = tax_total;
                shipping.total = result.gross;
            }
        }

        // 4. After-tax discounts, on the taxed amounts less earlier after-tax discounts.
        let before_after = priced
            .iter()
            .map(|line| line.discount_total)
            .collect::<Vec<_>>();
        let shipping_before_after = shipping.as_ref().map(|shipping| shipping.discount_total);
        run_stage(
            Stage::AfterTax,
            &mut priced,
            &mut shipping,
            &|line| {
                let after: Money = line
                    .discounts
                    .iter()
                    .filter(|discount| discount.stage == Stage::AfterTax)
                    .try_fold(Money::zero(line.total.currency()), |sum, discount| {
                        sum.add(&discount.amount)
                    })
                    .unwrap_or(line.total);
                line.total.sub(&after).unwrap_or(line.total)
            },
            &|shipping| {
                let after = shipping_before_after
                    .and_then(|before| shipping.discount_total.sub(&before).ok())
                    .unwrap_or(shipping.total);
                shipping.total.sub(&after).unwrap_or(shipping.total)
            },
        )?;
        for (line, before) in priced.iter_mut().zip(before_after) {
            let after = line.discount_total.sub(&before)?;
            line.total = line.total.sub(&after)?;
        }
        if let (Some(shipping), Some(before)) = (shipping.as_mut(), shipping_before_after) {
            let after = shipping.discount_total.sub(&before)?;
            shipping.total = shipping.total.sub(&after)?;
        }

        // 5. Fees.
        let items_total = Money::sum(priced.iter().map(|line| &line.total), currency)?;
        let shipping_total = shipping.as_ref().map_or(zero, |shipping| shipping.total);
        let before_fees = items_total.add(&shipping_total)?;
        let mut fees: Vec<AppliedFee> = Vec::with_capacity(self.fees.len());
        for charge in &self.fees {
            let base = match charge.base {
                FeeBase::Items => items_total,
                FeeBase::Total => before_fees,
            };
            fees.push(AppliedFee {
                id: charge.id.clone(),
                label: charge.label.clone(),
                amount: charge.fee.of(&base, mode)?,
            });
        }
        let fee_total = Money::sum(fees.iter().map(|fee| &fee.amount), currency)?;
        let before_rounding = before_fees.add(&fee_total)?;

        // 6. Cash rounding.
        let total = if self.cash_rounding {
            before_rounding.cash_rounded(mode)?
        } else {
            before_rounding
        };
        let rounding = total.sub(&before_rounding)?;

        // Summaries.
        let discount_total = Money::sum(applied.iter().map(|discount| &discount.amount), currency)?;
        let mut taxes: Vec<TaxSummary> = Vec::new();
        let all_taxes = priced
            .iter()
            .flat_map(|line| line.taxes.iter())
            .chain(shipping.iter().flat_map(|shipping| shipping.taxes.iter()));
        for line in all_taxes {
            match taxes
                .iter_mut()
                .find(|summary| summary.id == line.id && summary.rate == line.rate)
            {
                Some(summary) => {
                    summary.base = summary.base.add(&line.base)?;
                    summary.amount = summary.amount.add(&line.amount)?;
                }
                None => taxes.push(TaxSummary {
                    id: line.id.clone(),
                    name: line.name.clone(),
                    rate: line.rate.clone(),
                    base: line.base,
                    amount: line.amount,
                }),
            }
        }
        let tax_total = Money::sum(taxes.iter().map(|tax| &tax.amount), currency)?;

        // The explanation.
        let mut steps = Vec::new();
        let mut running = zero;
        let mut step = |kind: StepKind,
                        id: Option<String>,
                        label: String,
                        amount: Money,
                        counts: bool|
         -> Result<()> {
            if counts {
                running = running.add(&amount)?;
            }
            steps.push(Step {
                kind,
                id,
                label,
                amount,
                running_total: running,
            });
            Ok(())
        };
        step(StepKind::Subtotal, None, "Subtotal".into(), subtotal, true)?;
        if let Some(shipping) = &shipping {
            step(
                StepKind::Shipping,
                None,
                shipping.label.clone(),
                shipping.amount,
                true,
            )?;
        }
        for discount in applied
            .iter()
            .filter(|discount| discount.stage == Stage::BeforeTax)
        {
            step(
                StepKind::Discount,
                Some(discount.id.clone()),
                discount.label.clone(),
                discount.amount.negate()?,
                true,
            )?;
        }
        for tax in &taxes {
            let kind = if inclusive {
                StepKind::IncludedTax
            } else {
                StepKind::Tax
            };
            step(
                kind,
                Some(tax.id.clone()),
                tax.name.clone(),
                tax.amount,
                !inclusive,
            )?;
        }
        for discount in applied
            .iter()
            .filter(|discount| discount.stage == Stage::AfterTax)
        {
            step(
                StepKind::Discount,
                Some(discount.id.clone()),
                discount.label.clone(),
                discount.amount.negate()?,
                true,
            )?;
        }
        for fee in &fees {
            step(
                StepKind::Fee,
                Some(fee.id.clone()),
                fee.label.clone(),
                fee.amount,
                true,
            )?;
        }
        if !rounding.is_zero() {
            step(StepKind::Rounding, None, "Rounding".into(), rounding, true)?;
        }
        step(StepKind::Total, None, "Total".into(), total, false)?;
        if running != total {
            return Err(MoneyError::State(format!(
                "the price breakdown does not reconcile: steps add up to {running}, total is {total}"
            )));
        }

        Ok(PriceBreakdown {
            currency,
            prices_include_tax: inclusive,
            lines: priced,
            subtotal,
            shipping,
            discount_total,
            discounts: applied,
            skipped,
            tax_total,
            taxes,
            fee_total,
            fees,
            rounding,
            total,
            steps,
        })
    }
}

/// Per-total tax rounding: each tax's exact amounts over every unit are summed and rounded once,
/// then spread back over the units by their bases.
fn per_total(
    units: &[(Money, Vec<Tax>)],
    inclusive: bool,
    mode: crate::Rounding,
) -> Result<Vec<tax::TaxResult>> {
    let Some(currency) = units.first().map(|(amount, _)| amount.currency()) else {
        return Ok(Vec::new());
    };
    let exact: Vec<(PreciseMoney, Vec<PreciseMoney>)> = units
        .iter()
        .map(|(amount, taxes)| tax::exact(amount, taxes, inclusive))
        .collect::<Result<_>>()?;
    // Every distinct tax (by id), in first-seen order.
    let mut ids: Vec<&Tax> = Vec::new();
    for (_, taxes) in units {
        for tax in taxes {
            if !ids.iter().any(|seen| seen.id == tax.id) {
                ids.push(tax);
            }
        }
    }
    // amounts[unit][tax position in the unit's list]
    let mut amounts: Vec<Vec<Money>> = units
        .iter()
        .map(|(_, taxes)| vec![Money::zero(currency); taxes.len()])
        .collect();
    for tax in ids {
        let mut sum = PreciseMoney::zero(currency);
        let mut holders: Vec<(usize, usize)> = Vec::new();
        let mut weights: Vec<Money> = Vec::new();
        for (unit, (_, taxes)) in units.iter().enumerate() {
            if let Some(position) = taxes.iter().position(|candidate| candidate.id == tax.id) {
                sum = sum.add(&exact[unit].1[position])?;
                holders.push((unit, position));
                weights.push(
                    exact[unit].1[position]
                        .round(crate::Rounding::HalfEven)?
                        .max(&Money::zero(currency))?,
                );
            }
        }
        let total = sum.round(mode)?;
        let shares = if weights.iter().all(Money::is_zero) {
            let bases: Vec<Money> = holders.iter().map(|(unit, _)| units[*unit].0).collect();
            if total.is_zero() {
                vec![Money::zero(currency); holders.len()]
            } else {
                total.allocate_by(&bases)?
            }
        } else {
            total.allocate_by(&weights)?
        };
        for ((unit, position), share) in holders.into_iter().zip(shares) {
            amounts[unit][position] = share;
        }
    }
    units
        .iter()
        .zip(amounts)
        .map(|((amount, taxes), shares)| {
            let total_tax = Money::sum(&shares, currency)?;
            let (net, gross) = if inclusive {
                (amount.sub(&total_tax)?, *amount)
            } else {
                (*amount, amount.add(&total_tax)?)
            };
            let mut lines = Vec::with_capacity(taxes.len());
            let mut before = Money::zero(currency);
            for (tax, share) in taxes.iter().zip(shares) {
                let base = if tax.compound { net.add(&before)? } else { net };
                before = before.add(&share)?;
                lines.push(tax::TaxLine {
                    tax: tax.clone(),
                    base,
                    amount: share,
                });
            }
            Ok(tax::TaxResult {
                net,
                taxes: lines,
                gross,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
