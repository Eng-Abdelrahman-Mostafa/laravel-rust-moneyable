//! Errors.

/// Everything that can go wrong with money in this crate.
///
/// Arithmetic never panics and never silently wraps: an operation that would mix currencies,
/// overflow, divide by zero or lose a fraction you asked it to keep returns one of these instead.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum MoneyError {
    /// Two amounts in different currencies met in one operation (`100 EGP + 5 USD`).
    #[error("currency mismatch: expected {expected}, found {found}")]
    CurrencyMismatch {
        /// The currency of the left-hand side, or the one the operation was set up for.
        expected: String,
        /// The other currency.
        found: String,
    },
    /// A currency code that isn't in the registry.
    #[error("unknown currency `{0}`")]
    UnknownCurrency(String),
    /// A currency definition that can't be registered (bad code, exponent out of range).
    #[error("invalid currency definition: {0}")]
    InvalidCurrency(String),
    /// The result doesn't fit in an `i64` number of minor units.
    #[error("arithmetic overflow")]
    Overflow,
    /// Division by zero, or allocation over ratios that sum to zero.
    #[error("division by zero")]
    DivisionByZero,
    /// The exact result has a fraction of a minor unit and the rounding mode was
    /// [`Rounding::Unnecessary`](crate::Rounding::Unnecessary), or a parsed amount has more
    /// fractional digits than the currency allows.
    #[error("the result is not exact in the currency's minor unit")]
    Inexact,
    /// Text that isn't an amount, a currency, a percentage or a rounding mode.
    #[error("cannot parse: {0}")]
    Parse(String),
    /// An argument outside its allowed range (a negative ratio, a percentage over 100 where one
    /// isn't allowed, a zero installment count).
    #[error("invalid argument: {0}")]
    Invalid(String),
    /// No exchange rate between two currencies (on a date, when one was asked for).
    #[error("no exchange rate from {from} to {to}{}", on.as_ref().map(|date| format!(" on {date}")).unwrap_or_default())]
    RateNotFound {
        /// The source currency.
        from: String,
        /// The target currency.
        to: String,
        /// The date asked for, `None` for the latest rate.
        on: Option<String>,
    },
    /// A rate provider failed (network, bad payload).
    #[error("exchange-rate provider `{provider}` failed: {message}")]
    Provider {
        /// The provider's name.
        provider: String,
        /// What went wrong.
        message: String,
    },
    /// A coupon that can't be applied, with the reason.
    #[error("coupon `{code}` cannot be applied: {reason}")]
    Coupon {
        /// The coupon code.
        code: String,
        /// Why.
        reason: crate::discount::CouponRejection,
    },
    /// A debit or refund larger than what is available.
    #[error("insufficient funds: {available} available, {requested} requested")]
    InsufficientFunds {
        /// What is available, formatted.
        available: String,
        /// What was asked for, formatted.
        requested: String,
    },
    /// A ledger operation whose idempotency key was already used for a different operation.
    #[error("idempotency key `{0}` was already used for a different operation")]
    IdempotencyConflict(String),
    /// Something that doesn't exist (a cart line, a ledger account, a payment).
    #[error("not found: {0}")]
    NotFound(String),
    /// An operation not allowed in the current state (checking out an empty cart, refunding a
    /// voided payment).
    #[error("not allowed: {0}")]
    State(String),
    /// A framework error (database, cache, HTTP client).
    #[error("{0}")]
    Framework(laravel::Error),
}

impl MoneyError {
    pub(crate) fn mismatch(
        expected: impl std::fmt::Display,
        found: impl std::fmt::Display,
    ) -> Self {
        MoneyError::CurrencyMismatch {
            expected: expected.to_string(),
            found: found.to_string(),
        }
    }

    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        MoneyError::Invalid(message.into())
    }
}

impl From<laravel::Error> for MoneyError {
    fn from(error: laravel::Error) -> Self {
        MoneyError::Framework(error)
    }
}

impl From<laravel::numeric::ParseDecimalError> for MoneyError {
    fn from(error: laravel::numeric::ParseDecimalError) -> Self {
        MoneyError::Parse(error.to_string())
    }
}

/// The crate's result type.
pub type Result<T, E = MoneyError> = std::result::Result<T, E>;

#[cfg(test)]
mod conversion_tests {
    use super::MoneyError;

    fn handler() -> laravel::Result<()> {
        Err(MoneyError::Overflow)?;
        Ok(())
    }

    #[test]
    fn money_errors_become_framework_errors() {
        assert!(handler().is_err());
    }
}
