# API reference for dependent crates

This page lists the types other crates build on (`laravel-rust-subscriptions`, `egypay`, the
applications) and the shapes they can rely on: Rust names, JSON and database columns. These names
are stable within `0.x`; a change to any of them is listed in `CHANGELOG.md` and updated here in
the same commit.

Depend on the crate as `money`:

```toml
[dependencies]
money = { package = "laravel-rust-moneyable", version = "0.1", features = ["postgres"] }
```

## Money

`money::Money` — an amount in **integer minor units** (`i64`) of a `Currency`. `Copy`, `Eq`,
`Hash`; `PartialOrd` is `None` across currencies. Never built from `f64`.

| Constructor | Meaning |
|---|---|
| `Money::of("150.25", "EGP")?` | exact parse; more digits than the currency has is an error |
| `Money::parse(text, currency)?` / `parse_rounded(text, currency, mode)?` | exact / rounded parse |
| `Money::from_minor(15025, Currency::EGP)` | minor units |
| `Money::from_major(150, currency)?` | whole units |
| `Money::from_decimal(&decimal, currency, mode)?` | from `laravel::numeric::Decimal` |
| `Money::zero(currency)` | zero |

Arithmetic returns `Result` and refuses mixed currencies (`MoneyError::CurrencyMismatch`) and
overflow (`MoneyError::Overflow`): `add`, `sub`, `negate`, `abs`, `times(i64)`,
`multiply(&Decimal, mode)`, `divide(&Decimal, mode)`, `percentage(&Percent, mode)`,
`allocate(&[u64])`, `allocate_by(&[Money])`, `split(n)`, `min`, `max`, `clamp_to`,
`saturating_sub_to_zero`, `cash_rounded(mode)`, `Money::sum(iter, currency)`,
`installments(count, Remainder::First | Remainder::Last)` (parts that add up exactly; the
remainder goes to the first or the last part), `covers(&due)` (whether a payment settles an amount;
a currency mismatch is an error).
Accessors: `minor()`, `currency()`, `major()` (`"150.25"`), `to_decimal()`, `is_zero`,
`is_positive`, `is_negative`. `Display` is `150.25 EGP`; locale text is `money.format(Locale::Ar)`.

**JSON** (serialize), stable:

```json
{ "amount": "150.25", "minor": 15025, "currency": "EGP" }
```

Deserialize accepts `amount` (string or number, read exactly), `minor`, or both (they must agree),
plus `currency`.

**Database** (`database` feature, via a backend feature):

- `#[embed] price: Money` → columns `price_amount` (BIGINT, minor units) and `price_currency`
  (string, ISO code).
- A plain `snapshot: Money` field → one JSON column with the shape above.
- `money::db::MajorMoney { amount: Decimal, currency }` → `<field>_amount` NUMERIC major units +
  `<field>_currency` (legacy schemas); `money::db::from_columns(&decimal, "currency text",
  default, mode)` and `to_columns(&money)` read and write any legacy pair.

`PreciseMoney` holds an exact fraction of a minor unit for intermediate values; `round(mode)`
gives `Money`. `MoneyBag` totals several currencies without mixing them (JSON: a list of `Money`).

## Currency

`money::Currency` — `Copy`, identified by its code **and** exponent. Constants: `EGP USD EUR GBP
SAR AED KWD QAR BHD OMR JOD JPY CHF TRY`. `Currency::of("EGP")?` (registered codes only),
`Currency::resolve("جنيه مصري")?` (dirty input: symbols, Arabic names, aliases),
`Currency::register(CurrencyInfo::new("PTS", 0)?.name("Points"))?` (custom currencies; changing a
registered exponent is refused). `code()`, `exponent()`, `info()`, `cash_increment()`.
JSON and database: the code as a string (`"EGP"`).

## Percent and Rounding

`money::Percent` — an exact percentage: `Percent::new("14")?`, `from_int(14)`,
`from_basis_points(1400)`, `from_fraction("0.14")?`. JSON: a string, `"14"` (not `"14%"`).

`money::Rounding` — `HalfUp` (default), `HalfDown`, `HalfEven`, `Up`, `Down`, `Ceiling`, `Floor`,
`Unnecessary` (errors when rounding would be needed). JSON/env: snake case (`"half_even"`).

## Exchange rates and conversion — `money::fx`

