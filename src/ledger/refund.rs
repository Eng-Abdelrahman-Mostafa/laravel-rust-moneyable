//! Refund tracking for a paid order: partial amounts, per-line quantities, shipping once, and the
//! rest; never more than was paid.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::pricing::{PriceBreakdown, find_line, line_key};
use crate::{Currency, Money, MoneyError, Result};

/// One line's refund state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RefundLineState {
    /// The line id.
    pub id: String,
    /// The line's attributes (lines with the same id but other attributes are separate lines).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    /// Units bought.
    pub quantity: u64,
    /// What each unit cost, after discounts and taxes; the parts add up to the line total.
    pub units: Vec<Money>,
    /// Units refunded so far.
    pub refunded_quantity: u64,
    /// The currency.
    pub currency: Currency,
}

impl RefundLineState {
    /// The line key ([`crate::pricing::line_key`]).
    #[must_use]
    pub fn key(&self) -> String {
        line_key(&self.id, &self.attributes)
    }

    /// What the line cost.
    #[must_use]
    pub fn total(&self) -> Money {
        sum(self.units.iter(), self.currency)
    }

    /// What was refunded on this line.
    #[must_use]
    pub fn refunded(&self) -> Money {
        sum(
            self.units.iter().take(as_index(self.refunded_quantity)),
            self.currency,
        )
    }
}

/// A refunded line in a [`Refund`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RefundLine {
    /// The line id.
    pub id: String,
    /// The line's attributes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    /// Units refunded.
    pub quantity: u64,
    /// The amount.
    pub amount: Money,
}

/// One refund.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Refund {
    /// The whole amount.
    pub amount: Money,
    /// The lines it covers (empty for an amount refund).
    pub lines: Vec<RefundLine>,
    /// The shipping part.
    pub shipping: Money,
    /// The free-amount part (fees, rounding, goodwill).
    pub other: Money,
    /// Why.
    pub reason: Option<String>,
}

/// A paid order and the refunds taken from it.
///
/// ```
/// use money::ledger::Refundable;
/// use money::Money;
///
/// let mut order = Refundable::new(Money::of("300", "EGP")?);
/// order.refund_amount(Money::of("100", "EGP")?, Some("late delivery"))?;
/// assert_eq!(order.remaining().to_string(), "200.00 EGP");
/// assert!(order.refund_amount(Money::of("250", "EGP")?, None).is_err());
/// # Ok::<_, money::MoneyError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Refundable {
    /// What was paid.
    pub paid: Money,
    /// The lines (from a breakdown).
    pub lines: Vec<RefundLineState>,
    /// The shipping paid.
    pub shipping: Money,
    /// Whether shipping was refunded.
    pub shipping_refunded: bool,
    /// The refunds so far.
    pub refunds: Vec<Refund>,
}

fn as_index(quantity: u64) -> usize {
    usize::try_from(quantity).unwrap_or(usize::MAX)
}

fn sum<'a>(items: impl Iterator<Item = &'a Money>, currency: Currency) -> Money {
    Money::from_minor(items.map(Money::minor).sum(), currency)
}

impl Refundable {
    /// A payment with no line detail: only amount refunds.
    #[must_use]
    pub fn new(paid: Money) -> Refundable {
        Refundable {
            paid,
            lines: Vec::new(),
            shipping: Money::zero(paid.currency()),
            shipping_refunded: false,
            refunds: Vec::new(),
        }
    }

    /// A paid breakdown: lines can be refunded by quantity, shipping once.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] for absurd quantities.
    pub fn from_breakdown(breakdown: &PriceBreakdown) -> Result<Refundable> {
        let mut lines = Vec::with_capacity(breakdown.lines.len());
        for line in &breakdown.lines {
            let units = if line.quantity == 0 {
                Vec::new()
            } else {
                line.total
                    .split(usize::try_from(line.quantity).map_err(|_| MoneyError::Overflow)?)?
            };
            lines.push(RefundLineState {
                id: line.id.clone(),
                attributes: line.attributes.clone(),
                quantity: line.quantity,
                units,
                refunded_quantity: 0,
                currency: breakdown.currency,
            });
        }
        Ok(Refundable {
            paid: breakdown.total,
            lines,
            shipping: breakdown.shipping.as_ref().map_or_else(
                || Money::zero(breakdown.currency),
                |shipping| shipping.total,
            ),
            shipping_refunded: false,
            refunds: Vec::new(),
        })
    }

