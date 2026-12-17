//! Dated rates in the `money_exchange_rates` table.

use async_trait::async_trait;
use laravel::db::{self, Row, Transaction};
use laravel::time::civil::Date;

use super::{ExchangeRate, RateProvider, not_found};
use crate::decimal::{from_big, parse_big};
use crate::{Currency, MoneyError, Result};

/// Rates stored in `money_exchange_rates` (one row per pair, day and provider; rates kept as
/// text so every digit survives on SQLite).
///
/// A lookup returns the latest rate dated on or before the day asked for (any day when none is),
/// then tries the inverse pair. Fill the table with [`DatabaseRates::store`], the `money:rates`
/// command, or an admin screen.
#[derive(Debug, Clone, Default)]
pub struct DatabaseRates {
    provider: Option<String>,
}

impl DatabaseRates {
    /// Rates of every provider (the newest wins).
    #[must_use]
    pub fn new() -> DatabaseRates {
        DatabaseRates::default()
    }

    /// Only rates recorded by `provider`.
    #[must_use]
    pub fn from_provider(provider: impl Into<String>) -> DatabaseRates {
        DatabaseRates {
            provider: Some(provider.into()),
        }
    }

    /// Save a rate, replacing the one of the same pair, day and provider. A rate without a day is
    /// stored for today.
    ///
    /// # Errors
    ///
    /// The database's errors.
    pub async fn store(rate: &ExchangeRate) -> Result<()> {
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
        db::transaction(async move |tx: &mut Transaction<'_>| {
            let now = laravel::now().timestamp();
            db::query!(
                tx,
                "DELETE FROM money_exchange_rates WHERE base = {base} AND quote = {quote} AND effective_on = {day} AND provider = {provider}"
            )
            .delete()
            .await?;
            db::query!(
                tx,
                "INSERT INTO money_exchange_rates (base, quote, rate, per, effective_on, provider, created_at, updated_at) VALUES ({base}, {quote}, {value}, {per}, {day}, {provider}, {now}, {now})"
            )
            .insert()
            .await?;
            Ok(())
        })
        .await?;
        Ok(())
    }

    /// Save many rates.
    ///
    /// # Errors
    ///
    /// The database's errors.
    pub async fn store_all(rates: &[ExchangeRate]) -> Result<()> {
        for rate in rates {
            DatabaseRates::store(rate).await?;
        }
        Ok(())
    }

    async fn find(
        &self,
        from: Currency,
        to: Currency,
        on: Option<Date>,
    ) -> Result<Option<ExchangeRate>> {
        let base = from.code().to_owned();
        let quote = to.code().to_owned();
        let day = on.map_or_else(|| "9999-12-31".to_owned(), |day| day.to_string());
        let row = match &self.provider {
            Some(provider) => {
                db::query!(
                    "SELECT rate, per, effective_on, provider FROM money_exchange_rates WHERE base = {base} AND quote = {quote} AND effective_on <= {day} AND provider = {provider} ORDER BY effective_on DESC, id DESC LIMIT 1"
                )
                .select_one()
                .await?
            }
            None => {
                db::query!(
                    "SELECT rate, per, effective_on, provider FROM money_exchange_rates WHERE base = {base} AND quote = {quote} AND effective_on <= {day} ORDER BY effective_on DESC, id DESC LIMIT 1"
                )
                .select_one()
                .await?
            }
        };
        row.map(|row| read(&row, from, to)).transpose()
    }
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
        if let Some(rate) = self.find(from, to, on).await? {
            return Ok(rate);
        }
        if let Some(rate) = self.find(to, from, on).await? {
            return Ok(rate.inverse());
        }
        Err(not_found(from, to, on))
    }
}
