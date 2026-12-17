//! [`Money`]: an exact amount of one currency, in integer minor units.

use std::cmp::Ordering;
use std::fmt;

use bigdecimal::BigDecimal;
use laravel::numeric::Decimal;
use num_bigint::BigInt;
use num_traits::Zero as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::decimal::{parse_big, pow10, ratio, to_big, to_i64};
use crate::rounding::div_round;
use crate::{Currency, MoneyError, Percent, Result, Rounding};

/// An exact amount of money: a whole number of minor units (piastres, cents, fils) of one
/// [`Currency`].
///
/// - Every operation that can't be exact takes a [`Rounding`] and rounds once.
/// - Operations between two amounts refuse different currencies with
///   [`MoneyError::CurrencyMismatch`]; comparing two currencies with `<` is always `false`
///   (`partial_cmp` is `None`).
/// - Overflow is an error, never a wrap or a panic.
///
/// The JSON shape is stable: `{"amount": "150.25", "minor": 15025, "currency": "EGP"}`.
/// Deserializing accepts `minor` or `amount` (string or number) with `currency`.
///
/// With a `database` feature, `Money` is also a [`db::Embed`](laravel::db::Embed) (two columns,
/// `<field>_amount` in minor units and `<field>_currency`) and a [`db::Json`](laravel::db::Json)
/// value.
///
/// ```
/// use money::{Money, Rounding};
///
/// let price = Money::of("100.00", "EGP")?;
/// let total = price.times(3)?.add(&Money::of("0.50", "EGP")?)?;
/// assert_eq!(total.to_string(), "300.50 EGP");
///
/// let thirds = Money::of("100", "EGP")?.split(3)?;
/// assert_eq!(thirds.iter().map(|m| m.minor()).collect::<Vec<_>>(), [3334, 3333, 3333]);
///
/// assert!(price.add(&Money::of("1", "USD")?).is_err());
/// # Ok::<_, money::MoneyError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "database", derive(laravel::db::Embed, laravel::db::Json))]
pub struct Money {
    /// The amount in minor units (piastres for EGP). Public so the database derive can name the
    /// `<field>_amount` column (`Order::total.amount.gt(1000)`); [`Money::minor`] reads it.
    pub amount: i64,
    /// The currency, stored in the `<field>_currency` column.
    pub currency: Currency,
}

impl Money {
    /// `minor` minor units of `currency`: `Money::from_minor(15025, Currency::EGP)` is 150.25 EGP.
    #[must_use]
    pub const fn from_minor(minor: i64, currency: Currency) -> Money {
        Money {
            amount: minor,
            currency,
        }
    }

    /// Zero of `currency`.
    #[must_use]
    pub const fn zero(currency: Currency) -> Money {
        Money::from_minor(0, currency)
    }

    /// Whole major units: `Money::from_major(150, Currency::EGP)` is 150.00 EGP.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`].
    pub fn from_major(major: i64, currency: Currency) -> Result<Money> {
        major
            .checked_mul(currency.minor_per_major())
            .map(|minor| Money::from_minor(minor, currency))
            .ok_or(MoneyError::Overflow)
    }

    /// Parse plain decimal text in major units (`"150.25"`, `"-3"`), exactly.
    ///
    /// For text with symbols, grouping or Arabic digits, use [`crate::format::parse`].
    ///
    /// # Errors
    ///
    /// [`MoneyError::Parse`] for text that isn't a number, [`MoneyError::Inexact`] when it has
    /// more fractional digits than the currency (use [`Money::parse_rounded`]),
    /// [`MoneyError::Overflow`].
    pub fn parse(text: &str, currency: Currency) -> Result<Money> {
        Money::parse_rounded(text, currency, Rounding::Unnecessary)
    }

    /// Parse plain decimal text in major units, rounding extra fractional digits with `mode`.
    ///
    /// # Errors
    ///
    /// As [`Money::parse`].
    pub fn parse_rounded(text: &str, currency: Currency, mode: Rounding) -> Result<Money> {
        Money::from_big(&parse_big(text)?, currency, mode)
    }

