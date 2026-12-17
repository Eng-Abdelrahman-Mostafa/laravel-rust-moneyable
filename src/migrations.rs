//! The crate's migrations: exchange rates, coupons, carts and the ledger.
//!
//! Every table has a `tenant_id` column (`''` for the central application). Where the tables must
//! exist depends on the tenancy layout (see the README's *Tenancy* section):
//!
//! | Layout | `migrate` (central) | `tenants:migrate` |
//! |---|---|---|
//! | no tenancy, or one shared database (`TENANCY_ISOLATION=none`, `rls`) | [`central`] | nothing |
//! | database (or schema) per tenant, tenants only | nothing | [`tenant`] |
//! | database per tenant, central and tenant records | [`central`] | [`tenant`] |

laravel::db::migrations!(fn money_migrations = "database/migrations");
laravel::db::migrations!(fn settings_migrations = "database/settings");

/// Every migration of the crate, for `app.migrations().add(money::migrations::all())` (the
/// service provider adds them for you).
#[must_use]
pub fn all() -> laravel::db::Migrations {
    money_migrations()
}

/// The migrations for the central database: the same set as [`all`].
#[must_use]
pub fn central() -> laravel::db::Migrations {
    money_migrations()
}

/// The migrations for each tenant's own database, for
/// `TenancyBuilder::tenant_migrations`: the same set as [`all`]. Running them on an existing tenant
/// database marks the rows already there as that tenant's.
#[must_use]
pub fn tenant() -> laravel::db::Migrations {
    money_migrations()
}

/// The `spatie/laravel-settings` table, for [`DatabaseSettings`](crate::overrides::DatabaseSettings).
#[must_use]
pub fn settings_table() -> laravel::db::Migrations {
    settings_migrations()
}
