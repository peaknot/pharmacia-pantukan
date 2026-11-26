use thiserror::Error;

use crate::model::{LoadBrand, MarkupRate, Network, PriceCents};

use super::pricing;

// E-load regular markup is capped at 100.00% (10_000 bp), matching eload_markup CHECK.
pub const MAX_MARKUP_BP: u32 = 10_000;

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ELoadError {
    #[error("e-load markup rate {0} must be between 0% and 100%")]
    MarkupOutOfRange(MarkupRate),
}

pub fn validate_markup(rate: MarkupRate) -> Result<MarkupRate, ELoadError> {
    if rate.basis_point() <= MAX_MARKUP_BP {
        Ok(rate)
    } else {
        Err(ELoadError::MarkupOutOfRange(rate))
    }
}

pub fn network_of(brand: LoadBrand) -> Network {
    match brand {
        LoadBrand::Smart | LoadBrand::Tnt => Network::Smart,
        LoadBrand::Globe | LoadBrand::Tm => Network::Globe,
    }
}

pub fn checked_regular_load_price(
    rate: MarkupRate,
    load_amount: PriceCents,
) -> Option<PriceCents> {
    if rate.is_zero() {
        return Some(load_amount);
    }

    let marked_up = pricing::checked_apply_markup(load_amount, rate)?;
    pricing::checked_round_up_to_peso(marked_up)
}

// Amount + markup, rounded up to the whole peso. 2% of ₱75.00 -> ₱77.00.
pub fn regular_load_price(rate: MarkupRate, load_amount: PriceCents) -> PriceCents {
    checked_regular_load_price(rate, load_amount).expect("price overflow")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_of_brands() {
        assert_eq!(network_of(LoadBrand::Smart), Network::Smart);
        assert_eq!(network_of(LoadBrand::Tnt), Network::Smart);
        assert_eq!(network_of(LoadBrand::Globe), Network::Globe);
        assert_eq!(network_of(LoadBrand::Tm), Network::Globe);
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
    fn regular_load_price_rounding() {
        let two_pct = MarkupRate::try_from("2").unwrap();
        let zero_pct = MarkupRate::ZERO;
        let tiny_pct = MarkupRate::try_from("0.01").unwrap();

        assert_eq!(
            regular_load_price(two_pct, PriceCents::try_from("50").unwrap()),
            PriceCents::try_from("51").unwrap()
        );
        assert_eq!(
            regular_load_price(two_pct, PriceCents::try_from("75").unwrap()),
            PriceCents::try_from("77").unwrap()
        );
        assert_eq!(
            regular_load_price(zero_pct, PriceCents::try_from("75").unwrap()),
            PriceCents::try_from("75").unwrap()
        );
        assert_eq!(
            regular_load_price(tiny_pct, PriceCents::try_from("10").unwrap()),
            PriceCents::try_from("11").unwrap()
        );
    }

    #[test]
    fn checked_regular_load_price_returns_none_on_overflow() {
        let two_pct = MarkupRate::try_from("2").unwrap();
        let max = PriceCents::from_cents(u32::MAX);

        assert_eq!(checked_regular_load_price(MarkupRate::ZERO, max), Some(max));
        assert_eq!(checked_regular_load_price(two_pct, max), None);
    }
}
