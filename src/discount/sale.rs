//! Sale prices.

use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{Money, MoneyError, Percent, Result, Rounding};

/// How a sale is stated. Saying which one removes the "is 80 the discount or the new price?"
/// ambiguity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[non_exhaustive]
pub enum SaleKind {
    /// This much off the price.
    AmountOff {
        /// The amount.
        amount: Money,
    },
    /// The price becomes this.
    PriceAfter {
        /// The sale price.
        price: Money,
    },
    /// This percentage off the price.
    PercentOff {
        /// The rate.
        percent: Percent,
    },
}

/// A sale on a price, optionally inside a window.
///
/// ```
/// use money::{Money, Rounding};
/// use money::discount::SalePrice;
///
/// let price = Money::of("500", "EGP")?;
/// let sale = SalePrice::price_after(Money::of("399", "EGP")?);
/// assert_eq!(sale.apply(&price, None, Rounding::HalfUp)?, Some(Money::of("399", "EGP")?));
/// # Ok::<_, money::MoneyError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SalePrice {
    /// How it is stated.
    pub kind: SaleKind,
    /// From.
    #[serde(default)]
    pub starts_at: Option<Timestamp>,
    /// Until (exclusive).
    #[serde(default)]
    pub ends_at: Option<Timestamp>,
}

impl SalePrice {
    /// An amount off.
    #[must_use]
    pub fn amount_off(amount: Money) -> SalePrice {
        SalePrice::new(SaleKind::AmountOff { amount })
    }

    /// A new price.
    #[must_use]
    pub fn price_after(price: Money) -> SalePrice {
        SalePrice::new(SaleKind::PriceAfter { price })
    }

    /// A percentage off.
    #[must_use]
    pub fn percent_off(percent: Percent) -> SalePrice {
        SalePrice::new(SaleKind::PercentOff { percent })
    }

    fn new(kind: SaleKind) -> SalePrice {
        SalePrice {
            kind,
            starts_at: None,
            ends_at: None,
        }
    }

    /// Set the window.
    #[must_use]
    pub fn between(mut self, starts_at: Option<Timestamp>, ends_at: Option<Timestamp>) -> Self {
        self.starts_at = starts_at;
        self.ends_at = ends_at;
        self
    }

    /// Whether the sale runs at `at` (`None` for the system clock).
    #[must_use]
    pub fn is_active(&self, at: Option<Timestamp>) -> bool {
        let at = at.unwrap_or_else(Timestamp::now);
        self.starts_at.is_none_or(|start| at >= start) && self.ends_at.is_none_or(|end| at < end)
    }

    /// The sale price of `price`, or `None` when the sale isn't running or doesn't lower it. The
    /// result is never above the price nor below zero.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] for a sale in another currency, [`MoneyError::Invalid`]
    /// for a negative amount or rate.
    pub fn apply(
        &self,
        price: &Money,
        at: Option<Timestamp>,
        mode: Rounding,
    ) -> Result<Option<Money>> {
        let check = |money: &Money| -> Result<()> {
            if money.currency() != price.currency() {
                return Err(MoneyError::mismatch(price.currency(), money.currency()));
            }
            if money.is_negative() {
                return Err(MoneyError::invalid("a sale amount cannot be negative"));
            }
            Ok(())
        };
        let after = match &self.kind {
            SaleKind::AmountOff { amount } => {
                check(amount)?;
                price.saturating_sub_to_zero(amount)?
            }
            SaleKind::PriceAfter { price: after } => {
                check(after)?;
                *after
            }
            SaleKind::PercentOff { percent } => {
                if percent.is_negative() {
                    return Err(MoneyError::invalid("a sale rate cannot be negative"));
                }
                price.saturating_sub_to_zero(&price.percentage(percent, mode)?)?
            }
        };
        if !self.is_active(at) || after.minor() >= price.minor() {
            return Ok(None);
        }
        Ok(Some(after))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn egp(text: &str) -> Money {
        Money::of(text, "EGP").unwrap()
    }

    #[test]
    fn sale_kinds_are_explicit_and_clamped() {
        let price = egp("100");
        let mode = Rounding::HalfUp;
        assert_eq!(
            SalePrice::amount_off(egp("80"))
                .apply(&price, None, mode)
                .unwrap(),
            Some(egp("20"))
        );
        assert_eq!(
            SalePrice::price_after(egp("80"))
                .apply(&price, None, mode)
                .unwrap(),
            Some(egp("80"))
        );
        assert_eq!(
            SalePrice::amount_off(egp("150"))
                .apply(&price, None, mode)
                .unwrap(),
            Some(egp("0"))
        );
        assert_eq!(
            SalePrice::price_after(egp("120"))
                .apply(&price, None, mode)
                .unwrap(),
            None
        );
        assert_eq!(
            SalePrice::percent_off(Percent::from_int(15))
                .apply(&price, None, mode)
                .unwrap(),
            Some(egp("85"))
        );
        assert!(
            SalePrice::amount_off(Money::of("1", "USD").unwrap())
                .apply(&price, None, mode)
                .is_err()
        );
        assert!(
            SalePrice::amount_off(egp("-1"))
                .apply(&price, None, mode)
                .is_err()
        );
        let windowed = SalePrice::price_after(egp("50")).between(
            Some("2026-12-01T00:00:00Z".parse().unwrap()),
            Some("2026-12-31T00:00:00Z".parse().unwrap()),
        );
        assert_eq!(
            windowed
                .apply(&price, Some("2026-12-17T00:00:00Z".parse().unwrap()), mode)
                .unwrap(),
            Some(egp("50"))
        );
        assert_eq!(
            windowed
                .apply(&price, Some("2026-12-31T00:00:00Z".parse().unwrap()), mode)
                .unwrap(),
            None
        );
        let json = serde_json::to_value(&windowed).unwrap();
        assert_eq!(json["kind"]["type"], "price_after");
        assert_eq!(serde_json::from_value::<SalePrice>(json).unwrap(), windowed);
    }
}