```rust
pub struct ExchangeRate { pub from: Currency, pub to: Currency, pub rate: Decimal, pub per: Decimal,
                          pub on: Option<Date>, pub provider: String }
pub type Rate = ExchangeRate;

#[async_trait]
pub trait RateProvider: Send + Sync {
    fn name(&self) -> &str;
    async fn rate(&self, from: Currency, to: Currency, on: Option<Date>) -> Result<ExchangeRate>;
}

pub struct Converter;            // Converter::new(provider).rounding(Rounding::HalfUp)
impl Converter {
    pub async fn rate(&self, from, to, on) -> Result<ExchangeRate>;
    pub async fn convert(&self, money: &Money, to: Currency, on: Option<Date>) -> Result<Conversion>;
    pub async fn total(&self, bag: &MoneyBag, to: Currency, on: Option<Date>) -> Result<Money>;
}

pub struct Conversion { pub original: Money, pub converted: Money, pub rate: ExchangeRate,
                        pub rounding: Rounding }
```

`per` units of `from` are worth `rate` units of `to` (major units); `per` is 1 for ordinary quotes
and lets inverse and cross rates stay exact. `rate.convert(&money, mode)` rounds once **to the
target currency's exponent**. Store a `Conversion` (JSON) with any transaction that converted
money; it is the rate snapshot.

`ExchangeRate` JSON: `{"from":"USD","to":"EGP","rate":"48.25","per":"1","on":"2026-12-17","provider":"cbe"}`.

Providers: `StaticRates` (table, inverse, triangulation through `.base(currency)`),
`ChainRates` (first that answers), `CachedRates` (framework cache, 12 h TTL, 30-day stale
fallback), `HttpRates` (open.er-api / frankfurter JSON), `DatabaseRates` (`money_exchange_rates`,
`database` feature; `DatabaseRates::new().scope(scope).put(&rate)`, `DatabaseRates::store(&rate)` for the current scope, central fallback unless `without_central_fallback()`).

## Taxes — `money::tax`

```rust
pub struct Tax { pub id: String, pub name: String, pub rate: Percent, pub compound: bool }
pub struct TaxRule { pub tax: Tax, pub regions: Vec<String>, pub categories: Vec<String>,
                     pub exempt_categories: Vec<String>, pub starts_on: Option<Date>,
                     pub ends_on: Option<Date> }
pub struct TaxRules;             // ordered rules; taxes_for(&TaxQuery { region, category, on })
pub struct TaxPolicy { pub prices_include_tax: bool, pub rounding: TaxRounding /* PerLine | PerTotal */,
                       pub mode: Rounding, pub charge: TaxCharge /* Always | WhenRegistered{registered} | Never */,
                       pub exempt: bool }
pub fn compute(amount: &Money, taxes: &[Tax], inclusive: bool, mode: Rounding) -> Result<TaxResult>;
pub struct TaxResult { pub net: Money, pub taxes: Vec<TaxLine>, pub gross: Money } // net + Σ taxes == gross
```

Presets: `tax::presets::egypt_vat()` (14 %, region `EG`), `saudi_vat()`, `uae_vat()`,
`vat_rate("EG")`, `by_name("eg_vat")`.

## Discounts and coupons — `money::discount`

```rust
pub struct Discount { pub id: String, pub label: String, pub kind: DiscountKind, pub scope: Scope,
                      pub stage: Stage, pub priority: i32, pub exclusive: bool,
                      pub coupon: Option<String> }
pub enum DiscountKind { Percentage{percent}, Fixed{amount}, CappedPercentage{percent, cap},
                        FixedPrice{price}, Free, BuyXGetY{buy, get, percent, cheapest_first},
                        Tiered{tiers: Vec<Tier>} }
pub enum Scope { Order, Items{ids}, Categories{categories}, Except{items, categories}, Shipping,
                 OrderAndShipping }
pub enum Stage { BeforeTax, AfterTax }
pub struct Coupon { pub code: String, pub discount: Discount, pub rules: CouponRules }
pub struct CouponRules { active, starts_at, ends_at, minimum_order, currency, eligibility,
                         usage_limit, per_customer_limit, stackable }
pub struct StackingPolicy { pub max_coupons: usize }   // default 1
pub enum CouponRejection { NotFound, Inactive, NotStarted, Expired, UsageLimitReached,
                           CustomerLimitReached, BelowMinimum{minimum}, NewCustomersOnly,
                           CustomerNotEligible, NoEligibleItems, CurrencyMismatch{coupon, order},
                           NotStackable, TooManyCoupons, AlreadyApplied }
#[async_trait] pub trait CouponRedemptions { uses, redeem, release }  // MemoryRedemptions, DatabaseRedemptions
pub struct SalePrice { pub kind: SaleKind /* AmountOff | PriceAfter | PercentOff */, starts_at, ends_at }
```

Enums serialize with a `"type"` tag in snake case (`{"type":"percentage","percent":"10"}`);
`CouponRejection` with a `"reason"` tag; `rejection.code()` gives the same stable string for
translations.

## Fees — `money::fee`

