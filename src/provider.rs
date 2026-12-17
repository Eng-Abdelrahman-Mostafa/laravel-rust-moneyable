//! The service provider and the `money:*` console commands.

use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::console::{Console, clap};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

use crate::fx::{CachedRates, ChainRates, Converter, HttpRates, RateProvider, StaticRates};
use crate::overrides::{SettingsProvider, SettingsProviders};
use crate::settings::{FxDriver, MoneyConfig};
use crate::{Currency, MoneyError};

/// A configuration error found while reading the environment, raised at boot.
#[derive(Debug, Clone)]
struct InvalidConfig(String);

/// Registers [`MoneyConfig`] (from `MONEY_*`), custom currencies, the [`Converter`] service, the
/// migrations (with a database backend) and the `money:currencies` and `money:rates` commands.
///
/// ```ignore
/// Application::configure()
///     .with_providers([Provider::new(MoneyServiceProvider::new())])
/// ```
#[derive(Debug, Clone)]
pub struct MoneyServiceProvider {
    migrations: bool,
    settings: Option<SettingsProviders>,
}

impl Default for MoneyServiceProvider {
    fn default() -> Self {
        MoneyServiceProvider::new()
    }
}

impl MoneyServiceProvider {
    /// The provider, with the migrations.
    #[must_use]
    pub fn new() -> MoneyServiceProvider {
        MoneyServiceProvider {
            migrations: true,
            settings: None,
        }
    }

    /// Add a [settings provider](crate::overrides) for [`MoneySettings`](crate::MoneySettings)
    /// (group `money`); later ones win. Without any, the defaults are used
    /// ([`SettingsProviders::defaults`]: the tenant's `data.money` with the `tenancy` feature).
    /// Add [`TenantDataSettings`](crate::overrides::TenantDataSettings) yourself to keep it next
    /// to your own.
    #[must_use]
    pub fn settings(mut self, provider: impl SettingsProvider) -> Self {
        self.settings = Some(self.settings.take().unwrap_or_default().with(provider));
        self
    }

    /// Don't register the migrations (when you copy them into your own).
    #[must_use]
    pub fn without_migrations(mut self) -> Self {
        self.migrations = false;
        self
    }
}

/// The rate provider for a configuration.
#[must_use]
pub fn rate_provider(config: &MoneyConfig) -> Arc<dyn RateProvider> {
    match config.fx_driver {
        FxDriver::None => Arc::new(StaticRates::new().named("none")),
        #[cfg(feature = "database")]
        FxDriver::Database => Arc::new(crate::fx::DatabaseRates::new()),
        #[cfg(not(feature = "database"))]
        FxDriver::Database => {
            tracing::warn!("MONEY_FX_DRIVER=database needs a database backend feature; no rates");
            Arc::new(StaticRates::new().named("none"))
        }
        FxDriver::Http => {
            let http = CachedRates::new(HttpRates::new(config.fx_url.clone())).ttl(config.fx_cache);
            let chain = ChainRates::new().then(http);
            #[cfg(feature = "database")]
            let chain = chain.then(crate::fx::DatabaseRates::new());
            Arc::new(chain)
        }
    }
}

impl ServiceProvider for MoneyServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        if config.get::<MoneyConfig>().is_some() {
            return;
        }
        match MoneyConfig::from_env(env) {
            Ok(section) => {
                config.set(section);
            }
            Err(error) => {
                config.set(MoneyConfig::default());
                config.set(InvalidConfig(error.to_string()));
            }
        }
    }

    fn register(&self, app: &mut Registrar) {
        app.singleton(|container: Container| async move {
            let config = container.config().section::<MoneyConfig>().clone();
            Ok(Converter::shared(rate_provider(&config)).rounding(config.rounding))
        });
        let settings = self
            .settings
            .clone()
            .unwrap_or_else(SettingsProviders::defaults);
        app.singleton(move |_container: Container| {
            let settings = settings.clone();
            async move { Ok(settings) }
        });
        #[cfg(feature = "database")]
        if self.migrations {
            app.migrations().add(crate::migrations::all());
        }
        let commands = app.commands();
        commands.add::<ListCurrencies>();
        commands.add::<FetchRates>();
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        if let Some(InvalidConfig(message)) = app.config().get::<InvalidConfig>() {
            return Err(
                MoneyError::invalid(format!("invalid money configuration: {message}")).into(),
            );
        }
        for info in &app.config().section::<MoneyConfig>().currencies {
            Currency::register(info.clone())?;
        }
        Ok(())
    }
}

