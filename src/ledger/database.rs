//! A ledger in the `money_ledger_accounts` and `money_ledger_entries` tables.

use async_trait::async_trait;
use laravel::db::{self, Driver, Row, Transaction};

use super::{
    Account, AccountKey, Direction, Entry, Ledger, Overdraft, Posting, next_balance, same_posting,
};
use crate::scope::Scope;
use crate::{Currency, Money, MoneyError, Result};

/// A ledger in the database.
///
/// Every posting runs in one transaction: it locks the account row first (an `UPDATE` of the row,
/// which PostgreSQL and MySQL hold until commit and SQLite serializes), reads the stored balance,
/// checks the idempotency key and the overdraft policy, inserts the entry with its
/// `balance_after`, and stores the new balance. Two concurrent debits can't both spend the same
/// money. Transfers lock both accounts in id order.
///
/// Accounts and entries belong to an owner ([`Scope`]): the central application's ledger and
/// each tenant's are apart, also in one shared database. An entry id of another owner is
/// "not found".
#[derive(Debug, Clone, Default)]
pub struct DatabaseLedger {
    scope: Scope,
}

impl DatabaseLedger {
    /// The ledger of the current owner (the current tenant, or central outside one).
    #[must_use]
    pub fn new() -> DatabaseLedger {
        DatabaseLedger::default()
    }

    /// Whose ledger: [`Scope::Current`] (default), [`Scope::Central`] or a tenant's.
    #[must_use]
    pub fn scope(mut self, scope: Scope) -> DatabaseLedger {
        self.scope = scope;
        self
    }

    /// Run `work` with the owner's `tenant_id` key, on the scope's connection.
    async fn within<T, Fut>(&self, work: impl FnOnce(String) -> Fut) -> Result<T>
    where
        Fut: std::future::Future<Output = Result<T>>,
    {
        let tenant = self.scope.owner().key().to_owned();
        self.scope.run(work(tenant)).await?
    }
}

/// A [`MoneyError`] carried through the framework's transaction and recovered after it.
fn carry(error: MoneyError) -> laravel::Error {
    laravel::Error::from(error)
}

fn recover(error: laravel::Error) -> MoneyError {
    match error.downcast_ref::<MoneyError>() {
        Some(error) => error.clone(),
        None => MoneyError::Framework(error),
    }
}

fn read_account(row: &Row) -> laravel::Result<Account> {
    let currency: Currency = row.try_get("currency")?;
    let overdraft = Overdraft::from_parts(
        &row.try_get::<String>("overdraft")?,
        row.try_get::<Option<i64>>("overdraft_limit")?,
        currency,
    )
    .map_err(carry)?;
    Ok(Account {
        id: row.try_get("id")?,
        key: AccountKey::new(
            row.try_get::<String>("owner")?,
            row.try_get::<String>("purse")?,
            currency,
        ),
        balance: Money::from_minor(row.try_get("balance")?, currency),
        overdraft,
    })
}

fn read_entry(row: &Row, currency: Currency) -> laravel::Result<Entry> {
    let metadata = row
        .try_get::<Option<String>>("metadata")?
        .map(|text| serde_json::from_str(&text))
        .transpose()
        .map_err(|error| carry(MoneyError::State(format!("ledger metadata: {error}"))))?;
    Ok(Entry {
        id: row.try_get("id")?,
        account_id: row.try_get("account_id")?,
        direction: Direction::parse(&row.try_get::<String>("direction")?).map_err(carry)?,
        amount: Money::from_minor(row.try_get("amount")?, currency),
        balance_after: Money::from_minor(row.try_get("balance_after")?, currency),
        reversed: Money::from_minor(row.try_get("reversed")?, currency),
        reverses: row.try_get("reverses")?,
        reference: row.try_get("reference")?,
        description: row.try_get("description")?,
        idempotency_key: row.try_get("idempotency_key")?,
        metadata,
        created_at: row.try_get("created_at")?,
    })
}

async fn find_account(tenant: &str, key: &AccountKey) -> laravel::Result<Option<Account>> {
    let tenant = tenant.to_owned();
    let (owner, purse, currency) = (key.owner.clone(), key.purse.clone(), key.currency);
    db::query!(
        "SELECT id, owner, purse, currency, balance, overdraft, overdraft_limit FROM money_ledger_accounts WHERE tenant_id = {tenant} AND owner = {owner} AND purse = {purse} AND currency = {currency}"
    )
    .use_write_connection()
    .select_one()
    .await?
    .as_ref()
    .map(read_account)
    .transpose()
}

