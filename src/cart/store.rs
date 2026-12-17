//! Where carts live between requests.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use laravel::session::Session;

use super::Cart;
use crate::{MoneyError, Result};

/// A place to keep carts.
#[async_trait]
pub trait CartStore: Send + Sync {
    /// The cart, when there is one.
    ///
    /// # Errors
    ///
    /// The store's errors, and [`MoneyError::State`] for a stored cart that no longer reads.
    async fn load(&self, id: &str) -> Result<Option<Cart>>;

    /// Save the cart.
    ///
    /// # Errors
    ///
    /// The store's errors.
    async fn save(&self, cart: &Cart) -> Result<()>;

    /// Delete the cart.
    ///
    /// # Errors
    ///
    /// The store's errors.
    async fn forget(&self, id: &str) -> Result<()>;
}

/// Carts in memory, for tests and single-process tools.
#[derive(Debug, Default)]
pub struct MemoryCartStore {
    carts: Mutex<HashMap<String, Cart>>,
}

impl MemoryCartStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> MemoryCartStore {
        MemoryCartStore::default()
    }
}

#[async_trait]
impl CartStore for MemoryCartStore {
    async fn load(&self, id: &str) -> Result<Option<Cart>> {
        Ok(self
            .carts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned())
    }

    async fn save(&self, cart: &Cart) -> Result<()> {
        self.carts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(cart.id.clone(), cart.clone());
        Ok(())
    }

    async fn forget(&self, id: &str) -> Result<()> {
        self.carts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        Ok(())
    }
}

/// Carts in the request's session (any session driver). The session is saved when the request
/// finishes.
#[derive(Clone)]
pub struct SessionCartStore {
    session: Session,
    prefix: String,
}

impl std::fmt::Debug for SessionCartStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionCartStore")
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

impl SessionCartStore {
    /// Carts in this session, under `money_cart_<id>`.
    #[must_use]
    pub fn new(session: Session) -> SessionCartStore {
        SessionCartStore {
            session,
            prefix: "money_cart_".into(),
        }
    }

    /// Change the key prefix.
    #[must_use]
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    fn key(&self, id: &str) -> String {
        // The session reads dots as nesting; keep each cart one key.
        format!("{}{}", self.prefix, id.replace('.', "_"))
    }
}

#[async_trait]
impl CartStore for SessionCartStore {
    async fn load(&self, id: &str) -> Result<Option<Cart>> {
        let key = self.key(id);
        match self.session.get::<serde_json::Value>(&key) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(value) => serde_json::from_value(value).map(Some).map_err(|error| {
                MoneyError::State(format!("the cart in the session does not read: {error}"))
            }),
        }
    }

    async fn save(&self, cart: &Cart) -> Result<()> {
        self.session.put(&self.key(&cart.id), cart);
        Ok(())
    }

    async fn forget(&self, id: &str) -> Result<()> {
        self.session.forget(&self.key(id));
        Ok(())
    }
}

/// Carts in the framework cache (Redis, the database store, memory, as configured).
#[derive(Debug, Clone)]
pub struct CacheCartStore {
    store: Option<String>,
    ttl: Duration,
    prefix: String,
}

impl Default for CacheCartStore {
    fn default() -> Self {
        CacheCartStore::new()
    }
}

impl CacheCartStore {
    /// Carts in the default cache store for 30 days.
    #[must_use]
    pub fn new() -> CacheCartStore {
        CacheCartStore {
            store: None,
            ttl: Duration::from_secs(30 * 24 * 3600),
            prefix: "money:cart:".into(),
        }
    }

    /// Use a named cache store.
    #[must_use]
    pub fn store(mut self, store: impl Into<String>) -> Self {
        self.store = Some(store.into());
        self
    }

    /// How long a cart lives after its last save.
    #[must_use]
    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    fn key(&self, id: &str) -> String {
        format!("{}{id}", self.prefix)
    }
}

#[async_trait]
impl CartStore for CacheCartStore {
    async fn load(&self, id: &str) -> Result<Option<Cart>> {
        let key = self.key(id);
        Ok(match &self.store {
            Some(store) => laravel::cache::store(store)?.get::<Cart>(&key).await?,
            None => laravel::cache::get::<Cart>(&key).await?,
        })
    }

    async fn save(&self, cart: &Cart) -> Result<()> {
        let key = self.key(&cart.id);
        match &self.store {
            Some(store) => {
                laravel::cache::store(store)?
                    .put(&key, cart, self.ttl)
                    .await?
            }
            None => laravel::cache::put(&key, cart, self.ttl).await?,
        }
        Ok(())
    }

    async fn forget(&self, id: &str) -> Result<()> {
        let key = self.key(id);
        match &self.store {
            Some(store) => laravel::cache::store(store)?.forget(&key).await?,
            None => laravel::cache::forget(&key).await?,
        };
        Ok(())
    }
}

#[cfg(feature = "database")]
pub use database::DatabaseCartStore;

#[cfg(feature = "database")]
mod database {
    use std::time::Duration;

    use async_trait::async_trait;
    use laravel::db::{self, Transaction};
    use laravel::time::Timestamp;

