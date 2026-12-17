//! Fees: gateway and service charges, gross-up, and minimum charges.
//!
//! ```
//! use money::{Money, Percent, Rounding};
//! use money::fee::Fee;
//!
//! // 2.5 % + 2 EGP, at least 5 EGP, at most 100 EGP.
//! let fee = Fee::range(Percent::new("2.5")?)
//!     .fixed(Money::of("2", "EGP")?)
//!     .min(Money::of("5", "EGP")?)
//!     .max(Money::of("100", "EGP")?);
//! assert_eq!(fee.of(&Money::of("1000", "EGP")?, Rounding::HalfUp)?.to_string(), "27.00 EGP");
//!
//! // Charge enough that 1000 EGP is left after the fee.
//! let gross = fee.gross_up(&Money::of("1000", "EGP")?, Rounding::HalfUp)?;
//! assert_eq!(gross.to_string(), "1027.70 EGP");
//! # Ok::<_, money::MoneyError>(())
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Currency, Money, MoneyError, Percent, Result, Rounding};

/// A fee on an amount.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[non_exhaustive]
pub enum Fee {
    /// The same amount whatever is charged.
    Fixed {
        /// The fee.
        amount: Money,
    },
    /// A percentage of the amount.
    Percentage {
        /// The rate.
        percent: Percent,
    },
    /// A percentage plus a fixed part, kept within a minimum and a maximum (the maximum wins when
    /// they conflict).
    Range {
        /// The rate.
        percent: Percent,
        /// A fixed part added to the percentage.
        #[serde(default)]
        fixed: Option<Money>,
        /// The smallest fee.
        #[serde(default)]
        min: Option<Money>,
        /// The largest fee.
        #[serde(default)]
        max: Option<Money>,
    },
}

impl Fee {
    /// A fixed fee.
    #[must_use]
    pub fn fixed_amount(amount: Money) -> Fee {
        Fee::Fixed { amount }
    }

    /// A percentage fee.
    #[must_use]
    pub fn percentage(percent: Percent) -> Fee {
        Fee::Percentage { percent }
    }

    /// A percentage fee to which [`Fee::fixed`], [`Fee::min`] and [`Fee::max`] can be added.
    #[must_use]
    pub fn range(percent: Percent) -> Fee {
        Fee::Range {
            percent,
            fixed: None,
            min: None,
            max: None,
        }
    }

    fn into_range(self) -> (Percent, Option<Money>, Option<Money>, Option<Money>) {
        match self {
            Fee::Fixed { amount } => (Percent::zero(), Some(amount), None, None),
            Fee::Percentage { percent } => (percent, None, None, None),
            Fee::Range {
                percent,
                fixed,
                min,
                max,
            } => (percent, fixed, min, max),
        }
    }

    /// Add a fixed part.
    #[must_use]
    pub fn fixed(self, amount: Money) -> Fee {
        let (percent, _, min, max) = self.into_range();
        Fee::Range {
            percent,
            fixed: Some(amount),
            min,
            max,
        }
    }

    /// Set a minimum.
    #[must_use]
    pub fn min(self, amount: Money) -> Fee {
        let (percent, fixed, _, max) = self.into_range();
        Fee::Range {
            percent,
            fixed,
            min: Some(amount),
            max,
        }
    }

    /// Set a maximum.
    #[must_use]
    pub fn max(self, amount: Money) -> Fee {
        let (percent, fixed, min, _) = self.into_range();
        Fee::Range {
            percent,
            fixed,
            min,
            max: Some(amount),
        }
    }

    fn check(currency: Currency, money: Option<&Money>) -> Result<()> {
        match money {
            Some(money) if money.currency() != currency => {
                Err(MoneyError::mismatch(currency, money.currency()))
            }
            _ => Ok(()),
        }
    }

