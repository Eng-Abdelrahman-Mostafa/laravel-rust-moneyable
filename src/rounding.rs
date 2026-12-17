//! Rounding modes and exact integer division with rounding.
//!
//! Every operation in this crate that can produce a fraction of a minor unit (multiplying by a
//! rate, dividing, converting, extracting an inclusive tax) computes the exact rational result
//! first and then rounds it once, with the [`Rounding`] the caller chose. Nothing goes through a
//! binary float.

use num_bigint::{BigInt, Sign};
use num_integer::Integer as _;
use num_traits::{Signed as _, Zero as _};
use serde::{Deserialize, Serialize};

/// How to round a value that falls between two representable amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Rounding {
    /// To the nearest; ties away from zero (`2.5 → 3`, `-2.5 → -3`). PHP's `round()`.
    #[default]
    HalfUp,
    /// To the nearest; ties toward zero (`2.5 → 2`).
    HalfDown,
    /// To the nearest; ties to the even neighbour (`2.5 → 2`, `3.5 → 4`). Banker's rounding.
    HalfEven,
    /// Away from zero (`2.1 → 3`, `-2.1 → -3`).
    Up,
    /// Toward zero, truncating (`2.9 → 2`, `-2.9 → -2`).
    Down,
    /// Toward positive infinity (`2.1 → 3`, `-2.9 → -2`). PHP's `ceil()`.
    Ceiling,
    /// Toward negative infinity (`2.9 → 2`, `-2.1 → -3`). PHP's `floor()`.
    Floor,
    /// Refuse to round: an operation whose exact result isn't a whole number of the target unit
    /// fails with [`MoneyError::Inexact`](crate::MoneyError::Inexact).
    Unnecessary,
}

impl Rounding {
    /// Every mode, for documentation and validation.
    pub const ALL: [Rounding; 8] = [
        Rounding::HalfUp,
        Rounding::HalfDown,
        Rounding::HalfEven,
        Rounding::Up,
        Rounding::Down,
        Rounding::Ceiling,
        Rounding::Floor,
        Rounding::Unnecessary,
    ];

    /// The snake-case name (`half_up`), as serialized.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Rounding::HalfUp => "half_up",
            Rounding::HalfDown => "half_down",
            Rounding::HalfEven => "half_even",
            Rounding::Up => "up",
            Rounding::Down => "down",
            Rounding::Ceiling => "ceiling",
            Rounding::Floor => "floor",
            Rounding::Unnecessary => "unnecessary",
        }
    }
}

impl std::str::FromStr for Rounding {
    type Err = crate::MoneyError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        Rounding::ALL
            .into_iter()
            .find(|mode| mode.name() == normalized)
            .or(match normalized.as_str() {
                "bankers" | "banker" | "banker_s" => Some(Rounding::HalfEven),
                "ceil" => Some(Rounding::Ceiling),
                "truncate" => Some(Rounding::Down),
                _ => None,
            })
            .ok_or_else(|| crate::MoneyError::Parse(format!("unknown rounding mode `{value}`")))
    }
}

