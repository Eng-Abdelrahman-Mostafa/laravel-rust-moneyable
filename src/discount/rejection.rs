//! Why a coupon can't be applied.

use serde::{Deserialize, Serialize};

use crate::Money;

/// The machine-readable reason a coupon was refused, for localized messages
/// (`coupons.rejected.<code>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case", tag = "reason")]
#[non_exhaustive]
pub enum CouponRejection {
    /// No coupon has this code.
    #[error("no such coupon")]
    NotFound,
    /// The coupon is switched off.
    #[error("the coupon is inactive")]
    Inactive,
    /// The coupon's window hasn't started.
    #[error("the coupon is not valid yet")]
    NotStarted,
    /// The coupon's window has ended.
    #[error("the coupon has expired")]
    Expired,
    /// The coupon was redeemed as many times as allowed.
    #[error("the coupon has reached its usage limit")]
    UsageLimitReached,
    /// This customer redeemed it as many times as allowed.
    #[error("the coupon was already used the maximum number of times by this customer")]
    CustomerLimitReached,
    /// The order is below the coupon's minimum.
    #[error("the order is below the coupon's minimum of {minimum}")]
    BelowMinimum {
        /// The minimum order.
        minimum: Money,
    },
    /// Only new customers may use it.
    #[error("the coupon is for new customers only")]
    NewCustomersOnly,
    /// The customer isn't on the coupon's list, or is signed out.
    #[error("the coupon is not available to this customer")]
    CustomerNotEligible,
    /// Nothing in the order is covered by the coupon.
    #[error("the coupon does not apply to any item in the order")]
    NoEligibleItems,
    /// A fixed-amount coupon in another currency than the order.
    #[error("the coupon is in {coupon} but the order is in {order}")]
    CurrencyMismatch {
        /// The coupon's currency.
        coupon: String,
        /// The order's currency.
        order: String,
    },
    /// The coupon can't be combined with the ones already applied.
    #[error("the coupon cannot be combined with other coupons")]
    NotStackable,
    /// The order already has as many coupons as allowed.
    #[error("the order already has the maximum number of coupons")]
    TooManyCoupons,
    /// The same code twice.
    #[error("the coupon is already applied")]
    AlreadyApplied,
}

impl CouponRejection {
    /// A stable snake-case code for translations (`"expired"`, `"below_minimum"`).
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            CouponRejection::NotFound => "not_found",
            CouponRejection::Inactive => "inactive",
            CouponRejection::NotStarted => "not_started",
            CouponRejection::Expired => "expired",
            CouponRejection::UsageLimitReached => "usage_limit_reached",
            CouponRejection::CustomerLimitReached => "customer_limit_reached",
            CouponRejection::BelowMinimum { .. } => "below_minimum",
            CouponRejection::NewCustomersOnly => "new_customers_only",
            CouponRejection::CustomerNotEligible => "customer_not_eligible",
            CouponRejection::NoEligibleItems => "no_eligible_items",
            CouponRejection::CurrencyMismatch { .. } => "currency_mismatch",
            CouponRejection::NotStackable => "not_stackable",
            CouponRejection::TooManyCoupons => "too_many_coupons",
            CouponRejection::AlreadyApplied => "already_applied",
        }
    }
}