`Fee::{Fixed{amount}, Percentage{percent}, Range{percent, fixed, min, max}}` (JSON tag `"type"`),
`fee.of(&amount, mode)`, `fee.gross_up(&net, mode)` (charge so that `net` is left),
`fee.max_within(&budget, mode)` (largest amount whose amount + fee fits). `MinimumCharge` maps a
currency to its smallest chargeable amount.

## Pricing — `money::pricing`

```rust
pub struct LineItem { pub id, pub name, pub unit_price: Money, pub quantity: u64, pub category,
                      pub tax_category, pub discountable: bool, pub tax_exempt: bool,
                      pub sale: Option<SalePrice>, pub weight_grams: Option<u64>,
                      pub attributes: BTreeMap<String, String> }
pub trait Priceable { fn price_key(&self) -> String; fn price(&self) -> Money; /* + defaults:
                      price_name, sale_price, category, tax_category, discountable */ }
pub struct Pricer;   // Pricer::new(currency).taxes(rules).region("EG").policy(policy)
                     //   .discount(d).shipping(ShippingCharge).fee(FeeCharge).at(ts).price(&lines)?
```

### `PriceBreakdown` JSON (stable)

```json
{
  "currency": "EGP",
  "prices_include_tax": false,
  "lines": [{
    "id": "course:7", "name": "Rust", "quantity": 1,
    "unit_price": {"amount": "1000.00", "minor": 100000, "currency": "EGP"},
    "regular_unit_price": null,
    "subtotal": {…}, "discounts": [{"id": "launch", "stage": "before_tax", "amount": {…}}],
    "discount_total": {…}, "net": {…},
    "taxes": [{"id": "vat", "name": "…", "rate": "14", "base": {…}, "amount": {…}}],
    "tax_total": {…}, "total": {…}
  }],
  "subtotal": {…},
  "shipping": null,
  "discount_total": {…},
  "discounts": [{"id": "launch", "label": "Launch", "coupon": null, "stage": "before_tax", "amount": {…}}],
  "skipped": [{"id": "small", "coupon": null, "reason": "exclusive"}],
  "tax_total": {…},
  "taxes": [{"id": "vat", "name": "…", "rate": "14", "base": {…}, "amount": {…}}],
  "fee_total": {…},
  "fees": [{"id": "card", "label": "Card surcharge", "amount": {…}}],
  "rounding": {…},
  "total": {…},
  "steps": [{"kind": "subtotal", "label": "Subtotal", "amount": {…}, "running_total": {…}}]
}
```

`shipping`, when present: `{"label", "amount", "discount_total", "net", "taxes", "tax_total",
"total"}`. Step kinds: `subtotal`, `shipping`, `discount` (negative amount), `tax`,
`included_tax` (shown, not added), `fee`, `rounding`, `total`.

Invariants: `total = subtotal + shipping.amount − discount_total + tax_total (exclusive prices
only) + fee_total + rounding`; `Σ line.total + shipping.total + fee_total + rounding = total`; no
line is negative.

## Settings — `money::settings`

