//! Currencies: the ISO 4217 registry, custom currencies and their metadata.
//!
//! A [`Currency`] is a small `Copy` value (its code and minor-unit exponent), so money arithmetic
//! never looks anything up. Everything else about a currency (names, symbols, cash rounding) is
//! in its [`CurrencyInfo`] in the process-wide registry, which starts with every active ISO 4217
//! currency and takes custom ones ([`Currency::register`]).

mod iso;

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{MoneyError, Result};

/// The longest currency code accepted, for custom currencies such as `POINTS` or `USDT`.
pub const MAX_CODE_LEN: usize = 8;

/// The largest minor-unit exponent accepted. With `i64` minor units, a currency with this exponent
/// still holds about 9.2 billion major units.
pub const MAX_EXPONENT: u8 = 9;

/// A currency: its code and the number of decimal digits of its minor unit (2 for EGP, 0 for JPY,
/// 3 for KWD).
///
/// Two currencies are equal when their codes and exponents are. Build one with [`Currency::of`] (from the
/// registry), [`str::parse`], or one of the constants.
///
/// ```
/// use money::Currency;
///
/// let egp = Currency::of("egp")?;
/// assert_eq!(egp, Currency::EGP);
/// assert_eq!(egp.exponent(), 2);
/// assert_eq!(Currency::KWD.exponent(), 3);
/// # Ok::<_, money::MoneyError>(())
/// ```
#[derive(Clone, Copy)]
pub struct Currency {
    code: [u8; MAX_CODE_LEN],
    len: u8,
    exponent: u8,
}

macro_rules! constants {
    ($($code:ident = $exponent:literal, $doc:literal;)*) => {
        impl Currency {
            $(
                #[doc = $doc]
                pub const $code: Currency = Currency::constant(stringify!($code), $exponent);
            )*
        }
    };
}

constants! {
    EGP = 2, "Egyptian pound (ج.م), 100 piastres.";
    USD = 2, "US dollar.";
    EUR = 2, "Euro.";
    GBP = 2, "Pound sterling.";
    SAR = 2, "Saudi riyal.";
    AED = 2, "UAE dirham.";
    KWD = 3, "Kuwaiti dinar, 1000 fils.";
    QAR = 2, "Qatari riyal.";
    BHD = 3, "Bahraini dinar, 1000 fils.";
    OMR = 3, "Omani rial, 1000 baisa.";
    JOD = 3, "Jordanian dinar, 1000 fils.";
    JPY = 0, "Japanese yen, no minor unit.";
    CHF = 2, "Swiss franc (cash rounds to 0.05).";
    TRY = 2, "Turkish lira.";
}

impl Currency {
    const fn constant(code: &str, exponent: u8) -> Currency {
        let bytes = code.as_bytes();
        let mut buffer = [0u8; MAX_CODE_LEN];
        let mut index = 0;
        while index < bytes.len() {
            buffer[index] = bytes[index];
            index += 1;
        }
        Currency {
            code: buffer,
            len: bytes.len() as u8,
            exponent,
        }
    }

    /// A currency from the registry, by code (case-insensitive).
    ///
    /// # Errors
    ///
    /// [`MoneyError::UnknownCurrency`] when the code isn't registered.
    pub fn of(code: &str) -> Result<Currency> {
        let normalized = normalize_code(code)?;
        registry()
            .read()
            .expect("currency registry poisoned")
            .get(normalized.as_str())
            .map(|info| info.currency)
            .ok_or_else(|| MoneyError::UnknownCurrency(code.trim().to_owned()))
    }

    /// A currency from its ISO 4217 numeric code (818 for EGP).
    ///
    /// # Errors
    ///
    /// [`MoneyError::UnknownCurrency`] when no registered currency has that number.
    pub fn of_numeric(numeric: u16) -> Result<Currency> {
        registry()
            .read()
            .expect("currency registry poisoned")
            .values()
            .find(|info| info.numeric == Some(numeric))
            .map(|info| info.currency)
            .ok_or_else(|| MoneyError::UnknownCurrency(numeric.to_string()))
    }

