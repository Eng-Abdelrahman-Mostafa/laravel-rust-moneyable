# Requirements

What `laravel-rust-moneyable` must do, and why. The requirements come from what applications that
sell courses, subscriptions and physical products need when they handle money (catalog prices and
sale prices, coupons, carts, VAT, wallets, refunds, instructor revenue shares, payouts and
currency conversion, in Egypt, the Gulf and elsewhere), and from the best of the PHP/Laravel
ecosystem (moneyphp/money, brick/money, akaunting/laravel-money, cknow/laravel-money,
darryldecode/cart, binafy/laravel-cart, lukepolo/laracart, Laravel Cashier, Bavix wallet).

Requirement ids (`R-…`) are referenced from `DESIGN.md` and from the tests.

---

## 1. Common needs

### 1.1 Money values and storage

- Currencies have different minor units: KWD, BHD, OMR, JOD, IQD, LYD, TND have 3 decimals; JPY,
  KRW, CLP, ISK, XAF, XOF, VND have 0; most have 2.
- Existing schemas often keep the amount as a `numeric(18,3)` major-unit column next to a currency
  column with a free name (`price` + `price_currency`, `amount` + `currency`).
- Floating-point arithmetic is never acceptable for money.

### 1.2 Currencies

- Currency settings entered by people are dirty: a code in any case, a symbol, or an English or
  Arabic name (sometimes misspelled, such as "جنية مصري") all have to resolve to one currency.
- Applications also need custom units (points, tokens).

### 1.3 Formatting

- Arabic interfaces often show Latin digits; amounts in RTL text must stay left-to-right
  (FSI/PDI isolation).
- Codes and symbols are shown either before the number (`$0.02`) or after it (`0.02 ج.م`).

### 1.4 Prices and sale prices

- A sale price may be an amount off, a price after discount or a percentage off, inside a date
  window, and must be stated explicitly so it can never be misread.
- Volume pricing: price breaks by minimum quantity.

### 1.5 Coupons

- Types: free, fixed, percentage (with a cap), custom price; minimum order; global and per-user
  limits; eligibility (all, new users, specific users); date windows; scopes (all, specific items,
  everything except some, products, shipping, or both).
- Limits must hold under concurrent checkouts, and a coupon must be re-validated at checkout.

### 1.6 Taxes

- VAT per line or per total, inclusive or exclusive, with per-country rates (Egypt 14 %, Saudi
  Arabia 15 %, UAE 5 %) and a "charge only once registered for VAT" switch.
- Tax rules by category and region with effective dates; several taxes on one line; invoice-level
  discounts applied before or after tax.

### 1.7 Carts, checkout and shipping

- An order discount spread over lines must keep the lines adding up to the total sent to a
  payment gateway.
- A minimum chargeable amount per currency.
- Shipping: flat, per item (first copy + additional copies), weight tiers, a free-shipping
  threshold; the cheapest matching rule wins.

### 1.8 Wallets, ledgers and refunds

- A wallet is a ledger of credit and debit entries per currency, with several purses per owner
  (for example a main wallet and a canteen purse that may go negative).
- Debits must be safe under concurrency; retries must be idempotent; mistakes are corrected by
  reversing entries, never by edits.
- Refunds: full or partial, per line or spread over lines, shipping refunded at most once.
- Settlement checks compare at the currency's scale and fail closed on a currency mismatch.
- Reports total per currency and never add amounts in different currencies.

### 1.9 Commissions, fees, payouts

- Revenue shares (`line_total × share %`) that never lose a minor unit.
- Payout fees: percentage or fixed with a minimum and maximum, gross-up, and the largest amount
  that fits in a budget once the fee is added.

### 1.10 Exchange rates

- Live rates from an HTTP source with caching and a stale fallback, manual dated rates (the latest
  on or before a date, inverse pairs), conversion rounded to the target currency's exponent, and a
  snapshot of the rate stored with each transaction for later FX gain/loss.

---

## 2. Requirements

### Money (R-M)

- **R-M1** Amounts are whole numbers of minor units (`i64`); no API takes or returns `f32`/`f64`.
- **R-M2** The exponent comes from the currency (ISO 4217 table, 3 for KWD/BHD/OMR/JOD/IQD/LYD/TND,
  0 for JPY…); nothing hard-codes 2 decimals.
- **R-M3** Arithmetic between two amounts refuses different currencies; comparing two currencies is
  never `<` or `>`.
- **R-M4** Overflow is an error, never a wrap or a panic.
- **R-M5** Every inexact operation (multiply, divide, percentage, conversion, tax extraction) is
  computed exactly and rounded **once** with an explicit mode: half-up, half-down, half-even, up,
  down, ceiling, floor, or "unnecessary" (refuse to round).
