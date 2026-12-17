# Design

How `laravel-rust-moneyable` meets [`REQUIREMENTS.md`](REQUIREMENTS.md). The public types siblings
depend on are listed with their exact shapes in [`API.md`](API.md).

## Layers

```
            ┌───────────────────────────── provider (MoneyServiceProvider, MoneyConfig, commands)
            │         settings (+ tenancy)        cart (feature)        ledger
            │                     \                  |                   /
            │                      pricing (PriceBreakdown, Pricer)  ──  fee
            │                     /        |          \
            │                  tax     discount      fx (ExchangeRate, RateProvider, Converter)
            │                     \        |          /
            │                 Money, PreciseMoney, MoneyBag, Percent, Rounding, format
            └──────────────────────────── Currency (+ registry)       db (feature database)
```

The lower layers are synchronous and pure: no I/O, no global state except the currency registry.
I/O (rate providers, cart stores, ledgers, coupon redemptions) is behind `async` traits with an
in-memory implementation and a framework-backed one.

## Numbers (R-M1, R-M5, R-M12)

- `Money { amount: i64 /* minor units */, currency: Currency }`. Exact, `Copy`, cheap.
- Inexact operations reduce to **`minor × numerator ÷ denominator`** on `BigInt`s and round once
  with `rounding::div_round`, which implements every `Rounding` mode on the exact quotient and
  remainder. Decimals (`laravel::numeric::Decimal`, the framework's exact decimal) are turned into
  `numerator / 10^scale` first, so nothing goes through a float or a precision-limited division.
- `PreciseMoney` is an exact rational amount (`BigInt / BigInt` minor units) for intermediate
  values (a unit price of 100/3, a chained conversion); `round(mode)` turns it into `Money`.
- `Percent` is an exact decimal in percent units.
- Public decimal inputs and outputs are the framework's `Decimal`, so models and requests use the
  same type; `bigdecimal` stays an internal detail.

## Currency identity (R-C1, R-C2)

- `Currency` is `Copy`: an up-to-8-byte ASCII code and the exponent. **Equality and hashing use
  the code and the exponent**, so two definitions of a custom code can never be added together.
- The registry is process-wide (`RwLock<BTreeMap>`), seeded with ISO 4217. Custom currencies are
  registered at boot (`MONEY_CURRENCIES=POINTS:0,TOKEN:4` or `Currency::register`). Registering an
  already-registered code with **another exponent is refused**, ISO or custom; registering the
  same exponent again only updates names and symbols, so parallel tests and repeated boots are
  idempotent.
- Deserializing or decoding a code that isn't registered fails: currencies are data definitions
  that must exist before amounts in them are read. The registry is global, not per tenant: tenants
  choose a *default* currency (`settings`), they don't define different exponents for one code.
- `Currency::resolve` maps dirty values (names, misspelled Arabic names, symbols) to a currency for
  legacy free-text currency columns (§1.2); `Currency::of` stays strict.
- `MAX_EXPONENT = 9` keeps at least 9.2 billion major units inside an `i64`.

## Allocation (R-M7, R-B3)

`Money::allocate(ratios)` gives every part `⌊amount × ratio ÷ Σ⌋` and hands the leftover units to
the largest remainders (ties to the earlier part); parts with a zero ratio never receive one. The
sign is applied after allocating the magnitude, so negative amounts split symmetrically.
`allocate_by(weights)` uses other amounts as ratios (order discount over line totals). The pricing
engine uses only these two, which is why lines always sum to totals.

## Formatting (R-F)

`Formatter` holds a `Locale` (`En`, `Ar`, or custom separators), `Digits` (`Latin` default,
`ArabicIndic`, `Persian`), `Display` (`Code`, `Symbol`, `None`), `Position` (`Before`, `After`,
`LocaleDefault`), spacing, a decimals policy and a bidi policy. The Arabic default produces
`‏⁨150.00⁩ ج.م`-style text: Latin digits, symbol after, the number isolated with FSI/PDI.
`format::parse` is the inverse and is tolerant: any digit system, Arabic separators, RTL/bidi marks,
symbols, codes, names, parentheses and either minus position.

## Taxes (R-T)

- `Tax { id, name, rate: Percent, compound: bool }` — one rate.
- `TaxRule { tax, region, categories, effective window }`; `TaxRules` resolves the taxes for a
  `(region, category, date)`; `TaxPolicy { inclusive, rounding: PerLine | PerTotal, mode, exempt }`.
- `TaxCalculator::compute(base, taxes, inclusive)`:
  - Exclusive: additive taxes are `base × r`; a compound tax's base includes the taxes before it.
  - Inclusive: the combined factor `F` (`1 + Σr` for additive, `∏(1+r)` with compounds) gives the
    net `gross ÷ F` rounded once; the taxes are computed from that net and the **last tax absorbs
    the rounding difference** so `net + Σtaxes == gross` exactly (never extracting
    each tax from the same gross).
- `PerTotal` rounding: line taxes are computed on the exact (unrounded) rational per line, summed
  per tax, rounded once, then allocated back over the lines by their exact share.
- Presets: `tax::presets::egypt_vat()` (14 %), `saudi_vat()` (15 %), `uae_vat()` (5 %), and
  `TaxCharge::WhenRegistered` for "only with a tax number".

## Discounts and coupons (R-D)

- `Discount { id, label, kind: DiscountKind, scope: Scope, stage: Stage, priority, exclusive,
  coupon }` (`coupon` names the code a coupon's discount came from).
- `DiscountKind`: `Percentage`, `Fixed`, `CappedPercentage { percent, cap }`, `FixedPrice`
  (custom price), `Free`, `BuyXGetY { buy, get, percent_off, cheapest_first }`,
  `Tiered(Vec<Tier>)` (by quantity or by amount, each tier a percentage or a fixed amount or a unit
  price).
- `Scope`: `Order`, `Items(ids)`, `Categories(ids)`, `Except { items, categories }`, `Shipping`,
  `OrderAndShipping`. A scoped discount is computed on the eligible base and allocated over the
  eligible lines only (§1.5).
- `Stage`: `BeforeTax` (default) or `AfterTax`.
- `Coupon { code, discount, rules: CouponRules }` with min order, currency, eligibility, limits,
  window, active. `Coupon::check(&CouponContext) -> Result<(), CouponRejection>` is pure; the
  context carries the customer, the time, the order subtotal and the **usage counts**.
- `CouponRedemptions` (async trait) redeems atomically: the in-memory store under a mutex, the
  database store with a counter row it locks by updating it first (portable row lock on PostgreSQL
  and MySQL, write lock on SQLite) before counting and inserting the redemption. A limit reached
  at redemption time is an error, never a log line (§1.5).
- Stacking: discounts are applied in priority order on what is left after the earlier ones.
  Exclusive discounts are compared: each one alone against all the non-exclusive ones together;
  the lowest total wins and the others are reported in `skipped` with the reason `exclusive`.
  Coupons combine only when every one of them is `stackable` (a `CouponRules` flag), and
  `StackingPolicy::max_coupons` bounds how many (default 1).
- `SalePrice { kind: AmountOff | PriceAfter | PercentOff, window }` makes "amount off" versus
  "price after" explicit and clamps to the price.

## Fees (R-FE)

`Fee { kind: Fixed | Percentage | Range { percent, fixed, min, max } }`. `fee.of(amount)`,
`fee.gross_up(net)` (smallest gross with `gross − fee(gross) ≥ net`), `fee.max_within(budget)`
(largest `a` with `a + fee(a) ≤ budget`) solved exactly by bisection on minor units (monotone,
`O(log n)`), not by fixed-point iteration. A fee rule in another currency is an error.
`MinimumCharge` maps currencies to minimum chargeable amounts.

## Currency conversion (R-X)

- `ExchangeRate { from, to, rate: Decimal, on: Option<Date>, provider }` — `to` major units per
  one `from` major unit. `convert(money, mode)` computes
  `minor_to = minor_from × rate × 10^(e_to − e_from)` exactly, rounded once **to the target's
  exponent**.
- `#[async_trait] RateProvider { async fn rate(&self, from, to, on: Option<Date>) -> Result<ExchangeRate> }`.
- Providers: `StaticRates` (a table, with inverse and base-currency triangulation), `ChainRates`
  (first that answers), `CachedRates` (framework cache, TTL, key per pair and date, stale fallback
  when the inner provider fails), `HttpRates` (framework HTTP client, open.er-api / frankfurter
  shapes, numbers read through their shortest decimal text), `DatabaseRates` (`money_exchange_rates`
  table: latest rate on or before the date, inverse fallback).
- `Converter::convert(money, to, on, mode) -> Conversion { from, to, rate snapshot, rounding }`;
  the conversion serializes so it can be stored with the transaction (R-X5).

## Price breakdown and the pricer (R-B, R-P)

`Pricer` is the single engine used by carts, invoices and subscriptions:

1. **Lines**: `gross = unit_price × quantity` (exact).
2. **Line discounts** (tiered, buy-X-get-Y, item-scoped): computed per line, clamped to the line.
3. **Before-tax order discounts** in priority order, each on its eligible base, allocated over
   eligible lines by their current amount; a shipping-scoped share reduces shipping.
4. **Taxes** per line by category and region (inclusive or exclusive), rounded per line or per
   total.
5. **After-tax discounts** on the taxed totals (tax unchanged).
6. **Fees** (fixed or percentage of the subtotal after discounts) and **shipping** (optionally
   taxed).
7. `total = Σ line totals + fees + shipping − after-tax discounts`, never below zero.

The result is a `PriceBreakdown`: `lines`, `subtotal`, `discount_total`, `discounts` (one entry per
applied discount), `tax_total`, `taxes` (per tax), `fees`, `shipping`, `total`, `prices_include_tax`
and `steps` (the explanation, in order). Its JSON is stable and documented in `API.md`.
`Priceable` is the trait a model implements to become a pricer line (`price`, `sale_price`,
`tax_category`, `discountable`, `price_key`).

## Cart (R-CA, feature `cart`)

`Cart { id, currency, items, coupons, discounts, shipping_rules, shipping_choice, fees,
customer, new_customer, region, stacking, metadata }`; `cart.price(&Pricer) -> PriceBreakdown`
(the pricer brings the taxes and the tax policy, e.g. `MoneySettings::current().pricer()`). `CartStore` (async):
`MemoryCartStore`, `SessionCartStore` (a framework `Session`), `CacheCartStore` (framework cache,
which is Redis or the database store depending on configuration), `DatabaseCartStore`
(`money_carts`, JSON payload). `ShippingRule`s: `Flat`, `PerItem { first, additional }`,
`WeightTiers`, `FreeOver`; the cheapest matching rule wins. `cart.display_in(converter, currency)`
converts every figure of a breakdown for display. `cart.checkout(...) -> Checkout` re-validates
coupons, refuses empty carts and amounts below the minimum charge, freezes the lines, the breakdown,
the applied coupons and any rate snapshots, and stamps the time.

## Ledger (R-L)

- `AccountKey { owner, purse, currency }`, `Overdraft::{None, Limit { limit }, Unlimited}`.
- `Entry { id, account_id, direction, amount, balance_after, reversed, reverses, reference,
  description, idempotency_key, metadata, created_at }`; amounts are always positive, the direction carries the
  sign.
- `Ledger` (async trait): `open`, `account`, `set_overdraft`, `credit`, `debit`, `reverse`,
  `transfer`, `balance`, `entries`, `verify`.
  `MemoryLedger` (mutex) and `DatabaseLedger` (`money_ledger_accounts`, `money_ledger_entries`).
  A write takes the account's row lock (an `UPDATE` on the account row first, inside the
  framework transaction), checks the overdraft against the stored balance, inserts the entry with
  `balance_after`, and updates the balance — one transaction (R-L4). `verify` recomputes the
  balance from the entries.
- Idempotency: the same key with the same operation returns the original entry; with a different
  one it is `IdempotencyConflict`.
- `Refundable` tracks a payment: paid, refunded, per-line refunded quantities and amounts,
  shipping refunded once; `refund_amount`, `refund_lines`, `refund_all`, all bounded by what's
  left.

## Settings and tenancy (R-I2)

`MoneySettings { currency, locale, rounding, prices_include_tax, tax_preset, tax_region,
tax_registered, tax_rules }` (`tax_rules: Option<TaxRules>` replaces the preset when set).

- `MoneySettings::resolve(&Scope)` layers `MoneyConfig`, then the registered `SettingsProviders`
  for group `money` (`overrides::SettingsProviders::resolve(owner, "money")`: central values,
  then the tenant's except centrally locked keys), then `apply`s the result; a value that doesn't
  parse is an error naming `money.<key>`. `resolve_with(config, providers, owner)` is the same
  without the container.
- `MoneyServiceProvider::settings(provider)` adds providers (later wins) and registers the
  `SettingsProviders` singleton; with none, `SettingsProviders::defaults()` (the tenant's
  `data.money` through `TenantDataSettings` with the `tenancy` feature), which keeps 0.1.2's
  behaviour.
- `MoneySettings::current()` stays synchronous: it returns the `MoneySettings` that
  `settings::SettingsBootstrapper` (a laravel-rust-tenants bootstrapper) stored in the tenant
  scope, else the configuration and the tenant's `data.money` as before. The bootstrapper
  resolves `Scope::Tenant(id)` while the scope is being built: a task-local marks the tenant as
  "being bootstrapped" so `Scope::Tenant` of that tenant runs on the scope's connection instead of
  entering the tenant again (which would recurse into the bootstrappers). A failed resolve (a
  tenant database without the settings table yet) logs a warning and leaves the fallback.

## Scopes and owners (R-I3)

- `Scope { Current, Central, Tenant(id) }` picks whose records a store touches; `Owner { Central,
  Tenant(id) }` is the resolved owner, stored as `tenant_id` (`''` for central).
- Every database store (`DatabaseRates`, `DatabaseRedemptions`, `DatabaseCartStore`,
  `DatabaseLedger`) has a `scope` field (default `Current`). Each call computes the owner first,
  then runs all of its SQL inside `Scope::run`, which enters the central context
  (`Tenancy::central`) or the tenant (`Tenancy::run` after a store lookup; an unknown tenant is
  `MoneyError::NotFound`), and every statement filters and writes `tenant_id`. Queries are built
  inside the scope because `db::query!` binds the scope's default connection when it's called.
- So one code path covers every layout: no tenancy (everything central), one shared database
  (rows told apart by `tenant_id`), a database or schema per tenant (the tenant's connection; the
  column is the tenant's id there too, harmless and useful when moving tenants between layouts).
- Unique keys include the owner: rates `(tenant_id, base, quote, effective_on)` index, coupon usage
  primary key `(tenant_id, code)`, redemption unique `(tenant_id, code, reference)`, cart primary
  key `(tenant_id, id)`, ledger account unique `(tenant_id, owner, purse, currency)`. Index names
  are short and explicit (MySQL's 64-character limit).
- `DatabaseRates` falls back to central rates for a tenant lookup (direct, then inverse, in the
  tenant's rates first); `without_central_fallback()` turns it off.
- Upgrade migration `2026_12_17_000005_add_tenant_id_to_money_tables`: adds the column with
  default `''` (existing rows central); with the `tenancy` feature, when it runs inside a tenant
  on a connection other than the central one (its own database or schema, `tenants:migrate`) it
  sets `tenant_id` to that tenant on the rows still `''`.

## Database (R-P2, R-I3)

- `Currency` implements the framework's column traits (text code; decoding resolves through the
  registry), so `Money` derives `db::Embed` (`<field>_amount` BIGINT minor + `<field>_currency`)
  and `db::Json`.
- `MajorMoney { amount: Decimal, currency: Currency }` embeds `numeric` major-unit columns;
  `money::db::from_columns(&Decimal, &str, Rounding)` reads legacy pairs with any names.
- Migrations (`database/migrations`): `money_exchange_rates`, `money_carts`,
  `money_coupon_usages` + `money_coupon_redemptions`, `money_ledger_accounts` +
  `money_ledger_entries`. Rates are stored as text so SQLite keeps every digit.

## Provider (R-I1)

`MoneyServiceProvider` registers `MoneyConfig` (env: `MONEY_CURRENCY`, `MONEY_LOCALE`,
`MONEY_ROUNDING`, `MONEY_PRICES_INCLUDE_TAX`, `MONEY_TAX_PRESET`, `MONEY_CURRENCIES`,
`MONEY_FX_DRIVER`, `MONEY_FX_URL`, `MONEY_FX_CACHE_SECONDS`), registers custom currencies at boot,
binds a `Converter` singleton for the configured driver, adds the migrations (database feature) and
the commands `money:currencies` and `money:rates` (fetch and store rates).

## Testing

Unit tests next to each module for the pure layers; integration tests under `tests/` for the
framework parts (embed/json round trips, stores, ledgers, redemptions, rate providers with
`client::fake()`, the provider and commands). Database tests run on SQLite always and on PostgreSQL
and MySQL when `MONEY_TEST_POSTGRES_URL` / `MONEY_TEST_MYSQL_URL` are set (CI sets them and
`MONEY_TEST_STRICT=1` turns a skip into a failure).
