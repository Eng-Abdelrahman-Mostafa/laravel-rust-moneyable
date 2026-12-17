//! The result of pricing: every figure, how it was reached, and a stable JSON shape.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::discount::Stage;
use crate::fx::ExchangeRate;
use crate::{Currency, Money, Percent, Result, Rounding};

/// A discount's share of one line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LineDiscount {
    /// The discount's id.
    pub id: String,
    /// Before or after tax.
    pub stage: Stage,
    /// The amount taken off this line.
    pub amount: Money,
}

/// One tax on one line (or on shipping).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LineTax {
    /// The tax id.
    pub id: String,
    /// The tax name.
    pub name: String,
    /// The rate.
    pub rate: Percent,
    /// The amount the rate applied to.
    pub base: Money,
    /// The tax.
    pub amount: Money,
}

/// One priced line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PricedLine {
    /// The line id.
    pub id: String,
    /// The line's attributes; with the id they make the line key ([`PricedLine::key`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    /// The line name.
    pub name: String,
    /// Units.
    pub quantity: u64,
    /// The unit price charged (the sale price while a sale runs).
    pub unit_price: Money,
    /// The regular unit price when a sale lowered it.
    pub regular_unit_price: Option<Money>,
    /// `unit_price × quantity`.
    pub subtotal: Money,
    /// Each discount's share of the line.
    pub discounts: Vec<LineDiscount>,
    /// The sum of the line's discounts.
    pub discount_total: Money,
    /// The amount before tax, after before-tax discounts.
    pub net: Money,
    /// The line's taxes.
    pub taxes: Vec<LineTax>,
    /// The sum of the line's taxes.
    pub tax_total: Money,
    /// What the line costs, tax included, after every discount.
    pub total: Money,
}

impl PricedLine {
    /// The line key ([`crate::pricing::line_key`]).
    #[must_use]
    pub fn key(&self) -> String {
        super::line_key(&self.id, &self.attributes)
    }
}

/// Shipping, priced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PricedShipping {
    /// The label (the carrier or the rule).
    pub label: String,
    /// The charge before discounts.
    pub amount: Money,
    /// The discounts on it.
    pub discount_total: Money,
    /// The amount before tax, after before-tax discounts.
    pub net: Money,
    /// Its taxes.
    pub taxes: Vec<LineTax>,
    /// The sum of its taxes.
    pub tax_total: Money,
    /// What shipping costs, tax included, after every discount.
    pub total: Money,
}

/// A discount that was applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AppliedDiscount {
    /// The discount's id.
    pub id: String,
    /// Its label.
    pub label: String,
    /// The coupon code it came from.
    pub coupon: Option<String>,
    /// Before or after tax.
    pub stage: Stage,
    /// How much it took off in total (lines and shipping).
    pub amount: Money,
}

/// A discount that was offered but not applied, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SkippedDiscount {
    /// The discount's id.
    pub id: String,
    /// The coupon code it came from.
    pub coupon: Option<String>,
    /// `"exclusive"` (another choice saved more) or `"nothing_to_discount"`.
    pub reason: String,
}

/// One tax over the whole order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaxSummary {
    /// The tax id.
    pub id: String,
    /// The tax name.
    pub name: String,
    /// The rate.
    pub rate: Percent,
    /// The amount the rate applied to, over every line.
    pub base: Money,
    /// The tax, over every line.
    pub amount: Money,
}

/// A fee that was charged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AppliedFee {
    /// The fee id.
    pub id: String,
    /// Its label.
    pub label: String,
    /// The amount.
    pub amount: Money,
}

/// What a [`Step`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StepKind {
    /// The lines' subtotal.
    Subtotal,
    /// The shipping charge.
    Shipping,
    /// A discount (a negative amount).
    Discount,
    /// A tax added on top.
    Tax,
    /// A tax already inside the prices (shown, not added).
    IncludedTax,
    /// A fee.
    Fee,
    /// Cash rounding.
    Rounding,
    /// The total.
    Total,
}

/// One step of the explanation. Adding every step's `amount` (except included taxes and the
/// total) gives the total; `running_total` is the total so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Step {
    /// What it is.
    pub kind: StepKind,
    /// The id of the discount, tax or fee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The text to show.
    pub label: String,
    /// The amount (negative for discounts).
    pub amount: Money,
    /// The total after this step.
    pub running_total: Money,
}