/// Lock an account row for the rest of the transaction and read it.
async fn lock(tx: &mut Transaction<'_>, tenant: &str, id: i64) -> laravel::Result<Account> {
    let tenant = tenant.to_owned();
    db::query!(
        tx,
        "UPDATE money_ledger_accounts SET balance = balance WHERE id = {id} AND tenant_id = {tenant}"
    )
    .update()
    .await?;
    let row = db::query!(
        tx,
        "SELECT id, owner, purse, currency, balance, overdraft, overdraft_limit FROM money_ledger_accounts WHERE id = {id} AND tenant_id = {tenant}"
    )
    .select_one()
    .await?
    .ok_or_else(|| carry(MoneyError::NotFound(format!("ledger account {id}"))))?;
    read_account(&row)
}

async fn entry_by_key(
    tx: &mut Transaction<'_>,
    tenant: &str,
    account: &Account,
    key: &str,
) -> laravel::Result<Option<Entry>> {
    let (id, key, tenant) = (account.id, key.to_owned(), tenant.to_owned());
    db::query!(
        tx,
        "SELECT id, account_id, direction, amount, balance_after, reversed, reverses, reference, description, idempotency_key, metadata, created_at FROM money_ledger_entries WHERE tenant_id = {tenant} AND account_id = {id} AND idempotency_key = {key}"
    )
    .select_one()
    .await?
    .as_ref()
    .map(|row| read_entry(row, account.key.currency))
    .transpose()
}

/// Insert an entry and move the balance, on a locked account.
async fn post(
    tx: &mut Transaction<'_>,
    tenant: &str,
    account: &mut Account,
    direction: Direction,
    posting: &Posting,
    reverses: Option<i64>,
) -> laravel::Result<Entry> {
    let balance = next_balance(
        &account.balance,
        &account.overdraft,
        direction,
        &posting.amount,
    )
    .map_err(carry)?;
    let now = laravel::now().timestamp();
    let tenant = tenant.to_owned();
    let account_id = account.id;
    let direction_text = direction.as_str().to_owned();
    let amount = posting.amount.minor();
    let balance_after = balance.minor();
    let zero = 0_i64;
    let reference = posting.reference.clone();
    let description = posting.description.clone();
    let key = posting.idempotency_key.clone();
    let metadata = posting.metadata.as_ref().map(serde_json::Value::to_string);
    let id = if tx.driver() == Driver::MySql || tx.driver() == Driver::MariaDb {
        db::query!(
            tx,
            "INSERT INTO money_ledger_entries (tenant_id, account_id, direction, amount, balance_after, reversed, reverses, reference, description, idempotency_key, metadata, created_at) VALUES ({tenant}, {account_id}, {direction_text}, {amount}, {balance_after}, {zero}, {reverses}, {reference}, {description}, {key}, {metadata}, {now})"
        )
        .insert_returning_id()
        .await?
    } else {
        db::query!(
            tx,
            "INSERT INTO money_ledger_entries (tenant_id, account_id, direction, amount, balance_after, reversed, reverses, reference, description, idempotency_key, metadata, created_at) VALUES ({tenant}, {account_id}, {direction_text}, {amount}, {balance_after}, {zero}, {reverses}, {reference}, {description}, {key}, {metadata}, {now}) RETURNING id"
        )
        .insert_returning_id()
        .await?
    }
    .ok_or_else(|| carry(MoneyError::State("the ledger entry got no id".into())))?;
    db::query!(
        tx,
        "UPDATE money_ledger_accounts SET balance = {balance_after}, updated_at = {now} WHERE id = {account_id} AND tenant_id = {tenant}"
    )
    .update()
    .await?;
    account.balance = balance;
    Ok(Entry {
        id,
        account_id,
        direction,
        amount: posting.amount,
        balance_after: balance,
        reversed: Money::zero(account.key.currency),
        reverses,
        reference,
        description,
        idempotency_key: key,
        metadata: posting.metadata.clone(),
        created_at: now,
    })
}