    /// Parse an amount and a currency code: `Money::of("150.25", "EGP")`.
    ///
    /// # Errors
    ///
    /// As [`Money::parse`], and [`MoneyError::UnknownCurrency`].
    pub fn of(amount: &str, currency: &str) -> Result<Money> {
        Money::parse(amount, Currency::of(currency)?)
    }

    /// From the framework's exact decimal in major units (a `DECIMAL(10,2)` column), rounding
    /// extra digits with `mode` ([`Rounding::Unnecessary`] to refuse them).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Inexact`], [`MoneyError::Overflow`].
    pub fn from_decimal(value: &Decimal, currency: Currency, mode: Rounding) -> Result<Money> {
        Money::from_big(&to_big(value), currency, mode)
    }

    pub(crate) fn from_big(
        value: &BigDecimal,
        currency: Currency,
        mode: Rounding,
    ) -> Result<Money> {
        let (numerator, denominator) = ratio(value);
        let minor = div_round(
            &(numerator * pow10(u32::from(currency.exponent()))),
            &denominator,
            mode,
        )?;
        Ok(Money::from_minor(to_i64(&minor)?, currency))
    }

    /// The amount in minor units.
    #[must_use]
    pub const fn minor(&self) -> i64 {
        self.amount
    }

    /// The currency.
    #[must_use]
    pub const fn currency(&self) -> Currency {
        self.currency
    }

    /// The amount in major units as the framework's exact decimal, with the currency's scale
    /// (`150.25`, `3.000` for KWD), for a `DECIMAL` column.
    #[must_use]
    pub fn to_decimal(&self) -> Decimal {
        self.to_big().to_plain_string().parse().unwrap_or_default()
    }

    pub(crate) fn to_big(self) -> BigDecimal {
        BigDecimal::new(
            BigInt::from(self.amount),
            i64::from(self.currency.exponent()),
        )
    }

    /// The amount in major units as plain text with the currency's scale: `"150.25"`, `"-0.50"`.
    #[must_use]
    pub fn major(&self) -> String {
        self.to_big().to_plain_string()
    }

    /// Whether the amount is zero.
    #[must_use]
    pub const fn is_zero(&self) -> bool {
        self.amount == 0
    }

    /// Whether the amount is above zero.
    #[must_use]
    pub const fn is_positive(&self) -> bool {
        self.amount > 0
    }

    /// Whether the amount is below zero.
    #[must_use]
    pub const fn is_negative(&self) -> bool {
        self.amount < 0
    }

    /// Whether `other` has the same currency.
    #[must_use]
    pub fn same_currency(&self, other: &Money) -> bool {
        self.currency == other.currency
    }

    fn check(&self, other: &Money) -> Result<()> {
        if self.same_currency(other) {
            Ok(())
        } else {
            Err(MoneyError::mismatch(self.currency, other.currency))
        }
    }

    fn with_minor(&self, minor: Option<i64>) -> Result<Money> {
        minor
            .map(|minor| Money::from_minor(minor, self.currency))
            .ok_or(MoneyError::Overflow)
    }

    /// `self + other`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`], [`MoneyError::Overflow`].
    pub fn add(&self, other: &Money) -> Result<Money> {
        self.check(other)?;
        self.with_minor(self.amount.checked_add(other.amount))
    }

    /// `self - other`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`], [`MoneyError::Overflow`].
    pub fn sub(&self, other: &Money) -> Result<Money> {
        self.check(other)?;
        self.with_minor(self.amount.checked_sub(other.amount))
    }

