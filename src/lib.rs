//! Exact money for [Laravel Rust](https://github.com/laravel/rust-framework).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod bag;
pub mod currency;
#[cfg(feature = "database")]
pub mod db;
mod decimal;
pub mod discount;
mod error;
pub mod fee;
pub mod format;
pub mod fx;
mod money;
mod precise;
pub mod rounding;
pub mod tax;

pub use bag::MoneyBag;
pub use currency::{Currency, CurrencyInfo};
pub use decimal::Percent;
pub use error::{MoneyError, Result};
pub use fx::{Converter, ExchangeRate, Rate, RateProvider};
pub use money::Money;
pub use precise::PreciseMoney;
pub use rounding::Rounding;
pub use tax::{Tax, TaxPolicy, TaxRule, TaxRules};