/// Post on a locked account, honouring the idempotency key.
async fn post_once(
    tx: &mut Transaction<'_>,
    tenant: &str,
    account: &mut Account,
    direction: Direction,
    posting: &Posting,
) -> laravel::Result<Entry> {
    if let Some(key) = &posting.idempotency_key
        && let Some(existing) = entry_by_key(tx, tenant, account, key).await?
    {
        return same_posting(&existing, direction, posting).map_err(carry);
    }
    post(tx, tenant, account, direction, posting, None).await
}

impl DatabaseLedger {
    async fn ensure(tenant: &str, key: &AccountKey, overdraft: Overdraft) -> Result<Account> {
        overdraft.check(key.currency)?;
        if let Some(account) = find_account(tenant, key).await? {
            return Ok(account);
        }
        let (owner, purse, currency) = (key.owner.clone(), key.purse.clone(), key.currency);
        let kind = overdraft.kind().to_owned();
        let limit = match overdraft {
            Overdraft::Limit { limit } => Some(limit.minor()),
            _ => None,
        };
        let now = laravel::now().timestamp();
        let zero = 0_i64;
        let owner_key = tenant.to_owned();
        // A concurrent open of the same account loses on the unique key; read the winner's row.
        let inserted = db::transaction(async move |tx: &mut Transaction<'_>| {
            db::query!(
                tx,
                "INSERT INTO money_ledger_accounts (tenant_id, owner, purse, currency, balance, overdraft, overdraft_limit, created_at, updated_at) VALUES ({owner_key}, {owner}, {purse}, {currency}, {zero}, {kind}, {limit}, {now}, {now})"
            )
            .insert()
            .await?;
            Ok(())
        })
        .await;
        if let Err(error) = inserted {
            tracing::debug!(%error, "ledger account insert raced; reading the existing row");
        }
        find_account(tenant, key).await?.ok_or_else(|| {
            MoneyError::State(format!(
                "could not open the ledger account {}/{}",
                key.owner, key.purse
            ))
        })
    }

    async fn post_to(
        &self,
        key: &AccountKey,
        direction: Direction,
        posting: Posting,
    ) -> Result<Entry> {
        posting.check(key.currency)?;
        self.within(async move |tenant| {
            let account = Self::ensure(&tenant, key, Overdraft::None).await?;
            db::transaction(async move |tx: &mut Transaction<'_>| {
                let mut account = lock(tx, &tenant, account.id).await?;
                post_once(tx, &tenant, &mut account, direction, &posting).await
            })
            .await
            .map_err(recover)
        })
        .await
    }
}

#[async_trait]
impl Ledger for DatabaseLedger {
    async fn open(&self, key: &AccountKey, overdraft: Overdraft) -> Result<Account> {
        self.within(async |tenant| Self::ensure(&tenant, key, overdraft).await)
            .await
    }

    async fn account(&self, key: &AccountKey) -> Result<Option<Account>> {
        self.within(async |tenant| Ok(find_account(&tenant, key).await?))
            .await
    }

    async fn set_overdraft(&self, key: &AccountKey, overdraft: Overdraft) -> Result<Account> {
        self.within(async |tenant| {
        let account = Self::ensure(&tenant, key, overdraft).await?;
        let (id, kind) = (account.id, overdraft.kind().to_owned());
        let limit = match overdraft {
            Overdraft::Limit { limit } => Some(limit.minor()),
            _ => None,
        };
        let now = laravel::now().timestamp();
        db::query!(
            "UPDATE money_ledger_accounts SET overdraft = {kind}, overdraft_limit = {limit}, updated_at = {now} WHERE id = {id} AND tenant_id = {tenant}"
        )
        .update()
        .await?;
        Ok(Account {
            overdraft,
            ..account
        })
        })
        .await
    }

    async fn credit(&self, key: &AccountKey, posting: Posting) -> Result<Entry> {
        self.post_to(key, Direction::Credit, posting).await
    }

    async fn debit(&self, key: &AccountKey, posting: Posting) -> Result<Entry> {
        self.post_to(key, Direction::Debit, posting).await
    }

