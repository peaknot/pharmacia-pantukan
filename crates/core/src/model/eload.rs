use std::fmt;
use thiserror::Error;

use super::money::{MarkupRate, PriceCents};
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
pub struct PromoId(i64);

impl PromoId {
    pub const fn new(id: i64) -> Self {
        Self(id)
    }

    pub const fn get(self) -> i64 {
        self.0
    }
}

impl fmt::Display for PromoId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPromo {
    pub brand: LoadBrand,
    pub code: String,
    pub description: Option<String>,
    pub load_amount: PriceCents,
    pub status: ProductStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Promo {
    pub id: PromoId,
    pub brand: LoadBrand,
    pub code: String,
    pub description: Option<String>,
    pub load_amount: PriceCents,
    pub status: ProductStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromoFilter {
    pub brand: Option<LoadBrand>,
    pub status: Option<ProductStatus>,
    pub query: Option<String>,
}

impl Default for PromoFilter {
    fn default() -> Self {
        Self {
            brand: None,
            status: Some(ProductStatus::Active),
            query: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkMarkup {
    pub network: Network,
    pub markup: MarkupRate,
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn promo_filter_defaults_to_active_unfiltered() {
        assert_eq!(
            PromoFilter::default(),
            PromoFilter {
                brand: None,
                status: Some(ProductStatus::Active),
                query: None,
            }
        );
    }
}
