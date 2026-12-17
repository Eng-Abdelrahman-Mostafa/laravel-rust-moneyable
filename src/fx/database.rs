//! Dated rates in the `money_exchange_rates` table.

use async_trait::async_trait;
use laravel::db::{self, Row, Transaction};
use laravel::time::civil::Date;

use super::{ExchangeRate, RateProvider, not_found};
use crate::decimal::{from_big, parse_big};
use crate::scope::Scope;
use crate::{Currency, MoneyError, Result};

/// Rates stored in `money_exchange_rates` (one row per pair, day, provider and owner; rates kept as
/// text so every digit survives on SQLite).
///
/// A lookup returns the latest rate dated on or before the day asked for (any day when none is),
/// then tries the inverse pair. Fill the table with [`DatabaseRates::put`], the `money:rates`
/// command, or an admin screen.
///
/// Rates belong to an owner ([`Scope`]): the central application's rates and each tenant's own.
/// A tenant's lookup uses the tenant's rates first and falls back to the central rates (turn that
/// off with [`DatabaseRates::without_central_fallback`]).
#[derive(Debug, Clone)]
pub struct DatabaseRates {
    provider: Option<String>,
    scope: Scope,
    central_fallback: bool,
}

impl Default for DatabaseRates {
    fn default() -> Self {
        DatabaseRates {
            provider: None,
            scope: Scope::Current,
            central_fallback: true,
        }
    }
}

impl DatabaseRates {
    /// Rates of every provider (the newest wins), of the current owner.
    #[must_use]
    pub fn new() -> DatabaseRates {
        DatabaseRates::default()
    }

    /// Only rates recorded by `provider`.
    #[must_use]
    pub fn from_provider(provider: impl Into<String>) -> DatabaseRates {
        DatabaseRates {
            provider: Some(provider.into()),
            ..DatabaseRates::default()
        }
    }

    /// Whose rates: [`Scope::Current`] (default), [`Scope::Central`] or a tenant's.
    #[must_use]
    pub fn scope(mut self, scope: Scope) -> DatabaseRates {
        self.scope = scope;
        self
    }

    /// Don't fall back to the central rates when a tenant has no rate of its own.
    #[must_use]
    pub fn without_central_fallback(mut self) -> DatabaseRates {
        self.central_fallback = false;
        self
    }

    /// Save a rate for the current owner. See [`DatabaseRates::put`].
    ///
    /// # Errors
    ///
    /// The database's errors.
    pub async fn store(rate: &ExchangeRate) -> Result<()> {
        DatabaseRates::new().put(rate).await
    }

    /// Save many rates for the current owner.
    ///
    /// # Errors
    ///
    /// The database's errors.
    pub async fn store_all(rates: &[ExchangeRate]) -> Result<()> {
        DatabaseRates::new().put_all(rates).await
    }

