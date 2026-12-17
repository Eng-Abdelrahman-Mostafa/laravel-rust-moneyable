# Changelog

All notable changes to this crate are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows semantic versioning
(public types listed in `docs/API.md` change only with a minor version while in `0.x`).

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

[0.1.2]: https://github.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/releases/tag/v0.1.2
[0.1.1]: https://github.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/releases/tag/v0.1.1
[0.1.0]: https://github.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/releases/tag/v0.1.0
