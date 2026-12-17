//! Carts (feature `cart`): items, coupons, discounts, shipping rules and fees that price
//! themselves through a [`Pricer`], persist in the session, the cache or the database, show in
//! another currency, and freeze into a [`Checkout`].
//!
//! ```
//! use money::cart::{Cart, ShippingRule};
//! use money::pricing::LineItem;
//! use money::{Currency, Money, Pricer};
//!
//! let mut cart = Cart::new("guest-42", Currency::EGP);
//! cart.add(LineItem::new("book", "Physics", Money::of("150", "EGP")?, 2))?;
//! cart.shipping_rule(ShippingRule::flat("courier", "Courier", Money::of("40", "EGP")?).taxable(None));
//! cart.shipping_rule(ShippingRule::free_over("free", "Free shipping", Money::of("500", "EGP")?));
//!
//! let pricer = Pricer::new(Currency::EGP).taxes(money::tax::presets::egypt_vat()).region("EG");
//! let breakdown = cart.price(&pricer)?;
//! assert_eq!(breakdown.total.to_string(), "387.60 EGP"); // (300 + 40) × 1.14
//! # Ok::<_, money::MoneyError>(())
//! ```

mod shipping;
mod store;

use std::collections::BTreeMap;

use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use shipping::{Parcel, ShippingKind, ShippingQuote, ShippingRule, WeightTier, quotes};
#[cfg(feature = "database")]
pub use store::DatabaseCartStore;
pub use store::{CacheCartStore, CartStore, MemoryCartStore, SessionCartStore};

use crate::discount::{
    Coupon, CouponContext, CouponRedemptions, CouponRejection, Discount, StackingPolicy,
};
use crate::fee::MinimumCharge;
use crate::fx::{Converter, ExchangeRate};
use crate::pricing::{FeeCharge, LineItem, PriceBreakdown, Pricer, ShippingCharge, find_line};
use crate::{Currency, Money, MoneyError, Result, Rounding};

/// A cart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Cart {
    /// The id (a session id, a user id, a UUID).
    pub id: String,
    /// The currency it charges in.
    pub currency: Currency,
    /// The items.
    #[serde(default)]
    pub items: Vec<LineItem>,
    /// Applied coupons.
    #[serde(default)]
    pub coupons: Vec<Coupon>,
    /// Automatic discounts (promotions without a code).
    #[serde(default)]
    pub discounts: Vec<Discount>,
    /// The shipping rules on offer.
    #[serde(default)]
    pub shipping_rules: Vec<ShippingRule>,
    /// The rule the customer picked (otherwise the cheapest matching one).
    #[serde(default)]
    pub shipping_choice: Option<String>,
    /// Fees.
    #[serde(default)]
    pub fees: Vec<FeeCharge>,
    /// The customer.
    #[serde(default)]
    pub customer: Option<String>,
    /// Whether the customer has never ordered (for new-customer coupons).
    #[serde(default)]
    pub new_customer: bool,
    /// The region taxes and shipping use.
    #[serde(default)]
    pub region: Option<String>,
    /// How many coupons may combine.
    #[serde(default)]
    pub stacking: StackingPolicy,
    /// Anything else.
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
}

impl Cart {
    /// An empty cart.
    #[must_use]
    pub fn new(id: impl Into<String>, currency: Currency) -> Cart {
        Cart {
            id: id.into(),
            currency,
            items: Vec::new(),
            coupons: Vec::new(),
            discounts: Vec::new(),
            shipping_rules: Vec::new(),
            shipping_choice: None,
            fees: Vec::new(),
            customer: None,
            new_customer: false,
            region: None,
            stacking: StackingPolicy::default(),
            metadata: BTreeMap::new(),
        }
    }

    /// Add an item. An item with the same id and attributes (the same [line key](LineItem::key))
    /// gains the quantity; other attributes make another line.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] for a price in another currency, [`MoneyError::Invalid`]
    /// for a zero quantity or a negative price, [`MoneyError::Overflow`].
    pub fn add(&mut self, item: LineItem) -> Result<&mut Self> {
        if item.unit_price.currency() != self.currency {
            return Err(MoneyError::mismatch(
                self.currency,
                item.unit_price.currency(),
            ));
        }
        if item.quantity == 0 {
            return Err(MoneyError::invalid("a cart item needs a quantity"));
        }
        if item.unit_price.is_negative() {
            return Err(MoneyError::invalid(
                "a cart item cannot have a negative price",
            ));
        }
        match self
            .items
            .iter_mut()
            .find(|existing| existing.id == item.id && existing.attributes == item.attributes)
        {
            Some(existing) => {
                existing.quantity = existing
                    .quantity
                    .checked_add(item.quantity)
                    .ok_or(MoneyError::Overflow)?;
                existing.unit_price = item.unit_price;
                existing.sale = item.sale;
            }
            None => self.items.push(item),
        }
        Ok(self)
    }

