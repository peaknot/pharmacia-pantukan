use std::fmt;
use thiserror::Error;

use crate::money::{MarkupRate, PriceCents, checked_apply_markup, checked_round_up_to_peso};
use crate::text;

// E-load markup is capped at 100.00% (10_000 bp), matching eload_markup CHECK.
pub const MAX_MARKUP_BP: u32 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoadBrand {
    Smart,
    Tnt,
    Globe,
    Tm,
}

impl LoadBrand {
    pub const fn network(self) -> Network {
        match self {
            Self::Smart | Self::Tnt => Network::Smart,
            Self::Globe | Self::Tm => Network::Globe,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Network {
    Smart,
    Globe,
}

impl Network {
    pub const fn brands(self) -> [LoadBrand; 2] {
        match self {
            Self::Smart => [LoadBrand::Smart, LoadBrand::Tnt],
            Self::Globe => [LoadBrand::Globe, LoadBrand::Tm],
        }
    }
}

// "09" + 9 digits. Built only by parse, which accepts "0917 123 4567",
// "+639171234567" and "639171234567", and stores "09171234567".
#[derive(Clone, PartialEq, Eq, Hash)]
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

    pub fn masked(&self) -> String {
        let mask_length = self.0.len().saturating_sub(4);
        // NOTE: unwrapping self.0 defeats the purpose of masking
        // in cases where .get() fails
        // to be reviewed again later
        let tail = self.0.get(mask_length..).unwrap_or(&self.0);

        format!("{tail:*>padding$}", padding = self.0.len())
    }
}

impl fmt::Debug for PhoneNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PhoneNumber").field(&self.masked()).finish()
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PromoStatus {
    Active,
    Inactive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPromo {
    pub brand: LoadBrand,
    pub code: String,
    pub description: Option<String>,
    pub load_amount: PriceCents,
    pub status: PromoStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Promo {
    pub id: PromoId,
    pub brand: LoadBrand,
    pub code: String,
    pub description: Option<String>,
    pub load_amount: PriceCents,
    pub status: PromoStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromoFilter {
    pub brand: Option<LoadBrand>,
    pub status: Option<PromoStatus>,
    pub query: Option<String>,
}

impl Default for PromoFilter {
    fn default() -> Self {
        Self {
            brand: None,
            status: Some(PromoStatus::Active),
            query: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkMarkup {
    pub network: Network,
    pub markup: MarkupRate,
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ELoadError {
    #[error("e-load markup rate {0} must be between 0% and 100%")]
    MarkupOutOfRange(MarkupRate),
    #[error("promo code cannot be blank")]
    BlankPromoCode,
    #[error("promo description cannot be blank")]
    BlankPromoDescription,
    #[error("promo load amount must be greater than zero")]
    ZeroLoadAmount,
}

pub fn validate_markup(rate: MarkupRate) -> Result<MarkupRate, ELoadError> {
    if rate.basis_point() <= MAX_MARKUP_BP {
        Ok(rate)
    } else {
        Err(ELoadError::MarkupOutOfRange(rate))
    }
}

pub fn validate_new_promo(mut promo: NewPromo) -> Result<NewPromo, ELoadError> {
    promo.code = text::trim_required(promo.code, ELoadError::BlankPromoCode)?;
    promo.description = text::trim_optional(promo.description, ELoadError::BlankPromoDescription)?;

    if promo.load_amount == PriceCents::ZERO {
        return Err(ELoadError::ZeroLoadAmount);
    }

    Ok(promo)
}

pub fn validate_promo(promo: Promo) -> Result<Promo, ELoadError> {
    let valid = validate_new_promo(NewPromo {
        brand: promo.brand,
        code: promo.code,
        description: promo.description,
        load_amount: promo.load_amount,
        status: promo.status,
    })?;

    Ok(Promo {
        id: promo.id,
        brand: valid.brand,
        code: valid.code,
        description: valid.description,
        load_amount: valid.load_amount,
        status: valid.status,
    })
}

pub fn markup_for_brand(markups: &[NetworkMarkup], brand: LoadBrand) -> MarkupRate {
    let target = brand.network();
    markups
        .iter()
        .find(|m| m.network == target)
        .map_or(MarkupRate::ZERO, |m| m.markup)
}

pub fn checked_load_price(rate: MarkupRate, load_amount: PriceCents) -> Option<PriceCents> {
    if rate.is_zero() {
        return Some(load_amount);
    }

    let marked_up = checked_apply_markup(load_amount, rate)?;
    checked_round_up_to_peso(marked_up)
}

// Amount + markup, rounded up to the whole peso. 2% of ₱75.00 -> ₱77.00.
pub fn load_price(rate: MarkupRate, load_amount: PriceCents) -> PriceCents {
    checked_load_price(rate, load_amount).expect("price overflow")
}

pub fn checked_brand_load_price(
    markups: &[NetworkMarkup],
    brand: LoadBrand,
    load_amount: PriceCents,
) -> Option<PriceCents> {
    checked_load_price(markup_for_brand(markups, brand), load_amount)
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
    fn phone_masked_and_debug_redact_digits() {
        let phone = PhoneNumber::parse("09171234567").unwrap();
        assert_eq!(phone.masked(), "*******4567");
        assert_eq!(format!("{phone:?}"), "PhoneNumber(\"*******4567\")");
        assert!(!format!("{phone:?}").contains("0917123"));
        assert_eq!(phone.as_str(), "09171234567");
        assert_eq!(format!("{phone}"), "09171234567");
    }

    #[test]
    fn promo_filter_defaults_to_active_unfiltered() {
        assert_eq!(
            PromoFilter::default(),
            PromoFilter {
                brand: None,
                status: Some(PromoStatus::Active),
                query: None,
            }
        );
    }

    #[test]
    fn network_of_brands() {
        assert_eq!(LoadBrand::Smart.network(), Network::Smart);
        assert_eq!(LoadBrand::Tnt.network(), Network::Smart);
        assert_eq!(LoadBrand::Globe.network(), Network::Globe);
        assert_eq!(LoadBrand::Tm.network(), Network::Globe);
    }

    #[test]
    fn brands_of_networks() {
        assert_eq!(Network::Smart.brands(), [LoadBrand::Smart, LoadBrand::Tnt]);
        assert_eq!(Network::Globe.brands(), [LoadBrand::Globe, LoadBrand::Tm]);
    }

    #[test]
    fn validate_markup_bounds() {
        let zero = MarkupRate::ZERO;
        let hundred = MarkupRate::try_from("100").unwrap();
        let over_slightly = MarkupRate::try_from("100.01").unwrap();
        let one_fifty = MarkupRate::try_from("150").unwrap();

        assert_eq!(validate_markup(zero), Ok(zero));
        assert_eq!(validate_markup(hundred), Ok(hundred));
        assert_eq!(
            validate_markup(over_slightly),
            Err(ELoadError::MarkupOutOfRange(over_slightly))
        );
        assert_eq!(
            validate_markup(one_fifty),
            Err(ELoadError::MarkupOutOfRange(one_fifty))
        );
    }

    #[test]
    fn load_price_rounding() {
        let two_pct = MarkupRate::try_from("2").unwrap();
        let zero_pct = MarkupRate::ZERO;
        let tiny_pct = MarkupRate::try_from("0.01").unwrap();

        assert_eq!(
            load_price(two_pct, PriceCents::try_from("50").unwrap()),
            PriceCents::try_from("51").unwrap()
        );
        assert_eq!(
            load_price(two_pct, PriceCents::try_from("75").unwrap()),
            PriceCents::try_from("77").unwrap()
        );
        assert_eq!(
            load_price(zero_pct, PriceCents::try_from("75").unwrap()),
            PriceCents::try_from("75").unwrap()
        );
        assert_eq!(
            load_price(tiny_pct, PriceCents::try_from("10").unwrap()),
            PriceCents::try_from("11").unwrap()
        );
    }

    #[test]
    fn checked_load_price_returns_none_on_overflow() {
        let two_pct = MarkupRate::try_from("2").unwrap();
        let max = PriceCents::from_cents(u32::MAX);

        assert_eq!(checked_load_price(MarkupRate::ZERO, max), Some(max));
        assert_eq!(checked_load_price(two_pct, max), None);
    }

    fn cents(s: &str) -> PriceCents {
        PriceCents::try_from(s).unwrap()
    }

    fn sample_new_promo() -> NewPromo {
        NewPromo {
            brand: LoadBrand::Globe,
            code: "  GO50 ".into(),
            description: Some(" 5GB all-access, 3 days\t".into()),
            load_amount: cents("50.00"),
            status: PromoStatus::Active,
        }
    }

    #[test]
    fn validate_new_promo_trims_fields() {
        let got = validate_new_promo(sample_new_promo()).unwrap();
        assert_eq!(got.code, "GO50");
        assert_eq!(got.description.as_deref(), Some("5GB all-access, 3 days"));
        assert_eq!(got.load_amount, cents("50.00"));

        let no_desc = NewPromo {
            description: None,
            ..sample_new_promo()
        };
        let got_no_desc = validate_new_promo(no_desc).unwrap();
        assert_eq!(got_no_desc.code, "GO50");
        assert_eq!(got_no_desc.description, None);
        assert_eq!(got_no_desc.load_amount, cents("50.00"));
    }

    #[test]
    fn validate_new_promo_rejects_blank_and_zero() {
        for blank in ["", " \t\n "] {
            assert_eq!(
                validate_new_promo(NewPromo {
                    code: blank.into(),
                    ..sample_new_promo()
                }),
                Err(ELoadError::BlankPromoCode)
            );
            assert_eq!(
                validate_new_promo(NewPromo {
                    description: Some(blank.into()),
                    ..sample_new_promo()
                }),
                Err(ELoadError::BlankPromoDescription)
            );
        }

        assert_eq!(
            validate_new_promo(NewPromo {
                load_amount: PriceCents::ZERO,
                ..sample_new_promo()
            }),
            Err(ELoadError::ZeroLoadAmount)
        );
    }

    #[test]
    fn validate_promo_preserves_id_and_rejects_invalid_fields() {
        let promo = Promo {
            id: PromoId::new(7),
            brand: LoadBrand::Smart,
            code: " GIGA50 ".into(),
            description: Some(" 2GB + unli texts ".into()),
            load_amount: cents("50.00"),
            status: PromoStatus::Inactive,
        };

        let valid = validate_promo(promo.clone()).unwrap();
        assert_eq!(valid.id, PromoId::new(7));
        assert_eq!(valid.code, "GIGA50");
        assert_eq!(valid.description.as_deref(), Some("2GB + unli texts"));
        assert_eq!(valid.status, PromoStatus::Inactive);

        assert_eq!(
            validate_promo(Promo {
                code: "   ".into(),
                ..promo
            }),
            Err(ELoadError::BlankPromoCode)
        );
    }

    #[test]
    fn markup_for_brand_maps_networks_and_defaults_to_zero() {
        let smart_rate = MarkupRate::try_from("4").unwrap();
        let globe_rate = MarkupRate::try_from("2.5").unwrap();
        let markups = [
            NetworkMarkup {
                network: Network::Smart,
                markup: smart_rate,
            },
            NetworkMarkup {
                network: Network::Globe,
                markup: globe_rate,
            },
        ];

        assert_eq!(markup_for_brand(&markups, LoadBrand::Smart), smart_rate);
        assert_eq!(markup_for_brand(&markups, LoadBrand::Tnt), smart_rate);
        assert_eq!(markup_for_brand(&markups, LoadBrand::Globe), globe_rate);
        assert_eq!(markup_for_brand(&markups, LoadBrand::Tm), globe_rate);
        assert_eq!(markup_for_brand(&[], LoadBrand::Smart), MarkupRate::ZERO);

        assert_eq!(
            checked_brand_load_price(&markups, LoadBrand::Tnt, cents("50.00")),
            Some(cents("52.00"))
        );
        assert_eq!(
            checked_brand_load_price(&markups, LoadBrand::Tm, cents("75.00")),
            Some(cents("77.00"))
        );
        assert_eq!(
            checked_brand_load_price(&markups, LoadBrand::Smart, PriceCents::from_cents(u32::MAX)),
            None
        );
    }
}