- **R-M6** Cash rounding per currency (CHF 0.05 …) and rounding to any increment (quarter pounds).
- **R-M7** Allocation without losing a minor unit: by ratios (largest remainder), by weights
  (other amounts), equal splits, installments with the remainder on the first or last one (§1.7,
  §1.9 revenue shares).
- **R-M8** Exact parsing of decimal text, refusing extra digits unless a rounding mode is given;
  conversion from and to the framework's `Decimal` for `numeric(18,3)` columns (§1.1).
- **R-M9** A stable JSON shape for APIs: `{"amount": "150.25", "minor": 15025, "currency": "EGP"}`;
  accepts `amount` or `minor` back.
- **R-M10** A multi-currency bag that totals per currency and never adds across currencies (§1.8).
- **R-M11** Settlement checks: "does this payment cover that amount" at the currency's scale,
  failing closed on a currency mismatch (§1.8).
- **R-M12** High-precision intermediate amounts (unit prices with sub-minor fractions, chained
  conversions) that round to `Money` once.

### Currencies (R-C)

- **R-C1** Registry of every active ISO 4217 currency with numeric code and exponent; constants for
  common ones (EGP, USD, EUR, GBP, SAR, AED, KWD, QAR, BHD, OMR, JOD, JPY, CHF, TRY).
- **R-C2** Custom currencies (points, tokens) registered at boot; an exponent can never be changed
  once registered (stored minor units would change value).
- **R-C3** Arabic and English names and symbols (`ج.م`, `ر.س`, `د.إ`, `د.ك` …).
- **R-C4** Resolve dirty input to a currency: a code in any case, a symbol (`ج.م`, `E£`, `$`), an
  English or Arabic name including common misspellings (`جنية مصري`) (§1.2).

### Formatting and parsing (R-F)

- **R-F1** Locale-aware formatting for English and Arabic: grouping, decimal separator, the
  currency's exponent, negative amounts.
- **R-F2** Digits: Latin by default in every locale (§1.3), Arabic-Indic opt-in.
- **R-F3** Symbol display: ISO code, Latin symbol or Arabic symbol; position before or after; a
  space or not; defaults: English `E£150.00` / `$150.00`, Arabic `150.00 ج.م`.
- **R-F4** Bidirectional safety: in Arabic the number is isolated with FSI/PDI (or LRI/PDI) so
  RTL text never reorders it (§1.3).
- **R-F5** Options to hide zero decimals and to show a fixed number of decimals.
- **R-F6** Parsing of formatted text back to `Money`: Latin, Arabic-Indic and Persian digits,
  Arabic separators (`٫`, `٬`), grouping, symbols or codes, RTL marks, parentheses or a leading or
  trailing minus.

### Taxes (R-T)

- **R-T1** Inclusive and exclusive taxes; extraction from an inclusive price is `p·r/(100+r)`
  rounded once.
- **R-T2** Several taxes on one line: additive (each on the net) or compound (on the net plus the
  taxes before it); inclusive stacks are extracted from the combined rate, never one by one from the
  same gross.
- **R-T3** Rules by region and by category, with effective dates and exemptions (tax-exempt
  customers or items) (§1.6).
- **R-T4** Rounding per line (sum of line taxes, POS) or per total (tax on the summed base), chosen
  by policy.
- **R-T5** Presets: Egyptian VAT 14 %, Saudi VAT 15 %, UAE VAT 5 %, and a "charge only when a tax
  number exists" switch (§1.6).

### Discounts and coupons (R-D)

- **R-D1** Kinds: percentage, fixed amount, capped percentage, fixed price ("custom price"), free,
  buy-X-get-Y, tiered/volume (price breaks by minimum quantity, §1.4).
- **R-D2** A discount never exceeds what it applies to, and never makes a total negative.
- **R-D3** Scope: whole order, specific items/categories, everything except some (`excluded`),
  shipping, or both (§1.5); a scoped coupon discounts **only the eligible lines**.
- **R-D4** Coupons: code, minimum order, user eligibility (all, new users, specific users), global
  and per-user usage limits, date window, currency (a fixed coupon in another currency doesn't
  apply), active flag.
- **R-D5** Stacking: priority order, exclusive coupons, stackable coupons, a maximum number of
  coupons; one coupon per order stays the default (§1.5).
- **R-D6** Applied before tax (default) or after tax (§1.6).
- **R-D7** Validation returns a machine-readable reason (expired, not started, limit reached, below
  minimum, not eligible, wrong currency, inactive, not stackable) for localized messages.
- **R-D8** Re-validation at checkout and an atomic "redeem" check against usage counts (§1.5).
- **R-D9** Sale prices: "amount off" or "price after" stated explicitly, inside an optional date
  window, never above the price (§1.4).

### Fees (R-FE)