    /// The line `key` names: the line with that [line key](LineItem::key) (`shirt?size=L`), or
    /// the only line with that id.
    #[must_use]
    pub fn line(&self, key: &str) -> Option<&LineItem> {
        self.find(key).ok().map(|index| &self.items[index])
    }

    fn find(&self, key: &str) -> Result<usize> {
        find_line(self.items.iter(), key, "cart item", |item| {
            (item.id.as_str(), &item.attributes)
        })
    }

    /// Set the quantity of a line (0 removes it). `key` is the line's [key](LineItem::key)
    /// (`shirt?size=L`); an id names the line too when only one line has it.
    ///
    /// # Errors
    ///
    /// [`MoneyError::NotFound`] for an unknown line, [`MoneyError::Invalid`] for an id that
    /// several lines share (they differ in attributes; pass the line key).
    pub fn update(&mut self, key: &str, quantity: u64) -> Result<&mut Self> {
        let index = self.find(key)?;
        if quantity == 0 {
            self.items.remove(index);
        } else {
            self.items[index].quantity = quantity;
        }
        Ok(self)
    }

    /// Remove lines; whether there was one. An id removes every line with that id (all its
    /// variants); a [line key](LineItem::key) (`shirt?size=L`) removes that one line. To remove
    /// only the attribute-less line of an id that has variants, `update(id, 0)`.
    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.id != key);
        if before == self.items.len()
            && let Some(index) = self.items.iter().position(|item| item.key() == key)
        {
            self.items.remove(index);
        }
        before != self.items.len()
    }

    /// Remove the items and the coupons.
    pub fn clear(&mut self) {
        self.items.clear();
        self.coupons.clear();
        self.shipping_choice = None;
    }

    /// Whether there are no items.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Units in the cart.
    #[must_use]
    pub fn units(&self) -> u64 {
        self.items.iter().map(|item| item.quantity).sum()
    }

    /// Move another cart's items in (a guest cart after login). Coupons that fit are kept.
    ///
    /// # Errors
    ///
    /// As [`Cart::add`].
    pub fn merge(&mut self, other: Cart) -> Result<&mut Self> {
        for item in other.items {
            self.add(item)?;
        }
        for coupon in other.coupons {
            if !self
                .coupons
                .iter()
                .any(|applied| applied.matches(&coupon.code))
                && self.stacking.admit(&self.coupons, &coupon).is_ok()
            {
                self.coupons.push(coupon);
            }
        }
        Ok(self)
    }

    /// Set the customer.
    pub fn customer(&mut self, customer: impl Into<String>, new_customer: bool) -> &mut Self {
        self.customer = Some(customer.into());
        self.new_customer = new_customer;
        self
    }

    /// Set the region.
    pub fn region(&mut self, region: impl Into<String>) -> &mut Self {
        self.region = Some(region.into());
        self
    }

    /// Add an automatic discount.
    pub fn discount(&mut self, discount: Discount) -> &mut Self {
        self.discounts.push(discount);
        self
    }

    /// Offer a shipping rule.
    pub fn shipping_rule(&mut self, rule: ShippingRule) -> &mut Self {
        self.shipping_rules.push(rule);
        self
    }

    /// Pick a shipping rule (`None`: the cheapest matching one).
    pub fn choose_shipping(&mut self, id: Option<&str>) -> &mut Self {
        self.shipping_choice = id.map(str::to_owned);
        self
    }

    /// Add a fee.
    pub fn fee(&mut self, fee: FeeCharge) -> &mut Self {
        self.fees.push(fee);
        self
    }

    /// Set the coupon stacking policy.
    pub fn stacking(&mut self, policy: StackingPolicy) -> &mut Self {
        self.stacking = policy;
        self
    }

    /// Store a metadata value.
    pub fn meta(&mut self, key: impl Into<String>, value: Value) -> &mut Self {
        self.metadata.insert(key.into(), value);
        self
    }

    fn base(&self, pricer: &Pricer) -> Result<Pricer> {
        if pricer.currency() != self.currency {
            return Err(MoneyError::mismatch(self.currency, pricer.currency()));
        }
        let mut pricer = pricer.clone().discounts(self.discounts.iter().cloned());
        if let Some(region) = &self.region {
            pricer = pricer.region(region.clone());
        }
        Ok(pricer)
    }

    fn with_coupons(&self, pricer: Pricer) -> Pricer {
        pricer.discounts(self.coupons.iter().map(|coupon| coupon.discount.clone()))
    }

    /// The parcel the shipping rules see: the items' subtotal after discounts (shipping and fees
    /// left out), the units and the weight.
    ///
    /// # Errors
    ///
    /// The pricer's errors.
    pub fn parcel(&self, pricer: &Pricer) -> Result<Parcel> {
        let items = self.with_coupons(self.base(pricer)?).price(&self.items)?;
        let subtotal = items
            .lines
            .iter()
            .map(|line| line.subtotal.minor() - line.discount_total.minor())
            .sum::<i64>();
        let grams = self
            .items
            .iter()
            .map(|item| item.weight_grams.unwrap_or(0).saturating_mul(item.quantity))
            .fold(0_u64, u64::saturating_add);
        Ok(Parcel {
            units: self.units(),
            grams,
            subtotal: Money::from_minor(subtotal, self.currency),
            region: self.region.clone(),
        })
    }

    /// The shipping for the cart: the chosen rule, or the cheapest matching one.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] when the chosen rule does not apply, and the pricer's errors.
    pub fn shipping(&self, pricer: &Pricer) -> Result<Option<ShippingQuote>> {
        if self.shipping_rules.is_empty() || self.is_empty() {
            return Ok(None);
        }
        let options = quotes(&self.shipping_rules, &self.parcel(pricer)?)?;
        match &self.shipping_choice {
            Some(choice) => options
                .into_iter()
                .find(|quote| &quote.id == choice)
                .map(Some)
                .ok_or_else(|| {
                    MoneyError::invalid(format!("the shipping option `{choice}` is not available"))
                }),
            None => Ok(options.into_iter().next()),
        }
    }

    /// Price the cart through `pricer` (which brings the taxes and the tax policy).
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] when the pricer is in another currency, and the pricer's
    /// errors.
    pub fn price(&self, pricer: &Pricer) -> Result<PriceBreakdown> {
        let mut full = self.with_coupons(self.base(pricer)?);
        if let Some(quote) = self.shipping(pricer)? {
            let rule = self.shipping_rules.iter().find(|rule| rule.id == quote.id);
            let mut charge = ShippingCharge::new(quote.label, quote.amount);
            if let Some(rule) = rule
                && rule.taxable
            {
                charge = charge.taxable(rule.tax_category.clone());
            }
            full = full.shipping(charge);
        }
        for fee in &self.fees {
            full = full.fee(fee.clone());
        }
        full.price(&self.items)
    }

    /// Price the cart and convert every figure into `to` for display; the cart still charges in
    /// its own currency. Returns the converted breakdown and the rate used.
    ///
    /// # Errors
    ///
    /// The converter's and the pricer's errors.
    pub async fn display_in(
        &self,
        pricer: &Pricer,
        converter: &Converter,
        to: Currency,
        mode: Rounding,
    ) -> Result<(PriceBreakdown, ExchangeRate)> {
        let breakdown = self.price(pricer)?;
        let rate = converter.rate(self.currency, to, None).await?;
        Ok((breakdown.converted(&rate, mode)?, rate))
    }

    fn coupon_context(&self, coupon: &Coupon, subtotal: Money, uses: (u64, u64)) -> CouponContext {
        let scope = &coupon.discount.scope;
        let eligible = self
            .items
            .iter()
            .any(|item| item.discountable && scope.covers(&item.id, item.category.as_deref()))
            || (scope.covers_shipping() && !self.shipping_rules.is_empty());
        let mut context = CouponContext::new(subtotal)
            .at(crate::clock::now())
            .uses(uses.0, uses.1)
            .eligible_items(eligible);
        if let Some(customer) = &self.customer {
            context = context.customer(customer.clone(), self.new_customer);
        }
        context
    }

    fn check_coupon(&self, coupon: &Coupon, pricer: &Pricer, uses: (u64, u64)) -> Result<()> {
        let subtotal = self.base(pricer)?.price(&self.items)?.subtotal;
        coupon
            .check(&self.coupon_context(coupon, subtotal, uses))
            .map_err(|reason| MoneyError::Coupon {
                code: coupon.code.clone(),
                reason,
            })
    }

    /// Apply a coupon after checking its rules (with the usage counts from `redemptions`) and the
    /// stacking policy. Applying an applied code again changes nothing.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Coupon`] with the reason, and the store's errors.
    pub async fn apply_coupon(
        &mut self,
        coupon: Coupon,
        pricer: &Pricer,
        redemptions: &dyn CouponRedemptions,
    ) -> Result<&mut Self> {
        if self
            .coupons
            .iter()
            .any(|applied| applied.matches(&coupon.code))
        {
            return Ok(self);
        }
        self.stacking
            .admit(&self.coupons, &coupon)
            .map_err(|reason| MoneyError::Coupon {
                code: coupon.code.clone(),
                reason,
            })?;
        let uses = redemptions
            .uses(&coupon.code, self.customer.as_deref())
            .await?;
        self.check_coupon(&coupon, pricer, uses)?;
        self.coupons.push(coupon);
        Ok(self)
    }

    /// Remove a coupon; whether it was applied.
    pub fn remove_coupon(&mut self, code: &str) -> bool {
        let before = self.coupons.len();
        self.coupons.retain(|coupon| !coupon.matches(code));
        before != self.coupons.len()
    }

    /// Freeze the cart for payment: re-check every coupon (time windows, minimums, eligibility)
    /// and redeem it atomically for `reference` (limits are enforced there; retrying with the same
    /// reference keeps the earlier redemption), price the cart, refuse an empty cart or a total below the
    /// minimum charge, and snapshot the lines, the breakdown, the coupons and the time. When a
    /// step fails after redemptions, they are released.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] for an empty cart or a total below the minimum,
    /// [`MoneyError::Coupon`] for a coupon that no longer applies, and the stores' errors.
    pub async fn checkout(
        &self,
        pricer: &Pricer,
        redemptions: &dyn CouponRedemptions,
        minimum: &MinimumCharge,
        reference: &str,
    ) -> Result<Checkout> {
        if self.is_empty() {
            return Err(MoneyError::invalid("the cart is empty"));
        }
        for coupon in &self.coupons {
            let uses = redemptions
                .uses(&coupon.code, self.customer.as_deref())
                .await?;
            match self.check_coupon(coupon, pricer, uses) {
                // Usage limits are decided by the atomic redemption below, which also lets a
                // retried checkout with the same reference keep its own earlier redemption.
                Err(MoneyError::Coupon {
                    reason:
                        CouponRejection::UsageLimitReached | CouponRejection::CustomerLimitReached,
                    ..
                }) => {}
                other => other?,
            }
        }
        let breakdown = self.price(pricer)?;
        minimum.check(&breakdown.total)?;
        let shipping = self.shipping(pricer)?;
        let mut redeemed: Vec<&Coupon> = Vec::new();
        for coupon in &self.coupons {
            if let Err(error) = redemptions
                .redeem(coupon, self.customer.as_deref(), reference)
                .await
            {
                for done in redeemed {
                    if let Err(release) = redemptions.release(&done.code, reference).await {
                        tracing::error!(%release, code = %done.code, reference, "releasing a coupon after a failed checkout failed");
                    }
                }
                return Err(error);
            }
            redeemed.push(coupon);
        }
        Ok(Checkout {
            cart_id: self.id.clone(),
            reference: reference.to_owned(),
            currency: self.currency,
            customer: self.customer.clone(),
            region: self.region.clone(),
            lines: self.items.clone(),
            breakdown,
            coupons: self.coupons.clone(),
            shipping,
            rates: Vec::new(),
            metadata: self.metadata.clone(),
            created_at: crate::clock::now(),
        })
    }
}

