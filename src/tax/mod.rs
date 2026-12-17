//! Taxes: rates, rules by region and category, inclusive and exclusive computation, stacking and
//! compounding, and presets.
//!
//! ```
//! use money::{Money, Rounding};
//! use money::tax::{self, Tax};
//!
//! let vat = Tax::new("vat", "VAT", "14")?;
//!
//! // 100 EGP before tax: 14 EGP of VAT, 114 EGP to pay.
//! let exclusive = tax::compute(&Money::of("100", "EGP")?, &[vat.clone()], false, Rounding::HalfUp)?;
//! assert_eq!(exclusive.gross.to_string(), "114.00 EGP");
//!
//! // 114 EGP including tax: 100 net, 14 VAT.
//! let inclusive = tax::compute(&Money::of("114", "EGP")?, &[vat], true, Rounding::HalfUp)?;
//! assert_eq!(inclusive.net.to_string(), "100.00 EGP");
//! assert_eq!(inclusive.total_tax()?.to_string(), "14.00 EGP");
//! # Ok::<_, money::MoneyError>(())
//! ```

pub mod presets;

use laravel::time::civil::Date;
use num_bigint::BigInt;
use num_traits::{One as _, Zero as _};
use serde::{Deserialize, Serialize};

use crate::precise::PreciseMoney;
use crate::{Money, Percent, Result, Rounding};

/// One tax rate.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Tax {
    /// A stable id (`"vat"`), used to group amounts per tax.
    pub id: String,
    /// The name shown on receipts (`"VAT 14%"`, `"ضريبة القيمة المضافة"`).
    pub name: String,
    /// The rate.
    pub rate: Percent,
    /// Whether the tax is charged on the amount *plus the taxes before it* (compound) instead of
    /// on the amount alone (additive, the default).
    #[serde(default)]
    pub compound: bool,
}

impl Tax {
    /// An additive tax.
    ///
    /// # Errors
    ///
    /// [`crate::MoneyError::Parse`] for a rate that isn't a number,
    /// [`crate::MoneyError::Invalid`] for a negative one.
    pub fn new(id: impl Into<String>, name: impl Into<String>, rate: &str) -> Result<Tax> {
        Tax::with_rate(id, name, Percent::new(rate)?)
    }

    /// An additive tax from a [`Percent`].
    ///
    /// # Errors
    ///
    /// [`crate::MoneyError::Invalid`] for a negative rate.
    pub fn with_rate(id: impl Into<String>, name: impl Into<String>, rate: Percent) -> Result<Tax> {
        if rate.is_negative() {
            return Err(crate::MoneyError::invalid("a tax rate cannot be negative"));
        }
        Ok(Tax {
            id: id.into(),
            name: name.into(),
            rate,
            compound: false,
        })
    }

    /// Make the tax compound.
    #[must_use]
    pub fn compound(mut self) -> Self {
        self.compound = true;
        self
    }
}

/// When a tax applies: regions, categories, exclusions and dates. Empty lists match everything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaxRule {
    /// The tax.
    pub tax: Tax,
    /// Regions it applies in (`"EG"`, `"EG-C"`); empty for all.
    #[serde(default)]
    pub regions: Vec<String>,
    /// Categories it applies to (`"books"`, `"courses"`); empty for all.
    #[serde(default)]
    pub categories: Vec<String>,
    /// Categories exempt from it.
    #[serde(default)]
    pub exempt_categories: Vec<String>,
    /// The first day it applies.
    #[serde(default)]
    pub starts_on: Option<Date>,
    /// The last day it applies.
    #[serde(default)]
    pub ends_on: Option<Date>,
}

impl TaxRule {
    /// A rule that applies the tax everywhere, to everything, always.
    #[must_use]
    pub fn new(tax: Tax) -> TaxRule {
        TaxRule {
            tax,
            regions: Vec::new(),
            categories: Vec::new(),
            exempt_categories: Vec::new(),
            starts_on: None,
            ends_on: None,
        }
    }

    /// Limit to regions.
    #[must_use]
    pub fn regions<I: IntoIterator<Item = S>, S: Into<String>>(mut self, regions: I) -> Self {
        self.regions = regions.into_iter().map(Into::into).collect();
        self
    }