    /// A currency that isn't (or needn't be) in the registry, such as one read from a trusted
    /// source with its own exponent. Prefer [`Currency::of`] or [`Currency::register`].
    ///
    /// # Errors
    ///
    /// [`MoneyError::InvalidCurrency`] for a code that isn't 1 to 8 ASCII letters and digits,
    /// starting with a letter, or an exponent above [`MAX_EXPONENT`].
    pub fn new(code: &str, exponent: u8) -> Result<Currency> {
        let code = normalize_code(code).map_err(|_| {
            MoneyError::InvalidCurrency(format!(
                "`{code}` must be 1 to {MAX_CODE_LEN} ASCII letters or digits, starting with a letter"
            ))
        })?;
        if exponent > MAX_EXPONENT {
            return Err(MoneyError::InvalidCurrency(format!(
                "exponent {exponent} of `{code}` is above {MAX_EXPONENT}"
            )));
        }
        let mut buffer = [0u8; MAX_CODE_LEN];
        buffer[..code.len()].copy_from_slice(code.as_bytes());
        Ok(Currency {
            code: buffer,
            len: code.len() as u8,
            exponent,
        })
    }

    /// Register a custom currency (or replace the names and symbols of a registered one) and
    /// return it.
    ///
    /// Registering a code that is already registered with a different exponent is refused, ISO
    /// or custom: amounts already stored in minor units would change value. Registering the same
    /// exponent again is allowed and only updates the metadata, so boots and tests may repeat it.
    ///
    /// ```
    /// use money::{Currency, CurrencyInfo, Money};
    ///
    /// let points = Currency::register(CurrencyInfo::new("POINTS", 0)?.name("Points").symbol("pts"))?;
    /// assert_eq!(Money::parse("150", points)?.minor(), 150);
    /// # Ok::<_, money::MoneyError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`MoneyError::InvalidCurrency`] when the code is registered with another exponent.
    pub fn register(info: CurrencyInfo) -> Result<Currency> {
        let mut registry = registry().write().expect("currency registry poisoned");
        if let Some(existing) = registry.get(info.currency.code())
            && existing.currency.exponent != info.currency.exponent
        {
            return Err(MoneyError::InvalidCurrency(format!(
                "`{}` is already registered with exponent {}",
                info.currency.code(),
                existing.currency.exponent
            )));
        }
        let currency = info.currency;
        registry.insert(currency.code().to_owned(), info);
        Ok(currency)
    }

    /// Whether a code is registered.
    #[must_use]
    pub fn exists(code: &str) -> bool {
        Currency::of(code).is_ok()
    }

    /// Every registered currency, sorted by code.
    #[must_use]
    pub fn all() -> Vec<CurrencyInfo> {
        registry()
            .read()
            .expect("currency registry poisoned")
            .values()
            .cloned()
            .collect()
    }

    /// The code, upper case (`"EGP"`).
    #[must_use]
    pub fn code(&self) -> &str {
        // The bytes are ASCII by construction.
        std::str::from_utf8(&self.code[..self.len as usize]).unwrap_or("")
    }

    /// Decimal digits of the minor unit: 2 for EGP (piastres), 3 for KWD (fils), 0 for JPY.
    #[must_use]
    pub const fn exponent(&self) -> u8 {
        self.exponent
    }

    /// Minor units in one major unit (`10^exponent`): 100 for EGP.
    #[must_use]
    pub fn minor_per_major(&self) -> i64 {
        10i64.pow(u32::from(self.exponent))
    }

    /// The currency's registry metadata, or a bare description for an unregistered currency.
    #[must_use]
    pub fn info(&self) -> CurrencyInfo {
        registry()
            .read()
            .expect("currency registry poisoned")
            .get(self.code())
            .filter(|info| info.currency.exponent == self.exponent)
            .cloned()
            .unwrap_or_else(|| CurrencyInfo::bare(*self))
    }

