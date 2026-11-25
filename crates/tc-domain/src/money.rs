//! Money. Always an integer number of **micro-dollars** (1 USD = 1 000 000), never a float.

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, Sub};

use serde::{Deserialize, Serialize};

const MICROS_PER_USD: i64 = 1_000_000;

/// An amount of US dollars in millionths of a dollar. Serialized as a bare integer.
///
/// Costs and caps are `>= 0`; the type itself allows negative values (differences) and the
/// aggregates' `validate()` reject them where they make no sense.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(transparent)]
pub struct UsdMicros(
    // TypeScript has no 64-bit integer: amounts cross the IPC boundary as plain numbers (an
    // amount stays far below 2^53 micro-dollars, i.e. 9 billion dollars).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))] i64,
);

impl UsdMicros {
    /// Zero dollars.
    pub const ZERO: Self = Self(0);

    /// Wraps a raw number of micro-dollars.
    #[must_use]
    pub const fn new(micros: i64) -> Self {
        Self(micros)
    }

    /// Whole dollars (saturating).
    #[must_use]
    pub const fn from_dollars(dollars: i64) -> Self {
        Self(dollars.saturating_mul(MICROS_PER_USD))
    }

    /// Converts a price expressed as a float of dollars, **rounding up** to the next
    /// micro-dollar (estimates must never be too low). Float noise (`0.1 + 0.2`) does not add
    /// a spurious micro-dollar. NaN gives zero; infinities saturate.
    #[must_use]
    pub fn from_usd_f64(usd: f64) -> Self {
        let micros = usd * 1_000_000.0;
        if micros.is_nan() {
            return Self::ZERO;
        }
        let nearest = micros.round();
        let tolerance = 1e-9_f64.max(micros.abs() * 1e-12);
        let exact = if (micros - nearest).abs() <= tolerance {
            nearest
        } else {
            micros.ceil()
        };
        // `as` saturates at the i64 bounds, which is what we want for infinities.
        #[allow(clippy::cast_possible_truncation)]
        Self(exact as i64)
    }

    /// The raw number of micro-dollars.
    #[must_use]
    pub const fn micros(self) -> i64 {
        self.0
    }

    /// Dollars as a float, for ratios and display only (never for accounting).
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn to_usd_f64(self) -> f64 {
        self.0 as f64 / 1_000_000.0
    }

    /// `true` for exactly zero.
    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// `true` when below zero.
    #[must_use]
    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }

    /// Addition that returns `None` on overflow.
    #[must_use]
    pub const fn checked_add(self, rhs: Self) -> Option<Self> {
        match self.0.checked_add(rhs.0) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    /// Subtraction that returns `None` on overflow.
    #[must_use]
    pub const fn checked_sub(self, rhs: Self) -> Option<Self> {
        match self.0.checked_sub(rhs.0) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    /// Multiplication by a quantity that returns `None` on overflow.
    #[must_use]
    pub const fn checked_mul(self, rhs: i64) -> Option<Self> {
        match self.0.checked_mul(rhs) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    /// Addition clamped at the `i64` bounds.
    #[must_use]
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }

    /// Subtraction clamped at the `i64` bounds.
    #[must_use]
    pub const fn saturating_sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }
}

/// Saturating addition (no panic on overflow; 9.2 trillion dollars is unreachable anyway).
impl Add for UsdMicros {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        self.saturating_add(rhs)
    }
}

/// Saturating subtraction.
impl Sub for UsdMicros {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        self.saturating_sub(rhs)
    }
}

impl Sum for UsdMicros {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, Add::add)
    }
}