    /// `self - other`, but never below zero (a discount larger than the price leaves zero).
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`], [`MoneyError::Overflow`].
    pub fn saturating_sub_to_zero(&self, other: &Money) -> Result<Money> {
        let difference = self.sub(other)?;
        Ok(if difference.is_negative() {
            Money::zero(self.currency)
        } else {
            difference
        })
    }

    /// `-self`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] for `i64::MIN` minor units.
    pub fn negate(&self) -> Result<Money> {
        self.with_minor(self.amount.checked_neg())
    }

    /// `|self|`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] for `i64::MIN` minor units.
    pub fn abs(&self) -> Result<Money> {
        self.with_minor(self.amount.checked_abs())
    }

    /// `self × quantity`, exactly.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`].
    pub fn times(&self, quantity: i64) -> Result<Money> {
        self.with_minor(self.amount.checked_mul(quantity))
    }

    /// `self × factor`, rounded once with `mode`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`], [`MoneyError::Inexact`] with [`Rounding::Unnecessary`].
    pub fn multiply(&self, factor: &Decimal, mode: Rounding) -> Result<Money> {
        let (numerator, denominator) = ratio(&to_big(factor));
        self.scale_by(&numerator, &denominator, mode)
    }

    /// `self ÷ divisor`, rounded once with `mode`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::DivisionByZero`], [`MoneyError::Overflow`], [`MoneyError::Inexact`].
    pub fn divide(&self, divisor: &Decimal, mode: Rounding) -> Result<Money> {
        let (numerator, denominator) = ratio(&to_big(divisor));
        self.scale_by(&denominator, &numerator, mode)
    }

    /// `self × numerator ÷ denominator`, rounded once with `mode`. The building block of every
    /// other scaling operation; exact until the single rounding.
    ///
    /// # Errors
    ///
    /// [`MoneyError::DivisionByZero`], [`MoneyError::Overflow`], [`MoneyError::Inexact`].
    pub fn scale(&self, numerator: i64, denominator: i64, mode: Rounding) -> Result<Money> {
        self.scale_by(&BigInt::from(numerator), &BigInt::from(denominator), mode)
    }

    pub(crate) fn scale_by(
        &self,
        numerator: &BigInt,
        denominator: &BigInt,
        mode: Rounding,
    ) -> Result<Money> {
        let minor = div_round(&(BigInt::from(self.amount) * numerator), denominator, mode)?;
        Ok(Money::from_minor(to_i64(&minor)?, self.currency))
    }

    /// `percent` of `self`, rounded once with `mode`.
    ///
    /// # Errors
    ///
    /// As [`Percent::of`].
    pub fn percentage(&self, percent: &Percent, mode: Rounding) -> Result<Money> {
        percent.of(self, mode)
    }

    /// The percentage `self` is of `whole` (`25 of 200` is 12.5 %), to `digits` decimal places.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`], [`MoneyError::DivisionByZero`].
    pub fn percent_of(&self, whole: &Money, digits: u32, mode: Rounding) -> Result<Percent> {
        self.check(whole)?;
        let scaled = div_round(
            &(BigInt::from(self.amount) * 100 * pow10(digits)),
            &BigInt::from(whole.amount),
            mode,
        )?;
        Ok(Percent::from_big_value(BigDecimal::new(
            scaled,
            i64::from(digits),
        )))
    }

    /// Round to the currency's cash increment (0.05 for CHF) with `mode`; amounts of currencies
    /// without one are returned as they are.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`], [`MoneyError::Inexact`].
    pub fn cash_rounded(&self, mode: Rounding) -> Result<Money> {
        match self.currency.cash_increment() {
            Some(increment) => self.round_to_increment(increment, mode),
            None => Ok(*self),
        }
    }

    /// Round to a multiple of `increment` minor units (`25` rounds EGP to quarter pounds,
    /// `100` to whole pounds) with `mode`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] for an increment below 1, [`MoneyError::Overflow`],
    /// [`MoneyError::Inexact`].
    pub fn round_to_increment(&self, increment: i64, mode: Rounding) -> Result<Money> {
        if increment < 1 {
            return Err(MoneyError::invalid(
                "the rounding increment must be at least 1",
            ));
        }
        let steps = div_round(&BigInt::from(self.amount), &BigInt::from(increment), mode)?;
        let minor = to_i64(&steps)?
            .checked_mul(increment)
            .ok_or(MoneyError::Overflow)?;
        Ok(Money::from_minor(minor, self.currency))
    }

    /// Compare with another amount of the same currency.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`].
    pub fn compare(&self, other: &Money) -> Result<Ordering> {
        self.check(other)?;
        Ok(self.amount.cmp(&other.amount))
    }

    /// The larger of two amounts of the same currency.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`].
    pub fn max(&self, other: &Money) -> Result<Money> {
        Ok(if self.compare(other)? == Ordering::Less {
            *other
        } else {
            *self
        })
    }

    /// The smaller of two amounts of the same currency.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`].
    pub fn min(&self, other: &Money) -> Result<Money> {
        Ok(if self.compare(other)? == Ordering::Greater {
            *other
        } else {
            *self
        })
    }

    /// `self` limited to `0..=ceiling`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`].
    pub fn clamp_to(&self, ceiling: &Money) -> Result<Money> {
        let capped = self.min(ceiling)?;
        Ok(if capped.is_negative() {
            Money::zero(self.currency)
        } else {
            capped
        })
    }

    /// The sum of `amounts`, all in `currency` (zero for none).
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`], [`MoneyError::Overflow`].
    pub fn sum<'a>(
        amounts: impl IntoIterator<Item = &'a Money>,
        currency: Currency,
    ) -> Result<Money> {
        amounts
            .into_iter()
            .try_fold(Money::zero(currency), |total, amount| total.add(amount))
    }

    /// Split into `count` installments of equal whole amounts (in the currency's minor units),
    /// with the remainder on the first or the last one.
    ///
    /// ```
    /// use money::{Money, Remainder};
    ///
    /// let plan = Money::of("1000", "EGP")?.installments(3, Remainder::Last)?;
    /// let text: Vec<String> = plan.iter().map(Money::to_string).collect();
    /// assert_eq!(text, ["333.33 EGP", "333.33 EGP", "333.34 EGP"]);
    /// # Ok::<_, money::MoneyError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] for zero installments.
    pub fn installments(&self, count: usize, remainder: Remainder) -> Result<Vec<Money>> {
        let parts = i64::try_from(count).map_err(|_| MoneyError::Overflow)?;
        if parts == 0 {
            return Err(MoneyError::invalid("at least one installment is needed"));
        }
        let each = self.amount / parts;
        let rest = self.amount - each * parts;
        let mut out = vec![Money::from_minor(each, self.currency); count];
        let index = match remainder {
            Remainder::First => 0,
            Remainder::Last => count - 1,
        };
        out[index].amount += rest;
        Ok(out)
    }

    /// Whether this payment covers `due` (is at least as much), at the currency's scale. A payment
    /// in another currency never covers anything: it is an error, not `false`, so a mismatch
    /// can't be read as "underpaid, ask again".
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`].
    pub fn covers(&self, due: &Money) -> Result<bool> {
        Ok(self.compare(due)? != Ordering::Less)
    }

    /// Split into `parts` amounts that differ by at most one minor unit and sum to `self`; the
    /// first amounts get the extra units.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] for zero parts.
    pub fn split(&self, parts: usize) -> Result<Vec<Money>> {
        if parts == 0 {
            return Err(MoneyError::invalid("cannot split into zero parts"));
        }
        self.allocate(&vec![1u64; parts])
    }

    /// Allocate by `ratios` without losing or creating a minor unit: each part gets its exact
    /// share rounded toward zero, and the units left over go one each to the parts with the
    /// largest remainders (earlier parts first on ties). The parts always sum to `self`.
    ///
    /// ```
    /// use money::Money;
    ///
    /// let shares = Money::of("0.05", "EGP")?.allocate(&[30, 70])?;
    /// assert_eq!(shares.iter().map(|m| m.minor()).collect::<Vec<_>>(), [2, 3]);
    /// # Ok::<_, money::MoneyError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] for no ratios, [`MoneyError::DivisionByZero`] when they sum to zero.
    pub fn allocate(&self, ratios: &[u64]) -> Result<Vec<Money>> {
        if ratios.is_empty() {
            return Err(MoneyError::invalid("cannot allocate over no ratios"));
        }
        let total: BigInt = ratios.iter().map(|ratio| BigInt::from(*ratio)).sum();
        if total.is_zero() {
            return Err(MoneyError::DivisionByZero);
        }
        let amount = BigInt::from(self.amount);
        let negative = self.amount < 0;
        let magnitude = if negative { -&amount } else { amount };
        let mut shares = Vec::with_capacity(ratios.len());
        let mut remainders = Vec::with_capacity(ratios.len());
        let mut allocated = BigInt::zero();
        for (index, ratio) in ratios.iter().enumerate() {
            let product = &magnitude * BigInt::from(*ratio);
            let share = &product / &total;
            remainders.push((product % &total, index));
            allocated += &share;
            shares.push(share);
        }
        let mut leftover = to_i64(&(magnitude - allocated))?;
        remainders.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, index) in remainders {
            if leftover == 0 {
                break;
            }
            // Parts with a zero ratio never receive leftovers.
            if ratios[index] == 0 {
                continue;
            }
            shares[index] += 1;
            leftover -= 1;
        }
        shares
            .into_iter()
            .map(|share| {
                let minor = to_i64(&share)?;
                Ok(Money::from_minor(
                    if negative { -minor } else { minor },
                    self.currency,
                ))
            })
            .collect()
    }

    /// Allocate in proportion to other amounts (split a cart discount over its lines by line
    /// total). The weights may be in any one currency.
    ///
    /// # Errors
    ///
    /// As [`Money::allocate`], and [`MoneyError::Invalid`] for negative weights.
    pub fn allocate_by(&self, weights: &[Money]) -> Result<Vec<Money>> {
        let ratios = weights
            .iter()
            .map(|weight| {
                u64::try_from(weight.amount)
                    .map_err(|_| MoneyError::invalid("allocation weights cannot be negative"))
            })
            .collect::<Result<Vec<_>>>()?;
        if ratios.iter().all(|ratio| *ratio == 0) {
            // Nothing to weigh by: share equally.
            return self.split(weights.len());
        }
        self.allocate(&ratios)
    }
}

