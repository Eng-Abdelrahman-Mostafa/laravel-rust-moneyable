//! Caching any provider through the framework cache.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use laravel::time::civil::Date;

use super::{ExchangeRate, RateProvider};
use crate::{Currency, MoneyError, Result};

/// Caches another provider's rates in the framework cache (whichever store is configured: Redis,
/// the database, memory), with a long-lived stale copy served when the provider fails.
///
/// The defaults are a 12-hour cache with a 30-day stale fallback.
/// A provider's "no such rate" is not cached and not served stale; only failures are.
#[derive(Clone)]
pub struct CachedRates {
    inner: Arc<dyn RateProvider>,
    ttl: Duration,
    stale: Option<Duration>,
    store: Option<String>,
    prefix: String,
    name: String,
}

impl std::fmt::Debug for CachedRates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedRates")
            .field("inner", &self.inner.name())
            .field("ttl", &self.ttl)
            .field("stale", &self.stale)
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

impl CachedRates {
    /// Cache `inner` for 12 hours, with a 30-day stale copy, in the default store.
    #[must_use]
    pub fn new(inner: impl RateProvider + 'static) -> CachedRates {
        CachedRates::shared(Arc::new(inner))
    }

    /// Cache a shared provider.
    #[must_use]
    pub fn shared(inner: Arc<dyn RateProvider>) -> CachedRates {
        let name = format!("cached:{}", inner.name());
        CachedRates {
            inner,
            ttl: Duration::from_secs(12 * 60 * 60),
            stale: Some(Duration::from_secs(30 * 24 * 60 * 60)),
            store: None,
            prefix: "money:fx".into(),
            name,
        }
    }

    /// How long a rate stays fresh.
    #[must_use]
    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// How long a stale copy is kept for when the provider fails; `None` to never serve stale
    /// rates.
    #[must_use]
    pub fn stale_for(mut self, stale: Option<Duration>) -> Self {
        self.stale = stale;
        self
    }

    /// Use a named cache store instead of the default one.
    #[must_use]
    pub fn store(mut self, store: impl Into<String>) -> Self {
        self.store = Some(store.into());
        self
    }

    /// The cache key prefix (`money:fx`).
    #[must_use]
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    fn key(&self, from: Currency, to: Currency, on: Option<Date>) -> String {
        let day = on.map_or_else(|| "latest".to_owned(), |day| day.to_string());
        format!("{}:{}:{from}:{to}:{day}", self.prefix, self.inner.name())
    }

    async fn get(&self, key: &str) -> Option<ExchangeRate> {
        let result = match &self.store {
            Some(store) => match laravel::cache::store(store) {
                Ok(repository) => repository.get::<ExchangeRate>(key).await,
                Err(error) => Err(error),
            },
            None => laravel::cache::get::<ExchangeRate>(key).await,
        };
        result.unwrap_or_else(|error| {
            tracing::warn!(%error, key, "reading a cached exchange rate failed");
            None
        })
    }

    async fn put(&self, key: &str, rate: &ExchangeRate, ttl: Duration) {
        let result = match &self.store {
            Some(store) => match laravel::cache::store(store) {
                Ok(repository) => repository.put(key, rate, ttl).await,
                Err(error) => Err(error),
            },
            None => laravel::cache::put(key, rate, ttl).await,
        };
        if let Err(error) = result {
            tracing::warn!(%error, key, "caching an exchange rate failed");
        }
    }

    /// Forget the cached rate (fresh and stale) of a pair.
    ///
    /// # Errors
    ///
    /// The cache's errors.
    pub async fn forget(&self, from: Currency, to: Currency, on: Option<Date>) -> Result<()> {
        let key = self.key(from, to, on);
        for key in [key.clone(), format!("{key}:stale")] {
            match &self.store {
                Some(store) => laravel::cache::store(store)?.forget(&key).await?,
                None => laravel::cache::forget(&key).await?,
            };
        }
        Ok(())
    }
}

#[async_trait]
impl RateProvider for CachedRates {
    fn name(&self) -> &str {
        &self.name
    }

    async fn rate(&self, from: Currency, to: Currency, on: Option<Date>) -> Result<ExchangeRate> {
        let key = self.key(from, to, on);
        if let Some(rate) = self.get(&key).await {
            return Ok(rate);
        }
        let stale_key = format!("{key}:stale");
        match self.inner.rate(from, to, on).await {
            Ok(rate) => {
                self.put(&key, &rate, self.ttl).await;
                if let Some(stale) = self.stale {
                    self.put(&stale_key, &rate, stale).await;
                }
                Ok(rate)
            }
            Err(error @ MoneyError::RateNotFound { .. }) => Err(error),
            Err(error) => {
                if self.stale.is_some()
                    && let Some(rate) = self.get(&stale_key).await
                {
                    tracing::warn!(%error, %from, %to, "serving a stale exchange rate");
                    return Ok(rate);
                }
                Err(error)
            }
        }
    }
}
