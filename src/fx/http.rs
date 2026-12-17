//! Rates from an HTTP JSON API, through the framework's HTTP client.

use async_trait::async_trait;
use laravel::time::civil::Date;
use serde_json::Value;

use super::{ExchangeRate, RateProvider, not_found};
use crate::decimal::{from_big, parse_big};
use crate::{Currency, MoneyError, Result};

/// The rates of one base currency, as a JSON API returns them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RatesPayload {
    /// The base currency of the table.
    pub base: Currency,
    /// The day of the table, when the payload states one.
    pub on: Option<Date>,
    /// Every rate of the table: `1 base = rate quote`.
    pub rates: Vec<ExchangeRate>,
}

impl RatesPayload {
    /// Parse the common shapes:
    ///
    /// - open.er-api.com: `{"result": "success", "base_code": "USD", "rates": {"EGP": 48.25}}`
    /// - frankfurter / exchangerate.host: `{"base": "USD", "date": "2026-12-17", "rates": {...}}`
    ///
    /// Numbers are read through their shortest decimal text, so `48.25` is exactly 48.25. Codes
    /// that aren't registered currencies are skipped.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Provider`] for a payload without `rates`, an error `result`, or an unknown
    /// base.
    pub fn parse(provider: &str, body: &Value, base: Option<Currency>) -> Result<RatesPayload> {
        let fail = |message: String| MoneyError::Provider {
            provider: provider.to_owned(),
            message,
        };
        if let Some(result) = body.get("result").and_then(Value::as_str)
            && result != "success"
        {
            let detail = body
                .get("error-type")
                .and_then(Value::as_str)
                .unwrap_or(result);
            return Err(fail(format!("the API answered `{detail}`")));
        }
        let base = match body
            .get("base_code")
            .or_else(|| body.get("base"))
            .and_then(Value::as_str)
        {
            Some(code) => Currency::of(code).map_err(|_| fail(format!("unknown base `{code}`")))?,
            None => base.ok_or_else(|| fail("the payload has no base currency".into()))?,
        };
        let on = body
            .get("date")
            .and_then(Value::as_str)
            .and_then(|text| text.parse::<Date>().ok());
        let table = body
            .get("rates")
            .and_then(Value::as_object)
            .ok_or_else(|| fail("the payload has no `rates` object".into()))?;
        let mut rates = Vec::with_capacity(table.len());
        for (code, value) in table {
            let Ok(quote) = Currency::of(code) else {
                continue;
            };
            let text = match value {
                Value::Number(number) => number.to_string(),
                Value::String(text) => text.clone(),
                _ => continue,
            };
            let Ok(rate) = parse_big(&text) else {
                continue;
            };
            let Ok(mut rate) = ExchangeRate::from_decimal(base, quote, from_big(&rate)) else {
                continue;
            };
            rate.on = on;
            rate.provider = provider.to_owned();
            rates.push(rate);
        }
        Ok(RatesPayload { base, on, rates })
    }

    /// The rate to `quote`.
    #[must_use]
    pub fn get(&self, quote: Currency) -> Option<&ExchangeRate> {
        self.rates.iter().find(|rate| rate.to == quote)
    }
}

/// Rates from a JSON API. The URL may contain `{base}` (the source currency's code) and `{date}`
/// (`YYYY-MM-DD`, for historical tables; `latest` when no day is asked for).
///
/// ```
/// use money::fx::HttpRates;
///
/// let rates = HttpRates::new("https://open.er-api.com/v6/latest/{base}");
/// let historical = HttpRates::new("https://api.frankfurter.app/{date}?from={base}");
/// ```
///
/// Wrap it in [`super::CachedRates`]: every call is a request. Tests fake the responses with
/// `laravel::http::client::fake()`.
#[derive(Debug, Clone)]
pub struct HttpRates {
    url: String,
    name: String,
    token: Option<String>,
}

impl HttpRates {
    /// A provider for a URL template, named after its host.
    #[must_use]
    pub fn new(url: impl Into<String>) -> HttpRates {
        let url = url.into();
        let name = url
            .split("://")
            .nth(1)
            .and_then(|rest| rest.split(['/', '?']).next())
            .unwrap_or("http")
            .to_owned();
        HttpRates {
            url,
            name,
            token: None,
        }
    }

    /// Rename the provider.
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Send a bearer token.
    #[must_use]
    pub fn token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// Fetch the whole table of `base`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Provider`] when the request fails, the status isn't 2xx, or the body isn't a
    /// rates payload.
    pub async fn table(&self, base: Currency, on: Option<Date>) -> Result<RatesPayload> {
        let fail = |message: String| MoneyError::Provider {
            provider: self.name.clone(),
            message,
        };
        let day = on.map_or_else(|| "latest".to_owned(), |day| day.to_string());
        let url = self
            .url
            .replace("{base}", base.code())
            .replace("{date}", &day);
        let mut request = laravel::http::client::get(url).accept_json();
        if let Some(token) = &self.token {
            request = request.token(token);
        }
        let response = request.await.map_err(|error| fail(error.to_string()))?;
        if !response.successful() {
            return Err(fail(format!("HTTP {}", response.status())));
        }
        let body: Value = response.json().map_err(|error| fail(error.to_string()))?;
        RatesPayload::parse(&self.name, &body, Some(base))
    }
}

#[async_trait]
impl RateProvider for HttpRates {
    fn name(&self) -> &str {
        &self.name
    }

    async fn rate(&self, from: Currency, to: Currency, on: Option<Date>) -> Result<ExchangeRate> {
        if from == to {
            return Ok(ExchangeRate::identity(from));
        }
        let table = self.table(from, on).await?;
        table
            .get(to)
            .cloned()
            .ok_or_else(|| not_found(from, to, on))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_open_er_api_and_frankfurter() {
        let open = json!({"result": "success", "base_code": "USD", "rates": {"EGP": 48.25, "SAR": 3.75, "XXX": 1, "USD": 1}});
        let table = RatesPayload::parse("open", &open, None).unwrap();
        assert_eq!(table.base, Currency::USD);
        assert_eq!(table.get(Currency::EGP).unwrap().rate.to_string(), "48.25");
        assert_eq!(table.rates.len(), 3);
        let frank = json!({"base": "EUR", "date": "2026-12-16", "rates": {"USD": "1.0801"}});
        let table = RatesPayload::parse("frankfurter", &frank, None).unwrap();
        assert_eq!(table.on, Some("2026-12-16".parse().unwrap()));
        assert_eq!(table.get(Currency::USD).unwrap().rate.to_string(), "1.0801");
        let error = json!({"result": "error", "error-type": "unsupported-code"});
        assert!(RatesPayload::parse("open", &error, None).is_err());
        assert!(RatesPayload::parse("x", &json!({"rates": {}}), None).is_err());
        assert!(RatesPayload::parse("x", &json!({"base": "USD"}), None).is_err());
        let implied =
            RatesPayload::parse("x", &json!({"rates": {"EGP": 50}}), Some(Currency::USD)).unwrap();
        assert_eq!(implied.base, Currency::USD);
    }

    #[test]
    fn names_itself_after_the_host() {
        assert_eq!(
            HttpRates::new("https://open.er-api.com/v6/latest/{base}").name(),
            "open.er-api.com"
        );
        assert_eq!(
            HttpRates::new("https://api.frankfurter.app/{date}?from={base}").name(),
            "api.frankfurter.app"
        );
        assert_eq!(HttpRates::new("x").named("mine").name(), "mine");
    }
}
