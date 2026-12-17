//! Currency conversion: exchange rates, rate providers, and a converter that rounds to the
//! target currency and returns a snapshot to store with the transaction.
//!
//! ```
//! use money::{Currency, Money, Rounding};
//! use money::fx::{Converter, ExchangeRate, StaticRates};
//!
//! # tokio_test(async {
//! let rates = StaticRates::new().with(ExchangeRate::new(Currency::USD, Currency::EGP, "48.25")?);
//! let converter = Converter::new(rates);
//!
//! let conversion = converter.convert(&Money::of("10", "USD")?, Currency::EGP, None).await?;
//! assert_eq!(conversion.converted.to_string(), "482.50 EGP");
//!
//! // The inverse pair is derived exactly and rounded to the target's exponent.
//! let back = converter.convert(&Money::of("100", "EGP")?, Currency::USD, None).await?;
//! assert_eq!(back.converted.to_string(), "2.07 USD");
//! # Ok::<_, money::MoneyError>(())
//! # });
//! # fn tokio_test<F: std::future::Future<Output = money::Result<()>>>(f: F) {
//! #     tokio::runtime::Runtime::new().unwrap().block_on(f).unwrap();
//! # }
//! ```

mod cached;
#[cfg(feature = "database")]
mod database;
mod http;
mod providers;

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use laravel::numeric::Decimal;
use laravel::time::civil::Date;
use num_bigint::BigInt;
use serde::{Deserialize, Serialize};

pub use cached::CachedRates;
#[cfg(feature = "database")]
pub use database::DatabaseRates;
pub use http::{HttpRates, RatesPayload};
pub use providers::{ChainRates, StaticRates};

use crate::decimal::{from_big, parse_big, pow10, ratio, to_big};
use crate::precise::PreciseMoney;
use crate::{Currency, Money, MoneyBag, MoneyError, Result, Rounding};

/// An exchange rate: `per` units of `from` are worth `rate` units of `to` (major units).
///
/// `per` is 1 for an ordinary quote (`1 USD = 48.25 EGP`). Keeping it lets an inverse
/// (`48.25 EGP = 1 USD`) and a cross rate stay exact decimals instead of a rounded `1/48.25`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ExchangeRate {
    /// The currency converted from.
    pub from: Currency,
    /// The currency converted to.
    pub to: Currency,
    /// Units of `to`…
    pub rate: Decimal,
    /// …per this many units of `from` (1 for an ordinary quote).
    #[serde(default = "one")]
    pub per: Decimal,
    /// The day the rate is for; `None` for a current rate.
    #[serde(default)]
    pub on: Option<Date>,
    /// Who quoted it (`"static"`, `"database"`, `"open.er-api.com"`).
    #[serde(default)]
    pub provider: String,
}

fn one() -> Decimal {
    Decimal::from(1)
}

/// Another name for [`ExchangeRate`].
pub type Rate = ExchangeRate;

impl ExchangeRate {
    /// `1 from = rate to`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Parse`] for a rate that isn't a number, [`MoneyError::Invalid`] for a rate
    /// that isn't positive.
    pub fn new(from: Currency, to: Currency, rate: &str) -> Result<ExchangeRate> {
        ExchangeRate::from_decimal(from, to, from_big(&parse_big(rate)?))
    }

    /// `1 from = rate to`, from the framework decimal.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] for a rate that isn't positive.
    pub fn from_decimal(from: Currency, to: Currency, rate: Decimal) -> Result<ExchangeRate> {
        if to_big(&rate).sign() != bigdecimal::num_bigint::Sign::Plus {
            return Err(MoneyError::invalid("an exchange rate must be positive"));
        }
        Ok(ExchangeRate {
            from,
            to,
            rate,
            per: one(),
            on: None,
            provider: String::new(),
        })
    }

    /// The identity rate of a currency to itself.
    #[must_use]
    pub fn identity(currency: Currency) -> ExchangeRate {
        ExchangeRate {
            from: currency,
            to: currency,
            rate: one(),
            per: one(),
            on: None,
            provider: "identity".into(),
        }
    }

    /// Set the day.
    #[must_use]
    pub fn on(mut self, day: Date) -> Self {
        self.on = Some(day);
        self
    }

