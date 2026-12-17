//! Exact money for [Laravel Rust](https://github.com/laravel/rust-framework).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod bag;
#[cfg(feature = "cart")]
pub mod cart;
mod clock;
pub mod currency;
#[cfg(feature = "database")]
pub mod db;
mod decimal;
pub mod discount;
mod error;
pub mod fee;
pub mod format;
pub mod fx;
pub mod ledger;
#[cfg(feature = "database")]
pub mod migrations;
mod money;
pub mod overrides;
mod precise;
pub mod pricing;
pub mod provider;
pub mod rounding;
pub mod scope;
pub mod settings;
pub mod tax;

pub use bag::MoneyBag;
pub use currency::{Currency, CurrencyInfo};
pub use decimal::Percent;
pub use discount::{Coupon, Discount};
pub use error::{MoneyError, Result};
pub use fx::{Converter, ExchangeRate, Rate, RateProvider};
pub use money::{Money, Remainder};
pub use precise::PreciseMoney;
pub use pricing::{LineItem, PriceBreakdown, Priceable, Pricer};
pub use provider::MoneyServiceProvider;
pub use rounding::Rounding;
pub use scope::{Owner, Scope};
pub use settings::{MoneyConfig, MoneySettings};
pub use tax::{Tax, TaxPolicy, TaxRule, TaxRules};

/// Every code example in the README, compiled (and run where it can) as a doctest. The examples
/// use the cart and the database, so they are checked when those features are on
/// (`cargo test --doc --all-features`).
#[cfg(all(doctest, feature = "cart", feature = "database"))]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
