# Changelog

All notable changes to this crate are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows semantic versioning
(public types listed in `docs/API.md` change only with a minor version while in `0.x`).

## [0.2.0] - 2026-12-17

### Changed

- **Requires `laravel-rust` 0.4** (was 0.3) and, with the `tenancy` feature,
  `laravel-rust-tenants` 0.5 (was 0.4). Cargo can't build one application against two
  `laravel-rust` versions, so this is a breaking release: applications that stay on
  `laravel-rust` 0.3 keep `laravel-rust-moneyable` 0.1. The crate's own API is unchanged.

### Upgrading from 0.1

1. In `Cargo.toml`, set `laravel-rust = "=0.4.0"`,
   `money = { package = "laravel-rust-moneyable", version = "0.2", ... }` and, if you use it,
   `laravel-rust-tenants = "0.5"`.
2. Work through the [Laravel Rust 0.4 upgrade guide](https://github.com/laravel/rust-framework/blob/v0.4.0/docs/upgrade.md#v0-4-0)
   for your own code. Note that Laravel Rust's `Decimal::round` now rounds halfway values away
   from zero; this crate rounds with its own `Rounding` modes and is not affected.

## [0.1.3] - 2026-12-17

### Added

- Scopes: `Scope { Current, Central, Tenant(id) }` and `Owner`. Every database store takes
  `.scope(..)` (default `Scope::Current`): `DatabaseRates`, `DatabaseRedemptions`,
  `DatabaseCartStore`, `DatabaseLedger`. Central and tenant records live side by side, with one
  shared database or a database per tenant (laravel-rust-tenants).
- A `tenant_id` column on every table, part of every unique key (coupon limits, cart ids, ledger
  accounts and rates are per owner).
- `DatabaseRates::put` / `put_all` for its scope; tenant lookups fall back to central rates
  (`without_central_fallback()` to opt out). `money:rates --store --scope central|tenant:<id>`.
- Layered settings (`money::overrides`): the `SettingsProvider` trait, `SettingsProviders`,
  `StaticSettings`, `EnvSettings`, `TenantDataSettings`, `CachedSettings` and `DatabaseSettings`
  (a spatie/laravel-settings compatible `settings` table, `migrations::settings_table()`).
  Central values apply to every tenant; a tenant overrides any key not locked centrally.
- `MoneySettings::resolve(&Scope)` / `resolve_with(..)`, `MoneyServiceProvider::settings(..)`,
  `settings::GROUP` (`"money"`), and `settings::SettingsBootstrapper` (feature `tenancy`), which
  resolves a tenant's settings when its scope starts so `MoneySettings::current()` sees them.
- A `tax_rules` setting: a tenant's own list of tax rules, replacing the preset.
- `migrations::central()` and `migrations::tenant()`.

### Changed

- `DatabaseLedger`, `DatabaseRedemptions` and `DatabaseCartStore` are no longer `Copy` (they
  carry a scope); clone them instead.

### Upgrading

- Run the new migration `2026_12_17_000005_add_tenant_id_to_money_tables` (`cargo run --
  migrate`, and `tenants:migrate` for tenant databases). In a single database, every existing row
  becomes central-owned (`tenant_id = ''`), which is what 0.1.2 code saw, even when the migration
  runs inside a tenant scope on the shared connection. Inside a tenant's own database or schema the
  migration marks the existing rows as that tenant's.
- Applications that kept tenants' money records in one shared database without telling them apart
  should move each tenant's rows to its id (`UPDATE ... SET tenant_id = '<id>' WHERE ...`) before
  using tenant scopes; otherwise they stay central.
- Settings keep working unchanged: with no provider registered, the tenant's `data.money` still
  overrides the configuration.

## [0.1.2] - 2026-12-17

### Fixed

- Cart lines are keyed by id **and** attributes everywhere, as `Cart::add` already did.
  `Cart::update` used to change the first line with the id, so with two sizes of one shirt it
  could change the wrong size; it now takes the line key (`shirt?size=L`), or an id only one line
  has, and refuses an id several lines share instead of guessing. `Cart::remove` also takes a key
  (one line); an id still removes every line with it. `Refundable::refund_lines` resolves lines the
  same way, so refunding "the L shirt" no longer refunds the M one.

### Added

- `LineItem::key()`, `pricing::line_key(id, &attributes)` and `Cart::line(key)`.
- `PricedLine`, `RefundLineState` and `RefundLine` carry the line's `attributes` (left out of the
  JSON when empty, so stored breakdowns still read) and a `key()`.
- Every README example is compiled as a doctest.

## [0.1.1] - 2026-12-17

### Changed

- Documentation only: a cover image and a Support section at the top of the README, and Gumroad
  links on the repository's Sponsor button.

## [0.1.0] - 2026-12-17

### Added

- `Money` in integer minor units with checked arithmetic, explicit rounding (`Rounding`),
  allocation, splitting, installments, cash rounding and a stable JSON shape; `PreciseMoney` for
  exact intermediate fractions; `MoneyBag` for several currencies.
- `Currency`: the ISO 4217 registry with exponents and English/Arabic names and symbols, custom
  currencies, and `Currency::resolve` for codes, symbols and names in legacy data.
- `Percent`, locale formatting (`en`, `ar`, Arabic-Indic digits, RTL isolation) and parsing of
  typed amounts.
- Database mapping: `#[embed]` amount + currency columns, JSON columns, legacy `numeric` pairs.
- Taxes: inclusive and exclusive prices, compound taxes, rules by region, category and date,
  exemptions, per-line or per-total rounding, registration-dependent charging, presets for Egypt,
  Saudi Arabia and the UAE.
- Discounts: percentage, fixed, capped, fixed price, free, buy X get Y, tiers; scopes; before or
  after tax; priorities and exclusive best-of; sale prices.
- Coupons with windows, minimums, currency, eligibility, usage and per-customer limits, stacking;
  atomic redemptions in memory and in the database.
- Fees (fixed, percentage, ranged), gross-up and minimum charges.
- Exchange rates and conversion: `ExchangeRate`, the `RateProvider` trait, static, HTTP, cached,
  database and chained providers, and `Converter` with rate snapshots.
- `Pricer` and `PriceBreakdown` with reconciled steps; `Priceable` models.
- Ledgers (memory and database) with overdraft policies, idempotent postings, reversals and
  transfers; refund tracking.
- Feature `cart`: carts, shipping rules, coupons, display in another currency, memory, session,
  cache and database stores, and checkout snapshots.
- `MoneyServiceProvider`, `MoneyConfig` from `MONEY_*`, `MoneySettings` with per-tenant overrides
  (feature `tenancy`), migrations, and the `money:currencies` and `money:rates` commands.

[0.1.3]: https://github.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/releases/tag/v0.1.3
[0.1.2]: https://github.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/releases/tag/v0.1.2
[0.1.1]: https://github.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/releases/tag/v0.1.1
[0.1.0]: https://github.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/releases/tag/v0.1.0
