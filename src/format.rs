//! Locale-aware formatting and tolerant parsing.
//!
//! The defaults follow what Arabic and English money interfaces usually show:
//!
//! - **Latin digits in every locale**; Arabic-Indic (`١٢٣`) and Persian (`۱۲۳`) digits are opt-in.
//! - English puts a sign-like symbol before the number (`$150.00`, `E£150.00`) and a word-like one
//!   before it with a space (`SAR 150.00`).
//! - Arabic puts the symbol after the number (`150.00 ج.م`) and isolates the number with
//!   FSI/PDI (U+2068/U+2069) so right-to-left text never reorders its digits or its minus sign.
//! - The ISO code, when shown instead of a symbol, goes after the number (`150,400.00 EGP`).
//!
//! ```
//! use money::{Money, format::{Formatter, Locale, Digits, Display}};
//!
//! let price = Money::of("1500.5", "EGP")?;
//! assert_eq!(Formatter::new(Locale::En).format(&price), "E£1,500.50");
//! assert_eq!(Formatter::new(Locale::Ar).format(&price), "\u{2068}1,500.50\u{2069} ج.م");
//! assert_eq!(
//!     Formatter::new(Locale::Ar).digits(Digits::ArabicIndic).bidi(false).format(&price),
//!     "١٬٥٠٠٫٥٠ ج.م"
//! );
//! assert_eq!(Formatter::new(Locale::En).display(Display::Code).format(&price), "1,500.50 EGP");
//! assert_eq!(money::format::parse("١٬٥٠٠٫٥٠ ج.م", None)?, price);
//! # Ok::<_, money::MoneyError>(())
//! ```

use serde::{Deserialize, Serialize};

use crate::{Currency, Money, MoneyError, Result};

/// First strong isolate (U+2068).
pub const FSI: char = '\u{2068}';
/// Pop directional isolate (U+2069).
pub const PDI: char = '\u{2069}';

/// The language whose conventions to follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Locale {
    /// English: symbol before, `,` grouping, `.` decimals.
    #[default]
    En,
    /// Arabic: symbol after, isolated number, Arabic symbols and names.
    Ar,
}

impl Locale {
    /// Parse a locale tag: `ar`, `ar-EG`, `ar_SA` are Arabic; anything else is English.
    #[must_use]
    pub fn from_tag(tag: &str) -> Locale {
        let primary = tag
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if primary == "ar" {
            Locale::Ar
        } else {
            Locale::En
        }
    }

    /// Whether the locale writes right to left.
    #[must_use]
    pub const fn is_rtl(self) -> bool {
        matches!(self, Locale::Ar)
    }
}

/// Which digits to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Digits {
    /// `0123456789`, in every locale (the default).
    #[default]
    Latin,
    /// `٠١٢٣٤٥٦٧٨٩`, with the Arabic separators `٫` and `٬`.
    ArabicIndic,
    /// `۰۱۲۳۴۵۶۷۸۹`, with the Arabic separators.
    Persian,
}

impl Digits {
    fn zero(self) -> u32 {
        match self {
            Digits::Latin => '0' as u32,
            Digits::ArabicIndic => '٠' as u32,
            Digits::Persian => '۰' as u32,
        }
    }
}

/// How to show the currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Display {
    /// The locale's symbol (`E£` in English, `ج.م` in Arabic).
    #[default]
    Symbol,
    /// The ISO code (`EGP`), after the number.
    Code,
    /// The name (`Egyptian Pound`, `جنيه مصري`), after the number.
    Name,
    /// The number only.
    None,
}

/// Where the currency goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Position {
    /// Before the number.
    Before,
    /// After the number.
    After,
}

/// How many decimals to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "digits")]
#[non_exhaustive]
pub enum Decimals {
    /// The currency's exponent (`150.00` EGP, `1.500` KWD, `150` JPY).
    #[default]
    Currency,
    /// The exponent, but none at all for whole amounts (`150` instead of `150.00`).
    TrimWhole,
    /// Exactly this many, rounding half up when fewer than the exponent.
    Fixed(u8),
}

