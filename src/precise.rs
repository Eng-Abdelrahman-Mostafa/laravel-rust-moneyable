//! [`PreciseMoney`]: an exact rational amount, for intermediate values that must round once.

use std::cmp::Ordering;
use std::fmt;

use num_bigint::BigInt;
use num_integer::Integer as _;
use num_traits::{One as _, Signed as _, Zero as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::decimal::to_i64;
use crate::rounding::div_round;
use crate::{Currency, Money, MoneyError, Percent, Result, Rounding};

/// An exact amount that may hold fractions of a minor unit: `numerator / denominator` minor units.
///
/// Use it for values that are not final: a unit price of 100/3, a share of a discount, a chain of
/// conversions. [`PreciseMoney::round`] turns it into [`Money`] with one rounding at the end.
///
/// ```
/// use money::{Money, PreciseMoney, Rounding};
///
/// let unit = PreciseMoney::from(Money::of("100", "EGP")?).divided_by(3)?;
/// let three = unit.times(3);
/// assert_eq!(three.round(Rounding::Unnecessary)?, Money::of("100", "EGP")?);
/// assert_eq!(unit.round(Rounding::HalfUp)?.to_string(), "33.33 EGP");
/// # Ok::<_, money::MoneyError>(())
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PreciseMoney {
    numerator: BigInt,
    denominator: BigInt,
    currency: Currency,
}

impl PreciseMoney {
    /// `numerator / denominator` minor units of `currency`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::DivisionByZero`].
    pub fn new(numerator: i64, denominator: i64, currency: Currency) -> Result<PreciseMoney> {
        PreciseMoney::from_parts(BigInt::from(numerator), BigInt::from(denominator), currency)
    }

    pub(crate) fn from_parts(
        numerator: BigInt,
        denominator: BigInt,
        currency: Currency,
    ) -> Result<PreciseMoney> {
        if denominator.is_zero() {
            return Err(MoneyError::DivisionByZero);
        }
        let sign: i32 = if denominator.is_negative() { -1 } else { 1 };
        let numerator: BigInt = numerator * sign;
        let denominator: BigInt = denominator.abs();
        let gcd: BigInt = numerator.gcd(&denominator);
        let (numerator, denominator) = if gcd.is_zero() || gcd.is_one() {
            (numerator, denominator)
        } else {
            (numerator / &gcd, denominator / &gcd)
        };
        Ok(PreciseMoney {
            numerator,
            denominator,
            currency,
        })
    }

    /// Zero of `currency`.
    #[must_use]
    pub fn zero(currency: Currency) -> PreciseMoney {
        PreciseMoney {
            numerator: BigInt::zero(),
            denominator: BigInt::one(),
            currency,
        }
    }

    /// The currency.
    #[must_use]
    pub fn currency(&self) -> Currency {
        self.currency
    }

    /// Whether the amount is zero.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.numerator.is_zero()
    }

    /// Whether the amount is a whole number of minor units.
    #[must_use]
    pub fn is_exact(&self) -> bool {
        self.denominator.is_one()
    }

    pub(crate) fn parts(&self) -> (&BigInt, &BigInt) {
        (&self.numerator, &self.denominator)
    }

    fn check(&self, other: &PreciseMoney) -> Result<()> {
        if self.currency == other.currency {
            Ok(())
        } else {
            Err(MoneyError::mismatch(self.currency, other.currency))
        }
    }

    /// `self + other`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`].
    pub fn add(&self, other: &PreciseMoney) -> Result<PreciseMoney> {
        self.check(other)?;
        PreciseMoney::from_parts(
            &self.numerator * &other.denominator + &other.numerator * &self.denominator,
            &self.denominator * &other.denominator,
            self.currency,
        )
    }

    /// `self - other`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`].
    pub fn sub(&self, other: &PreciseMoney) -> Result<PreciseMoney> {
        self.check(other)?;
        PreciseMoney::from_parts(
            &self.numerator * &other.denominator - &other.numerator * &self.denominator,
            &self.denominator * &other.denominator,
            self.currency,
        )
    }

    /// `self × quantity`.
    #[must_use]
    pub fn times(&self, quantity: i64) -> PreciseMoney {
        PreciseMoney::from_parts(
            &self.numerator * quantity,
            self.denominator.clone(),
            self.currency,
        )
        .unwrap_or_else(|_| PreciseMoney::zero(self.currency))
    }

    /// `self ÷ divisor`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::DivisionByZero`].
    pub fn divided_by(&self, divisor: i64) -> Result<PreciseMoney> {
        PreciseMoney::from_parts(
            self.numerator.clone(),
            &self.denominator * divisor,
            self.currency,
        )
    }

    /// `self × numerator ÷ denominator`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::DivisionByZero`].
    pub(crate) fn scaled(&self, numerator: &BigInt, denominator: &BigInt) -> Result<PreciseMoney> {
        PreciseMoney::from_parts(
            &self.numerator * numerator,
            &self.denominator * denominator,
            self.currency,
        )
    }

    /// `percent` of `self`, exactly.
    #[must_use]
    pub fn percentage(&self, percent: &Percent) -> PreciseMoney {
        let (numerator, denominator) = percent.ratio();
        self.scaled(&numerator, &(denominator * 100))
            .unwrap_or_else(|_| PreciseMoney::zero(self.currency))
    }

    /// Round once to [`Money`].
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`], [`MoneyError::Inexact`] with [`Rounding::Unnecessary`].
    pub fn round(&self, mode: Rounding) -> Result<Money> {
        let minor = div_round(&self.numerator, &self.denominator, mode)?;
        Ok(Money::from_minor(to_i64(&minor)?, self.currency))
    }
}

impl From<Money> for PreciseMoney {
    fn from(money: Money) -> Self {
        PreciseMoney {
            numerator: BigInt::from(money.minor()),
            denominator: BigInt::one(),
            currency: money.currency(),
        }
    }
}

impl PartialOrd for PreciseMoney {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        (self.currency == other.currency).then(|| {
            (&self.numerator * &other.denominator).cmp(&(&other.numerator * &self.denominator))
        })
    }
}

impl fmt::Debug for PreciseMoney {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "PreciseMoney({}/{} minor {})",
            self.numerator, self.denominator, self.currency
        )
    }
}

impl Serialize for PreciseMoney {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        let mut state = serializer.serialize_struct("PreciseMoney", 3)?;
        state.serialize_field("numerator", &self.numerator.to_string())?;
        state.serialize_field("denominator", &self.denominator.to_string())?;
        state.serialize_field("currency", &self.currency)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for PreciseMoney {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        use serde::de::Error as _;
        #[derive(Deserialize)]
        struct Repr {
            numerator: String,
            denominator: String,
            currency: Currency,
        }
        let repr = Repr::deserialize(deserializer)?;
        let parse = |text: &str| text.parse::<BigInt>().map_err(D::Error::custom);
        PreciseMoney::from_parts(
            parse(&repr.numerator)?,
            parse(&repr.denominator)?,
            repr.currency,
        )
        .map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thirds_add_back_exactly() {
        let unit = PreciseMoney::from(Money::of("10", "EGP").unwrap())
            .divided_by(3)
            .unwrap();
        let sum = unit.add(&unit).unwrap().add(&unit).unwrap();
        assert!(sum.is_exact());
        assert_eq!(sum.round(Rounding::Unnecessary).unwrap().minor(), 1000);
        assert!(unit.round(Rounding::Unnecessary).is_err());
        assert_eq!(unit.round(Rounding::Ceiling).unwrap().minor(), 334);
        assert!(unit < sum);
    }

    #[test]
    fn serde_and_mismatch() {
        let value = PreciseMoney::new(10, 4, Currency::EGP).unwrap();
        let json = serde_json::to_string(&value).unwrap();
        assert_eq!(
            json,
            r#"{"numerator":"5","denominator":"2","currency":"EGP"}"#
        );
        let back: PreciseMoney = serde_json::from_str(&json).unwrap();
        assert_eq!(back, value);
        let usd = PreciseMoney::zero(Currency::USD);
        assert!(value.add(&usd).is_err());
        assert!(PreciseMoney::new(1, 0, Currency::EGP).is_err());
        assert_eq!(
            value
                .percentage(&Percent::from_int(50))
                .round(Rounding::HalfEven)
                .unwrap()
                .minor(),
            1
        );
    }
}
