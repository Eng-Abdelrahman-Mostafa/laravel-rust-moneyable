//! Ledgers: append-only accounts (wallets, credit balances, purses) with overdraft policies,
//! idempotent postings, reversals and transfers; and refund tracking.
//!
//! ```
//! use money::Money;
//! use money::ledger::{AccountKey, Ledger, MemoryLedger, Posting};
//!
//! # tokio::runtime::Runtime::new().unwrap().block_on(async {
//! let ledger = MemoryLedger::new();
//! let wallet = AccountKey::new("student:42", "wallet", money::Currency::EGP);
//! ledger.credit(&wallet, Posting::new(Money::of("500", "EGP")?).idempotency_key("topup-1")).await?;
//! ledger.debit(&wallet, Posting::new(Money::of("120", "EGP")?).reference("order-9")).await?;
//! assert_eq!(ledger.balance(&wallet).await?.to_string(), "380.00 EGP");
//! assert!(ledger.debit(&wallet, Posting::new(Money::of("400", "EGP")?)).await.is_err());
//! # Ok::<_, money::MoneyError>(())
//! # }).unwrap();
//! ```

#[cfg(feature = "database")]
mod database;
mod memory;
mod refund;

use async_trait::async_trait;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(feature = "database")]
pub use database::DatabaseLedger;
pub use memory::MemoryLedger;
pub use refund::{Refund, RefundLine, RefundLineState, Refundable};

use crate::{Currency, Money, MoneyError, Result};

/// An account: who owns it, which purse, which currency. One owner may hold several purses
/// (`wallet`, `credit`, `canteen`) in several currencies.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AccountKey {
    /// The owner (`"student:42"`, `"tenant:7"`).
    pub owner: String,
    /// The purse.
    pub purse: String,
    /// The currency.
    pub currency: Currency,
}

impl AccountKey {
    /// An account key.
    #[must_use]
    pub fn new(
        owner: impl Into<String>,
        purse: impl Into<String>,
        currency: Currency,
    ) -> AccountKey {
        AccountKey {
            owner: owner.into(),
            purse: purse.into(),
            currency,
        }
    }
}

/// How far below zero an account may go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[non_exhaustive]
pub enum Overdraft {
    /// Never below zero (the default).
    #[default]
    None,
    /// Down to minus this amount.
    Limit {
        /// The most the account may owe.
        limit: Money,
    },
    /// Without limit (emergency credit).
    Unlimited,
}

impl Overdraft {
    /// Whether `balance` is allowed.
    #[must_use]
    pub fn allows(&self, balance: &Money) -> bool {
        match self {
            Overdraft::None => !balance.is_negative(),
            Overdraft::Limit { limit } => balance.minor() >= -limit.minor(),
            Overdraft::Unlimited => true,
        }
    }

    /// How much may be debited from `balance`.
    #[must_use]
    pub fn available(&self, balance: &Money) -> Option<Money> {
        match self {
            Overdraft::None => Some(Money::from_minor(
                balance.minor().max(0),
                balance.currency(),
            )),
            Overdraft::Limit { limit } => Some(Money::from_minor(
                balance.minor().saturating_add(limit.minor()).max(0),
                balance.currency(),
            )),
            Overdraft::Unlimited => None,
        }
    }

    #[cfg(feature = "database")]
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Overdraft::None => "none",
            Overdraft::Limit { .. } => "limit",
            Overdraft::Unlimited => "unlimited",
        }
    }

    #[cfg(feature = "database")]
    pub(crate) fn from_parts(
        kind: &str,
        limit: Option<i64>,
        currency: Currency,
    ) -> Result<Overdraft> {
        match (kind, limit) {
            ("none", _) => Ok(Overdraft::None),
            ("unlimited", _) => Ok(Overdraft::Unlimited),
            ("limit", Some(limit)) => Ok(Overdraft::Limit {
                limit: Money::from_minor(limit, currency),
            }),
            _ => Err(MoneyError::State(format!("unknown overdraft `{kind}`"))),
        }
    }

    fn check(&self, currency: Currency) -> Result<()> {
        match self {
            Overdraft::Limit { limit } if limit.currency() != currency => {
                Err(MoneyError::mismatch(currency, limit.currency()))
            }
            Overdraft::Limit { limit } if limit.is_negative() => {
                Err(MoneyError::invalid("an overdraft limit cannot be negative"))
            }
            _ => Ok(()),
        }
    }
}