/// How to write negative amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Negative {
    /// `-150.00`.
    #[default]
    Minus,
    /// `(150.00)`, as in accounting.
    Parentheses,
}

/// A configured money formatter. Cheap to build; [`Formatter::new`] gives the locale defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Formatter {
    /// The locale.
    pub locale: Locale,
    /// The digits.
    pub digits: Digits,
    /// What to show for the currency.
    pub display: Display,
    /// Where to put it; `None` for the locale's default.
    pub position: Option<Position>,
    /// A space between the number and the currency; `None` for the default.
    pub space: Option<bool>,
    /// The decimals.
    pub decimals: Decimals,
    /// Group thousands.
    pub grouping: bool,
    /// Isolate the number with FSI/PDI; `None` for the locale's default (on for Arabic).
    pub isolate: Option<bool>,
    /// Negative amounts.
    pub negative: Negative,
}

impl Default for Formatter {
    fn default() -> Self {
        Formatter::new(Locale::En)
    }
}

impl Formatter {
    /// The defaults of `locale`.
    #[must_use]
    pub fn new(locale: Locale) -> Formatter {
        Formatter {
            locale,
            digits: Digits::Latin,
            display: Display::Symbol,
            position: None,
            space: None,
            decimals: Decimals::Currency,
            grouping: true,
            isolate: None,
            negative: Negative::Minus,
        }
    }

    /// Set the digits.
    #[must_use]
    pub fn digits(mut self, digits: Digits) -> Self {
        self.digits = digits;
        self
    }

    /// Set what to show for the currency.
    #[must_use]
    pub fn display(mut self, display: Display) -> Self {
        self.display = display;
        self
    }

    /// Put the currency before or after the number.
    #[must_use]
    pub fn position(mut self, position: Position) -> Self {
        self.position = Some(position);
        self
    }

    /// Put a space (or not) between the number and the currency.
    #[must_use]
    pub fn space(mut self, space: bool) -> Self {
        self.space = Some(space);
        self
    }

    /// Set the decimals.
    #[must_use]
    pub fn decimals(mut self, decimals: Decimals) -> Self {
        self.decimals = decimals;
        self
    }

    /// Group thousands or not.
    #[must_use]
    pub fn grouping(mut self, grouping: bool) -> Self {
        self.grouping = grouping;
        self
    }

    /// Isolate the number with FSI/PDI or not.
    #[must_use]
    pub fn bidi(mut self, isolate: bool) -> Self {
        self.isolate = Some(isolate);
        self
    }

    /// Set the negative style.
    #[must_use]
    pub fn negative(mut self, negative: Negative) -> Self {
        self.negative = negative;
        self
    }

    /// Format an amount.
    #[must_use]
    pub fn format(&self, money: &Money) -> String {
        let currency = money.currency();
        let exponent = u32::from(currency.exponent());
        let (minor, exponent) = self.rescale(money.minor(), exponent);
        let negative = minor < 0;
        let magnitude = minor.unsigned_abs();
        let divisor = 10u128.pow(exponent);
        let integer = magnitude / divisor;
        let fraction = magnitude % divisor;
        let arabic_separators = !matches!(self.digits, Digits::Latin);
        let (decimal_separator, group_separator) = if arabic_separators {
            ('٫', '٬')
        } else {
            ('.', ',')
        };

        let mut number = group(
            &integer.to_string(),
            self.grouping.then_some(group_separator),
        );
        let trim = matches!(self.decimals, Decimals::TrimWhole) && fraction == 0;
        if exponent > 0 && !trim {
            number.push(decimal_separator);
            number.push_str(&format!("{fraction:0width$}", width = exponent as usize));
        }
        let number = self.localize_digits(&number);
        let signed = match (negative, self.negative) {
            (false, _) => number,
            (true, Negative::Minus) => format!("-{number}"),
            (true, Negative::Parentheses) => format!("({number})"),
        };
        let isolated = if self.isolate.unwrap_or(self.locale.is_rtl()) {
            format!("{FSI}{signed}{PDI}")
        } else {
            signed
        };

        let info = currency.info();
        let arabic = self.locale.is_rtl();
        let label = match self.display {
            Display::None => return isolated,
            Display::Symbol => info.symbol_for(arabic).to_owned(),
            Display::Code => currency.code().to_owned(),
            Display::Name => {
                if arabic {
                    info.name_ar.clone().unwrap_or(info.name.clone())
                } else {
                    info.name.clone()
                }
            }
        };
        // A label with a currency sign (`$`, `E£`, `CA$`) hugs the number; a word (`SAR`) doesn't.
        let word_like = !label.chars().any(is_currency_sign);
        let position = self.position.unwrap_or(match (self.display, self.locale) {
            (Display::Symbol, Locale::En) => Position::Before,
            _ => Position::After,
        });
        let space = self
            .space
            .unwrap_or(word_like || position == Position::After);
        let gap = if space { " " } else { "" };
        match position {
            Position::Before => {
                // `-$5.00` rather than `$-5.00`.
                if negative && self.negative == Negative::Minus && !self.isolate.unwrap_or(arabic) {
                    let digits = isolated.trim_start_matches('-');
                    format!("-{label}{gap}{digits}")
                } else {
                    format!("{label}{gap}{isolated}")
                }
            }
            Position::After => format!("{isolated}{gap}{label}"),
        }
    }