/// `$12.34`, rounded half-up to the cent (`-$1.50` for negative amounts).
impl fmt::Display for UsdMicros {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let micros = i128::from(self.0);
        let cents = (micros.abs() + 5_000) / 10_000;
        let sign = if micros < 0 && cents != 0 { "-" } else { "" };
        write!(f, "{sign}${}.{:02}", cents / 100, cents % 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_dollars_and_cents_rounded_to_the_cent() {
        assert_eq!(UsdMicros::new(12_340_000).to_string(), "$12.34");
        assert_eq!(UsdMicros::ZERO.to_string(), "$0.00");
        assert_eq!(UsdMicros::new(25_000_000).to_string(), "$25.00");
        assert_eq!(UsdMicros::new(12_344_999).to_string(), "$12.34");
        assert_eq!(UsdMicros::new(12_345_000).to_string(), "$12.35");
        assert_eq!(UsdMicros::new(1).to_string(), "$0.00");
        assert_eq!(UsdMicros::new(1_234_567_890_000).to_string(), "$1234567.89");
        assert_eq!(UsdMicros::new(-1_500_000).to_string(), "-$1.50");
        assert_eq!(UsdMicros::new(-1).to_string(), "$0.00");
        assert_eq!(UsdMicros::new(i64::MIN).to_string(), "-$9223372036854.78");
    }

    #[test]
    fn from_usd_f64_rounds_up_to_the_next_micro() {
        assert_eq!(UsdMicros::from_usd_f64(12.34), UsdMicros::new(12_340_000));
        assert_eq!(UsdMicros::from_usd_f64(0.0), UsdMicros::ZERO);
        assert_eq!(UsdMicros::from_usd_f64(0.000_001_1), UsdMicros::new(2));
        assert_eq!(UsdMicros::from_usd_f64(0.000_000_01), UsdMicros::new(1));
        // float noise must not add a spurious micro-dollar
        assert_eq!(UsdMicros::from_usd_f64(0.1 + 0.2), UsdMicros::new(300_000));
        assert_eq!(UsdMicros::from_usd_f64(0.07 * 5.0), UsdMicros::new(350_000));
    }

    #[test]
    fn from_usd_f64_is_total() {
        assert_eq!(UsdMicros::from_usd_f64(f64::NAN), UsdMicros::ZERO);
        assert_eq!(
            UsdMicros::from_usd_f64(f64::INFINITY),
            UsdMicros::new(i64::MAX)
        );
        assert_eq!(
            UsdMicros::from_usd_f64(f64::NEG_INFINITY),
            UsdMicros::new(i64::MIN)
        );
        assert_eq!(UsdMicros::from_usd_f64(-0.5), UsdMicros::new(-500_000));
    }

    #[test]
    fn checked_and_saturating_arithmetic() {
        let a = UsdMicros::new(i64::MAX);
        assert_eq!(a.checked_add(UsdMicros::new(1)), None);
        assert_eq!(a.saturating_add(UsdMicros::new(1)), a);
        assert_eq!(
            UsdMicros::new(5).checked_sub(UsdMicros::new(7)),
            Some(UsdMicros::new(-2))
        );
        assert_eq!(
            UsdMicros::new(i64::MIN).checked_sub(UsdMicros::new(1)),
            None
        );
        assert_eq!(UsdMicros::new(3).checked_mul(4), Some(UsdMicros::new(12)));
        assert_eq!(UsdMicros::new(i64::MAX).checked_mul(2), None);
        assert_eq!(UsdMicros::new(2) + UsdMicros::new(3), UsdMicros::new(5));
        assert_eq!(UsdMicros::new(2) - UsdMicros::new(3), UsdMicros::new(-1));
        let total: UsdMicros = [1, 2, 3].into_iter().map(UsdMicros::new).sum();
        assert_eq!(total, UsdMicros::new(6));
    }

    #[test]
    fn constructors_and_accessors() {
        assert_eq!(UsdMicros::from_dollars(25), UsdMicros::new(25_000_000));
        assert!(UsdMicros::new(-1).is_negative());
        assert!(!UsdMicros::ZERO.is_negative());
        assert!(UsdMicros::ZERO.is_zero());
        assert_eq!(UsdMicros::new(1_500_000).to_usd_f64(), 1.5);
        assert_eq!(UsdMicros::new(7).micros(), 7);
    }

    #[test]
    fn serializes_as_a_bare_integer() {
        assert_eq!(
            serde_json::to_string(&UsdMicros::new(25_000_000)).unwrap(),
            "25000000"
        );
        let back: UsdMicros = serde_json::from_str("25000000").unwrap();
        assert_eq!(back, UsdMicros::from_dollars(25));
        assert!(serde_json::from_str::<UsdMicros>("1.5").is_err());
    }
}
