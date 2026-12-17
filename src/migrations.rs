//! The crate's migrations: exchange rates, coupons, carts and the ledger.

laravel::db::migrations!(fn money_migrations = "database/migrations");

/// Every migration of the crate, for `app.migrations().add(money::migrations::all())` (the
/// service provider adds them for you).
#[must_use]
pub fn all() -> laravel::db::Migrations {
    money_migrations()
}