    /// What was refunded.
    #[must_use]
    pub fn refunded(&self) -> Money {
        sum(
            self.refunds.iter().map(|refund| &refund.amount),
            self.paid.currency(),
        )
    }

    /// What can still be refunded.
    #[must_use]
    pub fn remaining(&self) -> Money {
        Money::from_minor(
            self.paid.minor() - self.refunded().minor(),
            self.paid.currency(),
        )
    }

    /// Whether everything was refunded.
    #[must_use]
    pub fn is_fully_refunded(&self) -> bool {
        self.remaining().is_zero()
    }

    fn record(&mut self, refund: Refund) -> Result<Refund> {
        if refund.amount.currency() != self.paid.currency() {
            return Err(MoneyError::mismatch(
                self.paid.currency(),
                refund.amount.currency(),
            ));
        }
        if !refund.amount.is_positive() {
            return Err(MoneyError::invalid("nothing to refund"));
        }
        if refund.amount.minor() > self.remaining().minor() {
            return Err(MoneyError::invalid(format!(
                "cannot refund {}: only {} is left",
                refund.amount,
                self.remaining()
            )));
        }
        self.refunds.push(refund.clone());
        Ok(refund)
    }

    /// Refund a free amount (goodwill, a price adjustment).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] beyond what is left or for a non-positive amount,
    /// [`MoneyError::CurrencyMismatch`].
    pub fn refund_amount(&mut self, amount: Money, reason: Option<&str>) -> Result<Refund> {
        self.record(Refund {
            amount,
            lines: Vec::new(),
            shipping: Money::zero(self.paid.currency()),
            other: amount,
            reason: reason.map(str::to_owned),
        })
    }

    /// Refund an amount spread over the lines by what is left of each (a partial refund of the
    /// whole order). The line parts add up to the amount exactly; units stay unrefunded.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] when no line is left to spread over or beyond what is left of the
    /// payment, [`MoneyError::CurrencyMismatch`].
    pub fn refund_spread(&mut self, amount: Money, reason: Option<&str>) -> Result<Refund> {
        let currency = self.paid.currency();
        if amount.currency() != currency {
            return Err(MoneyError::mismatch(currency, amount.currency()));
        }
        let open: Vec<(&RefundLineState, Money)> = self
            .lines
            .iter()
            .map(|line| {
                let left = sum(
                    line.units[as_index(line.refunded_quantity)..].iter(),
                    currency,
                );
                (line, left)
            })
            .filter(|(_, left)| left.is_positive())
            .collect();
        if open.is_empty() {
            return Err(MoneyError::invalid(
                "no line is left to spread the refund over",
            ));
        }
        let weights: Vec<Money> = open.iter().map(|(_, left)| *left).collect();
        let parts = if amount.is_positive() {
            amount.allocate_by(&weights)?
        } else {
            vec![Money::zero(currency); weights.len()]
        };
        let lines = open
            .iter()
            .zip(parts)
            .map(|((line, _), part)| RefundLine {
                id: line.id.clone(),
                attributes: line.attributes.clone(),
                quantity: 0,
                amount: part,
            })
            .collect();
        self.record(Refund {
            amount,
            lines,
            shipping: Money::zero(currency),
            other: Money::zero(currency),
            reason: reason.map(str::to_owned),
        })
    }