/// A priced order: lines, discounts, taxes, shipping, fees, total, and the steps between them.
///
/// The figures always reconcile:
/// `total = subtotal + shipping − discount_total + tax_total (when prices exclude tax) + fee_total
/// + rounding`, and the lines (plus shipping and fees) add up to the total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PriceBreakdown {
    /// The currency of every figure.
    pub currency: Currency,
    /// Whether the prices included tax.
    pub prices_include_tax: bool,
    /// The lines.
    pub lines: Vec<PricedLine>,
    /// The lines' subtotal (sale prices × quantities), before discounts.
    pub subtotal: Money,
    /// Shipping, when there is any.
    pub shipping: Option<PricedShipping>,
    /// Every discount, lines and shipping, before and after tax.
    pub discount_total: Money,
    /// The applied discounts.
    pub discounts: Vec<AppliedDiscount>,
    /// The discounts offered but not applied.
    pub skipped: Vec<SkippedDiscount>,
    /// Every tax, lines and shipping (inside the prices when they include tax).
    pub tax_total: Money,
    /// Each tax over the order.
    pub taxes: Vec<TaxSummary>,
    /// Every fee.
    pub fee_total: Money,
    /// The fees.
    pub fees: Vec<AppliedFee>,
    /// The cash-rounding adjustment.
    pub rounding: Money,
    /// What to charge.
    pub total: Money,
    /// The explanation, in order.
    pub steps: Vec<Step>,
}

impl PriceBreakdown {
    /// The shipping charge before discounts, or zero.
    #[must_use]
    pub fn shipping_amount(&self) -> Money {
        self.shipping
            .as_ref()
            .map_or_else(|| Money::zero(self.currency), |shipping| shipping.amount)
    }

    /// Every figure converted at `rate` for display (show a USD cart in EGP). Each figure is
    /// converted on its own, so the converted lines may differ from the converted total by a
    /// minor unit; charge the original.
    ///
    /// # Errors
    ///
    /// [`crate::MoneyError::CurrencyMismatch`] when the rate isn't from this currency.
    pub fn converted(&self, rate: &ExchangeRate, mode: Rounding) -> Result<PriceBreakdown> {
        let convert = |money: &Money| rate.convert(money, mode);
        let taxes = |list: &[LineTax]| -> Result<Vec<LineTax>> {
            list.iter()
                .map(|tax| {
                    Ok(LineTax {
                        base: convert(&tax.base)?,
                        amount: convert(&tax.amount)?,
                        ..tax.clone()
                    })
                })
                .collect()
        };
        Ok(PriceBreakdown {
            currency: rate.to,
            prices_include_tax: self.prices_include_tax,
            lines: self
                .lines
                .iter()
                .map(|line| {
                    Ok(PricedLine {
                        unit_price: convert(&line.unit_price)?,
                        regular_unit_price: line
                            .regular_unit_price
                            .as_ref()
                            .map(convert)
                            .transpose()?,
                        subtotal: convert(&line.subtotal)?,
                        discounts: line
                            .discounts
                            .iter()
                            .map(|discount| {
                                Ok(LineDiscount {
                                    amount: convert(&discount.amount)?,
                                    ..discount.clone()
                                })
                            })
                            .collect::<Result<_>>()?,
                        discount_total: convert(&line.discount_total)?,
                        net: convert(&line.net)?,
                        taxes: taxes(&line.taxes)?,
                        tax_total: convert(&line.tax_total)?,
                        total: convert(&line.total)?,
                        ..line.clone()
                    })
                })
                .collect::<Result<_>>()?,
            subtotal: convert(&self.subtotal)?,
            shipping: self
                .shipping
                .as_ref()
                .map(|shipping| {
                    Ok::<_, crate::MoneyError>(PricedShipping {
                        label: shipping.label.clone(),
                        amount: convert(&shipping.amount)?,
                        discount_total: convert(&shipping.discount_total)?,
                        net: convert(&shipping.net)?,
                        taxes: taxes(&shipping.taxes)?,
                        tax_total: convert(&shipping.tax_total)?,
                        total: convert(&shipping.total)?,
                    })
                })
                .transpose()?,
            discount_total: convert(&self.discount_total)?,
            discounts: self
                .discounts
                .iter()
                .map(|discount| {
                    Ok(AppliedDiscount {
                        amount: convert(&discount.amount)?,
                        ..discount.clone()
                    })
                })
                .collect::<Result<_>>()?,
            skipped: self.skipped.clone(),
            tax_total: convert(&self.tax_total)?,
            taxes: self
                .taxes
                .iter()
                .map(|tax| {
                    Ok(TaxSummary {
                        base: convert(&tax.base)?,
                        amount: convert(&tax.amount)?,
                        ..tax.clone()
                    })
                })
                .collect::<Result<_>>()?,
            fee_total: convert(&self.fee_total)?,
            fees: self
                .fees
                .iter()
                .map(|fee| {
                    Ok(AppliedFee {
                        amount: convert(&fee.amount)?,
                        ..fee.clone()
                    })
                })
                .collect::<Result<_>>()?,
            rounding: convert(&self.rounding)?,
            total: convert(&self.total)?,
            steps: self
                .steps
                .iter()
                .map(|step| {
                    Ok(Step {
                        amount: convert(&step.amount)?,
                        running_total: convert(&step.running_total)?,
                        ..step.clone()
                    })
                })
                .collect::<Result<_>>()?,
        })
    }
}