    /// The fee on `amount`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] when a fixed part, minimum or maximum is in another
    /// currency (never skipped silently), [`MoneyError::Invalid`] for a negative amount,
    /// [`MoneyError::Overflow`].
    pub fn of(&self, amount: &Money, mode: Rounding) -> Result<Money> {
        if amount.is_negative() {
            return Err(MoneyError::invalid(
                "a fee is computed on a non-negative amount",
            ));
        }
        let currency = amount.currency();
        match self {
            Fee::Fixed { amount: fee } => {
                Fee::check(currency, Some(fee))?;
                Ok(*fee)
            }
            Fee::Percentage { percent } => amount.percentage(percent, mode),
            Fee::Range {
                percent,
                fixed,
                min,
                max,
            } => {
                for part in [fixed, min, max] {
                    Fee::check(currency, part.as_ref())?;
                }
                let mut fee = amount.percentage(percent, mode)?;
                if let Some(fixed) = fixed {
                    fee = fee.add(fixed)?;
                }
                if let Some(min) = min {
                    fee = fee.max(min)?;
                }
                if let Some(max) = max {
                    fee = fee.min(max)?;
                }
                Ok(fee)
            }
        }
    }

    /// The smallest amount to charge so that what is left after the fee is at least `net`
    /// (pass the fee on to the payer).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] when no amount works (a rate of 100 % or more without a maximum),
    /// and the errors of [`Fee::of`].
    pub fn gross_up(&self, net: &Money, mode: Rounding) -> Result<Money> {
        let currency = net.currency();
        let left = |minor: i64| -> Result<i64> {
            let gross = Money::from_minor(minor, currency);
            Ok(gross.minor() - self.of(&gross, mode)?.minor())
        };
        let target = net.minor();
        let mut low = target.max(0);
        if left(low)? >= target {
            return Ok(Money::from_minor(low, currency));
        }
        let mut high = low.max(1);
        loop {
            if left(high)? >= target {
                break;
            }
            low = high;
            high = high
                .checked_mul(2)
                .filter(|high| *high < i64::MAX / 4)
                .ok_or_else(|| MoneyError::invalid("no amount leaves that much after the fee"))?;
        }
        // left(low) < target <= left(high); left is non-decreasing.
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            if left(middle)? >= target {
                high = middle;
            } else {
                low = middle;
            }
        }
        Ok(Money::from_minor(high, currency))
    }

    /// The largest amount whose amount plus fee fits in `budget`, or `None` when even zero
    /// doesn't (a fixed fee larger than the budget).
    ///
    /// # Errors
    ///
    /// The errors of [`Fee::of`].
    pub fn max_within(&self, budget: &Money, mode: Rounding) -> Result<Option<Money>> {
        let currency = budget.currency();
        let cost = |minor: i64| -> Result<i64> {
            let amount = Money::from_minor(minor, currency);
            amount
                .minor()
                .checked_add(self.of(&amount, mode)?.minor())
                .ok_or(MoneyError::Overflow)
        };
        let limit = budget.minor();
        if limit < 0 || cost(0)? > limit {
            return Ok(None);
        }
        // cost(low) <= limit; find the largest such low in [0, limit].
        let (mut low, mut high) = (0_i64, limit);
        while low < high {
            let middle = low + (high - low + 1) / 2;
            if cost(middle)? <= limit {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        Ok(Some(Money::from_minor(low, currency)))
    }
}

/// The smallest amount that may be charged, per currency (a gateway's minimum, or a policy), in
/// place of a hard-coded number.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MinimumCharge {
    minimums: BTreeMap<Currency, Money>,
}

impl MinimumCharge {
    /// No minimums.
    #[must_use]
    pub fn new() -> MinimumCharge {
        MinimumCharge::default()
    }

    /// Set the minimum of the amount's currency.
    #[must_use]
    pub fn with(mut self, minimum: Money) -> Self {
        self.minimums.insert(minimum.currency(), minimum);
        self
    }

    /// The minimum of a currency.
    #[must_use]
    pub fn get(&self, currency: Currency) -> Option<Money> {
        self.minimums.get(&currency).copied()
    }

    /// Whether `amount` may be charged (no minimum for its currency means any positive amount).
    #[must_use]
    pub fn allows(&self, amount: &Money) -> bool {
        amount.is_positive()
            && self
                .get(amount.currency())
                .is_none_or(|minimum| amount.minor() >= minimum.minor())
    }