    /// Resolve messy input to a registered currency: a code in any case, a symbol (`ج.م`, `E£`,
    /// `$`, `ر.س`), an English or Arabic name, including the usual Arabic spelling variants
    /// (`جنية مصري`, `جنيه`). For legacy columns that stored names or symbols instead of codes.
    ///
    /// ```
    /// use money::Currency;
    ///
    /// assert_eq!(Currency::resolve("جنية مصري")?, Currency::EGP);
    /// assert_eq!(Currency::resolve("ج.م")?, Currency::EGP);
    /// assert_eq!(Currency::resolve("L.E")?, Currency::EGP);
    /// assert_eq!(Currency::resolve("ر.س")?, Currency::SAR);
    /// assert_eq!(Currency::resolve(" usd ")?, Currency::USD);
    /// # Ok::<_, money::MoneyError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`MoneyError::UnknownCurrency`] when nothing matches.
    pub fn resolve(text: &str) -> Result<Currency> {
        if let Ok(currency) = Currency::of(text) {
            return Ok(currency);
        }
        let wanted = loose(text);
        if wanted.is_empty() {
            return Err(MoneyError::UnknownCurrency(text.to_owned()));
        }
        for (alias, code) in ALIASES {
            if loose(alias) == wanted {
                return Currency::of(code);
            }
        }
        let registry = registry().read().expect("currency registry poisoned");
        let matches = |info: &&CurrencyInfo| {
            [
                Some(info.name.as_str()),
                info.name_ar.as_deref(),
                Some(info.symbol.as_str()),
                info.symbol_ar.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|candidate| loose(candidate) == wanted)
        };
        // Symbols shared by several currencies ($, ¥) resolve through the alias table first.
        registry
            .values()
            .find(matches)
            .map(|info| info.currency)
            .ok_or_else(|| MoneyError::UnknownCurrency(text.to_owned()))
    }

    /// The smallest amount, in minor units, that cash payments use (5 for CHF's 0.05), if the
    /// currency rounds cash.
    #[must_use]
    pub fn cash_increment(&self) -> Option<i64> {
        self.info().cash_increment
    }
}

/// Unambiguous aliases and the most common reading of shared symbols.
const ALIASES: &[(&str, &str)] = &[
    ("$", "USD"),
    ("US$", "USD"),
    ("دولار", "USD"),
    ("£", "GBP"),
    ("¥", "JPY"),
    ("€", "EUR"),
    ("LE", "EGP"),
    ("L.E", "EGP"),
    ("E£", "EGP"),
    ("EGY", "EGP"),
    ("جنيه", "EGP"),
    ("جم", "EGP"),
    ("pound", "EGP"),
    ("egyptian pound", "EGP"),
    ("ريال", "SAR"),
    ("رس", "SAR"),
    ("درهم", "AED"),
    ("دينار", "KWD"),
];

/// Text compared loosely: lower case, no spaces or punctuation, Arabic letter variants folded
/// (`ة`→`ه`, `ى`→`ي`, `أإآ`→`ا`), tatweel and diacritics dropped.
fn loose(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            'ة' => Some('ه'),
            'ى' => Some('ي'),
            'أ' | 'إ' | 'آ' => Some('ا'),
            'ـ' | '\u{064B}'..='\u{065F}' | '\u{0670}' => None,
            c if c.is_alphanumeric() || matches!(c, '$' | '£' | '€' | '¥' | '₹' | '₺') => {
                Some(c.to_lowercase().next().unwrap_or(c))
            }
            _ => None,
        })
        .collect()
}

fn normalize_code(code: &str) -> Result<String> {
    let code = code.trim();
    let valid = !code.is_empty()
        && code.len() <= MAX_CODE_LEN
        && code.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && code.as_bytes()[0].is_ascii_alphabetic();
    if valid {
        Ok(code.to_ascii_uppercase())
    } else {
        Err(MoneyError::UnknownCurrency(code.to_owned()))
    }
}

impl PartialEq for Currency {
    fn eq(&self, other: &Self) -> bool {
        self.code() == other.code() && self.exponent == other.exponent
    }
}

impl Eq for Currency {}

impl std::hash::Hash for Currency {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.code().hash(state);
        self.exponent.hash(state);
    }
}

impl PartialOrd for Currency {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Currency {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.code()
            .cmp(other.code())
            .then(self.exponent.cmp(&other.exponent))
    }
}

impl fmt::Debug for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Currency({}/{})", self.code(), self.exponent)
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for Currency {
    type Err = MoneyError;

    fn from_str(code: &str) -> Result<Self> {
        Currency::of(code)
    }
}

impl Serialize for Currency {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Currency {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Currency::of(&code).map_err(serde::de::Error::custom)
    }
}