/// A frozen cart, ready for payment. Store it with the order: it is what the customer agreed to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Checkout {
    /// The cart.
    pub cart_id: String,
    /// The order or payment reference the coupons were redeemed for.
    pub reference: String,
    /// The currency charged.
    pub currency: Currency,
    /// The customer.
    pub customer: Option<String>,
    /// The region.
    pub region: Option<String>,
    /// The lines as they were.
    pub lines: Vec<LineItem>,
    /// The priced breakdown; `breakdown.total` is the amount to charge.
    pub breakdown: PriceBreakdown,
    /// The coupons redeemed.
    pub coupons: Vec<Coupon>,
    /// The shipping chosen.
    pub shipping: Option<ShippingQuote>,
    /// Exchange rates shown to the customer (display currencies, gateway currencies).
    pub rates: Vec<ExchangeRate>,
    /// The cart's metadata.
    pub metadata: BTreeMap<String, Value>,
    /// When.
    pub created_at: Timestamp,
}

impl Checkout {
    /// The amount to charge.
    #[must_use]
    pub fn total(&self) -> Money {
        self.breakdown.total
    }

    /// Record a rate the customer saw.
    #[must_use]
    pub fn rate(mut self, rate: ExchangeRate) -> Self {
        self.rates.push(rate);
        self
    }

    /// Release the coupons (the payment failed or was abandoned).
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn release(&self, redemptions: &dyn CouponRedemptions) -> Result<()> {
        for coupon in &self.coupons {
            redemptions.release(&coupon.code, &self.reference).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