`MoneyConfig` is the config section (`MONEY_CURRENCY`, `MONEY_LOCALE`, `MONEY_ROUNDING`,
`MONEY_PRICES_INCLUDE_TAX`, `MONEY_TAX_PRESET`, `MONEY_TAX_REGION`, `MONEY_TAX_REGISTERED`,
`MONEY_CURRENCIES="PTS:0:Points,..."`, `MONEY_FX_DRIVER=none|database|http`, `MONEY_FX_URL`,
`MONEY_FX_CACHE_SECONDS`). `MoneySettings::current()` gives the effective settings (with
`tenancy`, the current tenant's `data.money` object overrides them); `.pricer()`,
`.tax_rules()`, `.tax_policy()` build pricing from them. `MoneyServiceProvider` registers the
section, custom currencies, a `Converter` service (`laravel::container::resolve::<Converter>()`),
the migrations and the `money:currencies` / `money:rates` commands.

```rust
pub const GROUP: &str = "money";
impl MoneySettings {                       // + field `tax_rules: Option<TaxRules>`
    pub async fn resolve(scope: &Scope) -> Result<MoneySettings>;
    pub async fn resolve_with(config: &MoneyConfig, providers: &SettingsProviders, owner: &Owner)
        -> Result<MoneySettings>;
    pub fn current() -> MoneySettings;     // the bootstrapped value inside a tenant scope
}
impl MoneyServiceProvider { pub fn settings(self, provider: impl SettingsProvider) -> Self; }
#[cfg(feature = "tenancy")] pub struct SettingsBootstrapper;   // tenancy::Bootstrapper
```

## Scopes — `money::scope` (re-exported at the root)

```rust
pub enum Scope { Current, Central, Tenant(String) }   // Default: Current
impl Scope {
    pub fn tenant(id: impl Display) -> Scope;
    pub fn parse(text: &str) -> Result<Scope>;          // current | central | tenant:<id>
    pub fn owner(&self) -> Owner;
    pub async fn run<F: Future>(&self, future: F) -> Result<F::Output>;
}
pub enum Owner { Central, Tenant(String) }            // key(): "" or the id (`tenant_id`)
```

`DatabaseRates`, `DatabaseRedemptions`, `DatabaseCartStore` and `DatabaseLedger` take
`.scope(Scope)`; `DatabaseRates` also `put`, `put_all`, `without_central_fallback()`.

## Settings providers — `money::overrides`

`#[async_trait] trait SettingsProvider { async fn load(&self, owner: &Owner, group: &str) ->
Result<SettingsMap>; fn name(&self) -> &'static str; }`; `SettingsProviders::{new, defaults,
with, with_arc, resolve(owner, group)}`; providers `StaticSettings`, `EnvSettings`,
`TenantDataSettings` (`tenancy`), `CachedSettings<P>`, `DatabaseSettings` (`database`;
`put`/`forget`, `TenantRows::{Auto, TenantDatabase, CentralTable}`).

## Ledgers — `money::ledger`

`AccountKey { owner, purse, currency }`, `Overdraft::{None, Limit { limit }, Unlimited}`,
`Posting::new(amount).reference(..).description(..).idempotency_key(..).metadata(json)`.
`#[async_trait] trait Ledger { open, account, set_overdraft, credit, debit, reverse(entry_id,
Option<Money>, Option<Posting>), transfer(from, to, posting) -> (Entry, Entry), balance, entries,
verify }`; `MemoryLedger`, `DatabaseLedger` (`database`). `Entry { id, account_id, direction,
amount (positive), balance_after, reversed, reverses, reference, description, idempotency_key,
metadata, created_at }`. The same idempotency key with the same posting returns the first entry;
otherwise `IdempotencyConflict`. `Refundable::new(paid)` / `Refundable::from_breakdown(&b)` with
`refund_amount`, `refund_spread` (over the lines by what is left), `refund_lines(&[(id, units)], with_shipping, reason)`, `refund_all`,
`remaining`; refunds never exceed what was paid.

## Carts — `money::cart` (feature `cart`)

`Cart::new(id, currency)` with `add(LineItem)`, `update(key, qty)`, `line(key)`, `remove(id or key)`, `clear`, `merge`,
`customer`, `region`, `discount`, `shipping_rule(ShippingRule)`, `choose_shipping`, `fee`,
`stacking`, `meta`; `apply_coupon(coupon, &pricer, &dyn CouponRedemptions).await`,
`remove_coupon`; `price(&pricer) -> PriceBreakdown`; `shipping(&pricer) -> Option<ShippingQuote>`;
`display_in(&pricer, &converter, currency, mode).await -> (PriceBreakdown, ExchangeRate)`;
`checkout(&pricer, &redemptions, &MinimumCharge, reference).await -> Checkout`.
`ShippingRule::{flat, per_item, weight_tiers, free_over}` (+ `regions`, `taxable`).
`Checkout { cart_id, reference, currency, customer, region, lines, breakdown, coupons, shipping,
rates, metadata, created_at }` serializes to JSON for the order record; `checkout.total()` is the
amount to charge; `checkout.release(&redemptions)` gives the coupons back when payment fails.
`CartStore` (async): `MemoryCartStore`, `SessionCartStore::new(session)`, `CacheCartStore`,
`DatabaseCartStore` (`money_carts`).
Lines are keyed by id + attributes: `LineItem::key()` / `pricing::line_key(id, &attributes)` is the
id, or `id?name=value&...` (sorted, `%?&=` percent-encoded) when there are attributes. `update`,
`line` and `Refundable::refund_lines` take a key, or an id that only one line has (an id several
lines share is `MoneyError::Invalid`, never "the first line"); `remove(id)` removes every line with
the id, `remove(key)` one line. `PricedLine`, `RefundLineState` and `RefundLine` carry the
`attributes` (omitted from JSON when empty) and a `key()`.

## Errors

`money::MoneyError` (`#[non_exhaustive]`, `Clone`): `CurrencyMismatch{expected, found}`,
`UnknownCurrency`, `InvalidCurrency`, `Overflow`, `DivisionByZero`, `Inexact`, `Parse`, `Invalid`,
`RateNotFound{from, to, on}`, `Provider{provider, message}`, `Coupon{code, reason}`,
`InsufficientFunds{available, requested}`, `IdempotencyConflict`, `NotFound`, `State`,
`Framework(laravel::Error)`. It converts into `laravel::Error`, so `?` works in handlers.
