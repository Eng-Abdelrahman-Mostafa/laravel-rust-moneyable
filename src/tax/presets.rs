//! Ready-made tax rules.

use super::{Tax, TaxRule, TaxRules};
use crate::Percent;

/// Egyptian VAT: 14 % (Law 67/2016), in region `EG`.
#[must_use]
pub fn egypt_vat() -> TaxRules {
    vat("EG", "ضريبة القيمة المضافة 14%", 14)
}

/// Saudi VAT: 15 %, in region `SA`.
#[must_use]
pub fn saudi_vat() -> TaxRules {
    vat("SA", "ضريبة القيمة المضافة 15%", 15)
}

/// UAE VAT: 5 %, in region `AE`.
#[must_use]
pub fn uae_vat() -> TaxRules {
    vat("AE", "ضريبة القيمة المضافة 5%", 5)
}

fn vat(region: &str, name: &str, rate: i64) -> TaxRules {
    let tax = Tax {
        id: "vat".into(),
        name: name.into(),
        rate: Percent::from_int(rate),
        compound: false,
    };
    TaxRules::new().with(TaxRule::new(tax).regions([region]))
}

/// The standard VAT rate of a country (ISO 3166 alpha-2), for common markets
/// such as EG 14, SA 15, AE 5, BH 10, OM 5.
#[must_use]
pub fn vat_rate(country: &str) -> Option<Percent> {
    let rate = match country.trim().to_ascii_uppercase().as_str() {
        "EG" => 14,
        "SA" => 15,
        "AE" | "OM" => 5,
        "BH" => 10,
        _ => return None,
    };
    Some(Percent::from_int(rate))
}

/// A preset by name: `eg_vat`, `sa_vat`, `ae_vat`, or `none` (case-insensitive), for
/// configuration (`MONEY_TAX_PRESET`).
#[must_use]
pub fn by_name(name: &str) -> Option<TaxRules> {
    match name.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "eg_vat" | "egypt" | "egypt_vat" => Some(egypt_vat()),
        "sa_vat" | "saudi" | "saudi_vat" => Some(saudi_vat()),
        "ae_vat" | "uae" | "uae_vat" => Some(uae_vat()),
        "none" | "" => Some(TaxRules::new()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tax::{TaxQuery, compute};
    use crate::{Money, Rounding};

    #[test]
    fn egyptian_vat_is_fourteen_percent_in_egypt() {
        let rules = egypt_vat();
        let taxes = rules.taxes_for(&TaxQuery {
            region: Some("EG"),
            ..TaxQuery::default()
        });
        let result = compute(
            &Money::of("200", "EGP").unwrap(),
            &taxes,
            false,
            Rounding::HalfUp,
        )
        .unwrap();
        assert_eq!(result.gross, Money::of("228", "EGP").unwrap());
        assert!(
            rules
                .taxes_for(&TaxQuery {
                    region: Some("SA"),
                    ..TaxQuery::default()
                })
                .is_empty()
        );
    }

    #[test]
    fn rates_and_names() {
        assert_eq!(vat_rate("eg"), Some(Percent::from_int(14)));
        assert_eq!(vat_rate("SA"), Some(Percent::from_int(15)));
        assert_eq!(vat_rate("FR"), None);
        assert_eq!(by_name("EG-VAT"), Some(egypt_vat()));
        assert_eq!(by_name("none"), Some(TaxRules::new()));
        assert!(by_name("mars").is_none());
        assert_eq!(saudi_vat().rules()[0].tax.rate, Percent::from_int(15));
        assert_eq!(uae_vat().rules()[0].tax.rate, Percent::from_int(5));
    }
}