    /// Refund units of lines (`[("sku-1", 2)]`), optionally with the shipping. A line is named
    /// by its key ([`crate::pricing::line_key`], `shirt?size=L`) or, when only one line has it,
    /// by its id. Each unit refunds its share of the line total, so refunding every unit returns
    /// the line total exactly.
    ///
    /// # Errors
    ///
    /// [`MoneyError::NotFound`] for an unknown line, [`MoneyError::Invalid`] for an id several
    /// lines share (name one by its key), more units than are left, shipping refunded twice, or
    /// more than is left of the payment.
    pub fn refund_lines(
        &mut self,
        lines: &[(&str, u64)],
        with_shipping: bool,
        reason: Option<&str>,
    ) -> Result<Refund> {
        let currency = self.paid.currency();
        let mut refunded = Vec::with_capacity(lines.len());
        let mut updated = self.lines.clone();
        for &(id, quantity) in lines {
            let index = find_line(updated.iter(), id, "order line", |line| {
                (line.id.as_str(), &line.attributes)
            })?;
            let line = &mut updated[index];
            let left = line.quantity - line.refunded_quantity;
            if quantity == 0 || quantity > left {
                return Err(MoneyError::invalid(format!(
                    "line `{id}` has {left} units left to refund, not {quantity}"
                )));
            }
            let start = as_index(line.refunded_quantity);
            let amount = sum(
                line.units[start..start + as_index(quantity)].iter(),
                currency,
            );
            line.refunded_quantity += quantity;
            refunded.push(RefundLine {
                id: line.id.clone(),
                attributes: line.attributes.clone(),
                quantity,
                amount,
            });
        }
        if with_shipping && self.shipping_refunded {
            return Err(MoneyError::invalid("the shipping was already refunded"));
        }
        let shipping = if with_shipping {
            self.shipping
        } else {
            Money::zero(currency)
        };
        let amount = sum(refunded.iter().map(|line| &line.amount), currency).add(&shipping)?;
        let refund = self.record(Refund {
            amount,
            lines: refunded,
            shipping,
            other: Money::zero(currency),
            reason: reason.map(str::to_owned),
        })?;
        self.lines = updated;
        if with_shipping {
            self.shipping_refunded = true;
        }
        Ok(refund)
    }

    /// Refund everything that is left: every unit, the shipping, and the rest (fees, rounding,
    /// what earlier amount refunds did not cover).
    ///
    /// # Errors
    ///
    /// [`MoneyError::Invalid`] when nothing is left.
    pub fn refund_all(&mut self, reason: Option<&str>) -> Result<Refund> {
        let currency = self.paid.currency();
        let remaining = self.remaining();
        let mut lines = Vec::new();
        let mut covered = 0_i64;
        for line in &self.lines {
            let left = line.quantity - line.refunded_quantity;
            if left > 0 {
                let amount = sum(
                    line.units[as_index(line.refunded_quantity)..].iter(),
                    currency,
                );
                covered += amount.minor();
                lines.push(RefundLine {
                    id: line.id.clone(),
                    attributes: line.attributes.clone(),
                    quantity: left,
                    amount,
                });
            }
        }
        let shipping = if self.shipping_refunded {
            Money::zero(currency)
        } else {
            self.shipping
        };
        covered += shipping.minor();
        // Earlier free-amount refunds came out of the whole; the itemized parts can't exceed it.
        if covered > remaining.minor() {
            let mut budget = remaining.minor();
            for line in &mut lines {
                let take = line.amount.minor().min(budget);
                line.amount = Money::from_minor(take, currency);
                budget -= take;
            }
            let shipping_part = shipping.minor().min(budget);
            let refund = self.record(Refund {
                amount: remaining,
                lines,
                shipping: Money::from_minor(shipping_part, currency),
                other: Money::zero(currency),
                reason: reason.map(str::to_owned),
            })?;
            self.mark_all();
            return Ok(refund);
        }
        let refund = self.record(Refund {
            amount: remaining,
            lines,
            shipping,
            other: Money::from_minor(remaining.minor() - covered, currency),
            reason: reason.map(str::to_owned),
        })?;
        self.mark_all();
        Ok(refund)
    }

    fn mark_all(&mut self) {
        for line in &mut self.lines {
            line.refunded_quantity = line.quantity;
        }
        self.shipping_refunded = true;
    }
}
