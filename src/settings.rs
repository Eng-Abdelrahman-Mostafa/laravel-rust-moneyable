//! Configuration (from the environment) and the effective settings (per tenant with the `tenancy`
//! feature).

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::currency::CurrencyInfo;
use crate::format::Locale;
use crate::overrides::SettingsProviders;
use crate::pricing::Pricer;
use crate::scope::{Owner, Scope};
use crate::tax::{TaxCharge, TaxPolicy, TaxRules, presets};
use crate::{Currency, MoneyError, Result, Rounding};

/// Where the converter gets its rates.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FxDriver {
    /// No conversion (every conversion is `RateNotFound`).
    #[default]
    None,
    /// The `money_exchange_rates` table.
    Database,
    /// An HTTP JSON API (`MONEY_FX_URL`), cached, with the database as fallback when the
    /// `database` feature is on.
    Http,
}

/// The `money` configuration section.
///
/// | Variable | Default | Meaning |
/// |---|---|---|
/// | `MONEY_CURRENCY` | `EGP` | default currency (codes, symbols and names are accepted) |
/// | `MONEY_LOCALE` | `en` | `en` or `ar` (`ar-EG`, `ar_SA` …) |
/// | `MONEY_ROUNDING` | `half_up` | rounding mode |
/// | `MONEY_PRICES_INCLUDE_TAX` | `false` | prices are tax-inclusive |
/// | `MONEY_TAX_PRESET` | `none` | `eg_vat`, `sa_vat`, `ae_vat` or `none` |
/// | `MONEY_TAX_REGION` | — | the region taxes are chosen for (`EG`) |
/// | `MONEY_TAX_REGISTERED` | `true` | charge tax only when registered for tax |
/// | `MONEY_CURRENCIES` | — | custom currencies: `PTS:0:Points,TOKEN:2:Token` |
/// | `MONEY_FX_DRIVER` | `none` | `none`, `database` or `http` |
/// | `MONEY_FX_URL` | open.er-api.com | URL template with `{base}` and `{date}` |
/// | `MONEY_FX_CACHE_SECONDS` | `43200` | how long fetched rates are cached |
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MoneyConfig {
    /// The default currency.
    pub currency: Currency,
    /// The default locale.
    pub locale: Locale,
    /// The default rounding mode.
    pub rounding: Rounding,
    /// Whether prices include tax.
    pub prices_include_tax: bool,
    /// The tax preset name.
    pub tax_preset: String,
    /// The tax region.
    pub tax_region: Option<String>,
    /// Whether the seller is registered for tax.
    pub tax_registered: bool,
    /// Custom currencies registered at boot.
    pub currencies: Vec<CurrencyInfo>,
    /// The rate source.
    pub fx_driver: FxDriver,
    /// The HTTP rate URL template.
    pub fx_url: String,
    /// How long rates are cached.
    pub fx_cache: Duration,
}

impl Default for MoneyConfig {
    fn default() -> Self {
        MoneyConfig {
            currency: Currency::EGP,
            locale: Locale::En,
            rounding: Rounding::HalfUp,
            prices_include_tax: false,
            tax_preset: "none".into(),
            tax_region: None,
            tax_registered: true,
            currencies: Vec::new(),
            fx_driver: FxDriver::None,
            fx_url: "https://open.er-api.com/v6/latest/{base}".into(),
            fx_cache: Duration::from_secs(12 * 60 * 60),
        }
    }
}

fn truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

