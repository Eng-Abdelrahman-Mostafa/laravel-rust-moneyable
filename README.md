<p align="center">
  <img src="https://raw.githubusercontent.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/main/assets/cover.png" alt="laravel-rust-moneyable cover" width="640">
</p>

# laravel-rust-moneyable

[![crates.io](https://img.shields.io/crates/v/laravel-rust-moneyable.svg)](https://crates.io/crates/laravel-rust-moneyable)
[![docs.rs](https://img.shields.io/docsrs/laravel-rust-moneyable)](https://docs.rs/laravel-rust-moneyable)
[![CI](https://github.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/actions/workflows/ci.yml/badge.svg)](https://github.com/Eng-Abdelrahman-Mostafa/laravel-rust-moneyable/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

## Support

laravel-rust-moneyable is free and MIT-licensed. If it saves you time, you can support its development:

<p>
  <a href="https://mostafawave675.gumroad.com/l/ngxxjc"><img alt="One-time support on Gumroad" src="https://img.shields.io/badge/One--time_support-Pay_what_you_want-ff90e8?style=for-the-badge&logo=gumroad&logoColor=black"></a>
  <a href="https://mostafawave675.gumroad.com/l/jlkazt"><img alt="Monthly sponsorship on Gumroad" src="https://img.shields.io/badge/Monthly_sponsor-From_%245%2Fmonth-ff90e8?style=for-the-badge&logo=gumroad&logoColor=black"></a>
</p>

- [One-time contribution](https://mostafawave675.gumroad.com/l/ngxxjc): pay what you want.
- [Monthly sponsorship](https://mostafawave675.gumroad.com/l/jlkazt): Supporter $5, Backer $15 or Sponsor $50 a month.

## Overview

Exact money for [Laravel Rust](https://github.com/laravel/rust-framework) applications: amounts in
integer minor units, an ISO 4217 currency registry with custom currencies, Arabic and English
formatting and parsing, explicit rounding, allocation and installments, taxes, discounts and
coupons, fees, currency conversion with dated and cached rates, price breakdowns that explain
every step, ledgers and refunds, and an optional cart.

Nothing in this crate touches `f64`. Every operation that could lose a fraction of a piaster
either takes a `Rounding` or returns an error.

| Module | What it gives |
|---|---|
| `money::{Money, Currency, Percent, Rounding}` | exact amounts, currencies, percentages, rounding modes |
| `money::format` | locale text (`en`, `ar`), Arabic digits, RTL isolation, parsing what people type |
| `money::db` | `#[embed]` columns, JSON columns, legacy `numeric` + currency pairs |
| `money::tax` | inclusive/exclusive, compound, per region and category, exemptions, presets (EG 14 %, SA 15 %, AE 5 %) |
| `money::discount` | percentage, fixed, capped, fixed price, free, buy X get Y, tiers; coupons, redemptions, sale prices |
| `money::fee` | fixed, percentage and ranged fees, gross-up, minimum charges |
| `money::fx` | `ExchangeRate`, `RateProvider`, static, HTTP, cached and database rates, `Converter` |
| `money::pricing` | `Pricer`, `LineItem`, `Priceable`, `PriceBreakdown` |
| `money::ledger` | wallets and purses with overdraft policies, idempotent postings, reversals, refunds |
| `money::cart` | carts, shipping rules, cart stores, checkout snapshots (feature `cart`) |
| `money::settings`, `money::provider` | configuration from `MONEY_*`, per-tenant settings, the service provider and commands |

Features:

| Feature | Enables |
|---|---|
| `cart` | the `cart` module |
| `postgres`, `mysql`, `sqlite` | the database backend (and the `database` parts: rate, redemption, cart and ledger stores, migrations) |
| `tenancy` | per-tenant money settings through `laravel-rust-tenants` 0.5 |

## Install

```toml
[dependencies]
money = { package = "laravel-rust-moneyable", version = "0.2", features = ["postgres", "cart"] }
```

The crate is published as `laravel-rust-moneyable`; its library name is `money`, so the
`package = "..."` rename above lets you write `use money::Money;`.

Register the provider; it reads the `MONEY_*` variables, registers custom currencies, binds a
`Converter`, adds the migrations and the commands:

```rust,no_run
use laravel::Application;
use money::MoneyServiceProvider;

fn main() -> std::process::ExitCode {
    Application::configure()
        .with_providers(|providers| {
            providers.add(MoneyServiceProvider::new());
        })
        .run()
}
```

```env
MONEY_CURRENCY=EGP
MONEY_LOCALE=ar
MONEY_ROUNDING=half_up
MONEY_PRICES_INCLUDE_TAX=false
MONEY_TAX_PRESET=eg_vat          # eg_vat | sa_vat | ae_vat | none
MONEY_TAX_REGION=EG
MONEY_TAX_REGISTERED=true
MONEY_CURRENCIES=PTS:0:Points    # custom currencies, CODE:digits:Name, comma separated
MONEY_FX_DRIVER=http             # none | database | http
MONEY_FX_URL=https://open.er-api.com/v6/latest/{base}
MONEY_FX_CACHE_SECONDS=43200
```

Running the migrations (`cargo run -- migrate`) creates `money_exchange_rates`,
`money_coupon_usages`, `money_coupon_redemptions`, `money_carts`, `money_ledger_accounts` and
`money_ledger_entries`. Use `MoneyServiceProvider::new().without_migrations()` to manage them
yourself.

## Quick start

```rust
use money::{Currency, Money, Rounding};
use money::format::Locale;
use money::pricing::{LineItem, Pricer};
use money::tax::presets;

let price = Money::of("150.25", "EGP")?;            // exact; "150.255" is an error
let total = price.times(3)?;                         // 450.75 EGP
let parts = Money::of("100", "EGP")?.split(3)?;      // 33.34 + 33.33 + 33.33
assert_eq!(Money::of("1234.5", "EGP")?.format(Locale::Ar), "\u{2068}1,234.50\u{2069} ج.م");

let breakdown = Pricer::new(Currency::EGP)
    .taxes(presets::egypt_vat())
    .region("EG")
    .price(&[LineItem::new("book", "Physics", Money::of("100", "EGP")?, 2)])?;
assert_eq!(breakdown.total.to_string(), "228.00 EGP");
# Ok::<_, money::MoneyError>(())
```

## Money

`Money` is `Copy`, holds an `i64` of minor units and a `Currency`, and never mixes currencies:
`add`, `sub`, `times`, `multiply(&Decimal, mode)`, `divide`, `percentage(&Percent, mode)`,
`allocate(&[ratios])`, `allocate_by(&[weights])`, `split(n)`, `installments(n, Remainder::Last)`,
`min`, `max`, `clamp_to`, `cash_rounded`, `covers(&due)`, `Money::sum`. Each returns `Result`;
overflow and currency mismatches are errors, not wraps or panics.

```rust
use money::{Money, Remainder, Rounding, Percent};

let fee = Money::of("1000", "EGP")?.percentage(&Percent::new("2.75")?, Rounding::HalfUp)?; // 27.50
let plan = Money::of("1000", "EGP")?.installments(3, Remainder::First)?;  // 333.34, 333.33, 333.33
let shares = Money::of("10", "EGP")?.allocate(&[1, 1, 1])?;               // never loses a piaster
# Ok::<_, money::MoneyError>(())
```

Rounding modes: `HalfUp`, `HalfDown`, `HalfEven`, `Up`, `Down`, `Ceiling`, `Floor`, and
`Unnecessary` (an error when rounding would be needed). `PreciseMoney` keeps exact fractions of a
minor unit for intermediate results, and `MoneyBag` totals several currencies side by side.

JSON is `{"amount": "150.25", "minor": 15025, "currency": "EGP"}`.

## Currencies

Every ISO 4217 currency with its exponent (KWD 3, JPY 0, EGP 2...), English and Arabic names and
symbols. Custom currencies (points, credits, a school's token) are registered once:

```rust
use money::{Currency, CurrencyInfo};

let points = Currency::register(CurrencyInfo::new("PTS", 0)?.name("Points").name_ar("نقاط"))?;
let egp = Currency::resolve("جنيه")?;     // codes, symbols, English and Arabic names
# Ok::<_, money::MoneyError>(())
```

## Formatting and parsing

```rust
use money::format::{self, Digits, Formatter, Locale};
use money::Money;

let money = Money::of("1234.5", "EGP")?;
money.format(Locale::En);                                  // "E£1,234.50"
Formatter::new(Locale::Ar).digits(Digits::ArabicIndic).format(&money); // Arabic-Indic digits, isolated for RTL
let typed = format::parse("١٬٢٣٤٫٥٠ ج.م", None)?;         // 1234.50 EGP
# Ok::<_, money::MoneyError>(())
```

## Database columns

```rust
use laravel::model::model;
use money::Money;

#[model]
struct Order {
    id: i64,
    #[embed]
    total: Money,          // total_amount BIGINT (minor units) + total_currency
    snapshot: Option<laravel::db::Json<money::PriceBreakdown>>,
}
```

`money::db::MajorMoney` maps legacy `numeric` major-unit columns, and
`money::db::from_columns(&decimal, "EGP", default, mode)` / `to_columns(&money)` read and write any
existing pair.

## Priceable models

```rust
use money::{Money, Priceable};

struct Course { slug: String, price: Money }

impl Priceable for Course {
    fn price_key(&self) -> String { self.slug.clone() }
    fn price(&self) -> Money { self.price }
    fn tax_category(&self) -> Option<String> { Some("education".into()) }
}
// LineItem::of(&course, 1) puts it in a pricer or a cart.
```

## Taxes

```rust
use money::tax::{Tax, TaxPolicy, TaxRule, TaxRules, TaxRounding, presets};

let rules = TaxRules::new()
    .with(TaxRule::new(Tax::new("vat", "VAT", "14")?).regions(["EG"]).exempt(["education"]))
    .with(TaxRule::new(Tax::new("stamp", "Stamp duty", "1")?.compound()).regions(["EG"]));
let policy = TaxPolicy::inclusive().rounding(TaxRounding::PerTotal);
# let _ = (rules, policy, presets::saudi_vat());
# Ok::<_, money::MoneyError>(())
```

Inclusive prices extract the tax so that net + tax equals the price exactly; exclusive prices add
it. Rounding is per line or per total (computed exactly, rounded once, allocated back). Rules can
be limited by region, category and date; `TaxCharge::WhenRegistered` only charges when the seller
has a tax number.

## Discounts and coupons

```rust
use money::discount::{Coupon, Discount, Eligibility, Reward, Scope, Tier};
use money::{Money, Percent};

let summer = Discount::capped("summer", Percent::new("20")?, Money::of("100", "EGP")?);
let bxgy = Discount::buy_x_get_y("pens", 2, 1).scope(Scope::Categories { categories: vec!["pens".into()] });
let bulk = Discount::tiered("bulk", vec![
    Tier::quantity(10, Reward::Percent { percent: Percent::new("5")? }),
    Tier::quantity(50, Reward::Percent { percent: Percent::new("10")? }),
]);
let welcome = Coupon::new("welcome", Discount::fixed("welcome", Money::of("50", "EGP")?))
    .minimum_order(Money::of("300", "EGP")?)
    .eligibility(Eligibility::NewCustomers)
    .usage_limit(1000)
    .per_customer_limit(1);
# let _ = (summer, bxgy, bulk, welcome);
# Ok::<_, money::MoneyError>(())
```

Discounts apply before tax (default) or after tax, in priority order, on what earlier discounts
left; exclusive discounts are compared and the best one wins; every discount that didn't apply is
reported with a reason. `Coupon::check` returns a `CouponRejection` with a stable code
(`expired`, `usage_limit_reached`, `below_minimum`...). `CouponRedemptions` redeems atomically:
`MemoryRedemptions` or `DatabaseRedemptions` (a counter row locked by updating it, so two
concurrent checkouts can't both take the last use). `SalePrice` covers amount-off, price-after and
percent-off sale windows.

## Fees

```rust
use money::fee::{Fee, MinimumCharge};
use money::{Money, Percent, Rounding};

let gateway = Fee::range(Percent::new("2.5")?).fixed(Money::of("2", "EGP")?)
    .min(Money::of("5", "EGP")?).max(Money::of("100", "EGP")?);
gateway.of(&Money::of("1000", "EGP")?, Rounding::HalfUp)?;       // 27.00
gateway.gross_up(&Money::of("1000", "EGP")?, Rounding::HalfUp)?; // 1027.69: charge this to net 1000
MinimumCharge::new().with(Money::of("5", "EGP")?).check(&Money::of("4", "EGP")?).unwrap_err();
# Ok::<_, money::MoneyError>(())
```

## Currency conversion

```rust,no_run
# async fn example() -> Result<(), Box<dyn std::error::Error>> {
use money::fx::{Converter, ExchangeRate, StaticRates};
use money::{Currency, Money};

let converter = Converter::new(StaticRates::new().with(ExchangeRate::new(Currency::USD, Currency::EGP, "48.25")?));
let conversion = converter.convert(&Money::of("10", "USD")?, Currency::EGP, None).await?;
// conversion.converted = 482.50 EGP; conversion.rate is the snapshot to store with the order.
# Ok(()) }
```

Rates carry their day and provider, invert, chain (`then`) and convert exactly before one explicit
rounding. Providers: `StaticRates` (with triangulation through a base), `HttpRates` (open.er-api
and frankfurter shapes, `{base}` and `{date}` in the URL, optional bearer token), `CachedRates`
(the framework cache, 12 h fresh and a 30-day stale copy served when the API fails),
`DatabaseRates` (`money_exchange_rates`, dated, the latest effective rate on or before a day) and
`ChainRates` (first that answers). With the provider, take the converter from the container:
`laravel::container::resolve::<Converter>().await?`.

## Price breakdowns

`Pricer::price` returns a `PriceBreakdown` with the lines (subtotal, discounts, net, taxes,
total), the shipping, applied and skipped discounts, tax totals per tax, fees, cash rounding, the
total and `steps`: an ordered explanation (`subtotal`, `discount`, `tax`, `fee`, `rounding`,
`total`) whose running totals reconcile. `breakdown.converted(&rate, mode)` shows it in another
currency. Its JSON is stable (see `docs/API.md`).

## Ledgers and refunds

```rust,no_run
# async fn example() -> Result<(), Box<dyn std::error::Error>> {
use money::ledger::{AccountKey, DatabaseLedger, Ledger, Overdraft, Posting};
use money::{Currency, Money};

let ledger = DatabaseLedger::new();
let wallet = AccountKey::new("student:42", "wallet", Currency::EGP);
ledger.credit(&wallet, Posting::new(Money::of("500", "EGP")?).idempotency_key("fawry-123")).await?;
ledger.set_overdraft(&AccountKey::new("student:42", "canteen", Currency::EGP),
    Overdraft::Limit { limit: Money::of("50", "EGP")? }).await?;
let spend = ledger.debit(&wallet, Posting::new(Money::of("120", "EGP")?).reference("order-9")).await?;
ledger.reverse(spend.id, Some(Money::of("20", "EGP")?), None).await?;   // partial refund
ledger.verify(&wallet).await?;
# Ok(()) }
```

Entries are never edited; debits check the balance under the account's row lock in the same
transaction as the insert; a retried posting with the same idempotency key returns the first entry.
`Refundable::from_breakdown(&breakdown)` tracks refunds by amount, by units of a line, shipping
once, or everything left, and never refunds more than was paid.

## Cart (feature `cart`)

```rust,no_run
# async fn example() -> Result<(), Box<dyn std::error::Error>> {
use money::cart::{Cart, CartStore, DatabaseCartStore, ShippingRule};
use money::discount::DatabaseRedemptions;
use money::fee::MinimumCharge;
use money::pricing::LineItem;
use money::{Currency, Money, MoneySettings};

let pricer = MoneySettings::current().pricer();
let store = DatabaseCartStore::new();
let mut cart = store.load("user:42").await?.unwrap_or_else(|| Cart::new("user:42", Currency::EGP));
cart.add(LineItem::new("book", "Physics", Money::of("150", "EGP")?, 2))?;
cart.shipping_rule(ShippingRule::per_item("courier", "Courier", Money::of("30", "EGP")?, Money::of("5", "EGP")?));
cart.shipping_rule(ShippingRule::free_over("free", "Free shipping", Money::of("500", "EGP")?));
let coupon = money::Coupon::new("welcome", money::Discount::fixed("welcome", Money::of("50", "EGP")?));
cart.apply_coupon(coupon, &pricer, &DatabaseRedemptions::new()).await?;
store.save(&cart).await?;

let checkout = cart.checkout(&pricer, &DatabaseRedemptions::new(), &MinimumCharge::new()
    .with(Money::of("5", "EGP")?), "order-1001").await?;
// charge checkout.total(); store the checkout JSON with the order.
# Ok(()) }
```

Lines are keyed by id **and** attributes: adding the same id with the same attributes adds to the
quantity, other attributes make another line. Each line has a key (`LineItem::key()`: the id, or
`shirt?colour=red&size=L` when it has attributes) that `update`, `line` and
`Refundable::refund_lines` take; a bare id still works while only one line has it, and is refused
(instead of picking a line) when several do. `remove(id)` removes every line with the id,
`remove(key)` one line.

```rust
use money::cart::Cart;
use money::pricing::LineItem;
use money::{Currency, Money};

let mut cart = Cart::new("guest-42", Currency::EGP);
let shirt = LineItem::new("shirt", "Shirt", Money::of("100", "EGP")?, 1);
cart.add(shirt.clone().attribute("size", "M"))?;
cart.add(shirt.clone().attribute("size", "L"))?;
cart.update("shirt?size=L", 3)?;                // only the L line
assert_eq!(cart.line("shirt?size=M").map(|line| line.quantity), Some(1));
assert!(cart.update("shirt", 2).is_err());       // ambiguous: two lines have that id
assert!(cart.remove("shirt?size=M"));
# Ok::<_, money::MoneyError>(())
```

Stores: `MemoryCartStore`, `SessionCartStore::new(session)`, `CacheCartStore` (any cache store)
and `DatabaseCartStore` (`money_carts`, optional expiry, `latest_for(owner)`, `prune`).
`cart.display_in(&pricer, &converter, Currency::USD, Rounding::HalfUp)` shows the cart in another
currency while it still charges in its own. Checkout re-validates every coupon, redeems them for
the reference (and releases them if a later step fails), and refuses an empty cart or a total
below the minimum charge.

## Tenancy and scopes

Every table has a `tenant_id` column (`''` for central records), and every database store works
for one owner, chosen with a `Scope`:

- `Scope::Current` (the default): the current tenant inside a tenant scope, central otherwise;
- `Scope::Central`: the central records, even from inside a tenant's request;
- `Scope::Tenant(id)` (`Scope::tenant(id)`): that tenant's records, from anywhere.

```rust,no_run
# async fn example() -> Result<(), Box<dyn std::error::Error>> {
use money::fx::{DatabaseRates, ExchangeRate, RateProvider};
use money::ledger::{AccountKey, DatabaseLedger, Ledger, Posting};
use money::{Currency, Money, Scope};

// The platform's own wallet and a tenant's, side by side.
let wallet = AccountKey::new("user:7", "wallet", Currency::EGP);
let topup = Posting::new(Money::of("100", "EGP")?);
DatabaseLedger::new().scope(Scope::Central).credit(&wallet, topup.clone()).await?;
DatabaseLedger::new().scope(Scope::tenant("acme")).credit(&wallet, topup).await?;

// Central rates for everyone; a tenant's own rate wins, and its lookups fall back to central.
DatabaseRates::new()
    .scope(Scope::Central)
    .put(&ExchangeRate::new(Currency::USD, Currency::EGP, "48.5")?)
    .await?;
let rate = DatabaseRates::new().scope(Scope::tenant("acme")).rate(Currency::USD, Currency::EGP, None).await?;
# let _ = rate;
# Ok(()) }
```

`DatabaseRedemptions` (coupon limits are per owner) and `DatabaseCartStore` take `.scope(..)` the
same way; `DatabaseRates::without_central_fallback()` keeps a tenant to its own rates, and
`money:rates --store --scope central|tenant:<id>|current` stores fetched rates for an owner.

It works with every layout of [laravel-rust-tenants](https://crates.io/crates/laravel-rust-tenants)
(feature `tenancy`): without tenancy everything is central; with one shared database the stores
filter by `tenant_id`; with a database (or schema) per tenant they run on the tenant's connection,
and `Scope::Central` reaches the central one. Register the migrations on both sides
(`money::migrations::central()` and, for a database per tenant,
`builder.tenant_migrations(money::migrations::tenant())`).

Upgrading from 0.1.2 adds `tenant_id` to the existing tables (`2026_12_17_000005`): in a shared
database, existing rows become central; run inside a tenant's own database or schema
(`tenants:migrate`), the migration marks that tenant's existing rows as its own.

## Per-tenant settings

`MoneySettings` (`currency`, `locale`, `rounding`, `prices_include_tax`, `tax_preset`,
`tax_region`, `tax_registered`, and `tax_rules`, a tenant's own list of `TaxRule`s replacing the
preset) are layered: the `MONEY_*` configuration, then the central values of the settings
providers (group `money`), then the tenant's values, except keys locked centrally.

```rust,no_run
# async fn example() -> Result<(), Box<dyn std::error::Error>> {
use laravel::Application;
use money::overrides::DatabaseSettings;
use money::{MoneyServiceProvider, MoneySettings, Owner, Scope};
use serde_json::json;

Application::configure().with_providers(|providers| {
    providers.add(
        MoneyServiceProvider::new().settings(DatabaseSettings::new()), // the `settings` table
    );
});

// An admin screen: the platform charges VAT everywhere; one tenant sells in SAR.
let settings = DatabaseSettings::new();
settings.put(&Owner::Central, "money", "tax_preset", &json!("eg_vat"), true).await?; // locked
settings.put(&Owner::Tenant("acme".into()), "money", "currency", &json!("SAR"), false).await?;

let acme = MoneySettings::resolve(&Scope::tenant("acme")).await?;
# let _ = acme;
# Ok(()) }
```

Providers added later win; add `TenantDataSettings::new()` first (feature `tenancy`) to keep the
tenant's `data.money` underneath the table. `DatabaseSettings` reads and writes a spatie/laravel-settings compatible `settings` table
(`money::migrations::settings_table()`): in the central database with a `tenant:<id>:` group
prefix, or in each tenant's own database with a database per tenant. `StaticSettings`,
`EnvSettings` (`MONEY__CURRENCY`, `MONEY__TENANT_<ID>__CURRENCY`, `MONEY__LOCKED__TAX_PRESET`)
and `CachedSettings` are the other providers; implement `SettingsProvider` for your own source.
Without any, the default is the tenant's `data.money` object (feature `tenancy`), as before:
`{"currency": "SAR", "locale": "ar", "tax_preset": "sa_vat", "tax_region": "SA"}`.

`MoneySettings::current()` is synchronous. To make it see database values inside a tenant scope,
add the bootstrapper after tenancy's own, so each tenant's settings are resolved once when its
scope starts:

```rust,ignore
TenancyServiceProvider::new().bootstrappers(|builder| {
    builder
        .default_bootstrappers()
        .bootstrapper(money::settings::SettingsBootstrapper::new())
})
```

Without it, `current()` reads the configuration and the tenant's `data.money`; an invalid value is
logged and ignored there, while `resolve` returns an error naming the key.

## Commands

- `money:currencies [search]` lists the registered currencies.
- `money:rates [BASE] --to USD,SAR [--date 2026-12-01] [--store]` fetches rates through the
  configured provider and optionally stores them in `money_exchange_rates`.

## PHP / Laravel mapping

| Laravel / PHP | Here |
|---|---|
| `moneyphp/money` `Money::EGP(15025)` | `Money::from_minor(15025, Currency::EGP)` |
| `brick/money` `Money::of('150.25', 'EGP')` | `Money::of("150.25", "EGP")?` |
| `$money->allocate([1, 1, 1])` | `money.allocate(&[1, 1, 1])?` |
| `RoundingMode::HALF_UP` | `Rounding::HalfUp` |
| `NumberFormatter` / `Number::currency()` | `money.format(Locale::Ar)`, `Formatter` |
| Eloquent cast `MoneyCast` | `#[embed] total: Money` (`total_amount` + `total_currency`) |
| `config('money.currency')` / `.env` | `MoneyConfig`, `MONEY_*` |
| `darryldecode/cart` `Cart::add()` / `getTotal()` | `cart.add(..)`, `cart.price(&pricer)?.total` |
| `Cart::condition()` (tax, coupon) | `Pricer::taxes`, `Discount`, `Coupon` |
| Cashier `Cashier::formatAmount()` | `money.format(locale)` |
| `bavix/laravel-wallet` `deposit` / `withdraw` / `transfer` | `ledger.credit` / `debit` / `transfer` |
| `exchangerate` packages + `Cache::remember` | `HttpRates` + `CachedRates` |
| `php artisan money:...` | `cargo run -- money:currencies`, `money:rates` |

## Testing

`cargo test --all-features` runs everything; database tests run on SQLite, and on PostgreSQL and
MySQL when `MONEY_TEST_POSTGRES_URL` and `MONEY_TEST_MYSQL_URL` are set (`MONEY_TEST_STRICT=1`
turns a missing backend into a failure).

## License

MIT.