    fn rescale(&self, minor: i64, exponent: u32) -> (i128, u32) {
        let minor = i128::from(minor);
        match self.decimals {
            Decimals::Fixed(digits) => {
                let digits = u32::from(digits);
                if digits >= exponent {
                    (minor * 10i128.pow(digits - exponent), digits)
                } else {
                    let divisor = 10i128.pow(exponent - digits);
                    let quotient = minor / divisor;
                    let remainder = (minor % divisor).abs();
                    let rounded = if remainder * 2 >= divisor {
                        quotient + minor.signum()
                    } else {
                        quotient
                    };
                    (rounded, digits)
                }
            }
            _ => (minor, exponent),
        }
    }

    fn localize_digits(&self, text: &str) -> String {
        let zero = self.digits.zero();
        text.chars()
            .map(|c| match c.to_digit(10) {
                Some(digit) if c.is_ascii_digit() => char::from_u32(zero + digit).unwrap_or(c),
                _ => c,
            })
            .collect()
    }
}

fn is_currency_sign(c: char) -> bool {
    matches!(
        c,
        '$' | '£'
            | '€'
            | '¥'
            | '₹'
            | '₺'
            | '₽'
            | '₩'
            | '₪'
            | '₫'
            | '฿'
            | '₦'
            | '₱'
            | '¢'
            | '₴'
            | '₸'
    )
}

fn group(digits: &str, separator: Option<char>) -> String {
    let Some(separator) = separator else {
        return digits.to_owned();
    };
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, c) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(c);
    }
    out
}

impl Money {
    /// Format with the defaults of `locale` (see [`Formatter`]).
    #[must_use]
    pub fn format(&self, locale: Locale) -> String {
        Formatter::new(locale).format(self)
    }
}