    /// [`MinimumCharge::allows`] as an error.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] naming the minimum.
    pub fn check(&self, amount: &Money) -> Result<()> {
        if self.allows(amount) {
            return Ok(());
        }
        Err(match self.get(amount.currency()) {
            Some(minimum) => MoneyError::invalid(format!(
                "the amount {amount} is below the minimum charge of {minimum}"
            )),
            None => MoneyError::invalid(format!("the amount {amount} is not chargeable")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn egp(text: &str) -> Money {
        Money::of(text, "EGP").unwrap()
    }

    #[test]
    fn kinds() {
        let mode = Rounding::HalfUp;
        assert_eq!(
            Fee::fixed_amount(egp("3")).of(&egp("100"), mode).unwrap(),
            egp("3")
        );
        assert_eq!(
            Fee::percentage(Percent::new("2.75").unwrap())
                .of(&egp("99.99"), mode)
                .unwrap(),
            egp("2.75")
        );
        let ranged = Fee::range(Percent::from_int(2))
            .min(egp("10"))
            .max(egp("8"));
        assert_eq!(
            ranged.of(&egp("1"), mode).unwrap(),
            egp("8"),
            "the maximum wins"
        );
        let usd = Fee::fixed_amount(Money::of("1", "USD").unwrap());
        assert!(matches!(
            usd.of(&egp("1"), mode),
            Err(MoneyError::CurrencyMismatch { .. })
        ));
        assert!(
            Fee::percentage(Percent::from_int(1))
                .of(&egp("-1"), mode)
                .is_err()
        );
        let json = serde_json::to_value(&ranged).unwrap();
        assert_eq!(json["type"], "range");
        assert_eq!(serde_json::from_value::<Fee>(json).unwrap(), ranged);
    }

    #[test]
    fn gross_up_is_the_smallest_sufficient_amount() {
        let mode = Rounding::HalfUp;
        let fees = [
            Fee::percentage(Percent::new("2.9").unwrap()).fixed(egp("3")),
            Fee::range(Percent::new("1.5").unwrap())
                .min(egp("5"))
                .max(egp("50")),
            Fee::fixed_amount(egp("10")),
        ];
        for fee in &fees {
            for net in ["0.01", "1", "99.99", "1000", "123456.78"] {
                let net = egp(net);
                let gross = fee.gross_up(&net, mode).unwrap();
                let left = gross.sub(&fee.of(&gross, mode).unwrap()).unwrap();
                assert!(left.minor() >= net.minor());
                let less = Money::from_minor(gross.minor() - 1, gross.currency());
                let left = less.sub(&fee.of(&less, mode).unwrap()).unwrap();
                assert!(left.minor() < net.minor(), "{fee:?} {net}");
            }
        }
        assert!(
            Fee::percentage(Percent::from_int(100))
                .gross_up(&egp("1"), mode)
                .is_err()
        );
    }

    #[test]
    fn max_within_is_the_largest_fitting_amount() {
        let mode = Rounding::HalfUp;
        let fee = Fee::range(Percent::from_int(2))
            .fixed(egp("1"))
            .max(egp("30"));
        for budget in ["1", "1.01", "102", "5000"] {
            let budget = egp(budget);
            let amount = fee.max_within(&budget, mode).unwrap().unwrap();
            assert!(amount.add(&fee.of(&amount, mode).unwrap()).unwrap().minor() <= budget.minor());
            let more = Money::from_minor(amount.minor() + 1, amount.currency());
            assert!(more.add(&fee.of(&more, mode).unwrap()).unwrap().minor() > budget.minor());
        }
        assert_eq!(fee.max_within(&egp("0.5"), mode).unwrap(), None);
    }

    #[test]
    fn minimum_charges() {
        let minimums = MinimumCharge::new()
            .with(egp("5"))
            .with(Money::of("0.5", "USD").unwrap());
        assert!(minimums.allows(&egp("5")));
        assert!(!minimums.allows(&egp("4.99")));
        assert!(
            minimums
                .check(&egp("4.99"))
                .unwrap_err()
                .to_string()
                .contains("5.00 EGP")
        );
        assert!(minimums.allows(&Money::of("1", "SAR").unwrap()));
        assert!(!minimums.allows(&Money::of("0", "SAR").unwrap()));
        let json = serde_json::to_string(&minimums).unwrap();
        assert_eq!(
            serde_json::from_str::<MinimumCharge>(&json).unwrap(),
            minimums
        );
    }
}
