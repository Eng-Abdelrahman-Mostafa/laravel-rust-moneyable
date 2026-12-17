//! Exact money for [Laravel Rust](https://github.com/laravel/rust-framework).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod currency;
#[cfg(feature = "database")]
pub mod db;
mod decimal;
pub mod discount;
mod error;
pub mod format;
mod money;
pub mod rounding;

pub use currency::{Currency, CurrencyInfo};
pub use decimal::Percent;
pub use error::{MoneyError, Result};
pub use money::Money;
pub use rounding::Rounding;