    /// Limit to categories.
    #[must_use]
    pub fn categories<I: IntoIterator<Item = S>, S: Into<String>>(mut self, categories: I) -> Self {
        self.categories = categories.into_iter().map(Into::into).collect();
        self
    }

    /// Exempt categories.
    #[must_use]
    pub fn exempt<I: IntoIterator<Item = S>, S: Into<String>>(mut self, categories: I) -> Self {
        self.exempt_categories = categories.into_iter().map(Into::into).collect();
        self
    }

    /// Apply from `starts_on` to `ends_on`, both inclusive; `None` leaves that side open.
    #[must_use]
    pub fn between(mut self, starts_on: Option<Date>, ends_on: Option<Date>) -> Self {
        self.starts_on = starts_on;
        self.ends_on = ends_on;
        self
    }

    /// Whether the rule applies to a line.
    #[must_use]
    pub fn applies(&self, query: &TaxQuery<'_>) -> bool {
        let matches = |list: &[String], value: Option<&str>| {
            list.is_empty()
                || value
                    .is_some_and(|value| list.iter().any(|item| item.eq_ignore_ascii_case(value)))
        };
        let exempt = query.category.is_some_and(|category| {
            self.exempt_categories
                .iter()
                .any(|item| item.eq_ignore_ascii_case(category))
        });
        let in_window = query.on.is_none_or(|day| {
            self.starts_on.is_none_or(|start| day >= start)
                && self.ends_on.is_none_or(|end| day <= end)
        });
        matches(&self.regions, query.region)
            && matches(&self.categories, query.category)
            && !exempt
            && in_window
    }
}

/// What a line is, for choosing its taxes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaxQuery<'a> {
    /// The region (`"EG"`).
    pub region: Option<&'a str>,
    /// The line's tax category.
    pub category: Option<&'a str>,
    /// The day of the sale, for dated rules.
    pub on: Option<Date>,
}

/// An ordered set of rules; the order is the order taxes are applied in (it matters for compound
/// taxes).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TaxRules {
    rules: Vec<TaxRule>,
}

impl TaxRules {
    /// No taxes.
    #[must_use]
    pub fn new() -> TaxRules {
        TaxRules::default()
    }

    /// Add a rule.
    #[must_use]
    pub fn with(mut self, rule: TaxRule) -> Self {
        self.rules.push(rule);
        self
    }

    /// Add a rule.
    pub fn push(&mut self, rule: TaxRule) {
        self.rules.push(rule);
    }

    /// The rules.
    #[must_use]
    pub fn rules(&self) -> &[TaxRule] {
        &self.rules
    }

    /// The taxes for a line, in order, without duplicates (by id).
    #[must_use]
    pub fn taxes_for(&self, query: &TaxQuery<'_>) -> Vec<Tax> {
        let mut taxes: Vec<Tax> = Vec::new();
        for rule in &self.rules {
            if rule.applies(query) && !taxes.iter().any(|tax| tax.id == rule.tax.id) {
                taxes.push(rule.tax.clone());
            }
        }
        taxes
    }
}

/// Round line taxes one by one, or round each tax's total once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TaxRounding {
    /// Round each line's tax; the total is the sum of line taxes (receipts, POS).
    #[default]
    PerLine,
    /// Compute every line's tax exactly, round each tax's total once, and allocate it back over
    /// the lines (invoices that state the tax on the total).
    PerTotal,
}

/// Whether to charge tax at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "when")]
#[non_exhaustive]
pub enum TaxCharge {
    /// Always.
    #[default]
    Always,
    /// Only when the seller is registered for tax (has a tax number).
    WhenRegistered {
        /// Whether it is.
        registered: bool,
    },
    /// Never.
    Never,
}

/// How a sale is taxed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaxPolicy {
    /// Prices already include tax (tax is extracted, not added).
    pub prices_include_tax: bool,
    /// Per line or per total.
    pub rounding: TaxRounding,
    /// The rounding mode.
    pub mode: Rounding,
    /// Whether to charge.
    pub charge: TaxCharge,
    /// The customer is exempt (no tax on anything; inclusive prices then keep their amount and
    /// carry no tax).
    pub exempt: bool,
}

