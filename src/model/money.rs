use std::fmt;
use std::iter::Sum;
use std::ops::{Add, Mul};

use crate::decimal::{self, DecimalParseErr};

// Non-negative amount in centavos. Built only by try_from or from_cents.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PriceCents(i64);

impl PriceCents {
    pub const ZERO: Self = Self(0);

    pub fn from_cents(cents: i64) -> Option<Self> {
        (cents >= 0).then_some(Self(cents))
    }

    pub fn cents(self) -> i64 {
        self.0
    }
}

impl TryFrom<&str> for PriceCents {
    type Error = DecimalParseErr;

    fn try_from(input: &str) -> Result<Self, Self::Error> {
        let s = input.trim();
        decimal::validate_price_input(s)?;

        let (whole_str, maybe_frac_str) = decimal::parse_decimal_input(s)?;

        let whole_price = decimal::validate_whole_part_str(whole_str)?;
        let frac = decimal::validate_fract_part_str(maybe_frac_str)?;

        let cents = whole_price
            .checked_mul(100)
            .and_then(|c| c.checked_add(frac))
            .ok_or(DecimalParseErr::OutOfRange)?;

        Ok(Self(cents))
    }
}

impl fmt::Display for PriceCents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "₱{}.{:02}", self.0 / 100, self.0 % 100)
    }
}

impl Add for PriceCents {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0 + rhs.0)
    }
}
impl Add<i64> for PriceCents {
    type Output = i64;

    fn add(self, rhs: i64) -> Self::Output {
        self.0 + rhs
    }
}

impl Mul<i64> for PriceCents {
    type Output = i64;
    fn mul(self, rhs: i64) -> Self::Output {
        self.0 * rhs
    }
}

impl Sum for PriceCents {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |acc, x| acc + x)
    }
}

// Basis points, 0..=100_000 (200 = 2.00%, 15_000 = 150.00%).
// Built only by try_from or from_basis_point.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MarkupRate(u32);

impl MarkupRate {
    pub const ZERO: Self = Self(0);
    // BP = Basis points (100_000 = 1,000.00%)
    pub const MAX_BP: u32 = 100_000;

    pub fn is_zero(self) -> bool {
        self == Self::ZERO
    }

    pub fn from_basis_point(bp: u32) -> Option<Self> {
        (bp <= Self::MAX_BP).then_some(Self(bp))
    }

    pub fn basis_point(self) -> u32 {
        self.0
    }
}

impl TryFrom<&str> for MarkupRate {
    type Error = DecimalParseErr;

    fn try_from(input: &str) -> Result<Self, Self::Error> {
        let s = input.trim();
        decimal::validate_price_input(s)?;

        let (whole_str, maybe_frac_str) = decimal::parse_decimal_input(s)?;

        let whole_price = decimal::validate_whole_part_str(whole_str)?;
        let frac = decimal::validate_fract_part_str(maybe_frac_str)?;

        let bp = whole_price
            .checked_mul(100)
            .and_then(|v| v.checked_add(frac))
            .ok_or(DecimalParseErr::OutOfRange)?;

        let bp = u32::try_from(bp).map_err(|_| DecimalParseErr::OutOfRange)?;

        Self::from_basis_point(bp).ok_or(DecimalParseErr::OutOfRange)
    }
}

impl fmt::Display for MarkupRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:02}%", self.0 / 100, self.0 % 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_parse() {
        assert_eq!(PriceCents::try_from("12").unwrap().cents(), 1200);
        assert_eq!(PriceCents::try_from("12.5").unwrap().cents(), 1250);
        assert_eq!(PriceCents::try_from(" 0.05 ").unwrap().cents(), 5);
        assert_eq!(PriceCents::try_from("12.50").unwrap().to_string(), "₱12.50");

        assert_eq!(PriceCents::try_from(""), Err(DecimalParseErr::Empty));
        assert_eq!(
            PriceCents::try_from("abc"),
            Err(DecimalParseErr::NotANumber)
        );
        assert_eq!(
            PriceCents::try_from("1.234"),
            Err(DecimalParseErr::TooManyDecimals)
        );
        assert_eq!(PriceCents::try_from("-5"), Err(DecimalParseErr::Negative));
        assert_eq!(PriceCents::from_cents(-1), None);
    }

    #[test]
    fn markup_parse() {
        assert_eq!(MarkupRate::try_from("2").unwrap().basis_point(), 200);
        assert_eq!(MarkupRate::try_from("2.5").unwrap().basis_point(), 250);

        assert_eq!(MarkupRate::try_from("2.5").unwrap().to_string(), "2.50%");

        assert_eq!(MarkupRate::try_from("0").unwrap().basis_point(), 0);
        assert_eq!(MarkupRate::try_from("100").unwrap().basis_point(), 10_000);
        assert_eq!(MarkupRate::try_from("150").unwrap().basis_point(), 15_000);
        assert_eq!(MarkupRate::try_from("1000").unwrap().basis_point(), 100_000);

        assert_eq!(MarkupRate::try_from("150").unwrap().to_string(), "150.00%");

        assert_eq!(
            MarkupRate::try_from("1000.01"),
            Err(DecimalParseErr::OutOfRange)
        );
        assert_eq!(MarkupRate::try_from("-1"), Err(DecimalParseErr::Negative));
        assert_eq!(MarkupRate::try_from("x"), Err(DecimalParseErr::NotANumber));
        assert_eq!(
            MarkupRate::try_from("1.234"),
            Err(DecimalParseErr::TooManyDecimals)
        );
        assert_eq!(MarkupRate::try_from(""), Err(DecimalParseErr::Empty));
        assert_eq!(MarkupRate::from_basis_point(100_001), None);
    }
}