    /// Set the provider name.
    #[must_use]
    pub fn provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = provider.into();
        self
    }

    /// The same rate the other way round, exactly.
    #[must_use]
    pub fn inverse(&self) -> ExchangeRate {
        ExchangeRate {
            from: self.to,
            to: self.from,
            rate: self.per.clone(),
            per: self.rate.clone(),
            on: self.on,
            provider: self.provider.clone(),
        }
    }

    /// Chain `self` (A→B) with `next` (B→C) into A→C, exactly. The day is the older of the two.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] when `next` doesn't start where `self` ends.
    pub fn then(&self, next: &ExchangeRate) -> Result<ExchangeRate> {
        if self.to != next.from {
            return Err(MoneyError::mismatch(self.to, next.from));
        }
        let on = match (self.on, next.on) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Ok(ExchangeRate {
            from: self.from,
            to: next.to,
            rate: from_big(&(to_big(&self.rate) * to_big(&next.rate))),
            per: from_big(&(to_big(&self.per) * to_big(&next.per))),
            on,
            provider: if self.provider == next.provider {
                self.provider.clone()
            } else {
                format!("{}+{}", self.provider, next.provider)
            },
        })
    }

    /// Units of `to` for one unit of `from`, to `digits` decimal places (for display).
    #[must_use]
    pub fn value(&self, digits: i64) -> Decimal {
        let value = to_big(&self.rate) / to_big(&self.per);
        from_big(&value.with_scale_round(digits, bigdecimal::RoundingMode::HalfEven))
    }

    /// The exact converted amount, before rounding.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] when `money` isn't in `from`.
    pub fn convert_exact(&self, money: &Money) -> Result<PreciseMoney> {
        if money.currency() != self.from {
            return Err(MoneyError::mismatch(self.from, money.currency()));
        }
        let (rate_num, rate_den) = ratio(&to_big(&self.rate));
        let (per_num, per_den) = ratio(&to_big(&self.per));
        let from_exp = u32::from(self.from.exponent());
        let to_exp = u32::from(self.to.exponent());
        // minor_to = minor_from × (rate / per) × 10^(to_exp − from_exp)
        let numerator: BigInt = BigInt::from(money.minor()) * rate_num * per_den * pow10(to_exp);
        let denominator: BigInt = rate_den * per_num * pow10(from_exp);
        PreciseMoney::from_parts(numerator, denominator, self.to)
    }

    /// Convert `money` and round once to the target currency's exponent.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`], [`MoneyError::Overflow`], [`MoneyError::Inexact`].
    pub fn convert(&self, money: &Money, mode: Rounding) -> Result<Money> {
        self.convert_exact(money)?.round(mode)
    }
}

impl fmt::Display for ExchangeRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} = {} {}", self.per, self.from, self.rate, self.to)?;
        if let Some(day) = self.on {
            write!(f, " ({day})")?;
        }
        Ok(())
    }
}

/// Where exchange rates come from.
#[async_trait]
pub trait RateProvider: Send + Sync {
    /// A short name, recorded on every rate it returns.
    fn name(&self) -> &str;

    /// The rate from `from` to `to`: the latest one, or the latest on or before `on`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::RateNotFound`] when the provider has none, [`MoneyError::Provider`] when it
    /// failed.
    async fn rate(&self, from: Currency, to: Currency, on: Option<Date>) -> Result<ExchangeRate>;
}

#[async_trait]
impl<P: RateProvider + ?Sized> RateProvider for Arc<P> {
    fn name(&self) -> &str {
        (**self).name()
    }

    async fn rate(&self, from: Currency, to: Currency, on: Option<Date>) -> Result<ExchangeRate> {
        (**self).rate(from, to, on).await
    }
}

pub(crate) fn not_found(from: Currency, to: Currency, on: Option<Date>) -> MoneyError {
    MoneyError::RateNotFound {
        from: from.to_string(),
        to: to.to_string(),
        on: on.map(|day| day.to_string()),
    }
}

/// A conversion, as stored with a transaction: what was converted, at which rate, into what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Conversion {
    /// The amount converted.
    pub original: Money,
    /// The result.
    pub converted: Money,
    /// The rate used.
    pub rate: ExchangeRate,
    /// The rounding used.
    pub rounding: Rounding,
}

/// Converts money through a [`RateProvider`], rounding to the target currency's exponent.
#[derive(Clone)]
pub struct Converter {
    provider: Arc<dyn RateProvider>,
    rounding: Rounding,
}

impl fmt::Debug for Converter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Converter")
            .field("provider", &self.provider.name())
            .field("rounding", &self.rounding)
            .finish()
    }
}

impl Converter {
    /// A converter over `provider`, rounding half up.
    #[must_use]
    pub fn new(provider: impl RateProvider + 'static) -> Converter {
        Converter {
            provider: Arc::new(provider),
            rounding: Rounding::HalfUp,
        }
    }

