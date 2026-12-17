//! Shipping rules: the cheapest one that matches wins, unless the customer picked one.

use serde::{Deserialize, Serialize};

use crate::{Money, MoneyError, Result};

/// One weight band.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WeightTier {
    /// The heaviest parcel this band takes, in grams (`None`: any weight).
    pub up_to_grams: Option<u64>,
    /// The price.
    pub amount: Money,
}

impl WeightTier {
    /// A band up to `grams`.
    #[must_use]
    pub fn up_to(grams: u64, amount: Money) -> WeightTier {
        WeightTier {
            up_to_grams: Some(grams),
            amount,
        }
    }

    /// The band for any weight.
    #[must_use]
    pub fn any(amount: Money) -> WeightTier {
        WeightTier {
            up_to_grams: None,
            amount,
        }
    }
}

/// How a rule prices a parcel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[non_exhaustive]
pub enum ShippingKind {
    /// One price.
    Flat {
        /// The price.
        amount: Money,
    },
    /// A price for the first unit and another for each further unit.
    PerItem {
        /// The first unit.
        first: Money,
        /// Each further unit.
        additional: Money,
    },
    /// By total weight: the first band (in order) whose limit holds the parcel.
    WeightTiers {
        /// The bands, lightest first.
        tiers: Vec<WeightTier>,
    },
    /// Free when the order reaches the threshold; otherwise the rule does not match.
    FreeOver {
        /// The order subtotal (after discounts) that earns free shipping.
        threshold: Money,
    },
}

/// A shipping rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ShippingRule {
    /// A stable id (the customer's choice refers to it).
    pub id: String,
    /// The label shown.
    pub label: String,
    /// The pricing.
    pub kind: ShippingKind,
    /// Regions it ships to (empty: everywhere).
    #[serde(default)]
    pub regions: Vec<String>,
    /// Whether the shipping is taxed, and by which tax category.
    #[serde(default)]
    pub taxable: bool,
    /// The tax category of a taxable shipping charge.
    #[serde(default)]
    pub tax_category: Option<String>,
}

/// What the cart knows about the parcel.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Parcel {
    /// Units.
    pub units: u64,
    /// Total weight in grams (units without a weight count as zero).
    pub grams: u64,
    /// The items subtotal after discounts.
    pub subtotal: Money,
    /// The region it goes to.
    pub region: Option<String>,
}

impl Parcel {
    /// A parcel of `units` weighing `grams`, worth `subtotal`, going to `region`.
    #[must_use]
    pub fn new(units: u64, grams: u64, subtotal: Money, region: Option<String>) -> Parcel {
        Parcel {
            units,
            grams,
            subtotal,
            region,
        }
    }
}

impl ShippingRule {
    fn new(id: impl Into<String>, label: impl Into<String>, kind: ShippingKind) -> ShippingRule {
        ShippingRule {
            id: id.into(),
            label: label.into(),
            kind,
            regions: Vec::new(),
            taxable: false,
            tax_category: None,
        }
    }

    /// One price.
    #[must_use]
    pub fn flat(id: impl Into<String>, label: impl Into<String>, amount: Money) -> ShippingRule {
        ShippingRule::new(id, label, ShippingKind::Flat { amount })
    }

    /// First unit + each further unit.
    #[must_use]
    pub fn per_item(
        id: impl Into<String>,
        label: impl Into<String>,
        first: Money,
        additional: Money,
    ) -> ShippingRule {
        ShippingRule::new(id, label, ShippingKind::PerItem { first, additional })
    }

    /// By weight.
    #[must_use]
    pub fn weight_tiers(
        id: impl Into<String>,
        label: impl Into<String>,
        tiers: Vec<WeightTier>,
    ) -> ShippingRule {
        ShippingRule::new(id, label, ShippingKind::WeightTiers { tiers })
    }

    /// Free over a threshold.
    #[must_use]
    pub fn free_over(
        id: impl Into<String>,
        label: impl Into<String>,
        threshold: Money,
    ) -> ShippingRule {
        ShippingRule::new(id, label, ShippingKind::FreeOver { threshold })
    }

    /// Only to these regions.
    #[must_use]
    pub fn regions(mut self, regions: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.regions = regions.into_iter().map(Into::into).collect();
        self
    }

    /// Taxed, by this category (or the default tax).
    #[must_use]
    pub fn taxable(mut self, tax_category: Option<String>) -> Self {
        self.taxable = true;
        self.tax_category = tax_category;
        self
    }

    /// The price for a parcel, or `None` when the rule does not apply.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] when the rule is in another currency, and
    /// [`MoneyError::Overflow`].
    pub fn quote(&self, parcel: &Parcel) -> Result<Option<Money>> {
        if !self.regions.is_empty()
            && !parcel
                .region
                .as_ref()
                .is_some_and(|region| self.regions.contains(region))
        {
            return Ok(None);
        }
        if parcel.units == 0 {
            return Ok(None);
        }
        let currency = parcel.subtotal.currency();
        let check = |money: &Money| {
            if money.currency() == currency {
                Ok(*money)
            } else {
                Err(MoneyError::mismatch(currency, money.currency()))
            }
        };
        let quote = match &self.kind {
            ShippingKind::Flat { amount } => Some(check(amount)?),
            ShippingKind::PerItem { first, additional } => {
                let further = i64::try_from(parcel.units - 1).map_err(|_| MoneyError::Overflow)?;
                Some(check(first)?.add(&check(additional)?.times(further)?)?)
            }
            ShippingKind::WeightTiers { tiers } => tiers
                .iter()
                .find(|tier| tier.up_to_grams.is_none_or(|limit| parcel.grams <= limit))
                .map(|tier| check(&tier.amount))
                .transpose()?,
            ShippingKind::FreeOver { threshold } => (parcel.subtotal.minor()
                >= check(threshold)?.minor())
            .then(|| Money::zero(currency)),
        };
        Ok(quote)
    }
}

/// The rule chosen for a parcel and its price.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ShippingQuote {
    /// The rule id.
    pub id: String,
    /// The label.
    pub label: String,
    /// The price.
    pub amount: Money,
}

/// Every matching rule with its price, cheapest first (ties keep the rules' order).
///
/// # Errors
///
/// As [`ShippingRule::quote`].
pub fn quotes(rules: &[ShippingRule], parcel: &Parcel) -> Result<Vec<ShippingQuote>> {
    let mut quotes = Vec::new();
    for rule in rules {
        if let Some(amount) = rule.quote(parcel)? {
            quotes.push(ShippingQuote {
                id: rule.id.clone(),
                label: rule.label.clone(),
                amount,
            });
        }
    }
    quotes.sort_by_key(|quote| quote.amount.minor());
    Ok(quotes)
}
