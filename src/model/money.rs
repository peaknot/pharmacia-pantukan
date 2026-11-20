use std::fmt;
use std::iter::Sum;
use std::ops::Add;
use thiserror::Error;

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum MoneyParseError {
    #[error("price is empty")]
    Empty,
    #[error("price is not a valid number")]
    NotANumber,
    #[error("price has more than two decimal places")]
    TooManyDecimals,
    #[error("price cannot be negative")]
    Negative,
    #[error("price is too large")]
    TooLarge,
}

// Non-negative amount in centavos. Built only by parse or from_cents.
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
    type Error = MoneyParseError;

    fn try_from(input: &str) -> Result<Self, Self::Error> {
        let s = input.trim();
        validate_price_input(s)?;

        let (whole_str, maybe_frac_str) = parse_price_input(s)?;

        let whole_price = validate_whole_price_str(whole_str)?;
        let frac = validate_fraction_str(maybe_frac_str)?;

        let cents = whole_price
            .checked_mul(100)
            .and_then(|c| c.checked_add(frac))
            .ok_or(MoneyParseError::TooLarge)?;

        Ok(Self(cents))
    }
}

fn validate_price_input(input: &str) -> Result<(), MoneyParseError> {
    if input.is_empty() {
        return Err(MoneyParseError::Empty);
    }

    if input.starts_with('-') {
        return Err(MoneyParseError::Negative);
    }
    Ok(())
}

fn parse_price_input(input: &str) -> Result<(&str, Option<&str>), MoneyParseError> {
    let (whole_str, maybe_frac_str) = match input.split_once('.') {
        Some((whole_str, fraction_str)) => {
            if fraction_str.contains('.') {
                return Err(MoneyParseError::NotANumber);
            }
            (whole_str, Some(fraction_str))
        }
        None => (input, None),
    };

    if whole_str.is_empty() && maybe_frac_str.is_none_or(str::is_empty) {
        return Err(MoneyParseError::NotANumber);
    }

    Ok((whole_str, maybe_frac_str))
}

fn validate_whole_price_str(whole_str: &str) -> Result<i64, MoneyParseError> {
    if !whole_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(MoneyParseError::NotANumber);
    }

    if whole_str.is_empty() {
        Ok(0)
    } else {
        let whole = whole_str.parse().map_err(|_| MoneyParseError::TooLarge)?;
        Ok(whole)
    }
}

fn validate_fraction_str(frac_str: Option<&str>) -> Result<i64, MoneyParseError> {
    match frac_str {
        None | Some("") => Ok(0),
        Some(f) if f.len() > 2 => Err(MoneyParseError::TooManyDecimals),
        Some(f) if !f.bytes().all(|b| b.is_ascii_digit()) => Err(MoneyParseError::NotANumber),
        Some(f) => {
            let n: i64 = f.parse().map_err(|_| MoneyParseError::NotANumber)?;
            if f.len() == 1 { Ok(n * 10) } else { Ok(n) }
        }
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
        assert_eq!(PriceCents::parse("12").unwrap().cents(), 1200);
        assert_eq!(PriceCents::parse("12.5").unwrap().cents(), 1250);
        assert_eq!(PriceCents::parse(" 0.05 ").unwrap().cents(), 5);
        assert_eq!(PriceCents::parse("12.50").unwrap().to_string(), "₱12.50");

        assert_eq!(PriceCents::parse(""), Err(MoneyParseError::Empty));
        assert_eq!(PriceCents::parse("abc"), Err(MoneyParseError::NotANumber));
        assert_eq!(
            PriceCents::parse("1.234"),
            Err(MoneyParseError::TooManyDecimals)
        );
        assert_eq!(PriceCents::parse("-5"), Err(MoneyParseError::Negative));
        assert_eq!(PriceCents::from_cents(-1), None);
    }
}