    /// A converter over a shared provider.
    #[must_use]
    pub fn shared(provider: Arc<dyn RateProvider>) -> Converter {
        Converter {
            provider,
            rounding: Rounding::HalfUp,
        }
    }

    /// Use another rounding mode.
    #[must_use]
    pub fn rounding(mut self, rounding: Rounding) -> Self {
        self.rounding = rounding;
        self
    }

    /// The provider.
    #[must_use]
    pub fn provider(&self) -> &Arc<dyn RateProvider> {
        &self.provider
    }

    /// The rate from `from` to `to` (identity for the same currency).
    ///
    /// # Errors
    ///
    /// As [`RateProvider::rate`].
    pub async fn rate(
        &self,
        from: Currency,
        to: Currency,
        on: Option<Date>,
    ) -> Result<ExchangeRate> {
        if from == to {
            return Ok(ExchangeRate::identity(from));
        }
        self.provider.rate(from, to, on).await
    }

    /// Convert `money` into `to` at the latest rate, or the rate of `on`.
    ///
    /// # Errors
    ///
    /// As [`RateProvider::rate`], and [`MoneyError::Overflow`].
    pub async fn convert(
        &self,
        money: &Money,
        to: Currency,
        on: Option<Date>,
    ) -> Result<Conversion> {
        let rate = self.rate(money.currency(), to, on).await?;
        Ok(Conversion {
            original: *money,
            converted: rate.convert(money, self.rounding)?,
            rate,
            rounding: self.rounding,
        })
    }

    /// The total of a bag in one currency: every amount converted exactly, summed, rounded once.
    ///
    /// # Errors
    ///
    /// As [`Converter::convert`].
    pub async fn total(&self, bag: &MoneyBag, to: Currency, on: Option<Date>) -> Result<Money> {
        let mut total = PreciseMoney::zero(to);
        for money in bag.iter() {
            let rate = self.rate(money.currency(), to, on).await?;
            total = total.add(&rate.convert_exact(&money)?)?;
        }
        total.round(self.rounding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usd_egp() -> ExchangeRate {
        ExchangeRate::new(Currency::USD, Currency::EGP, "48.25").unwrap()
    }

    #[test]
    fn conversion_rounds_to_the_target_exponent() {
        let rate = usd_egp();
        assert_eq!(
            rate.convert(&Money::of("1.99", "USD").unwrap(), Rounding::HalfUp)
                .unwrap()
                .minor(),
            9602
        );
        let kwd = ExchangeRate::new(Currency::KWD, Currency::USD, "3.2512").unwrap();
        assert_eq!(
            kwd.convert(&Money::of("1.005", "KWD").unwrap(), Rounding::HalfUp)
                .unwrap()
                .minor(),
            327
        );
        let jpy = ExchangeRate::new(Currency::USD, Currency::JPY, "151.37").unwrap();
        assert_eq!(
            jpy.convert(&Money::of("10", "USD").unwrap(), Rounding::HalfUp)
                .unwrap()
                .minor(),
            1514
        );
        assert!(
            rate.convert(&Money::of("1", "EUR").unwrap(), Rounding::HalfUp)
                .is_err()
        );
    }

    #[test]
    fn inverse_and_cross_rates_are_exact() {
        let inverse = usd_egp().inverse();
        assert_eq!(inverse.from, Currency::EGP);
        let hundred = Money::of("48.25", "EGP").unwrap();
        assert_eq!(
            inverse.convert(&hundred, Rounding::Unnecessary).unwrap(),
            Money::of("1", "USD").unwrap()
        );
        assert_eq!(inverse.value(6).to_string(), "0.020725");
        let eur_usd = ExchangeRate::new(Currency::EUR, Currency::USD, "1.08").unwrap();
        let eur_egp = eur_usd.then(&usd_egp()).unwrap();
        assert_eq!(eur_egp.rate.to_string(), "52.11");
        assert!(usd_egp().then(&eur_usd).is_err());
    }

    #[test]
    fn rates_must_be_positive_and_serialize() {
        assert!(ExchangeRate::new(Currency::USD, Currency::EGP, "0").is_err());
        assert!(ExchangeRate::new(Currency::USD, Currency::EGP, "-1").is_err());
        let rate = usd_egp().on("2026-12-01".parse().unwrap()).provider("cbe");
        let json = serde_json::to_value(&rate).unwrap();
        assert_eq!(json["rate"], "48.25");
        assert_eq!(json["on"], "2026-12-01");
        let back: ExchangeRate = serde_json::from_value(json).unwrap();
        assert_eq!(back, rate);
        assert_eq!(rate.to_string(), "1 USD = 48.25 EGP (2026-12-01)");
    }
}