/// An account and its balance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Account {
    /// The id.
    pub id: i64,
    /// The key.
    pub key: AccountKey,
    /// The balance (may be negative under an overdraft; never clamped).
    pub balance: Money,
    /// The overdraft policy.
    pub overdraft: Overdraft,
}

/// Money in or out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Direction {
    /// In.
    Credit,
    /// Out.
    Debit,
}

impl Direction {
    #[cfg(feature = "database")]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Direction::Credit => "credit",
            Direction::Debit => "debit",
        }
    }

    #[cfg(feature = "database")]
    pub(crate) fn parse(text: &str) -> Result<Direction> {
        match text {
            "credit" => Ok(Direction::Credit),
            "debit" => Ok(Direction::Debit),
            other => Err(MoneyError::State(format!(
                "unknown entry direction `{other}`"
            ))),
        }
    }

    /// The other direction.
    #[must_use]
    pub fn opposite(self) -> Direction {
        match self {
            Direction::Credit => Direction::Debit,
            Direction::Debit => Direction::Credit,
        }
    }

    fn signed(self, amount: &Money) -> i64 {
        match self {
            Direction::Credit => amount.minor(),
            Direction::Debit => -amount.minor(),
        }
    }
}

/// One entry. Entries are never edited or deleted; a mistake is reversed by a new entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Entry {
    /// The id.
    pub id: i64,
    /// The account.
    pub account_id: i64,
    /// In or out.
    pub direction: Direction,
    /// The amount (always positive; the direction carries the sign).
    pub amount: Money,
    /// The balance after this entry.
    pub balance_after: Money,
    /// How much of it later reversals took back.
    pub reversed: Money,
    /// The entry this one reverses.
    pub reverses: Option<i64>,
    /// What it is for (an order, an invoice).
    pub reference: Option<String>,
    /// A description.
    pub description: Option<String>,
    /// The key that makes retries safe.
    pub idempotency_key: Option<String>,
    /// Anything else.
    pub metadata: Option<Value>,
    /// When.
    pub created_at: Timestamp,
}

impl Entry {
    /// The signed amount (negative for debits).
    #[must_use]
    pub fn signed_amount(&self) -> Money {
        Money::from_minor(self.direction.signed(&self.amount), self.amount.currency())
    }

    /// What is left to reverse.
    #[must_use]
    pub fn reversible(&self) -> Money {
        Money::from_minor(
            self.amount.minor() - self.reversed.minor(),
            self.amount.currency(),
        )
    }
}

/// What to post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Posting {
    /// The amount (positive).
    pub amount: Money,
    /// What it is for.
    pub reference: Option<String>,
    /// A description.
    pub description: Option<String>,
    /// A key that makes retries safe: posting the same key again returns the first entry.
    pub idempotency_key: Option<String>,
    /// Anything else.
    pub metadata: Option<Value>,
}

impl Posting {
    /// A posting of `amount`.
    #[must_use]
    pub fn new(amount: Money) -> Posting {
        Posting {
            amount,
            reference: None,
            description: None,
            idempotency_key: None,
            metadata: None,
        }
    }

    /// Set the reference.
    #[must_use]
    pub fn reference(mut self, reference: impl Into<String>) -> Self {
        self.reference = Some(reference.into());
        self
    }

    /// Set the description.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Set the idempotency key.
    #[must_use]
    pub fn idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    /// Set the metadata.
    #[must_use]
    pub fn metadata(mut self, metadata: Value) -> Self {
        self.metadata = Some(metadata);
        self
    }

    pub(crate) fn check(&self, currency: Currency) -> Result<()> {
        if self.amount.currency() != currency {
            return Err(MoneyError::mismatch(currency, self.amount.currency()));
        }
        if !self.amount.is_positive() {
            return Err(MoneyError::invalid("a posting must be a positive amount"));
        }
        Ok(())
    }
}