/// Everything known about a currency: names, symbols, ISO number and cash rounding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CurrencyInfo {
    /// The currency itself.
    pub currency: Currency,
    /// The ISO 4217 number (818 for EGP); `None` for custom currencies.
    pub numeric: Option<u16>,
    /// English name (`"Egyptian Pound"`).
    pub name: String,
    /// Arabic name (`"جنيه مصري"`), when known.
    pub name_ar: Option<String>,
    /// The symbol used in Latin-script text (`"E£"`, `"$"`); the code when there is none.
    pub symbol: String,
    /// The symbol used in Arabic text (`"ج.م"`); falls back to [`symbol`](Self::symbol).
    pub symbol_ar: Option<String>,
    /// The cash rounding increment in minor units (5 for CHF), when cash is rounded.
    pub cash_increment: Option<i64>,
}

impl CurrencyInfo {
    /// A custom currency with a code and minor-unit exponent; the name and symbol default to the
    /// code.
    ///
    /// # Errors
    ///
    /// See [`Currency::new`].
    pub fn new(code: &str, exponent: u8) -> Result<CurrencyInfo> {
        Ok(CurrencyInfo::bare(Currency::new(code, exponent)?))
    }

    fn bare(currency: Currency) -> CurrencyInfo {
        CurrencyInfo {
            currency,
            numeric: None,
            name: currency.code().to_owned(),
            name_ar: None,
            symbol: currency.code().to_owned(),
            symbol_ar: None,
            cash_increment: None,
        }
    }

    /// Set the English name.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Set the Arabic name.
    #[must_use]
    pub fn name_ar(mut self, name: impl Into<String>) -> Self {
        self.name_ar = Some(name.into());
        self
    }

    /// Set the Latin-script symbol.
    #[must_use]
    pub fn symbol(mut self, symbol: impl Into<String>) -> Self {
        self.symbol = symbol.into();
        self
    }

    /// Set the Arabic symbol.
    #[must_use]
    pub fn symbol_ar(mut self, symbol: impl Into<String>) -> Self {
        self.symbol_ar = Some(symbol.into());
        self
    }

    /// Set the cash rounding increment, in minor units (`5` = 0.05 for a 2-digit currency).
    #[must_use]
    pub fn cash_increment(mut self, increment: i64) -> Self {
        self.cash_increment = (increment > 1).then_some(increment);
        self
    }

    /// Set the ISO 4217 number.
    #[must_use]
    pub fn numeric(mut self, numeric: u16) -> Self {
        self.numeric = Some(numeric);
        self
    }

    /// The symbol for a script: Arabic when `arabic` and one is known, Latin otherwise.
    #[must_use]
    pub fn symbol_for(&self, arabic: bool) -> &str {
        if arabic {
            self.symbol_ar.as_deref().unwrap_or(&self.symbol)
        } else {
            &self.symbol
        }
    }
}