    use super::{Cart, CartStore};
    use crate::scope::Scope;
    use crate::{MoneyError, Result};

    /// Carts in the `money_carts` table (a JSON payload, the owner, an optional expiry).
    ///
    /// Carts belong to an owner ([`Scope`]): a cart id of the central application and the same id
    /// of a tenant are different carts, also in one shared database.
    #[derive(Debug, Clone, Default)]
    pub struct DatabaseCartStore {
        ttl: Option<Duration>,
        scope: Scope,
    }

    impl DatabaseCartStore {
        /// Carts that never expire, of the current owner.
        #[must_use]
        pub fn new() -> DatabaseCartStore {
            DatabaseCartStore::default()
        }

        /// Whose carts: [`Scope::Current`] (default), [`Scope::Central`] or a tenant's.
        #[must_use]
        pub fn scope(mut self, scope: Scope) -> Self {
            self.scope = scope;
            self
        }

        /// Carts that expire this long after their last save.
        #[must_use]
        pub fn ttl(mut self, ttl: Duration) -> Self {
            self.ttl = Some(ttl);
            self
        }

        /// The most recently saved cart of a customer (to restore it after login).
        ///
        /// # Errors
        ///
        /// The database's errors.
        pub async fn latest_for(&self, owner: &str) -> Result<Option<Cart>> {
            let (owner, now) = (owner.to_owned(), crate::clock::now());
            let tenant = self.scope.owner().key().to_owned();
            // Built inside the scope: `db::query!` binds the default connection when it's called.
            let row = self
                .scope
                .run(async move {
                    db::query!(
                        "SELECT payload FROM money_carts WHERE tenant_id = {tenant} AND owner = {owner} AND (expires_at IS NULL OR expires_at > {now}) ORDER BY updated_at DESC, id DESC LIMIT 1"
                    )
                    .use_write_connection()
                    .select_one()
                    .await
                })
                .await??;
            row.map(|row| read(&row.try_get::<String>("payload")?))
                .transpose()
        }

        /// Delete this owner's expired carts; how many.
        ///
        /// # Errors
        ///
        /// The database's errors.
        pub async fn prune(&self) -> Result<u64> {
            let now = crate::clock::now();
            let tenant = self.scope.owner().key().to_owned();
            Ok(self
                .scope
                .run(async move {
                    db::query!(
                        "DELETE FROM money_carts WHERE tenant_id = {tenant} AND expires_at IS NOT NULL AND expires_at <= {now}"
                    )
                    .delete()
                    .await
                })
                .await??)
        }
    }

    fn read(payload: &str) -> Result<Cart> {
        serde_json::from_str(payload)
            .map_err(|error| MoneyError::State(format!("a stored cart does not read: {error}")))
    }

    #[async_trait]
    impl CartStore for DatabaseCartStore {
        async fn load(&self, id: &str) -> Result<Option<Cart>> {
            let (id, now) = (id.to_owned(), crate::clock::now());
            let tenant = self.scope.owner().key().to_owned();
            let row = self
                .scope
                .run(async move {
                    db::query!(
                        "SELECT payload FROM money_carts WHERE tenant_id = {tenant} AND id = {id} AND (expires_at IS NULL OR expires_at > {now})"
                    )
                    .use_write_connection()
                    .select_one()
                    .await
                })
                .await??;
            row.map(|row| read(&row.try_get::<String>("payload")?))
                .transpose()
        }

        async fn save(&self, cart: &Cart) -> Result<()> {
            let id = cart.id.clone();
            let owner = cart.customer.clone();
            let payload = serde_json::to_string(cart)
                .map_err(|error| MoneyError::State(error.to_string()))?;
            let now = crate::clock::now();
            let expires_at: Option<Timestamp> = match self.ttl {
                Some(ttl) => Some(
                    now.checked_add(
                        laravel::time::SignedDuration::try_from(ttl)
                            .map_err(|_| MoneyError::Overflow)?,
                    )
                    .map_err(|_| MoneyError::Overflow)?,
                ),
                None => None,
            };
            let tenant = self.scope.owner().key().to_owned();
            self.scope.run(async move { db::transaction(async move |tx: &mut Transaction<'_>| {
                let updated = db::query!(
                    tx,
                    "UPDATE money_carts SET owner = {owner}, payload = {payload}, expires_at = {expires_at}, updated_at = {now} WHERE tenant_id = {tenant} AND id = {id}"
                )
                .update()
                .await?;
                if updated == 0 {
                    db::query!(
                        tx,
                        "INSERT INTO money_carts (tenant_id, id, owner, payload, expires_at, created_at, updated_at) VALUES ({tenant}, {id}, {owner}, {payload}, {expires_at}, {now}, {now})"
                    )
                    .insert()
                    .await?;
                }
                Ok(())
            }).await })
            .await??;
            Ok(())
        }

        async fn forget(&self, id: &str) -> Result<()> {
            let id = id.to_owned();
            let tenant = self.scope.owner().key().to_owned();
            self.scope
                .run(async move {
                    db::query!("DELETE FROM money_carts WHERE tenant_id = {tenant} AND id = {id}")
                        .delete()
                        .await
                })
                .await??;
            Ok(())
        }
    }
}
