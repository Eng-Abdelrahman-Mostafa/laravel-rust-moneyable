//! Exact decimals: conversions between the framework's [`Decimal`] and the arbitrary-precision
//! integers the arithmetic runs on, and [`Percent`].

use std::fmt;
use std::str::FromStr;

use bigdecimal::BigDecimal;
use laravel::numeric::Decimal;
use num_bigint::BigInt;
use num_traits::{One as _, Signed as _, Zero as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Money, MoneyError, Result, Rounding};

/// The most digits a decimal parsed by this crate may have.
const MAX_DIGITS: usize = 64;

/// Parse decimal text strictly: optional sign, ASCII digits, at most one `.`; no exponent, no
/// grouping, no whitespace inside.
pub(crate) fn parse_big(text: &str) -> Result<BigDecimal> {
    let trimmed = text.trim();
    let unsigned = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let (integer, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let valid = !(integer.is_empty() && fraction.is_empty())
        && integer.bytes().all(|byte| byte.is_ascii_digit())
        && fraction.bytes().all(|byte| byte.is_ascii_digit())
        && integer.len() + fraction.len() <= MAX_DIGITS;
    if !valid {
        return Err(MoneyError::Parse(format!(
            "`{text}` is not a decimal number"
        )));
    }
    BigDecimal::from_str(trimmed)
        .map_err(|_| MoneyError::Parse(format!("`{text}` is not a decimal number")))
}

/// The framework decimal as a `BigDecimal`.
pub(crate) fn to_big(value: &Decimal) -> BigDecimal {
    // `Decimal`'s text form always parses back; fall back to zero only for the unreachable case.
    BigDecimal::from_str(&value.to_string()).unwrap_or_default()
}

/// A `BigDecimal` as the framework decimal.
pub(crate) fn from_big(value: &BigDecimal) -> Decimal {
    value
        .normalized()
        .to_plain_string()
        .parse()
        .unwrap_or_default()
}

/// `value` as `numerator / denominator` with a positive power-of-ten denominator.
pub(crate) fn ratio(value: &BigDecimal) -> (BigInt, BigInt) {
    let (digits, scale) = value.as_bigint_and_exponent();
    if scale >= 0 {
        (digits, pow10(scale as u32))
    } else {
        (digits * pow10(scale.unsigned_abs() as u32), BigInt::one())
    }
}

pub(crate) fn pow10(exponent: u32) -> BigInt {
    num_traits::pow(BigInt::from(10), exponent as usize)
}

pub(crate) fn to_i64(value: &BigInt) -> Result<i64> {
    i64::try_from(value).map_err(|_| MoneyError::Overflow)
}

/// A percentage, exact: `Percent::new("14")` is 14 %, `Percent::new("2.75")` is 2.75 %.
///
/// Serializes as a decimal string (`"14"`) and deserializes from a string or a JSON number.
///
/// ```
/// use money::{Money, Percent, Rounding};
///
/// let vat = Percent::new("14")?;
/// let price = Money::of("99.99", "EGP")?;
/// assert_eq!(vat.of(&price, Rounding::HalfUp)?.to_string(), "14.00 EGP");
/// # Ok::<_, money::MoneyError>(())
/// ```
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Percent(BigDecimal);

impl Percent {
    /// Parse a percentage (`"14"`, `"2.5"`, `"14%"`, `"١٤٪"`).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Parse`] for text that isn't a number.
    pub fn new(text: &str) -> Result<Percent> {
        let ascii = crate::format::normalize_digits(text);
        let stripped = ascii.trim().trim_end_matches(['%', '٪']).trim();
        Ok(Percent(parse_big(stripped)?.normalized()))
    }

    /// A whole-number percentage (`Percent::from_int(14)`).
    #[must_use]
    pub fn from_int(value: i64) -> Percent {
        Percent(BigDecimal::from(value))
    }

    /// From basis points: `1400` is 14 %.
    #[must_use]
    pub fn from_basis_points(bps: i64) -> Percent {
        Percent(BigDecimal::new(BigInt::from(bps), 2).normalized())
    }

    /// From a fraction: `"0.14"` is 14 %.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Parse`] for text that isn't a number.
    pub fn from_fraction(text: &str) -> Result<Percent> {
        Ok(Percent(
            (parse_big(text)? * BigDecimal::from(100)).normalized(),
        ))
    }

    /// From the framework decimal, in percent units.
    #[must_use]
    pub fn from_decimal(value: &Decimal) -> Percent {
        Percent(to_big(value).normalized())
    }

    /// Zero percent.
    #[must_use]
    pub fn zero() -> Percent {
        Percent(BigDecimal::zero())
    }

    /// One hundred percent.
    #[must_use]
    pub fn hundred() -> Percent {
        Percent(BigDecimal::from(100))
    }

    /// The value in percent units, as the framework decimal (`14`).
    #[must_use]
    pub fn to_decimal(&self) -> Decimal {
        from_big(&self.0)
    }

    /// The value as a fraction (`0.14`).
    #[must_use]
    pub fn to_fraction(&self) -> Decimal {
        from_big(&(&self.0 / BigDecimal::from(100)))
    }

    /// Whether this is 0 %.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.0.is_zero()
    }

    /// Whether this is below 0 %.
    #[must_use]
    pub fn is_negative(&self) -> bool {
        self.0.is_negative()
    }

    /// `self + other`.
    #[must_use]
    pub fn plus(&self, other: &Percent) -> Percent {
        Percent((&self.0 + &other.0).normalized())
    }

    /// `self` of `amount`, rounded once with `mode`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`], or [`MoneyError::Inexact`] with [`Rounding::Unnecessary`].
    pub fn of(&self, amount: &Money, mode: Rounding) -> Result<Money> {
        let (numerator, denominator) = self.ratio();
        amount.scale_by(&numerator, &(denominator * 100), mode)
    }

    /// The exact fraction `numerator / denominator` this percentage is of one hundred.
    pub(crate) fn ratio(&self) -> (BigInt, BigInt) {
        ratio(&self.0)
    }

    pub(crate) fn from_big_value(value: BigDecimal) -> Percent {
        Percent(value.normalized())
    }
}