    async fn reverse(
        &self,
        entry_id: i64,
        amount: Option<Money>,
        posting: Option<Posting>,
    ) -> Result<Entry> {
        self.within(async move |tenant| {
        db::transaction(async move |tx: &mut Transaction<'_>| {
            let owner = tenant.clone();
            let row = db::query!(tx, "SELECT account_id FROM money_ledger_entries WHERE id = {entry_id} AND tenant_id = {owner}")
                .select_one()
                .await?
                .ok_or_else(|| carry(MoneyError::NotFound(format!("ledger entry {entry_id}"))))?;
            let mut account = lock(tx, &tenant, row.try_get("account_id")?).await?;
            let original = db::query!(
                tx,
                "SELECT id, account_id, direction, amount, balance_after, reversed, reverses, reference, description, idempotency_key, metadata, created_at FROM money_ledger_entries WHERE id = {entry_id} AND tenant_id = {owner}"
            )
            .select_one()
            .await?
            .as_ref()
            .map(|row| read_entry(row, account.key.currency))
            .transpose()?
            .ok_or_else(|| carry(MoneyError::NotFound(format!("ledger entry {entry_id}"))))?;
            let amount = amount.unwrap_or_else(|| original.reversible());
            let mut posting = posting.unwrap_or_else(|| Posting::new(amount));
            posting.amount = amount;
            if posting.reference.is_none() {
                posting.reference.clone_from(&original.reference);
            }
            posting.check(account.key.currency).map_err(carry)?;
            if let Some(key) = &posting.idempotency_key
                && let Some(existing) = entry_by_key(tx, &tenant, &account, key).await?
            {
                return if existing.reverses == Some(entry_id) && existing.amount == amount {
                    Ok(existing)
                } else {
                    Err(carry(MoneyError::IdempotencyConflict(key.clone())))
                };
            }
            if amount.minor() > original.reversible().minor() {
                return Err(carry(MoneyError::invalid(format!(
                    "only {} of entry {entry_id} is left to reverse",
                    original.reversible()
                ))));
            }
            let entry = post(tx, &tenant, &mut account, original.direction.opposite(), &posting, Some(entry_id)).await?;
            let taken = amount.minor();
            db::query!(tx, "UPDATE money_ledger_entries SET reversed = reversed + {taken} WHERE id = {entry_id} AND tenant_id = {owner}")
                .update()
                .await?;
            Ok(entry)
        })
        .await
        .map_err(recover)
        })
        .await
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
        if from == to {
            return Err(MoneyError::invalid(
                "a transfer needs two different accounts",
            ));
        }
        posting.check(from.currency)?;
        self.within(async move |tenant| {
            let source = Self::ensure(&tenant, from, Overdraft::None).await?;
            let target = Self::ensure(&tenant, to, Overdraft::None).await?;
            db::transaction(async move |tx: &mut Transaction<'_>| {
                let (first, second) = if source.id <= target.id {
                    (source.id, target.id)
                } else {
                    (target.id, source.id)
                };
                let mut a = lock(tx, &tenant, first).await?;
                let mut b = lock(tx, &tenant, second).await?;
                let (source, target) = if a.id == source.id {
                    (&mut a, &mut b)
                } else {
                    (&mut b, &mut a)
                };
                let debit = post_once(tx, &tenant, source, Direction::Debit, &posting).await?;
                let credit = post_once(tx, &tenant, target, Direction::Credit, &posting).await?;
                Ok((debit, credit))
            })
            .await
            .map_err(recover)
        })
        .await
    }

    async fn balance(&self, key: &AccountKey) -> Result<Money> {
        self.within(async |tenant| {
            Ok(find_account(&tenant, key)
                .await?
                .map_or_else(|| Money::zero(key.currency), |account| account.balance))
        })
        .await
    }

    async fn entries(&self, key: &AccountKey) -> Result<Vec<Entry>> {
        self.within(async |tenant| {
        let Some(account) = find_account(&tenant, key).await? else {
            return Ok(Vec::new());
        };
        let id = account.id;
        let rows = db::query!(
            "SELECT id, account_id, direction, amount, balance_after, reversed, reverses, reference, description, idempotency_key, metadata, created_at FROM money_ledger_entries WHERE tenant_id = {tenant} AND account_id = {id} ORDER BY id"
        )
        .use_write_connection()
        .select()
        .await?;
        Ok(rows
            .iter()
            .map(|row| read_entry(row, key.currency))
            .collect::<laravel::Result<_>>()?)
        })
        .await
    }
}