    /// Save a rate for this store's owner, replacing the one of the same pair, day and provider.
    /// A rate without a day is stored for today.
    ///
    /// # Errors
    ///
    /// The database's errors.
    pub async fn put(&self, rate: &ExchangeRate) -> Result<()> {
        let base = rate.from.code().to_owned();
        let quote = rate.to.code().to_owned();
        let value = rate.rate.to_string();
        let per = rate.per.to_string();
        let day = rate.on.unwrap_or_else(laravel::time::today).to_string();
        let provider = if rate.provider.is_empty() {
            "manual".to_owned()
        } else {
            rate.provider.clone()
        };
        let owner = self.scope.owner().key().to_owned();
        self.scope
            .run(async move {
                db::transaction(async move |tx: &mut Transaction<'_>| {
                    let now = laravel::now().timestamp();
                    db::query!(
                        tx,
                        "DELETE FROM money_exchange_rates WHERE tenant_id = {owner} AND base = {base} AND quote = {quote} AND effective_on = {day} AND provider = {provider}"
                    )
                    .delete()
                    .await?;
                    db::query!(
                        tx,
                        "INSERT INTO money_exchange_rates (tenant_id, base, quote, rate, per, effective_on, provider, created_at, updated_at) VALUES ({owner}, {base}, {quote}, {value}, {per}, {day}, {provider}, {now}, {now})"
                    )
                    .insert()
                    .await?;
                    Ok(())
                })
                .await
            })
            .await??;
        Ok(())
    }

    /// Save many rates for this store's owner.
    ///
    /// # Errors
    ///
    /// The database's errors.
    pub async fn put_all(&self, rates: &[ExchangeRate]) -> Result<()> {
        for rate in rates {
            self.put(rate).await?;
        }
        Ok(())
    }

    /// The rate of `from`→`to` (or its inverse) stored for `scope`'s owner.
    async fn lookup(
        &self,
        scope: &Scope,
        from: Currency,
        to: Currency,
        on: Option<Date>,
    ) -> Result<Option<ExchangeRate>> {
        let owner = scope.owner().key().to_owned();
        let provider = self.provider.clone();
        scope
            .run(async move {
                if let Some(rate) = find(&owner, provider.as_deref(), from, to, on).await? {
                    return Ok(Some(rate));
                }
                Ok(find(&owner, provider.as_deref(), to, from, on)
                    .await?
                    .map(|rate| rate.inverse()))
            })
            .await?
    }
}

async fn find(
    owner: &str,
    provider: Option<&str>,
    from: Currency,
    to: Currency,
    on: Option<Date>,
) -> Result<Option<ExchangeRate>> {
    let owner = owner.to_owned();
    let base = from.code().to_owned();
    let quote = to.code().to_owned();
    let day = on.map_or_else(|| "9999-12-31".to_owned(), |day| day.to_string());
    let row = match provider {
        Some(provider) => {
            let provider = provider.to_owned();
            db::query!(
                "SELECT rate, per, effective_on, provider FROM money_exchange_rates WHERE tenant_id = {owner} AND base = {base} AND quote = {quote} AND effective_on <= {day} AND provider = {provider} ORDER BY effective_on DESC, id DESC LIMIT 1"
            )
            .select_one()
            .await?
        }
        None => {
            db::query!(
                "SELECT rate, per, effective_on, provider FROM money_exchange_rates WHERE tenant_id = {owner} AND base = {base} AND quote = {quote} AND effective_on <= {day} ORDER BY effective_on DESC, id DESC LIMIT 1"
            )
            .select_one()
            .await?
        }
    };
    row.map(|row| read(&row, from, to)).transpose()
}

fn read(row: &Row, from: Currency, to: Currency) -> Result<ExchangeRate> {
    let text = |column: &str| -> Result<String> { Ok(row.try_get::<String>(column)?) };
    let corrupt = |message: String| MoneyError::Provider {
        provider: "database".into(),
        message,
    };
    let rate = from_big(&parse_big(&text("rate")?).map_err(|error| corrupt(error.to_string()))?);
    let per = from_big(&parse_big(&text("per")?).map_err(|error| corrupt(error.to_string()))?);
    let on = text("effective_on")?
        .parse::<Date>()
        .map_err(|error| corrupt(error.to_string()))?;
    let mut exchange = ExchangeRate::from_decimal(from, to, rate)?;
    exchange.per = per;
    exchange.on = Some(on);
    exchange.provider = text("provider")?;
    Ok(exchange)
}

#[async_trait]
impl RateProvider for DatabaseRates {
    fn name(&self) -> &str {
        self.provider.as_deref().unwrap_or("database")
    }

    async fn rate(&self, from: Currency, to: Currency, on: Option<Date>) -> Result<ExchangeRate> {
        if from == to {
            return Ok(ExchangeRate::identity(from));
        }
        if let Some(rate) = self.lookup(&self.scope, from, to, on).await? {
            return Ok(rate);
        }
        if self.central_fallback
            && !self.scope.owner().is_central()
            && let Some(rate) = self.lookup(&Scope::Central, from, to, on).await?
        {
            return Ok(rate);
        }
        Err(not_found(from, to, on))
    }
}