/// An append-only ledger.
#[async_trait]
pub trait Ledger: Send + Sync {
    /// Open an account (or return the existing one unchanged).
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] for a limit in another currency, and the store's errors.
    async fn open(&self, key: &AccountKey, overdraft: Overdraft) -> Result<Account>;

    /// The account, when it exists.
    ///
    /// # Errors
    ///
    /// The store's errors.
    async fn account(&self, key: &AccountKey) -> Result<Option<Account>>;

    /// Change an account's overdraft policy (opening it when needed).
    ///
    /// # Errors
    ///
    /// As [`Ledger::open`].
    async fn set_overdraft(&self, key: &AccountKey, overdraft: Overdraft) -> Result<Account>;

    /// Credit the account (opening it with no overdraft when needed).
    ///
    /// # Errors
    ///
    /// [`MoneyError::IdempotencyConflict`] when the key was used for another posting,
    /// [`MoneyError::Invalid`] for a non-positive amount, [`MoneyError::CurrencyMismatch`].
    async fn credit(&self, key: &AccountKey, posting: Posting) -> Result<Entry>;

    /// Debit the account, checking the balance under the account's lock.
    ///
    /// # Errors
    ///
    /// [`MoneyError::InsufficientFunds`] beyond the overdraft policy, and as [`Ledger::credit`].
    async fn debit(&self, key: &AccountKey, posting: Posting) -> Result<Entry>;

    /// Reverse an entry, wholly (`amount: None`) or partly. The reversal is a new entry in the
    /// other direction linked to the original; reversals never exceed what is left of it. A
    /// reversal that takes money out respects the overdraft policy.
    ///
    /// # Errors
    ///
    /// [`MoneyError::NotFound`], [`MoneyError::Invalid`] beyond what is left,
    /// [`MoneyError::InsufficientFunds`], and as [`Ledger::credit`].
    async fn reverse(
        &self,
        entry_id: i64,
        amount: Option<Money>,
        posting: Option<Posting>,
    ) -> Result<Entry>;

    /// Move money between two different accounts of the same currency, atomically: a refusal
    /// of either leg posts nothing.
    ///
    /// # Errors
    ///
    /// As [`Ledger::debit`] and [`Ledger::credit`].
    async fn transfer(
        &self,
        from: &AccountKey,
        to: &AccountKey,
        posting: Posting,
    ) -> Result<(Entry, Entry)>;

    /// The balance (zero for an account never opened).
    ///
    /// # Errors
    ///
    /// The store's errors.
    async fn balance(&self, key: &AccountKey) -> Result<Money>;

    /// The account's entries, oldest first.
    ///
    /// # Errors
    ///
    /// The store's errors.
    async fn entries(&self, key: &AccountKey) -> Result<Vec<Entry>>;

    /// Recompute the balance from the entries and check every `balance_after`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::State`] describing the first mismatch, and the store's errors.
    async fn verify(&self, key: &AccountKey) -> Result<()> {
        let Some(account) = self.account(key).await? else {
            return Ok(());
        };
        let mut running = 0_i64;
        for entry in self.entries(key).await? {
            running = running
                .checked_add(entry.direction.signed(&entry.amount))
                .ok_or(MoneyError::Overflow)?;
            if running != entry.balance_after.minor() {
                return Err(MoneyError::State(format!(
                    "entry {} says the balance was {} but the entries add up to {}",
                    entry.id,
                    entry.balance_after,
                    Money::from_minor(running, key.currency)
                )));
            }
        }
        if running != account.balance.minor() {
            return Err(MoneyError::State(format!(
                "the account balance is {} but its entries add up to {}",
                account.balance,
                Money::from_minor(running, key.currency)
            )));
        }
        Ok(())
    }
}

/// The checks a posting goes through, shared by the stores: same key = same posting.
pub(crate) fn same_posting(
    existing: &Entry,
    direction: Direction,
    posting: &Posting,
) -> Result<Entry> {
    if existing.direction == direction
        && existing.amount == posting.amount
        && existing.reverses.is_none()
    {
        Ok(existing.clone())
    } else {
        Err(MoneyError::IdempotencyConflict(
            existing.idempotency_key.clone().unwrap_or_default(),
        ))
    }
}

/// The new balance after posting, or the refusal.
pub(crate) fn next_balance(
    balance: &Money,
    overdraft: &Overdraft,
    direction: Direction,
    amount: &Money,
) -> Result<Money> {
    let next = Money::from_minor(
        balance
            .minor()
            .checked_add(direction.signed(amount))
            .ok_or(MoneyError::Overflow)?,
        balance.currency(),
    );
    if direction == Direction::Debit && !overdraft.allows(&next) {
        return Err(MoneyError::InsufficientFunds {
            available: overdraft
                .available(balance)
                .map_or_else(|| "unlimited".to_owned(), |money| money.to_string()),
            requested: amount.to_string(),
        });
    }
    Ok(next)
}

#[cfg(test)]
mod tests;
