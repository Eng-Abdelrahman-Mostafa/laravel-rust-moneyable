//! A ledger in memory, for tests and single-process tools.

use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;

use super::{
    Account, AccountKey, Direction, Entry, Ledger, Overdraft, Posting, next_balance, same_posting,
};
use crate::{Money, MoneyError, Result};

#[derive(Debug, Default)]
struct State {
    accounts: Vec<Account>,
    entries: Vec<Entry>,
}

impl State {
    fn index(&self, key: &AccountKey) -> Option<usize> {
        self.accounts.iter().position(|account| &account.key == key)
    }

    fn open(&mut self, key: &AccountKey, overdraft: Overdraft) -> Result<usize> {
        overdraft.check(key.currency)?;
        if let Some(index) = self.index(key) {
            return Ok(index);
        }
        let id = i64::try_from(self.accounts.len()).map_err(|_| MoneyError::Overflow)? + 1;
        self.accounts.push(Account {
            id,
            key: key.clone(),
            balance: Money::zero(key.currency),
            overdraft,
        });
        Ok(self.accounts.len() - 1)
    }

    fn post(
        &mut self,
        index: usize,
        direction: Direction,
        posting: &Posting,
        reverses: Option<i64>,
    ) -> Result<Entry> {
        let account = &self.accounts[index];
        posting.check(account.key.currency)?;
        if let Some(key) = &posting.idempotency_key
            && let Some(existing) = self.entries.iter().find(|entry| {
                entry.account_id == account.id && entry.idempotency_key.as_ref() == Some(key)
            })
        {
            return match reverses {
                Some(original)
                    if existing.reverses == Some(original) && existing.amount == posting.amount =>
                {
                    Ok(existing.clone())
                }
                Some(_) => Err(MoneyError::IdempotencyConflict(key.clone())),
                None => same_posting(existing, direction, posting),
            };
        }
        let balance = next_balance(
            &account.balance,
            &account.overdraft,
            direction,
            &posting.amount,
        )?;
        let id = i64::try_from(self.entries.len()).map_err(|_| MoneyError::Overflow)? + 1;
        let entry = Entry {
            id,
            account_id: account.id,
            direction,
            amount: posting.amount,
            balance_after: balance,
            reversed: Money::zero(account.key.currency),
            reverses,
            reference: posting.reference.clone(),
            description: posting.description.clone(),
            idempotency_key: posting.idempotency_key.clone(),
            metadata: posting.metadata.clone(),
            created_at: crate::clock::now(),
        };
        self.accounts[index].balance = balance;
        self.entries.push(entry.clone());
        Ok(entry)
    }
}

/// A ledger in memory. Every operation holds one lock, so concurrent debits can't overdraw.
#[derive(Debug, Default)]
pub struct MemoryLedger {
    state: Mutex<State>,
}

impl MemoryLedger {
    /// An empty ledger.
    #[must_use]
    pub fn new() -> MemoryLedger {
        MemoryLedger::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl Ledger for MemoryLedger {
    async fn open(&self, key: &AccountKey, overdraft: Overdraft) -> Result<Account> {
        let mut state = self.lock();
        let index = state.open(key, overdraft)?;
        Ok(state.accounts[index].clone())
    }

    async fn account(&self, key: &AccountKey) -> Result<Option<Account>> {
        let state = self.lock();
        Ok(state.index(key).map(|index| state.accounts[index].clone()))
    }

    async fn set_overdraft(&self, key: &AccountKey, overdraft: Overdraft) -> Result<Account> {
        let mut state = self.lock();
        let index = state.open(key, overdraft)?;
        state.accounts[index].overdraft = overdraft;
        Ok(state.accounts[index].clone())
    }

    async fn credit(&self, key: &AccountKey, posting: Posting) -> Result<Entry> {
        let mut state = self.lock();
        let index = state.open(key, Overdraft::None)?;
        state.post(index, Direction::Credit, &posting, None)
    }

    async fn debit(&self, key: &AccountKey, posting: Posting) -> Result<Entry> {
        let mut state = self.lock();
        let index = state.open(key, Overdraft::None)?;
        state.post(index, Direction::Debit, &posting, None)
    }

    async fn reverse(
        &self,
        entry_id: i64,
        amount: Option<Money>,
        posting: Option<Posting>,
    ) -> Result<Entry> {
        let mut state = self.lock();
        let position = state
            .entries
            .iter()
            .position(|entry| entry.id == entry_id)
            .ok_or_else(|| MoneyError::NotFound(format!("ledger entry {entry_id}")))?;
        let original = state.entries[position].clone();
        let amount = amount.unwrap_or_else(|| original.reversible());
        let mut posting = posting.unwrap_or_else(|| Posting::new(amount));
        posting.amount = amount;
        if posting.reference.is_none() {
            posting.reference.clone_from(&original.reference);
        }
        let index = state
            .accounts
            .iter()
            .position(|account| account.id == original.account_id)
            .ok_or_else(|| {
                MoneyError::State(format!("the account of entry {entry_id} is missing"))
            })?;
        if let Some(key) = &posting.idempotency_key
            && let Some(existing) = state.entries.iter().find(|entry| {
                entry.account_id == original.account_id
                    && entry.idempotency_key.as_ref() == Some(key)
            })
        {
            return if existing.reverses == Some(entry_id) && existing.amount == amount {
                Ok(existing.clone())
            } else {
                Err(MoneyError::IdempotencyConflict(key.clone()))
            };
        }
        if amount.minor() > original.reversible().minor() {
            return Err(MoneyError::invalid(format!(
                "only {} of entry {entry_id} is left to reverse",
                original.reversible()
            )));
        }
        let entry = state.post(
            index,
            original.direction.opposite(),
            &posting,
            Some(entry_id),
        )?;
        let reversed = state.entries[position].reversed.add(&amount)?;
        state.entries[position].reversed = reversed;
        Ok(entry)
    }

    async fn transfer(
        &self,
        from: &AccountKey,
        to: &AccountKey,
        posting: Posting,
    ) -> Result<(Entry, Entry)> {
        if from.currency != to.currency {
            return Err(MoneyError::mismatch(from.currency, to.currency));
        }
        let mut state = self.lock();
        let source = state.open(from, Overdraft::None)?;
        let target = state.open(to, Overdraft::None)?;
        // Check the debit first so a refusal changes nothing.
        let account = &state.accounts[source];
        posting.check(account.key.currency)?;
        if posting.idempotency_key.is_none() {
            next_balance(
                &account.balance,
                &account.overdraft,
                Direction::Debit,
                &posting.amount,
            )?;
        }
        let debit = state.post(source, Direction::Debit, &posting, None)?;
        let credit = state.post(target, Direction::Credit, &posting, None)?;
        Ok((debit, credit))
    }

    async fn balance(&self, key: &AccountKey) -> Result<Money> {
        let state = self.lock();
        Ok(state.index(key).map_or_else(
            || Money::zero(key.currency),
            |index| state.accounts[index].balance,
        ))
    }

    async fn entries(&self, key: &AccountKey) -> Result<Vec<Entry>> {
        let state = self.lock();
        let Some(index) = state.index(key) else {
            return Ok(Vec::new());
        };
        let id = state.accounts[index].id;
        Ok(state
            .entries
            .iter()
            .filter(|entry| entry.account_id == id)
            .cloned()
            .collect())
    }
}