impl MoneyConfig {
    /// Read the section from variables (`MONEY_*`), through any lookup.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] naming the variable that doesn't parse.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<MoneyConfig> {
        let mut config = MoneyConfig::default();
        let get = |key: &str| {
            get(key)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let bad = |key: &str, error: &dyn std::fmt::Display| {
            MoneyError::invalid(format!("{key}: {error}"))
        };
        // Custom currencies first, so MONEY_CURRENCY may name one.
        if let Some(list) = get("MONEY_CURRENCIES") {
            for item in list
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
            {
                let mut parts = item.split(':');
                let code = parts.next().unwrap_or_default();
                let exponent = parts
                    .next()
                    .unwrap_or("2")
                    .parse::<u8>()
                    .map_err(|error| bad("MONEY_CURRENCIES", &error))?;
                let mut info = CurrencyInfo::new(code, exponent)
                    .map_err(|error| bad("MONEY_CURRENCIES", &error))?;
                if let Some(name) = parts.next() {
                    info = info.name(name);
                }
                config.currencies.push(info);
            }
        }
        if let Some(code) = get("MONEY_CURRENCY") {
            config.currency = match config
                .currencies
                .iter()
                .find(|info| info.currency.code().eq_ignore_ascii_case(&code))
            {
                Some(info) => info.currency,
                None => Currency::resolve(&code).map_err(|error| bad("MONEY_CURRENCY", &error))?,
            };
        }
        if let Some(locale) = get("MONEY_LOCALE") {
            config.locale = Locale::from_tag(&locale);
        }
        if let Some(mode) = get("MONEY_ROUNDING") {
            config.rounding = mode
                .parse()
                .map_err(|error| bad("MONEY_ROUNDING", &error))?;
        }
        if let Some(value) = get("MONEY_PRICES_INCLUDE_TAX") {
            config.prices_include_tax = truthy(&value);
        }
        if let Some(preset) = get("MONEY_TAX_PRESET") {
            if presets::by_name(&preset).is_none() {
                return Err(bad(
                    "MONEY_TAX_PRESET",
                    &format!("unknown preset `{preset}`"),
                ));
            }
            config.tax_preset = preset;
        }
        config.tax_region = get("MONEY_TAX_REGION");
        if let Some(value) = get("MONEY_TAX_REGISTERED") {
            config.tax_registered = truthy(&value);
        }
        if let Some(driver) = get("MONEY_FX_DRIVER") {
            config.fx_driver = match driver.to_ascii_lowercase().as_str() {
                "none" | "off" => FxDriver::None,
                "database" | "db" => FxDriver::Database,
                "http" => FxDriver::Http,
                other => return Err(bad("MONEY_FX_DRIVER", &format!("unknown driver `{other}`"))),
            };
        }
        if let Some(url) = get("MONEY_FX_URL") {
            config.fx_url = url;
        }
        if let Some(seconds) = get("MONEY_FX_CACHE_SECONDS") {
            let seconds = seconds
                .parse::<u64>()
                .map_err(|error| bad("MONEY_FX_CACHE_SECONDS", &error))?;
            config.fx_cache = Duration::from_secs(seconds);
        }
        Ok(config)
    }

    /// Read the section from the framework's environment.
    ///
    /// # Errors
    ///
    /// As [`MoneyConfig::from_lookup`].
    pub fn from_env(env: &laravel::config::Env) -> Result<MoneyConfig> {
        MoneyConfig::from_lookup(|key| env.get::<String>(key))
    }
}

/// The settings in effect for an owner: the configuration, overridden by the
/// [settings providers](crate::overrides) of group [`GROUP`] (`money`).
///
/// The settings are `currency`, `locale`, `rounding`, `prices_include_tax`, `tax_preset`,
/// `tax_region`, `tax_registered` and `tax_rules` (a list of [`TaxRule`](crate::TaxRule)s that
/// replaces the preset):
///
/// ```json
/// { "currency": "SAR", "locale": "ar", "tax_preset": "sa_vat", "tax_region": "SA" }
/// ```
///
/// [`MoneySettings::resolve`] reads them for any [`Scope`]; [`MoneySettings::current`] is the
/// synchronous answer for the current scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MoneySettings {
    /// The currency.
    pub currency: Currency,
    /// The locale.
    pub locale: Locale,
    /// The rounding mode.
    pub rounding: Rounding,
    /// Whether prices include tax.
    pub prices_include_tax: bool,
    /// The tax preset.
    pub tax_preset: String,
    /// The tax region.
    pub tax_region: Option<String>,
    /// Whether the seller is registered for tax.
    pub tax_registered: bool,
    /// Custom tax rules replacing the preset's (a tenant's own taxes), `None` for the preset.
    #[serde(default)]
    pub tax_rules: Option<TaxRules>,
}