fn registry() -> &'static RwLock<BTreeMap<String, CurrencyInfo>> {
    static REGISTRY: OnceLock<RwLock<BTreeMap<String, CurrencyInfo>>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut map = BTreeMap::new();
        for (code, numeric, exponent, name) in iso::ISO_4217 {
            let currency = Currency::constant(code, *exponent);
            let mut info = CurrencyInfo::bare(currency).name(*name).numeric(*numeric);
            info.cash_increment = match *code {
                "CHF" | "AUD" | "CAD" => Some(5),
                "NZD" => Some(10),
                "DKK" => Some(50),
                "SEK" | "NOK" | "CZK" => Some(100),
                "HUF" => Some(500),
                _ => None,
            };
            map.insert((*code).to_owned(), info);
        }
        for (code, name_ar, symbol_ar, symbol) in iso::LOCALIZED {
            if let Some(info) = map.get_mut(*code) {
                info.name_ar = Some((*name_ar).to_owned());
                info.symbol_ar = Some((*symbol_ar).to_owned());
                info.symbol = (*symbol).to_owned();
            }
        }
        RwLock::new(map)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponents_match_common_minor_unit_table() {
        // 3-decimal, 0-decimal and the usual 2-decimal currencies.
        for code in ["BHD", "IQD", "JOD", "KWD", "LYD", "OMR", "TND"] {
            assert_eq!(Currency::of(code).unwrap().exponent(), 3, "{code}");
        }
        for code in ["JPY", "KRW", "CLP", "ISK", "XAF", "XOF", "VND"] {
            assert_eq!(Currency::of(code).unwrap().exponent(), 0, "{code}");
        }
        for code in ["EGP", "SAR", "AED", "USD", "EUR", "QAR"] {
            assert_eq!(Currency::of(code).unwrap().exponent(), 2, "{code}");
        }
    }

    #[test]
    fn the_registry_knows_iso_exponents() {
        assert_eq!(Currency::of("EGP").unwrap().exponent(), 2);
        assert_eq!(Currency::of("kwd").unwrap().exponent(), 3);
        assert_eq!(Currency::of(" jpy ").unwrap().exponent(), 0);
        assert_eq!(Currency::of_numeric(818).unwrap(), Currency::EGP);
        assert!(Currency::of("XYZ").is_err());
        assert!(Currency::of("").is_err());
        assert!(Currency::all().len() > 150);
    }

    #[test]
    fn constants_match_the_registry() {
        for currency in [
            Currency::EGP,
            Currency::USD,
            Currency::EUR,
            Currency::GBP,
            Currency::SAR,
            Currency::AED,
            Currency::KWD,
            Currency::QAR,
            Currency::BHD,
            Currency::OMR,
            Currency::JOD,
            Currency::JPY,
            Currency::CHF,
            Currency::TRY,
        ] {
            let registered = Currency::of(currency.code()).unwrap();
            assert_eq!(registered.exponent(), currency.exponent(), "{currency}");
        }
    }

    #[test]
    fn arabic_metadata() {
        let info = Currency::EGP.info();
        assert_eq!(info.symbol_for(true), "ج.م");
        assert_eq!(info.name_ar.as_deref(), Some("جنيه مصري"));
        assert_eq!(Currency::CHF.cash_increment(), Some(5));
        assert_eq!(Currency::EGP.cash_increment(), None);
    }

    #[test]
    fn custom_currencies_register_but_cannot_redefine_iso_exponents() {
        let coin =
            Currency::register(CurrencyInfo::new("TCOIN", 4).unwrap().name("Test coin")).unwrap();
        assert_eq!(Currency::of("tcoin").unwrap().exponent(), 4);
        assert_eq!(coin.info().name, "Test coin");
        assert!(Currency::register(CurrencyInfo::new("EGP", 3).unwrap()).is_err());
        assert!(Currency::register(CurrencyInfo::new("TCOIN", 2).unwrap()).is_err());
        // The same exponent again only updates the metadata.
        Currency::register(CurrencyInfo::new("TCOIN", 4).unwrap().name("Test coin")).unwrap();
        assert!(Currency::new("1AB", 2).is_err());
        assert!(Currency::new("TOOLONGCODE", 2).is_err());
        assert!(Currency::new("ABC", 10).is_err());
        // Two definitions of one code are different currencies.
        assert_ne!(
            Currency::new("PTS", 0).unwrap(),
            Currency::new("PTS", 2).unwrap()
        );
    }

    #[test]
    fn resolves_dirty_values() {
        assert_eq!(Currency::resolve("جنية مصري").unwrap(), Currency::EGP);
        assert_eq!(Currency::resolve("جنيه مصرى").unwrap(), Currency::EGP);
        assert_eq!(Currency::resolve("ج . م").unwrap(), Currency::EGP);
        assert_eq!(Currency::resolve("Egyptian Pound").unwrap(), Currency::EGP);
        assert_eq!(Currency::resolve("د.ك").unwrap(), Currency::KWD);
        assert_eq!(Currency::resolve("$").unwrap(), Currency::USD);
        assert_eq!(Currency::resolve("ريال سعودي").unwrap(), Currency::SAR);
        assert!(Currency::resolve("").is_err());
        assert!(Currency::resolve("نقود").is_err());
    }

    #[test]
    fn serde_uses_the_code() {
        assert_eq!(serde_json::to_string(&Currency::EGP).unwrap(), "\"EGP\"");
        let parsed: Currency = serde_json::from_str("\"usd\"").unwrap();
        assert_eq!(parsed, Currency::USD);
        assert!(serde_json::from_str::<Currency>("\"NOPE\"").is_err());
    }
}
