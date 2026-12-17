//! [`MoneyBag`]: totals per currency, never added across currencies.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Currency, Money, MoneyError, Result};

/// Amounts in several currencies, totalled per currency.
///
/// Reports that mix EGP wallet top-ups and USD gateway payments add into a bag, so a figure is
/// never labelled with one currency while holding another. Convert explicitly
/// ([`crate::fx::Converter::total`]) when one figure is needed.
///
/// ```
/// use money::{Money, MoneyBag};
///
/// let mut takings = MoneyBag::new();
/// takings.add(&Money::of("100", "EGP")?)?;
/// takings.add(&Money::of("5", "USD")?)?;
/// takings.add(&Money::of("50", "EGP")?)?;
/// assert_eq!(takings.get(money::Currency::EGP).to_string(), "150.00 EGP");
/// assert_eq!(takings.len(), 2);
/// # Ok::<_, money::MoneyError>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoneyBag {
    totals: BTreeMap<Currency, i64>,
}

impl MoneyBag {
    /// An empty bag.
    #[must_use]
    pub fn new() -> MoneyBag {
        MoneyBag::default()
    }

    /// Add an amount to its currency's total.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`].
    pub fn add(&mut self, money: &Money) -> Result<&mut Self> {
        let total = self.totals.entry(money.currency()).or_insert(0);
        *total = total
            .checked_add(money.minor())
            .ok_or(MoneyError::Overflow)?;
        Ok(self)
    }

    /// Subtract an amount from its currency's total.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`].
    pub fn sub(&mut self, money: &Money) -> Result<&mut Self> {
        self.add(&money.negate()?)
    }

    /// Add every amount of another bag.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`].
    pub fn merge(&mut self, other: &MoneyBag) -> Result<&mut Self> {
        for money in other.iter() {
            self.add(&money)?;
        }
        Ok(self)
    }

    /// The total in `currency` (zero when there is none).
    #[must_use]
    pub fn get(&self, currency: Currency) -> Money {
        Money::from_minor(self.totals.get(&currency).copied().unwrap_or(0), currency)
    }

    /// Every total, by currency code.
    pub fn iter(&self) -> impl Iterator<Item = Money> + '_ {
        self.totals
            .iter()
            .map(|(currency, minor)| Money::from_minor(*minor, *currency))
    }

    /// The currencies in the bag.
    #[must_use]
    pub fn currencies(&self) -> Vec<Currency> {
        self.totals.keys().copied().collect()
    }

    /// How many currencies the bag holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.totals.len()
    }

    /// Whether the bag holds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.totals.is_empty()
    }

    /// The single total when the bag holds exactly one currency.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] when it holds several, [`MoneyError::NotFound`] when empty.
    pub fn single(&self) -> Result<Money> {
        let mut iter = self.iter();
        match (iter.next(), iter.next()) {
            (Some(money), None) => Ok(money),
            (Some(first), Some(second)) => {
                Err(MoneyError::mismatch(first.currency(), second.currency()))
            }
            (None, _) => Err(MoneyError::NotFound("the bag is empty".into())),
        }
    }
}

impl<'a> FromIterator<&'a Money> for MoneyBag {
    /// Collect amounts; panics only on `i64` overflow of a currency's total, use
    /// [`MoneyBag::add`] to handle it.
    fn from_iter<I: IntoIterator<Item = &'a Money>>(iter: I) -> Self {
        let mut bag = MoneyBag::new();
        for money in iter {
            bag.add(money).expect("a money bag total overflowed i64");
        }
        bag
    }
}

impl Serialize for MoneyBag {
    /// A list of [`Money`], sorted by currency.
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for MoneyBag {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let amounts = Vec::<Money>::deserialize(deserializer)?;
        let mut bag = MoneyBag::new();
        for money in &amounts {
            bag.add(money).map_err(serde::de::Error::custom)?;
        }
        Ok(bag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_stay_per_currency() {
        let egp = Money::of("10", "EGP").unwrap();
        let usd = Money::of("1", "USD").unwrap();
        let mut bag: MoneyBag = [egp, usd, egp].iter().collect();
        assert_eq!(bag.get(Currency::EGP).minor(), 2000);
        assert_eq!(bag.get(Currency::GBP).minor(), 0);
        assert!(bag.single().is_err());
        bag.sub(&usd).unwrap();
        assert_eq!(bag.get(Currency::USD).minor(), 0);
        let json = serde_json::to_value(&bag).unwrap();
        let back: MoneyBag = serde_json::from_value(json).unwrap();
        assert_eq!(back, bag);
        let mut other = MoneyBag::new();
        other.merge(&bag).unwrap();
        assert_eq!(other.currencies(), vec![Currency::EGP, Currency::USD]);
        assert!(MoneyBag::new().single().is_err());
        let one: MoneyBag = [egp].iter().collect();
        assert_eq!(one.single().unwrap(), egp);
    }
}