/// The settings group of this crate in [settings providers](crate::overrides).
pub const GROUP: &str = "money";

impl Default for MoneySettings {
    fn default() -> Self {
        MoneySettings::from_config(&MoneyConfig::default())
    }
}

impl MoneySettings {
    /// The settings of a configuration.
    #[must_use]
    pub fn from_config(config: &MoneyConfig) -> MoneySettings {
        MoneySettings {
            currency: config.currency,
            locale: config.locale,
            rounding: config.rounding,
            prices_include_tax: config.prices_include_tax,
            tax_preset: config.tax_preset.clone(),
            tax_region: config.tax_region.clone(),
            tax_registered: config.tax_registered,
            tax_rules: None,
        }
    }

    /// The settings of `scope`'s owner: the application's `MoneyConfig`, then the central values
    /// of the registered [`SettingsProviders`], then (for a tenant) the tenant's values except
    /// centrally locked keys. Outside an application: defaults, then the tenant's `data.money`
    /// with the `tenancy` feature.
    ///
    /// # Errors
    ///
    /// A provider's error, or [`MoneyError::Invalid`] naming a stored value that doesn't parse.
    pub async fn resolve(scope: &Scope) -> Result<MoneySettings> {
        let owner = scope.owner();
        let (config, providers) = if crate::clock::in_app() {
            let config = laravel::config()
                .get::<MoneyConfig>()
                .cloned()
                .unwrap_or_default();
            let providers = match laravel::container::resolve::<SettingsProviders>().await {
                Ok(providers) => (*providers).clone(),
                Err(_) => SettingsProviders::defaults(),
            };
            (config, providers)
        } else {
            (MoneyConfig::default(), SettingsProviders::defaults())
        };
        MoneySettings::resolve_with(&config, &providers, &owner).await
    }

    /// The settings of `owner` from an explicit configuration and providers.
    ///
    /// # Errors
    ///
    /// As [`MoneySettings::resolve`].
    pub async fn resolve_with(
        config: &MoneyConfig,
        providers: &SettingsProviders,
        owner: &Owner,
    ) -> Result<MoneySettings> {
        let mut settings = MoneySettings::from_config(config);
        let overrides = providers.resolve(owner, GROUP).await?;
        if !overrides.is_empty() {
            settings.apply(&Value::Object(overrides))?;
        }
        Ok(settings)
    }

    /// The settings in effect now, without waiting: inside a tenant scope, what
    /// [`SettingsBootstrapper`] resolved when the scope started; otherwise the application's
    /// `MoneyConfig` (defaults outside an application), then the current tenant's `data.money`.
    /// Use [`MoneySettings::resolve`] for database-backed central values.
    #[must_use]
    pub fn current() -> MoneySettings {
        #[cfg(feature = "tenancy")]
        if let Some(settings) = tenancy::scoped::<MoneySettings>() {
            return (*settings).clone();
        }
        let config = if crate::clock::in_app() {
            laravel::config()
                .get::<MoneyConfig>()
                .cloned()
                .unwrap_or_default()
        } else {
            MoneyConfig::default()
        };
        #[allow(unused_mut)]
        let mut settings = MoneySettings::from_config(&config);
        #[cfg(feature = "tenancy")]
        if let Some(tenant) = tenancy::current()
            && let Some(overrides) = tenant.data.get("money")
            && let Err(error) = settings.apply(overrides)
        {
            tracing::warn!(tenant = %tenant.id, %error, "ignoring invalid money settings of the tenant");
        }
        settings
    }