impl PartialOrd for Money {
    /// `None` for different currencies, so `<` and `>` are `false` across currencies.
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.same_currency(other)
            .then(|| self.amount.cmp(&other.amount))
    }
}

impl fmt::Display for Money {
    /// `"150.25 EGP"`; use [`crate::format`] for locale-aware text.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.major(), self.currency)
    }
}

impl fmt::Debug for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Money({} {})", self.major(), self.currency)
    }
}

impl Serialize for Money {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        let mut state = serializer.serialize_struct("Money", 3)?;
        state.serialize_field("amount", &self.major())?;
        state.serialize_field("minor", &self.amount)?;
        state.serialize_field("currency", &self.currency)?;
        state.end()
    }
}

#[derive(Deserialize)]
struct MoneyRepr {
    amount: Option<Decimal>,
    minor: Option<i64>,
    currency: Currency,
}

impl<'de> Deserialize<'de> for Money {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        use serde::de::Error as _;
        let repr = MoneyRepr::deserialize(deserializer)?;
        let from_amount = repr
            .amount
            .as_ref()
            .map(|amount| Money::from_decimal(amount, repr.currency, Rounding::Unnecessary))
            .transpose()
            .map_err(|error| D::Error::custom(format!("invalid money amount: {error}")))?;
        match (from_amount, repr.minor) {
            (Some(money), Some(minor)) if money.amount != minor => Err(D::Error::custom(format!(
                "money `amount` {} and `minor` {minor} disagree",
                money.major()
            ))),
            (Some(money), _) => Ok(money),
            (None, Some(minor)) => Ok(Money::from_minor(minor, repr.currency)),
            (None, None) => Err(D::Error::custom("money needs `amount` or `minor`")),
        }
    }
}

