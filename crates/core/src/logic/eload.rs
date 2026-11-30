use thiserror::Error;

use crate::model::{LoadBrand, MarkupRate, Network, NetworkMarkup, NewPromo, PriceCents, Promo};

use super::pricing;

// E-load regular markup is capped at 100.00% (10_000 bp), matching eload_markup CHECK.
pub const MAX_MARKUP_BP: u32 = 10_000;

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
    #[error("promo price {price} cannot be less than load amount {load_amount}")]
    PriceBelowLoadAmount {
        price: PriceCents,
        load_amount: PriceCents,
    },
}

pub fn validate_markup(rate: MarkupRate) -> Result<MarkupRate, ELoadError> {
    if rate.basis_point() <= MAX_MARKUP_BP {
        Ok(rate)
    } else {
        Err(ELoadError::MarkupOutOfRange(rate))
    }
}

pub fn validate_new_promo(mut promo: NewPromo) -> Result<NewPromo, ELoadError> {
    promo.code = trim_required(promo.code, ELoadError::BlankPromoCode)?;
    promo.description = trim_optional(promo.description, ELoadError::BlankPromoDescription)?;

    if promo.load_amount == PriceCents::ZERO {
        return Err(ELoadError::ZeroLoadAmount);
    }

    if promo.price < promo.load_amount {
        return Err(ELoadError::PriceBelowLoadAmount {
            price: promo.price,
            load_amount: promo.load_amount,
        });
    }

    Ok(promo)
}

pub fn validate_promo(promo: Promo) -> Result<Promo, ELoadError> {
    let valid = validate_new_promo(NewPromo {
        brand: promo.brand,
        code: promo.code,
        description: promo.description,
        load_amount: promo.load_amount,
        price: promo.price,
        status: promo.status,
    })?;

    Ok(Promo {
        id: promo.id,
        brand: valid.brand,
        code: valid.code,
        description: valid.description,
        load_amount: valid.load_amount,
        price: valid.price,
        status: valid.status,
    })
}

pub fn markup_for_brand(markups: &[NetworkMarkup], brand: LoadBrand) -> MarkupRate {
    let target = network_of(brand);
    markups
        .iter()
        .find(|m| m.network == target)
        .map_or(MarkupRate::ZERO, |m| m.markup)
}

fn trim_required(raw: String, err: ELoadError) -> Result<String, ELoadError> {
    let trimmed = raw.trim();

    if trimmed.is_empty() {
        Err(err)
    } else if trimmed.len() == raw.len() {
        Ok(raw)
    } else {
        Ok(trimmed.to_owned())
    }
}

fn trim_optional(raw: Option<String>, err: ELoadError) -> Result<Option<String>, ELoadError> {
    raw.map(|s| trim_required(s, err)).transpose()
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

    fn cents(s: &str) -> PriceCents {
        PriceCents::try_from(s).unwrap()
    }

    fn sample_new_promo() -> NewPromo {
        NewPromo {
            brand: LoadBrand::Globe,
            code: "  GO50 ".into(),
            description: Some(" 5GB all-access, 3 days\t".into()),
            load_amount: cents("50.00"),
            price: cents("53.00"),
            status: crate::model::ProductStatus::Active,
        }
    }

    #[test]
    fn validate_new_promo_trims_fields_and_allows_equal_price() {
        let got = validate_new_promo(sample_new_promo()).unwrap();
        assert_eq!(got.code, "GO50");
        assert_eq!(got.description.as_deref(), Some("5GB all-access, 3 days"));
        assert_eq!(got.load_amount, cents("50.00"));
        assert_eq!(got.price, cents("53.00"));

        let at_par = NewPromo {
            description: None,
            price: cents("50.00"),
            ..sample_new_promo()
        };
        let got_par = validate_new_promo(at_par).unwrap();
        assert_eq!(got_par.code, "GO50");
        assert_eq!(got_par.description, None);
        assert_eq!(got_par.price, cents("50.00"));
    }

    #[test]
    fn validate_new_promo_rejects_blank_zero_and_underpriced() {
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
                price: PriceCents::ZERO,
                ..sample_new_promo()
            }),
            Err(ELoadError::ZeroLoadAmount)
        );

        assert_eq!(
            validate_new_promo(NewPromo {
                load_amount: cents("50.00"),
                price: cents("49.99"),
                ..sample_new_promo()
            }),
            Err(ELoadError::PriceBelowLoadAmount {
                price: cents("49.99"),
                load_amount: cents("50.00"),
            })
        );
    }

    #[test]
    fn validate_promo_preserves_id_and_rejects_invalid_fields() {
        use crate::model::{ProductStatus, PromoId};

        let promo = Promo {
            id: PromoId(7),
            brand: LoadBrand::Smart,
            code: " GIGA50 ".into(),
            description: Some(" 2GB + unli texts ".into()),
            load_amount: cents("50.00"),
            price: cents("52.00"),
            status: ProductStatus::Inactive,
        };

        let valid = validate_promo(promo.clone()).unwrap();
        assert_eq!(valid.id, PromoId(7));
        assert_eq!(valid.code, "GIGA50");
        assert_eq!(valid.description.as_deref(), Some("2GB + unli texts"));
        assert_eq!(valid.status, ProductStatus::Inactive);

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
    }
}