    /// Apply overrides from a JSON object (unknown keys are ignored; nothing changes when a value
    /// is invalid).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] naming the key whose value doesn't parse.
    pub fn apply(&mut self, overrides: &Value) -> Result<()> {
        let Some(object) = overrides.as_object() else {
            return Err(MoneyError::invalid("money settings must be a JSON object"));
        };
        let mut next = self.clone();
        let text = |key: &str| object.get(key).and_then(Value::as_str);
        let flag = |key: &str| -> Result<Option<bool>> {
            match object.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Bool(value)) => Ok(Some(*value)),
                Some(Value::String(value)) => Ok(Some(truthy(value))),
                Some(Value::Number(value)) => Ok(Some(value.as_i64() != Some(0))),
                Some(_) => Err(MoneyError::invalid(format!(
                    "money.{key} must be a boolean"
                ))),
            }
        };
        if let Some(currency) = text("currency") {
            next.currency = Currency::resolve(currency)
                .map_err(|error| MoneyError::invalid(format!("money.currency: {error}")))?;
        }
        if let Some(locale) = text("locale") {
            next.locale = Locale::from_tag(locale);
        }
        if let Some(rounding) = text("rounding") {
            next.rounding = rounding
                .parse()
                .map_err(|error| MoneyError::invalid(format!("money.rounding: {error}")))?;
        }
        if let Some(value) = flag("prices_include_tax")? {
            next.prices_include_tax = value;
        }
        if let Some(preset) = text("tax_preset") {
            if presets::by_name(preset).is_none() {
                return Err(MoneyError::invalid(format!(
                    "money.tax_preset: unknown preset `{preset}`"
                )));
            }
            next.tax_preset = preset.to_owned();
        }
        if let Some(region) = object.get("tax_region") {
            next.tax_region = region.as_str().map(str::to_owned);
        }
        if let Some(value) = flag("tax_registered")? {
            next.tax_registered = value;
        }
        match object.get("tax_rules") {
            None => {}
            Some(Value::Null) => next.tax_rules = None,
            Some(rules) => {
                next.tax_rules =
                    Some(serde_json::from_value(rules.clone()).map_err(|error| {
                        MoneyError::invalid(format!("money.tax_rules: {error}"))
                    })?);
            }
        }
        *self = next;
        Ok(())
    }

    /// The tax rules: the custom `tax_rules` when set, else the preset's.
    #[must_use]
    pub fn tax_rules(&self) -> TaxRules {
        match &self.tax_rules {
            Some(rules) => rules.clone(),
            None => presets::by_name(&self.tax_preset).unwrap_or_default(),
        }
    }

    /// The tax policy.
    #[must_use]
    pub fn tax_policy(&self) -> TaxPolicy {
        let policy = if self.prices_include_tax {
            TaxPolicy::inclusive()
        } else {
            TaxPolicy::exclusive()
        };
        policy
            .mode(self.rounding)
            .charge(TaxCharge::WhenRegistered {
                registered: self.tax_registered,
            })
    }

    /// A pricer with these settings (currency, taxes, region, policy).
    #[must_use]
    pub fn pricer(&self) -> Pricer {
        let pricer = Pricer::new(self.currency)
            .taxes(self.tax_rules())
            .policy(self.tax_policy());
        match &self.tax_region {
            Some(region) => pricer.region(region.clone()),
            None => pricer,
        }
    }
}

/// A laravel-rust-tenants bootstrapper that resolves the tenant's [`MoneySettings`] (every
/// provider, database ones included) when a tenant scope starts, so the synchronous
/// [`MoneySettings::current`] sees them. `tenancy` feature.
///
/// Register it after the database bootstrapper:
/// `builder.default_bootstrappers().bootstrapper(money::settings::SettingsBootstrapper::new())`.
/// When the settings can't be read (a tenant database without the settings table yet, while
/// `tenants:migrate` creates it) the scope still starts; `current()` then falls back to the
/// configuration and the tenant's `data.money`, and a warning is logged.
#[cfg(feature = "tenancy")]
#[derive(Debug, Clone, Copy, Default)]
pub struct SettingsBootstrapper;

#[cfg(feature = "tenancy")]
impl SettingsBootstrapper {
    /// The bootstrapper.
    #[must_use]
    pub fn new() -> SettingsBootstrapper {
        SettingsBootstrapper
    }
}