/// Which installment takes the remainder of an uneven split.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Remainder {
    /// The first installment (collect the extra up front).
    First,
    /// The last installment.
    #[default]
    Last,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn egp(text: &str) -> Money {
        Money::of(text, "EGP").unwrap()
    }

    #[test]
    fn parsing_is_exact_and_refuses_extra_digits() {
        assert_eq!(egp("150.25").minor(), 15025);
        assert_eq!(egp("-0.5").minor(), -50);
        assert_eq!(Money::of("1.234", "KWD").unwrap().minor(), 1234);
        assert_eq!(Money::of("1500", "JPY").unwrap().minor(), 1500);
        assert!(matches!(
            Money::of("0.001", "EGP"),
            Err(MoneyError::Inexact)
        ));
        assert_eq!(
            Money::parse_rounded("0.005", Currency::EGP, Rounding::HalfUp)
                .unwrap()
                .minor(),
            1
        );
        assert!(Money::of("1,000", "EGP").is_err());
        assert!(Money::of("1e5", "EGP").is_err());
        assert!(Money::of("99999999999999999999", "EGP").is_err());
    }

    #[test]
    fn mixed_currencies_are_refused() {
        let usd = Money::of("1", "USD").unwrap();
        assert!(matches!(
            egp("1").add(&usd),
            Err(MoneyError::CurrencyMismatch { .. })
        ));
        assert!(egp("1").partial_cmp(&usd).is_none());
        assert_eq!(egp("1").partial_cmp(&usd), None);
        assert!(egp("1").compare(&usd).is_err());
    }

    #[test]
    fn overflow_is_an_error() {
        let max = Money::from_minor(i64::MAX, Currency::EGP);
        assert!(matches!(max.add(&egp("0.01")), Err(MoneyError::Overflow)));
        assert!(matches!(max.times(2), Err(MoneyError::Overflow)));
        assert!(Money::from_minor(i64::MIN, Currency::EGP).negate().is_err());
    }

    #[test]
    fn the_float_classic_is_exact() {
        let sum = egp("0.1").add(&egp("0.2")).unwrap();
        assert_eq!(sum, egp("0.3"));
    }

    #[test]
    fn multiplication_rounds_once() {
        let price = egp("10.00");
        let factor: Decimal = "0.333".parse().unwrap();
        assert_eq!(
            price.multiply(&factor, Rounding::HalfUp).unwrap().minor(),
            333
        );
        let third = price
            .divide(&"3".parse().unwrap(), Rounding::HalfEven)
            .unwrap();
        assert_eq!(third.minor(), 333);
        assert!(
            price
                .divide(&"0".parse().unwrap(), Rounding::HalfUp)
                .is_err()
        );
        assert_eq!(
            egp("0.05").scale(1, 2, Rounding::HalfEven).unwrap().minor(),
            2
        );
        assert_eq!(
            egp("0.05").scale(1, 2, Rounding::HalfUp).unwrap().minor(),
            3
        );
    }

    #[test]
    fn allocation_never_loses_a_unit() {
        let total = egp("100.00");
        for ratios in [
            vec![1, 1, 1],
            vec![70, 20, 10],
            vec![1, 0, 2],
            vec![3, 7, 11, 13],
        ] {
            let parts = total.allocate(&ratios).unwrap();
            assert_eq!(Money::sum(&parts, Currency::EGP).unwrap(), total);
        }
        assert_eq!(
            total.allocate(&[1, 0, 2]).unwrap()[1].minor(),
            0,
            "a zero ratio gets nothing"
        );
        let negative = egp("-0.10").split(3).unwrap();
        assert_eq!(
            negative.iter().map(Money::minor).collect::<Vec<_>>(),
            [-4, -3, -3]
        );
        assert!(total.allocate(&[]).is_err());
        assert!(total.allocate(&[0, 0]).is_err());
        assert!(total.split(0).is_err());
    }

    #[test]
    fn allocate_by_weights() {
        let discount = egp("10.00");
        let parts = discount
            .allocate_by(&[egp("100"), egp("50"), egp("50")])
            .unwrap();
        assert_eq!(
            parts.iter().map(Money::minor).collect::<Vec<_>>(),
            [500, 250, 250]
        );
        let equal = discount.allocate_by(&[egp("0"), egp("0")]).unwrap();
        assert_eq!(equal[0].minor(), 500);
    }

    #[test]
    fn cash_and_increment_rounding() {
        let chf = Money::of("1.03", "CHF").unwrap();
        assert_eq!(chf.cash_rounded(Rounding::HalfUp).unwrap().minor(), 105);
        assert_eq!(
            egp("1.03").cash_rounded(Rounding::HalfUp).unwrap(),
            egp("1.03")
        );
        assert_eq!(
            egp("10.13")
                .round_to_increment(25, Rounding::HalfUp)
                .unwrap(),
            egp("10.25")
        );
        assert_eq!(
            egp("10.60")
                .round_to_increment(100, Rounding::Down)
                .unwrap(),
            egp("10")
        );
    }

    #[test]
    fn percent_of_and_clamp() {
        let p = egp("25")
            .percent_of(&egp("200"), 2, Rounding::HalfUp)
            .unwrap();
        assert_eq!(p, Percent::new("12.5").unwrap());
        assert_eq!(egp("-5").clamp_to(&egp("10")).unwrap(), egp("0"));
        assert_eq!(egp("50").clamp_to(&egp("10")).unwrap(), egp("10"));
        assert_eq!(
            egp("5").saturating_sub_to_zero(&egp("10")).unwrap(),
            egp("0")
        );
    }

    #[test]
    fn serde_shape_is_stable() {
        let json = serde_json::to_value(egp("150.25")).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"amount": "150.25", "minor": 15025, "currency": "EGP"})
        );
        let back: Money = serde_json::from_value(json).unwrap();
        assert_eq!(back, egp("150.25"));
        let from_minor: Money = serde_json::from_str(r#"{"minor": 5, "currency": "KWD"}"#).unwrap();
        assert_eq!(from_minor.to_string(), "0.005 KWD");
        let from_number: Money =
            serde_json::from_str(r#"{"amount": 19.99, "currency": "USD"}"#).unwrap();
        assert_eq!(from_number.minor(), 1999);
        assert!(
            serde_json::from_str::<Money>(r#"{"amount": "1.234", "currency": "EGP"}"#).is_err()
        );
        assert!(
            serde_json::from_str::<Money>(r#"{"amount": "1.00", "minor": 5, "currency": "EGP"}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<Money>(r#"{"currency": "EGP"}"#).is_err());
    }

    #[test]
    fn decimal_round_trip() {
        let money = Money::of("3", "KWD").unwrap();
        assert_eq!(money.to_decimal().to_string(), "3.000");
        let back =
            Money::from_decimal(&money.to_decimal(), Currency::KWD, Rounding::Unnecessary).unwrap();
        assert_eq!(back, money);
    }

    #[test]
    fn installments_and_settlement() {
        let total = Money::of("100", "EGP").unwrap();
        let first = total.installments(3, Remainder::First).unwrap();
        assert_eq!(
            first.iter().map(Money::minor).collect::<Vec<_>>(),
            vec![3334, 3333, 3333]
        );
        let last = total.installments(3, Remainder::Last).unwrap();
        assert_eq!(
            last.iter().map(Money::minor).collect::<Vec<_>>(),
            vec![3333, 3333, 3334]
        );
        assert!(total.installments(0, Remainder::Last).is_err());
        let negative = Money::from_minor(-100, Currency::EGP)
            .installments(3, Remainder::Last)
            .unwrap();
        assert_eq!(negative.iter().map(Money::minor).sum::<i64>(), -100);
        assert!(total.covers(&Money::of("99.99", "EGP").unwrap()).unwrap());
        assert!(total.covers(&total).unwrap());
        assert!(!total.covers(&Money::of("100.01", "EGP").unwrap()).unwrap());
        assert!(total.covers(&Money::of("1", "USD").unwrap()).is_err());
    }
}
