//! Making any model priceable.

use crate::Money;
use crate::discount::SalePrice;

/// Implemented by anything with a price: a course, a bootcamp, a plan, a product, an invoice.
/// [`super::LineItem::of`] turns it into a line.
///
/// ```
/// use money::Money;
/// use money::pricing::{LineItem, Priceable, Pricer};
///
/// struct Course {
///     id: i64,
///     title: String,
///     price: Money,
/// }
///
/// impl Priceable for Course {
///     fn price_key(&self) -> String {
///         format!("course:{}", self.id)
///     }
///     fn price_name(&self) -> String {
///         self.title.clone()
///     }
///     fn price(&self) -> Money {
///         self.price
///     }
///     fn category(&self) -> Option<String> {
///         Some("courses".into())
///     }
/// }
///
/// let course = Course { id: 7, title: "Rust".into(), price: Money::of("900", "EGP")? };
/// let breakdown = Pricer::new(money::Currency::EGP).price(&[LineItem::of(&course, 1)])?;
/// assert_eq!(breakdown.total, course.price);
/// # Ok::<_, money::MoneyError>(())
/// ```
pub trait Priceable {
    /// A stable key for the line (`"course:7"`); discounts scope by it.
    fn price_key(&self) -> String;

    /// The name shown on the line.
    fn price_name(&self) -> String {
        self.price_key()
    }

    /// The regular price of one unit.
    fn price(&self) -> Money;

    /// A sale on the price.
    fn sale_price(&self) -> Option<SalePrice> {
        None
    }

    /// The category discounts scope by.
    fn category(&self) -> Option<String> {
        None
    }

    /// The category taxes are chosen by (the category by default).
    fn tax_category(&self) -> Option<String> {
        self.category()
    }

    /// Whether discounts may apply.
    fn discountable(&self) -> bool {
        true
    }
}