impl Default for TaxPolicy {
    fn default() -> Self {
        TaxPolicy {
            prices_include_tax: false,
            rounding: TaxRounding::PerLine,
            mode: Rounding::HalfUp,
            charge: TaxCharge::Always,
            exempt: false,
        }
    }
}

impl TaxPolicy {
    /// Prices exclude tax, per-line half-up rounding.
    #[must_use]
    pub fn exclusive() -> TaxPolicy {
        TaxPolicy::default()
    }

    /// Prices include tax, per-line half-up rounding.
    #[must_use]
    pub fn inclusive() -> TaxPolicy {
        TaxPolicy {
            prices_include_tax: true,
            ..TaxPolicy::default()
        }
    }

    /// Set the rounding strategy.
    #[must_use]
    pub fn rounding(mut self, rounding: TaxRounding) -> Self {
        self.rounding = rounding;
        self
    }

    /// Set the rounding mode.
    #[must_use]
    pub fn mode(mut self, mode: Rounding) -> Self {
        self.mode = mode;
        self
    }

    /// Set when to charge.
    #[must_use]
    pub fn charge(mut self, charge: TaxCharge) -> Self {
        self.charge = charge;
        self
    }

    /// Mark the customer exempt.
    #[must_use]
    pub fn exempt(mut self, exempt: bool) -> Self {
        self.exempt = exempt;
        self
    }

    /// Whether any tax is charged under this policy.
    #[must_use]
    pub fn charges(&self) -> bool {
        !self.exempt
            && match self.charge {
                TaxCharge::Always => true,
                TaxCharge::WhenRegistered { registered } => registered,
                TaxCharge::Never => false,
            }
    }
}

/// One tax on one amount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaxLine {
    /// The tax.
    pub tax: Tax,
    /// The amount the rate was applied to (the net, or the net plus earlier taxes for a compound
    /// tax).
    pub base: Money,
    /// The tax amount.
    pub amount: Money,
}

/// The result of taxing one amount: `net + Σ taxes == gross`, always.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaxResult {
    /// The amount before tax.
    pub net: Money,
    /// Each tax.
    pub taxes: Vec<TaxLine>,
    /// The amount including tax.
    pub gross: Money,
}

impl TaxResult {
    /// The sum of the taxes.
    ///
    /// # Errors
    ///
    /// [`crate::MoneyError::Overflow`].
    pub fn total_tax(&self) -> Result<Money> {
        Money::sum(
            self.taxes.iter().map(|line| &line.amount),
            self.net.currency(),
        )
    }
}

/// Each tax's coefficient on the net: `tax_i = net × c_i`. An additive tax's coefficient is its
/// rate; a compound tax's is its rate times one plus the coefficients before it.
pub(crate) fn coefficients(taxes: &[Tax]) -> Vec<(BigInt, BigInt)> {
    let mut out: Vec<(BigInt, BigInt)> = Vec::with_capacity(taxes.len());
    // Σ c_k so far, as a fraction.
    let mut sum = (BigInt::zero(), BigInt::one());
    for tax in taxes {
        let (rate_num, rate_den) = tax.rate.ratio();
        let rate_den = rate_den * 100;
        let coefficient = if tax.compound {
            // r × (1 + Σc) = r × (den + num) / den
            (&rate_num * (&sum.1 + &sum.0), &rate_den * &sum.1)
        } else {
            (rate_num, rate_den)
        };
        sum = (
            &sum.0 * &coefficient.1 + &coefficient.0 * &sum.1,
            &sum.1 * &coefficient.1,
        );
        out.push(coefficient);
    }
    out
}

/// The combined factor `1 + Σc` as a fraction.
fn factor(coefficients: &[(BigInt, BigInt)]) -> (BigInt, BigInt) {
    coefficients.iter().fold(
        (BigInt::one(), BigInt::one()),
        |(num, den), (c_num, c_den)| (&num * c_den + c_num * &den, den * c_den),
    )
}

