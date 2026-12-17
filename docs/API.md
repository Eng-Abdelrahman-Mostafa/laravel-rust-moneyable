# API reference for dependent crates

This page lists the types other crates build on (`laravel-rust-subscriptions`, `egypay`, the
applications) and the shapes they can rely on: Rust names, JSON and database columns. These names
are stable within `0.x`; a change to any of them is listed in `CHANGELOG.md` and updated here in
the same commit.

Depend on the crate as `money`:

```toml
[dependencies]
money = { package = "laravel-rust-money", version = "0.1", features = ["postgres"] }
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
`saturating_sub_to_zero`, `cash_rounded(mode)`, `Money::sum(iter, currency)`.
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
`database` feature; `DatabaseRates::store(&rate)`).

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

## Errors

`money::MoneyError` (`#[non_exhaustive]`, `Clone`): `CurrencyMismatch{expected, found}`,
`UnknownCurrency`, `InvalidCurrency`, `Overflow`, `DivisionByZero`, `Inexact`, `Parse`, `Invalid`,
`RateNotFound{from, to, on}`, `Provider{provider, message}`, `Coupon{code, reason}`,
`InsufficientFunds{available, requested}`, `IdempotencyConflict`, `NotFound`, `State`,
`Framework(laravel::Error)`. It converts into `laravel::Error`, so `?` works in handlers.
