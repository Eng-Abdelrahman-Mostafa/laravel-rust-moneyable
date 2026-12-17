//! Database mapping (feature `database`, enabled by `postgres`, `mysql` or `sqlite`).
//!
//! - [`Currency`] is a column type: its code, as text. Decoding resolves the code through the
//!   registry, so a custom currency must be registered before rows in it are read.
//! - [`Money`] derives `db::Embed`: a model field `#[embed] total: Money` maps to the columns
//!   `total_amount` (BIGINT, minor units) and `total_currency` (text). It also derives `db::Json`
//!   for JSON columns, with the shape `{"amount": "150.25", "minor": 15025, "currency": "EGP"}`.
//! - [`MajorMoney`] embeds an exact `numeric` major-unit amount and a currency, for tables that
//!   store `DECIMAL(18,3)` amounts (`price_amount`, `price_currency`).
//! - [`from_columns`] and [`to_columns`] read and write legacy pairs with any column names, such
//!   as `price` + `price_currency`, healing names and symbols stored instead of codes.

use std::borrow::Cow;

use laravel::db::{Decode, Nullable, Row, Value};
use laravel::numeric::Decimal;
use serde::{Deserialize, Serialize};

use crate::{Currency, Money, Result, Rounding};

impl Nullable for Currency {
    fn null() -> Value<'static> {
        Value::Text(None)
    }
}

impl From<Currency> for Value<'_> {
    fn from(currency: Currency) -> Self {
        Value::Text(Some(Cow::Owned(currency.code().to_owned())))
    }
}

impl<'a> From<&'a Currency> for Value<'a> {
    fn from(currency: &'a Currency) -> Self {
        Value::Text(Some(Cow::Borrowed(currency.code())))
    }
}

impl<'a> From<&&'a Currency> for Value<'a> {
    fn from(currency: &&'a Currency) -> Self {
        Value::Text(Some(Cow::Borrowed(currency.code())))
    }
}

impl Decode for Currency {
    fn decode(row: &Row, index: usize) -> laravel::Result<Self> {
        let code = String::decode(row, index)?;
        Ok(Currency::of(&code)?)
    }
}

impl laravel::db::JsonElement for Currency {}

/// An amount stored in major units as an exact `numeric` column, with its currency: embed it as
/// `#[embed] price: MajorMoney` for the columns `price_amount` (`DECIMAL`) and `price_currency`.
///
/// Convert with [`MajorMoney::to_money`] (which refuses more decimals than the currency has unless
/// you give a rounding mode) and `MajorMoney::from(money)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, laravel::db::Embed)]
pub struct MajorMoney {
    /// The amount in major units (`150.25`).
    pub amount: Decimal,
    /// The currency.
    pub currency: Currency,
}

impl MajorMoney {
    /// The exact [`Money`]; extra digits (a `numeric(18,3)` column holding EGP) are rounded with
    /// `mode`, or refused with [`Rounding::Unnecessary`].
    ///
    /// # Errors
    ///
    /// [`MoneyError::Inexact`], [`MoneyError::Overflow`].
    pub fn to_money(&self, mode: Rounding) -> Result<Money> {
        Money::from_decimal(&self.amount, self.currency, mode)
    }
}

impl From<Money> for MajorMoney {
    fn from(money: Money) -> Self {
        MajorMoney {
            amount: money.to_decimal(),
            currency: money.currency(),
        }
    }
}

/// Read a legacy amount/currency column pair: a major-unit decimal and whatever text the currency
/// column holds (a code, or a name or symbol written by older code, resolved with
/// [`Currency::resolve`]). An empty currency falls back to `default`.
///
/// ```
/// use money::{Currency, Rounding, db::from_columns};
///
/// let price: laravel::numeric::Decimal = "150.250".parse()?;
/// let money = from_columns(&price, "جنية مصري", Currency::USD, Rounding::Unnecessary)?;
/// assert_eq!(money.to_string(), "150.25 EGP");
/// # Ok::<_, money::MoneyError>(())
/// ```
///
/// # Errors
///
/// [`MoneyError::UnknownCurrency`], [`MoneyError::Inexact`], [`MoneyError::Overflow`].
pub fn from_columns(
    amount: &Decimal,
    currency: &str,
    default: Currency,
    mode: Rounding,
) -> Result<Money> {
    let currency = if currency.trim().is_empty() {
        default
    } else {
        Currency::resolve(currency)?
    };
    Money::from_decimal(amount, currency, mode)
}

/// The values for a legacy amount/currency column pair: the major-unit decimal and the code.
#[must_use]
pub fn to_columns(money: &Money) -> (Decimal, String) {
    (money.to_decimal(), money.currency().code().to_owned())
}