/// The exact (unrounded) net and taxes of an amount.
pub(crate) fn exact(
    amount: &Money,
    taxes: &[Tax],
    inclusive: bool,
) -> Result<(PreciseMoney, Vec<PreciseMoney>)> {
    let coefficients = coefficients(taxes);
    let base = PreciseMoney::from(*amount);
    let net = if inclusive {
        let (num, den) = factor(&coefficients);
        base.scaled(&den, &num)?
    } else {
        base
    };
    let amounts = coefficients
        .iter()
        .map(|(num, den)| net.scaled(num, den))
        .collect::<Result<Vec<_>>>()?;
    Ok((net, amounts))
}

/// Tax an amount.
///
/// - Exclusive (`inclusive == false`): `amount` is the net; each tax is rounded once; the gross is
///   the net plus the taxes.
/// - Inclusive: `amount` is the gross; the net is `gross ÷ (1 + Σc)` rounded once, each tax is
///   computed on that net, and the **last tax absorbs the rounding difference** so the net and the
///   taxes add up to the gross exactly. Stacked inclusive taxes are extracted from their combined
///   factor, never each from the same gross.
///
/// # Errors
///
/// [`crate::MoneyError::Overflow`], [`crate::MoneyError::Inexact`] with
/// [`Rounding::Unnecessary`].
pub fn compute(
    amount: &Money,
    taxes: &[Tax],
    inclusive: bool,
    mode: Rounding,
) -> Result<TaxResult> {
    let currency = amount.currency();
    let (exact_net, exact_taxes) = exact(amount, taxes, inclusive)?;
    let mut net = exact_net.round(mode)?;
    let mut amounts = exact_taxes
        .iter()
        .map(|tax| tax.round(mode))
        .collect::<Result<Vec<_>>>()?;
    let gross = if inclusive {
        if let Some(last) = amounts.len().checked_sub(1) {
            let others = Money::sum(&amounts[..last], currency)?;
            let remainder = amount.sub(&net)?.sub(&others)?;
            if remainder.is_negative() {
                amounts[last] = Money::zero(currency);
                net = amount.sub(&others)?;
            } else {
                amounts[last] = remainder;
            }
        }
        *amount
    } else {
        net.add(&Money::sum(&amounts, currency)?)?
    };
    let mut lines = Vec::with_capacity(taxes.len());
    let mut before = Money::zero(currency);
    for (tax, amount) in taxes.iter().zip(amounts) {
        let base = if tax.compound { net.add(&before)? } else { net };
        before = before.add(&amount)?;
        lines.push(TaxLine {
            tax: tax.clone(),
            base,
            amount,
        });
    }
    Ok(TaxResult {
        net,
        taxes: lines,
        gross,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Currency;

    fn egp(text: &str) -> Money {
        Money::of(text, "EGP").unwrap()
    }

    fn vat() -> Tax {
        Tax::new("vat", "VAT", "14").unwrap()
    }

    #[test]
    fn exclusive_and_inclusive_match_the_pos_formulas() {
        // POS: inclusive tax = v·r/(100+r), exclusive = v·r/100, half up.
        let exclusive = compute(&egp("99.99"), &[vat()], false, Rounding::HalfUp).unwrap();
        assert_eq!(exclusive.total_tax().unwrap(), egp("14.00"));
        assert_eq!(exclusive.gross, egp("113.99"));
        let inclusive = compute(&egp("99.99"), &[vat()], true, Rounding::HalfUp).unwrap();
        // 99.99 × 14 / 114 = 12.2795 → 12.28; net 87.71
        assert_eq!(inclusive.total_tax().unwrap(), egp("12.28"));
        assert_eq!(inclusive.net, egp("87.71"));
        assert_eq!(inclusive.gross, egp("99.99"));
    }

    #[test]
    fn stacked_inclusive_taxes_extract_from_the_combined_rate() {
        // Taking 10% and 5% each from the same 115 gross would over-extract the tax.
        let a = Tax::new("a", "A", "10").unwrap();
        let b = Tax::new("b", "B", "5").unwrap();
        let result = compute(&egp("115"), &[a, b], true, Rounding::HalfUp).unwrap();
        assert_eq!(result.net, egp("100"));
        assert_eq!(result.taxes[0].amount, egp("10"));
        assert_eq!(result.taxes[1].amount, egp("5"));
    }

    #[test]
    fn compound_taxes_apply_to_earlier_taxes() {
        let gst = Tax::new("gst", "GST", "5").unwrap();
        let qst = Tax::new("qst", "QST", "10").unwrap().compound();
        let result = compute(
            &egp("100"),
            &[gst.clone(), qst.clone()],
            false,
            Rounding::HalfUp,
        )
        .unwrap();
        assert_eq!(result.taxes[0].amount, egp("5"));
        assert_eq!(result.taxes[1].base, egp("105"));
        assert_eq!(result.taxes[1].amount, egp("10.50"));
        assert_eq!(result.gross, egp("115.50"));
        let back = compute(&egp("115.50"), &[gst, qst], true, Rounding::HalfUp).unwrap();
        assert_eq!(back.net, egp("100"));
        assert_eq!(back.total_tax().unwrap(), egp("15.50"));
    }

    #[test]
    fn inclusive_always_adds_up() {
        let taxes = [
            Tax::new("a", "A", "14").unwrap(),
            Tax::new("b", "B", "1.5").unwrap(),
            Tax::new("c", "C", "0.75").unwrap().compound(),
        ];
        for minor in [1, 2, 3, 7, 99, 101, 1_234, 99_999, 1_000_003] {
            let gross = Money::from_minor(minor, Currency::EGP);
            for mode in [
                Rounding::HalfUp,
                Rounding::HalfEven,
                Rounding::Down,
                Rounding::Up,
            ] {
                let result = compute(&gross, &taxes, true, mode).unwrap();
                let sum = result.net.add(&result.total_tax().unwrap()).unwrap();
                assert_eq!(sum, gross, "{gross} {mode}");
                assert!(result.taxes.iter().all(|line| !line.amount.is_negative()));
            }
        }
    }

    #[test]
    fn three_digit_currencies_keep_their_fils() {
        let kwd = Money::of("1.005", "KWD").unwrap();
        let result = compute(
            &kwd,
            &[Tax::new("vat", "VAT", "5").unwrap()],
            false,
            Rounding::HalfUp,
        )
        .unwrap();
        assert_eq!(result.total_tax().unwrap().minor(), 50); // 0.05025 → 0.050
    }

    #[test]
    fn rules_by_region_category_and_date() {
        let day = |text: &str| text.parse::<Date>().unwrap();
        let rules = TaxRules::new()
            .with(TaxRule::new(vat()).regions(["EG"]).exempt(["books"]))
            .with(
                TaxRule::new(Tax::new("stamp", "Stamp", "1").unwrap())
                    .categories(["courses"])
                    .between(Some(day("2026-01-01")), Some(day("2026-12-31"))),
            );
        let query = |region, category, on| TaxQuery {
            region,
            category,
            on,
        };
        assert_eq!(
            rules
                .taxes_for(&query(Some("eg"), Some("courses"), Some(day("2026-06-01"))))
                .len(),
            2
        );
        assert_eq!(
            rules
                .taxes_for(&query(Some("EG"), Some("courses"), Some(day("2027-01-01"))))
                .len(),
            1
        );
        assert!(
            rules
                .taxes_for(&query(Some("EG"), Some("books"), None))
                .is_empty()
        );
        assert!(rules.taxes_for(&query(Some("SA"), None, None)).is_empty());
        let json = serde_json::to_string(&rules).unwrap();
        assert_eq!(serde_json::from_str::<TaxRules>(&json).unwrap(), rules);
    }

    #[test]
    fn policies() {
        assert!(TaxPolicy::default().charges());
        assert!(!TaxPolicy::default().exempt(true).charges());
        assert!(
            !TaxPolicy::default()
                .charge(TaxCharge::WhenRegistered { registered: false })
                .charges()
        );
        assert!(
            TaxPolicy::default()
                .charge(TaxCharge::WhenRegistered { registered: true })
                .charges()
        );
        assert!(!TaxPolicy::default().charge(TaxCharge::Never).charges());
        assert!(Tax::new("x", "X", "-1").is_err());
    }
}
