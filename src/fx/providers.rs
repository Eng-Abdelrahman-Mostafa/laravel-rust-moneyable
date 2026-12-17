//! In-memory rate tables and provider chains.

use std::sync::Arc;

use async_trait::async_trait;
use laravel::time::civil::Date;

use super::{ExchangeRate, RateProvider, not_found};
use crate::{Currency, MoneyError, Result};

/// A table of rates held in memory: configuration, tests, or rates an admin typed in.
///
/// Lookup: the pair itself, then its inverse, then (with [`StaticRates::base`]) a cross rate
/// through the base currency. With a day, the latest rate dated on or before it wins, then an
/// undated one; without a day, an undated rate wins, then the latest dated one.
#[derive(Debug, Clone, Default)]
pub struct StaticRates {
    rates: Vec<ExchangeRate>,
    base: Option<Currency>,
    name: String,
}

impl StaticRates {
    /// An empty table named `"static"`.
    #[must_use]
    pub fn new() -> StaticRates {
        StaticRates {
            rates: Vec::new(),
            base: None,
            name: "static".into(),
        }
    }

    /// Rename the provider.
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Add a rate.
    #[must_use]
    pub fn with(mut self, rate: ExchangeRate) -> Self {
        self.push(rate);
        self
    }

    /// Add a rate.
    pub fn push(&mut self, rate: ExchangeRate) {
        self.rates.push(rate);
    }

    /// Triangulate missing pairs through `base` (USD→EGP and USD→SAR give EGP→SAR).
    #[must_use]
    pub fn base(mut self, base: Currency) -> Self {
        self.base = Some(base);
        self
    }

    /// Every rate in the table.
    #[must_use]
    pub fn rates(&self) -> &[ExchangeRate] {
        &self.rates
    }

    fn direct(&self, from: Currency, to: Currency, on: Option<Date>) -> Option<ExchangeRate> {
        let candidates = self
            .rates
            .iter()
            .filter(|rate| rate.from == from && rate.to == to);
        let pick = |rates: Vec<&ExchangeRate>| -> Option<ExchangeRate> {
            let dated = rates
                .iter()
                .filter(|rate| match (rate.on, on) {
                    (Some(day), Some(limit)) => day <= limit,
                    (Some(_), None) => true,
                    (None, _) => false,
                })
                .max_by_key(|rate| rate.on)
                .copied();
            let undated = rates.iter().find(|rate| rate.on.is_none()).copied();
            match on {
                Some(_) => dated.or(undated),
                None => undated.or(dated),
            }
            .cloned()
        };
        pick(candidates.collect()).or_else(|| {
            pick(
                self.rates
                    .iter()
                    .filter(|rate| rate.from == to && rate.to == from)
                    .collect(),
            )
            .map(|rate| rate.inverse())
        })
    }

    fn lookup(&self, from: Currency, to: Currency, on: Option<Date>) -> Option<ExchangeRate> {
        if from == to {
            return Some(ExchangeRate::identity(from));
        }
        let found = self.direct(from, to, on).or_else(|| {
            let base = self.base?;
            let first = self.direct(from, base, on)?;
            let second = self.direct(base, to, on)?;
            first.then(&second).ok()
        })?;
        Some(if found.provider.is_empty() {
            found.provider(self.name.clone())
        } else {
            found
        })
    }
}

#[async_trait]
impl RateProvider for StaticRates {
    fn name(&self) -> &str {
        &self.name
    }

    async fn rate(&self, from: Currency, to: Currency, on: Option<Date>) -> Result<ExchangeRate> {
        self.lookup(from, to, on)
            .ok_or_else(|| not_found(from, to, on))
    }
}

/// Ask providers in order; the first rate wins. A provider that has no rate passes to the next;
/// one that fails is remembered and passed over, and its error is returned when no provider
/// answers.
#[derive(Clone, Default)]
pub struct ChainRates {
    providers: Vec<Arc<dyn RateProvider>>,
}

impl std::fmt::Debug for ChainRates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self
            .providers
            .iter()
            .map(|provider| provider.name())
            .collect();
        f.debug_struct("ChainRates")
            .field("providers", &names)
            .finish()
    }
}

impl ChainRates {
    /// An empty chain.
    #[must_use]
    pub fn new() -> ChainRates {
        ChainRates::default()
    }

    /// Append a provider.
    #[must_use]
    pub fn then(mut self, provider: impl RateProvider + 'static) -> Self {
        self.providers.push(Arc::new(provider));
        self
    }