/// List the registered currencies.
#[derive(Debug, clap::Parser)]
#[command(name = "money:currencies")]
pub struct ListCurrencies {
    /// Only codes, names or symbols containing this text.
    search: Option<String>,
}

#[laravel::console::command]
impl ListCurrencies {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let needle = self.search.as_deref().map(str::to_lowercase);
        let rows: Vec<[String; 6]> = Currency::all()
            .into_iter()
            .filter(|info| {
                needle.as_ref().is_none_or(|needle| {
                    [
                        Some(info.currency.code()),
                        Some(info.name.as_str()),
                        info.name_ar.as_deref(),
                        Some(info.symbol.as_str()),
                        info.symbol_ar.as_deref(),
                    ]
                    .into_iter()
                    .flatten()
                    .any(|text| text.to_lowercase().contains(needle.as_str()))
                })
            })
            .map(|info| {
                [
                    info.currency.code().to_owned(),
                    info.numeric
                        .map_or_else(String::new, |numeric| format!("{numeric:03}")),
                    info.currency.exponent().to_string(),
                    info.name.clone(),
                    info.symbol.clone(),
                    info.symbol_ar.clone().unwrap_or_default(),
                ]
            })
            .collect();
        let count = rows.len();
        console.table(
            ["Code", "Numeric", "Digits", "Name", "Symbol", "Arabic"],
            rows,
        );
        console.info(format!("{count} currencies"));
        Ok(())
    }
}

/// Fetch exchange rates through the configured provider and print them (and store them with
/// `--store`).
#[derive(Debug, clap::Parser)]
#[command(name = "money:rates")]
pub struct FetchRates {
    /// The base currency (defaults to MONEY_CURRENCY).
    base: Option<String>,
    /// Quote currencies, comma separated (`USD,SAR`).
    #[arg(long, value_delimiter = ',')]
    to: Vec<String>,
    /// The day (`YYYY-MM-DD`), for historical rates.
    #[arg(long)]
    date: Option<String>,
    /// Save the rates in `money_exchange_rates`.
    #[arg(long)]
    store: bool,
    /// Whose rates `--store` writes: `current` (default), `central` or `tenant:<id>`.
    #[arg(long, default_value = "current")]
    scope: String,
}

#[laravel::console::command]
impl FetchRates {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let config = laravel::config().section::<MoneyConfig>().clone();
        let base = match &self.base {
            Some(code) => Currency::resolve(code)?,
            None => config.currency,
        };
        let on = self
            .date
            .as_deref()
            .map(str::parse::<laravel::time::civil::Date>)
            .transpose()
            .map_err(|error| MoneyError::invalid(format!("--date: {error}")))?;
        let quotes: Vec<Currency> = self
            .to
            .iter()
            .map(|code| Currency::resolve(code))
            .collect::<Result<_, _>>()?;
        let converter = laravel::container::resolve::<Converter>().await?;
        let mut rates = Vec::with_capacity(quotes.len());
        let mut rows = Vec::with_capacity(quotes.len());
        for quote in quotes {
            match converter.rate(base, quote, on).await {
                Ok(rate) => {
                    rows.push([
                        format!("{base}/{quote}"),
                        rate.value(6).to_string(),
                        rate.on.map_or_else(String::new, |day| day.to_string()),
                        rate.provider.clone(),
                    ]);
                    rates.push(rate);
                }
                Err(error) => console.warn(format!("{base}/{quote}: {error}")),
            }
        }
        console.table(["Pair", "Rate", "Day", "Provider"], rows);
        if self.store {
            #[cfg(feature = "database")]
            {
                let scope = crate::Scope::parse(&self.scope)?;
                crate::fx::DatabaseRates::new()
                    .scope(scope.clone())
                    .put_all(&rates)
                    .await?;
                console.info(format!(
                    "{} rates stored for {}",
                    rates.len(),
                    scope.owner()
                ));
            }
            #[cfg(not(feature = "database"))]
            return Err(MoneyError::invalid("--store needs a database backend feature").into());
        }
        Ok(())
    }
}