- **R-FE1** Fees: fixed, percentage, percentage with minimum and maximum (max wins over min);
  in the amount's currency only — a rule in another currency is an error, not silently skipped
  (§1.9).
- **R-FE2** Gross-up: the amount to charge so that the net after the fee is a target, and the
  inverse "largest amount whose amount + fee fits in a budget" (§1.9).
- **R-FE3** Minimum charge per currency (§1.7).

### Currency conversion (R-X)

- **R-X1** An `ExchangeRate` (from, to, exact decimal rate, date, provider) and a `RateProvider`
  trait.
- **R-X2** Providers: a static table, a database table of dated rates, an HTTP JSON provider
  (open.er-api-style payloads), a chain with fallback, and a cache wrapper on the framework cache.
- **R-X3** Historical rates: the latest rate on or before a date; inverse pairs; triangulation
  through a base currency.
- **R-X4** Conversion rounds to the **target** currency's exponent with an explicit mode (§1.10).
- **R-X5** A conversion snapshot (rate, date, provider, amounts) that can be stored with a
  transaction for later FX gain/loss (§1.10).

### Price breakdown (R-B)

- **R-B1** One breakdown object: lines (unit price, quantity, line discounts, taxes, line total),
  subtotal, discounts, taxes by rate, fees, shipping, total, and the currency.
- **R-B2** Every figure is explainable: an ordered list of steps (`label`, `kind`, `amount`) that
  adds up to the total.
- **R-B3** The lines always add up to the totals (no separately rounded line prices, §1.7);
  the order discount is allocated over lines with largest remainders.
- **R-B4** Serializable for the frontend in a stable shape, including tax so clients never
  compute it themselves.
- **R-B5** Price-including-tax and price-excluding-tax modes.

### Priceable models (R-P)

- **R-P1** A `Priceable` trait any model (course, bootcamp, plan, product, invoice) implements:
  its price, its sale price, its tax category, whether it can be discounted.
- **R-P2** Database mapping: two columns (`<field>_amount` minor units + `<field>_currency`)
  through the framework's `db::Embed`; one JSON column through `db::Json`; and the legacy
  `numeric` + currency-column pair (`price` + `price_currency`) through conversion helpers (§1.1).

### Cart (R-CA, feature `cart`)

- **R-CA1** Items with an id, name, unit price, quantity, attributes, tax category and
  discountability; add, update, remove, clear.
- **R-CA2** Per-line and cart-level discounts and coupons, taxes, shipping and fee hooks; the cart
  prices itself into a `PriceBreakdown`.
- **R-CA3** Shipping: flat, per item (first + additional), weight tiers, free over a threshold, the
  cheapest matching rule wins (§1.7).
- **R-CA4** Multi-currency display: show the cart converted into another currency through a
  converter, while charging in the cart currency.
- **R-CA5** Persistence through the framework: session, cache (Redis or database store), database
  table.
- **R-CA6** Checkout snapshot: frozen lines, breakdown, coupons and rate snapshots; re-validates
  coupons and refuses an empty cart or a total below the minimum charge.

### Ledger (R-L)

- **R-L1** Accounts identified by owner + purse + currency; entries are credits and debits that are
  never edited or deleted.
- **R-L2** Balance is derived from entries per currency; it is never clamped.
- **R-L3** Overdraft policy per account: none (default), a limit, or unlimited (canteen emergency
  credit).
- **R-L4** Debits check the balance under a lock in the same transaction as the insert (§1.8);
  idempotency keys make retries safe.
- **R-L5** Reversals are new entries linked to the original; a reversal can't exceed what is left.
- **R-L6** Refunds: refundable = paid − refunded; full and partial refunds; partial per line or
  spread over lines; shipping refunded at most once (§1.8).
- **R-L7** An in-memory ledger for tests and a database ledger (tables + migrations).

### Framework integration (R-I)

- **R-I1** `MoneyServiceProvider`: a config section from the environment (default currency,
  locale, rounding, prices-include-tax, tax preset, FX provider and cache TTL), custom currencies at
  boot, the converter as a service, the migrations, and console commands
  (`money:currencies`, `money:rates`).
- **R-I2** Feature `tenancy`: per-tenant default currency, locale and tax settings read from the
  tenant's data through `laravel-rust-tenants` (0.5, from crates.io).
- **R-I3** Features `postgres`, `mysql`, `sqlite`; every test that needs a database runs on all
  three in CI.

## 3. Non-goals

- Amounts beyond ±9.2 × 10^18 minor units (an `i64`); 18-decimal crypto tokens. `MAX_EXPONENT` is
  9 so a currency still holds 9.2 billion major units.
- Calling payment gateways (that is `egypay`), subscription plans and quotas (that is
  `laravel-rust-subscriptions`), accounting journals and FX revaluation postings (applications
  build them on the conversion snapshots).