impl std::fmt::Display for Rounding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// `numerator / denominator`, rounded to an integer with `mode`.
///
/// # Errors
///
/// [`MoneyError::DivisionByZero`](crate::MoneyError::DivisionByZero) for a zero denominator and
/// [`MoneyError::Inexact`](crate::MoneyError::Inexact) when `mode` is
/// [`Rounding::Unnecessary`] and the quotient isn't whole.
pub(crate) fn div_round(
    numerator: &BigInt,
    denominator: &BigInt,
    mode: Rounding,
) -> crate::Result<BigInt> {
    if denominator.is_zero() {
        return Err(crate::MoneyError::DivisionByZero);
    }
    // Work with a positive denominator so the remainder's sign is the quotient's.
    let (numerator, denominator) = if denominator.is_negative() {
        (-numerator, -denominator)
    } else {
        (numerator.clone(), denominator.clone())
    };
    let (quotient, remainder): (BigInt, BigInt) = numerator.div_rem(&denominator);
    if remainder.is_zero() {
        return Ok(quotient);
    }
    let negative: bool = numerator.sign() == Sign::Minus;
    // `quotient` is truncated toward zero; `away` is one step further from zero.
    let away: BigInt = if negative {
        &quotient - 1
    } else {
        &quotient + 1
    };
    let twice: BigInt = remainder.abs() * 2;
    let half = twice.cmp(&denominator);
    let rounded = match mode {
        Rounding::Unnecessary => return Err(crate::MoneyError::Inexact),
        Rounding::Down => quotient,
        Rounding::Up => away,
        Rounding::Ceiling => {
            if negative {
                quotient
            } else {
                away
            }
        }
        Rounding::Floor => {
            if negative {
                away
            } else {
                quotient
            }
        }
        Rounding::HalfUp => match half {
            std::cmp::Ordering::Less => quotient,
            _ => away,
        },
        Rounding::HalfDown => match half {
            std::cmp::Ordering::Greater => away,
            _ => quotient,
        },
        Rounding::HalfEven => match half {
            std::cmp::Ordering::Less => quotient,
            std::cmp::Ordering::Greater => away,
            std::cmp::Ordering::Equal => {
                if quotient.is_even() {
                    quotient
                } else {
                    away
                }
            }
        },
    };
    Ok(rounded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(n: i64, d: i64, mode: Rounding) -> i64 {
        i64::try_from(div_round(&BigInt::from(n), &BigInt::from(d), mode).unwrap()).unwrap()
    }

    #[test]
    fn rounds_every_mode_like_the_reference_table() {
        // value ×10:   55   25   16   11   10  -10  -11  -16  -25  -55
        let cases: [(i64, [i64; 10]); 7] = [
            (0, [6, 3, 2, 2, 1, -1, -2, -2, -3, -6]), // Up
            (1, [5, 2, 1, 1, 1, -1, -1, -1, -2, -5]), // Down
            (2, [6, 3, 2, 2, 1, -1, -1, -1, -2, -5]), // Ceiling
            (3, [5, 2, 1, 1, 1, -1, -2, -2, -3, -6]), // Floor
            (4, [6, 3, 2, 1, 1, -1, -1, -2, -3, -6]), // HalfUp
            (5, [5, 2, 2, 1, 1, -1, -1, -2, -2, -5]), // HalfDown
            (6, [6, 2, 2, 1, 1, -1, -1, -2, -2, -6]), // HalfEven
        ];
        let modes = [
            Rounding::Up,
            Rounding::Down,
            Rounding::Ceiling,
            Rounding::Floor,
            Rounding::HalfUp,
            Rounding::HalfDown,
            Rounding::HalfEven,
        ];
        let inputs = [55, 25, 16, 11, 10, -10, -11, -16, -25, -55];
        for (index, expected) in cases {
            let mode = modes[index as usize];
            for (input, want) in inputs.iter().zip(expected) {
                assert_eq!(r(*input, 10, mode), want, "{mode} of {input}/10");
            }
        }
    }

    #[test]
    fn negative_denominators_and_unnecessary() {
        assert_eq!(r(5, -2, Rounding::HalfUp), -3);
        assert_eq!(r(-5, -2, Rounding::HalfEven), 2);
        assert_eq!(r(10, 5, Rounding::Unnecessary), 2);
        assert!(div_round(&BigInt::from(1), &BigInt::from(3), Rounding::Unnecessary).is_err());
        assert!(div_round(&BigInt::from(1), &BigInt::from(0), Rounding::HalfUp).is_err());
    }

    #[test]
    fn parses_names_and_aliases() {
        assert_eq!("half-even".parse::<Rounding>().unwrap(), Rounding::HalfEven);
        assert_eq!("bankers".parse::<Rounding>().unwrap(), Rounding::HalfEven);
        assert_eq!("CEIL".parse::<Rounding>().unwrap(), Rounding::Ceiling);
        assert!("sideways".parse::<Rounding>().is_err());
    }
}