    /// Append a shared provider.
    #[must_use]
    pub fn then_shared(mut self, provider: Arc<dyn RateProvider>) -> Self {
        self.providers.push(provider);
        self
    }
}

#[async_trait]
impl RateProvider for ChainRates {
    fn name(&self) -> &str {
        "chain"
    }

    async fn rate(&self, from: Currency, to: Currency, on: Option<Date>) -> Result<ExchangeRate> {
        let mut failure: Option<MoneyError> = None;
        for provider in &self.providers {
            match provider.rate(from, to, on).await {
                Ok(rate) => return Ok(rate),
                Err(MoneyError::RateNotFound { .. }) => {}
                Err(error) => {
                    tracing::warn!(provider = provider.name(), %error, "exchange-rate provider failed");
                    failure.get_or_insert(error);
                }
            }
        }
        Err(failure.unwrap_or_else(|| not_found(from, to, on)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Money, Rounding};

    fn day(text: &str) -> Date {
        text.parse().unwrap()
    }

    fn block<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn latest_on_or_before_a_day() {
        let rates = StaticRates::new()
            .with(
                ExchangeRate::new(Currency::USD, Currency::EGP, "47")
                    .unwrap()
                    .on(day("2026-11-01")),
            )
            .with(
                ExchangeRate::new(Currency::USD, Currency::EGP, "48")
                    .unwrap()
                    .on(day("2026-12-01")),
            )
            .with(ExchangeRate::new(Currency::USD, Currency::EGP, "49").unwrap());
        let at = |on| {
            block(rates.rate(Currency::USD, Currency::EGP, on))
                .unwrap()
                .rate
                .to_string()
        };
        assert_eq!(at(Some(day("2026-11-15"))), "47");
        assert_eq!(at(Some(day("2026-12-25"))), "48");
        assert_eq!(at(Some(day("2026-01-01"))), "49");
        assert_eq!(at(None), "49");
        let inverse =
            block(rates.rate(Currency::EGP, Currency::USD, Some(day("2026-11-02")))).unwrap();
        assert_eq!(inverse.per.to_string(), "47");
        assert_eq!(inverse.provider, "static");
    }

    #[test]
    fn triangulates_through_the_base() {
        let rates = StaticRates::new()
            .base(Currency::USD)
            .with(ExchangeRate::new(Currency::USD, Currency::EGP, "48").unwrap())
            .with(ExchangeRate::new(Currency::USD, Currency::SAR, "3.75").unwrap());
        let rate = block(rates.rate(Currency::SAR, Currency::EGP, None)).unwrap();
        let converted = rate
            .convert(&Money::of("3.75", "SAR").unwrap(), Rounding::Unnecessary)
            .unwrap();
        assert_eq!(converted, Money::of("48", "EGP").unwrap());
        assert!(matches!(
            block(rates.rate(Currency::SAR, Currency::KWD, None)),
            Err(MoneyError::RateNotFound { .. })
        ));
        assert_eq!(
            block(rates.rate(Currency::EGP, Currency::EGP, None))
                .unwrap()
                .rate
                .to_string(),
            "1"
        );
    }

    struct Broken;

    #[async_trait]
    impl RateProvider for Broken {
        fn name(&self) -> &str {
            "broken"
        }

        async fn rate(&self, _: Currency, _: Currency, _: Option<Date>) -> Result<ExchangeRate> {
            Err(MoneyError::Provider {
                provider: "broken".into(),
                message: "down".into(),
            })
        }
    }

    #[test]
    fn chains_fall_through() {
        let chain = ChainRates::new()
            .then(Broken)
            .then(StaticRates::new())
            .then(
                StaticRates::new()
                    .named("backup")
                    .with(ExchangeRate::new(Currency::USD, Currency::EGP, "50").unwrap()),
            );
        let rate = block(chain.rate(Currency::USD, Currency::EGP, None)).unwrap();
        assert_eq!(rate.provider, "backup");
        let missing = block(chain.rate(Currency::USD, Currency::KWD, None));
        assert!(
            matches!(missing, Err(MoneyError::Provider { .. })),
            "the failure is reported"
        );
        let empty = ChainRates::new().then(StaticRates::new());
        assert!(matches!(
            block(empty.rate(Currency::USD, Currency::KWD, None)),
            Err(MoneyError::RateNotFound { .. })
        ));
        assert!(format!("{chain:?}").contains("backup"));
    }
}
