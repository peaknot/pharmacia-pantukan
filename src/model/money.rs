use std::fmt;
use std::iter::Sum;
use std::ops::Add;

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

        let (whole_str, maybe_frac_str) = decimal::parse_price_input(s)?;

        let whole_price = decimal::validate_whole_price_str(whole_str)?;
        let frac = decimal::validate_fraction_str(maybe_frac_str)?;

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

impl Sum for PriceCents {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |acc, x| acc + x)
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
}
