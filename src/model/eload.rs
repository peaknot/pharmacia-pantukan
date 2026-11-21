use std::fmt;
use thiserror::Error;

use crate::decimal::{self, DecimalParseErr};

use super::money::PriceCents;
use super::product::ProductStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoadBrand {
    Smart,
    Tnt,
    Globe,
    Tm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Network {
    Smart,
    Globe,
}

// Basis points, 0..=10_000 (200 = 2.00%). Built only by try_from or from_bp.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MarkupRate(u16);

impl MarkupRate {
    pub const ZERO: Self = Self(0);
    // BP = Basis points
    pub const MAX_BP: u16 = 10_000;

    pub fn from_basis_point(bp: u16) -> Option<Self> {
        (bp <= Self::MAX_BP).then_some(Self(bp))
    }

    pub fn basis_point(self) -> u16 {
        self.0
    }
}
impl TryFrom<&str> for MarkupRate {
    type Error = DecimalParseErr;
    fn try_from(input: &str) -> Result<Self, Self::Error> {
        let s = input.trim();
        decimal::validate_price_input(s)?;

        let (whole_str, maybe_frac_str) = decimal::parse_price_input(s)?;

        let whole_price = decimal::validate_whole_price_str(whole_str)?;
        let frac = decimal::validate_fraction_str(maybe_frac_str)?;

        let bp = whole_price
            .checked_mul(100)
            .and_then(|v| v.checked_add(frac))
            .ok_or(DecimalParseErr::OutOfRange)?;
        let bp = u16::try_from(bp).map_err(|_| DecimalParseErr::OutOfRange)?;

        Self::from_basis_point(bp).ok_or(DecimalParseErr::OutOfRange)
    }
}

// "09" + 9 digits. Built only by parse, which accepts "0917 123 4567",
// "+639171234567" and "639171234567", and stores "09171234567".
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PhoneNumber(String);

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum PhoneParseError {
    #[error("phone number must be a PH mobile number (09XXXXXXXXX)")]
    InvalidFormat,
}

impl PhoneNumber {
    pub fn parse(s: &str) -> Result<Self, PhoneParseError> {
        let cleaned: String = s
            .chars()
            .filter(|c| !c.is_ascii_whitespace() && *c != '-')
            .collect();

        let normalized = if let Some(rest) = cleaned.strip_prefix("+639") {
            format!("09{rest}")
        } else if let Some(rest) = cleaned.strip_prefix("639") {
            format!("09{rest}")
        } else {
            cleaned
        };

        if normalized.len() == 11
            && normalized.starts_with("09")
            && normalized.bytes().all(|b| b.is_ascii_digit())
        {
            Ok(Self(normalized))
        } else {
            Err(PhoneParseError::InvalidFormat)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PhoneNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PromoId(pub i64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPromo {
    pub brand: LoadBrand,
    pub code: String,
    pub description: Option<String>,
    pub load_amount: PriceCents,
    pub price: PriceCents,
    pub status: ProductStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Promo {
    pub id: PromoId,
    pub brand: LoadBrand,
    pub code: String,
    pub description: Option<String>,
    pub load_amount: PriceCents,
    pub price: PriceCents,
    pub status: ProductStatus,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_parse() {
        assert_eq!(MarkupRate::try_from("2").unwrap().basis_point(), 200);
        assert_eq!(MarkupRate::try_from("2.5").unwrap().basis_point(), 250);
        assert_eq!(MarkupRate::try_from("0").unwrap().basis_point(), 0);
        assert_eq!(MarkupRate::try_from("100").unwrap().basis_point(), 10_000);

        assert_eq!(
            MarkupRate::try_from("101"),
            Err(DecimalParseErr::OutOfRange)
        );
        assert_eq!(MarkupRate::try_from("-1"), Err(DecimalParseErr::Negative));
        assert_eq!(MarkupRate::try_from("x"), Err(DecimalParseErr::NotANumber));
        assert_eq!(
            MarkupRate::try_from("1.234"),
            Err(DecimalParseErr::TooManyDecimals)
        );
        assert_eq!(MarkupRate::try_from(""), Err(DecimalParseErr::Empty));
        assert_eq!(MarkupRate::from_basis_point(10_001), None);
    }

    #[test]
    fn phone_parse() {
        assert_eq!(
            PhoneNumber::parse("09171234567").unwrap().as_str(),
            "09171234567"
        );
        assert_eq!(
            PhoneNumber::parse("+639171234567").unwrap().as_str(),
            "09171234567"
        );
        assert_eq!(
            PhoneNumber::parse("639171234567").unwrap().as_str(),
            "09171234567"
        );
        assert_eq!(
            PhoneNumber::parse("0917 123 4567").unwrap().as_str(),
            "09171234567"
        );

        assert_eq!(
            PhoneNumber::parse("0917123"),
            Err(PhoneParseError::InvalidFormat)
        );
        assert_eq!(
            PhoneNumber::parse("08171234567"),
            Err(PhoneParseError::InvalidFormat)
        );
        assert_eq!(
            PhoneNumber::parse("0917123456a"),
            Err(PhoneParseError::InvalidFormat)
        );
    }
}