/// Replace Arabic-Indic (`٠-٩`), Persian (`۰-۹`) and full-width digits with ASCII ones.
#[must_use]
pub fn normalize_digits(text: &str) -> String {
    text.chars()
        .map(|c| {
            let code = c as u32;
            let ascii = match code {
                0x0660..=0x0669 => Some(code - 0x0660),
                0x06F0..=0x06F9 => Some(code - 0x06F0),
                0xFF10..=0xFF19 => Some(code - 0xFF10),
                _ => None,
            };
            ascii
                .and_then(|digit| char::from_digit(digit, 10))
                .unwrap_or(c)
        })
        .collect()
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Parse formatted text back into money.
///
/// Accepts any digit system, the separators `.` `,` `٫` `٬` `'` and spaces, bidi control marks, a
/// currency symbol, code or name anywhere (resolved with [`Currency::resolve`]), and a minus sign
/// before or after the number, `−`, or parentheses. With `expected`, the text may omit the
/// currency, and a different currency in the text is a mismatch.
///
/// A single `,` followed by exactly three digits is a thousands separator (`1,500`); otherwise a
/// lone `,` is the decimal separator (`12,50`). When both `.` and `,` appear, the last one is the
/// decimal separator.
///
/// # Errors
///
/// [`MoneyError::Parse`] for text without a number, [`MoneyError::UnknownCurrency`],
/// [`MoneyError::CurrencyMismatch`], [`MoneyError::Inexact`] for more decimals than the currency.
pub fn parse(text: &str, expected: Option<Currency>) -> Result<Money> {
    let cleaned: String = normalize_digits(text)
        .chars()
        .filter(|c| !is_bidi_control(*c))
        .map(|c| {
            if c == '\u{00A0}' || c == '\u{202F}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut negative = false;
    let mut number = String::new();
    let mut label = String::new();
    let mut seen_digit = false;
    for c in cleaned.chars() {
        match c {
            '0'..='9' => {
                seen_digit = true;
                number.push(c);
            }
            '.' | ',' | '٫' | '٬' | '\'' if seen_digit => number.push(c),
            '-' | '−' | '(' | ')' => {
                if c != ')' {
                    negative = true;
                }
            }
            ' ' => {
                if !label.is_empty() {
                    label.push(' ');
                }
            }
            _ => label.push(c),
        }
    }
    let number = number
        .trim_end_matches(['.', ',', '٫', '٬', '\''])
        .to_owned();
    if number.is_empty() {
        return Err(MoneyError::Parse(format!("`{text}` has no amount")));
    }
    let label = label.trim();
    let currency = match (label.is_empty(), expected) {
        (true, Some(expected)) => expected,
        (true, None) => {
            return Err(MoneyError::Parse(format!("`{text}` has no currency")));
        }
        (false, expected) => {
            let found = Currency::resolve(label)?;
            if let Some(expected) = expected
                && expected.code() != found.code()
            {
                return Err(MoneyError::mismatch(expected, found));
            }
            expected.unwrap_or(found)
        }
    };
    let plain = plain_number(&number);
    let signed = if negative { format!("-{plain}") } else { plain };
    Money::parse(&signed, currency)
}

fn plain_number(number: &str) -> String {
    if number.contains('٫') {
        return number
            .chars()
            .filter_map(|c| match c {
                '٫' => Some('.'),
                '0'..='9' => Some(c),
                _ => None,
            })
            .collect();
    }
    let last_dot = number.rfind('.');
    let last_comma = number.rfind(',');
    let decimal = match (last_dot, last_comma) {
        (Some(dot), Some(comma)) => Some(dot.max(comma)),
        (Some(dot), None) => (number.matches('.').count() == 1).then_some(dot),
        (None, Some(comma)) => {
            let single = number.matches(',').count() == 1;
            let digits_after = number.len() - comma - 1;
            (single && digits_after != 3).then_some(comma)
        }
        (None, None) => None,
    };
    number
        .char_indices()
        .filter_map(|(index, c)| {
            if Some(index) == decimal {
                Some('.')
            } else if c.is_ascii_digit() {
                Some(c)
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn egp(text: &str) -> Money {
        Money::of(text, "EGP").unwrap()
    }

    #[test]
    fn english_defaults() {
        let f = Formatter::new(Locale::En);
        assert_eq!(f.format(&egp("1234567.5")), "E£1,234,567.50");
        assert_eq!(f.format(&Money::of("-5", "USD").unwrap()), "-$5.00");
        assert_eq!(f.format(&Money::of("12.5", "SAR").unwrap()), "SAR 12.50");
        assert_eq!(f.format(&Money::of("1.5", "KWD").unwrap()), "KD 1.500");
        assert_eq!(f.format(&Money::of("1500", "JPY").unwrap()), "¥1,500");
    }

    #[test]
    fn arabic_defaults_isolate_the_number() {
        let f = Formatter::new(Locale::Ar);
        assert_eq!(f.format(&egp("150")), "\u{2068}150.00\u{2069} ج.م");
        assert_eq!(f.format(&egp("-150")), "\u{2068}-150.00\u{2069} ج.م");
        let indic = f.clone().digits(Digits::ArabicIndic).bidi(false);
        assert_eq!(
            indic.format(&Money::of("1234.5", "SAR").unwrap()),
            "١٬٢٣٤٫٥٠ ر.س"
        );
        let persian = f.digits(Digits::Persian).bidi(false).display(Display::Code);
        assert_eq!(persian.format(&egp("7")), "۷٫۰۰ EGP");
    }

    #[test]
    fn options() {
        let f = Formatter::new(Locale::En);
        assert_eq!(
            f.clone().display(Display::Code).format(&egp("150400")),
            "150,400.00 EGP"
        );
        assert_eq!(
            f.clone().display(Display::Name).format(&egp("1")),
            "1.00 Egyptian Pound"
        );
        assert_eq!(f.clone().display(Display::None).format(&egp("1")), "1.00");
        assert_eq!(
            f.clone().decimals(Decimals::TrimWhole).format(&egp("150")),
            "E£150"
        );
        assert_eq!(
            f.clone()
                .decimals(Decimals::TrimWhole)
                .format(&egp("150.5")),
            "E£150.50"
        );
        assert_eq!(
            f.clone().decimals(Decimals::Fixed(0)).format(&egp("150.5")),
            "E£151"
        );
        assert_eq!(
            f.clone().decimals(Decimals::Fixed(3)).format(&egp("1.5")),
            "E£1.500"
        );
        assert_eq!(f.clone().grouping(false).format(&egp("1500")), "E£1500.00");
        assert_eq!(
            f.clone().negative(Negative::Parentheses).format(&egp("-3")),
            "E£(3.00)"
        );
        assert_eq!(
            f.position(Position::After).space(true).format(&egp("3")),
            "3.00 E£"
        );
        let arabic_name = Formatter::new(Locale::Ar)
            .display(Display::Name)
            .bidi(false);
        assert_eq!(arabic_name.format(&egp("2")), "2.00 جنيه مصري");
    }

    #[test]
    fn parsing_round_trips_every_style() {
        let amount = egp("1500.5");
        for style in [
            Formatter::new(Locale::En),
            Formatter::new(Locale::Ar),
            Formatter::new(Locale::Ar).digits(Digits::ArabicIndic),
            Formatter::new(Locale::Ar)
                .digits(Digits::Persian)
                .display(Display::Code),
            Formatter::new(Locale::En).display(Display::Name),
        ] {
            let text = style.format(&amount);
            assert_eq!(parse(&text, None).unwrap(), amount, "{text}");
        }
        let negative = egp("-12.25");
        let text = Formatter::new(Locale::En)
            .negative(Negative::Parentheses)
            .format(&negative);
        assert_eq!(parse(&text, None).unwrap(), negative);
        assert_eq!(parse("\u{200F}12.25- ج.م", None).unwrap(), negative);
    }

    #[test]
    fn parsing_separators_and_expectations() {
        let eur = Currency::EUR;
        assert_eq!(parse("1.234,56 €", None).unwrap().minor(), 123_456);
        assert_eq!(parse("12,50", Some(eur)).unwrap().minor(), 1250);
        assert_eq!(
            parse("1,500", Some(Currency::EGP)).unwrap().minor(),
            150_000
        );
        assert_eq!(parse("1 500.25 EGP", None).unwrap().minor(), 150_025);
        assert_eq!(parse("L.E 20", None).unwrap(), egp("20"));
        assert!(matches!(
            parse("20 USD", Some(Currency::EGP)),
            Err(MoneyError::CurrencyMismatch { .. })
        ));
        assert!(parse("EGP", None).is_err());
        assert!(parse("20", None).is_err());
        assert!(matches!(parse("1.005 EGP", None), Err(MoneyError::Inexact)));
    }

    #[test]
    fn locale_tags() {
        assert_eq!(Locale::from_tag("ar-EG"), Locale::Ar);
        assert_eq!(Locale::from_tag("ar_SA"), Locale::Ar);
        assert_eq!(Locale::from_tag("en"), Locale::En);
        assert_eq!(Locale::from_tag("fr"), Locale::En);
    }
}