impl fmt::Display for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", self.0.normalized().to_plain_string())
    }
}

impl fmt::Debug for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Percent({})", self.0.normalized().to_plain_string())
    }
}

impl FromStr for Percent {
    type Err = MoneyError;

    fn from_str(text: &str) -> Result<Self> {
        Percent::new(text)
    }
}

impl Serialize for Percent {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.normalized().to_plain_string())
    }
}

impl<'de> Deserialize<'de> for Percent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = Decimal::deserialize(deserializer)?;
        Ok(Percent::from_decimal(&value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_parsing_and_display() {
        assert_eq!(Percent::new("14").unwrap().to_string(), "14%");
        assert_eq!(Percent::new(" 2.50 % ").unwrap().to_string(), "2.5%");
        assert_eq!(Percent::new("١٤٪").unwrap(), Percent::from_int(14));
        assert_eq!(Percent::from_basis_points(1400), Percent::from_int(14));
        assert_eq!(
            Percent::from_fraction("0.14").unwrap(),
            Percent::from_int(14)
        );
        assert_eq!(Percent::from_int(14).to_fraction().to_string(), "0.14");
        assert!(Percent::new("abc").is_err());
        assert!(Percent::new("1e3").is_err());
    }

    #[test]
    fn percent_serde_is_a_string() {
        let json = serde_json::to_string(&Percent::new("14.5").unwrap()).unwrap();
        assert_eq!(json, "\"14.5\"");
        let back: Percent = serde_json::from_str("14.5").unwrap();
        assert_eq!(back, Percent::new("14.5").unwrap());
    }

    #[test]
    fn ratios_are_exact() {
        let (n, d) = ratio(&BigDecimal::from_str("12.345").unwrap());
        assert_eq!((n, d), (BigInt::from(12345), BigInt::from(1000)));
        let (n, d) = ratio(&BigDecimal::new(BigInt::from(5), -2));
        assert_eq!((n, d), (BigInt::from(500), BigInt::from(1)));
    }
}