#[cfg(feature = "tenancy")]
#[async_trait::async_trait]
impl tenancy::Bootstrapper for SettingsBootstrapper {
    fn name(&self) -> &'static str {
        "money_settings"
    }

    async fn bootstrap(
        &self,
        tenant: &tenancy::Tenant,
        scope: &mut tenancy::Scope,
    ) -> tenancy::Result<()> {
        let id = tenant.id.to_string();
        let connection = scope.connection().map(str::to_owned);
        let resolved = crate::scope::while_bootstrapping(
            id.clone(),
            connection,
            MoneySettings::resolve(&Scope::Tenant(id.clone())),
        )
        .await;
        match resolved {
            Ok(settings) => scope.insert(settings),
            Err(error) => {
                tracing::warn!(tenant = %id, %error, "could not resolve the tenant's money settings; using the configuration");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn config_from_variables() {
        let config = MoneyConfig::from_lookup(lookup(&[
            ("MONEY_CURRENCIES", "PTS:0:Points, STAR:1"),
            ("MONEY_CURRENCY", "ج.م"),
            ("MONEY_LOCALE", "ar-EG"),
            ("MONEY_ROUNDING", "bankers"),
            ("MONEY_PRICES_INCLUDE_TAX", "yes"),
            ("MONEY_TAX_PRESET", "eg_vat"),
            ("MONEY_TAX_REGION", "EG"),
            ("MONEY_TAX_REGISTERED", "0"),
            ("MONEY_FX_DRIVER", "http"),
            ("MONEY_FX_CACHE_SECONDS", "60"),
        ]))
        .unwrap();
        assert_eq!(config.currency, Currency::EGP);
        assert_eq!(config.locale, Locale::Ar);
        assert_eq!(config.rounding, Rounding::HalfEven);
        assert!(config.prices_include_tax);
        assert!(!config.tax_registered);
        assert_eq!(config.currencies.len(), 2);
        assert_eq!(config.currencies[0].currency.exponent(), 0);
        assert_eq!(config.fx_driver, FxDriver::Http);
        assert_eq!(config.fx_cache, Duration::from_secs(60));
        let points = MoneyConfig::from_lookup(lookup(&[
            ("MONEY_CURRENCIES", "PTS:0"),
            ("MONEY_CURRENCY", "pts"),
        ]))
        .unwrap();
        assert_eq!(points.currency.code(), "PTS");
        for (key, value) in [
            ("MONEY_ROUNDING", "sideways"),
            ("MONEY_TAX_PRESET", "mars"),
            ("MONEY_FX_DRIVER", "pigeon"),
            ("MONEY_FX_CACHE_SECONDS", "soon"),
            ("MONEY_CURRENCY", "nope"),
            ("MONEY_CURRENCIES", "X:z"),
        ] {
            assert!(
                MoneyConfig::from_lookup(lookup(&[(key, value)])).is_err(),
                "{key}"
            );
        }
        assert_eq!(
            MoneyConfig::from_lookup(|_| None).unwrap(),
            MoneyConfig::default()
        );
    }

    #[test]
    fn overrides_and_derived_policy() {
        let mut settings = MoneySettings::default();
        settings
            .apply(&json!({"currency": "ريال سعودي", "locale": "ar", "tax_preset": "sa_vat", "tax_region": "SA", "prices_include_tax": true, "tax_registered": "true", "extra": 1}))
            .unwrap();
        assert_eq!(settings.currency, Currency::SAR);
        assert_eq!(settings.locale, Locale::Ar);
        assert!(settings.prices_include_tax);
        let before = settings.clone();
        assert!(
            settings
                .apply(&json!({"currency": "USD", "rounding": "sideways"}))
                .is_err()
        );
        assert_eq!(settings, before, "nothing changes on error");
        assert!(settings.apply(&json!("SAR")).is_err());
        assert!(settings.apply(&json!({"prices_include_tax": []})).is_err());
        let breakdown = settings
            .pricer()
            .price(&[crate::pricing::LineItem::new(
                "a",
                "A",
                crate::Money::of("115", "SAR").unwrap(),
                1,
            )])
            .unwrap();
        assert_eq!(breakdown.tax_total, crate::Money::of("15", "SAR").unwrap());
        settings.apply(&json!({"tax_registered": false})).unwrap();
        assert!(!settings.tax_policy().charges());
        assert_eq!(
            MoneySettings::current().currency,
            Currency::EGP,
            "defaults outside an application"
        );
    }
}
