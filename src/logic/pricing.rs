use crate::model::{MarkupRate, PriceCents};

pub fn checked_apply_markup(base: PriceCents, rate: MarkupRate) -> Option<PriceCents> {
    if rate.is_zero() {
        return Some(base);
    }

    let base_cents = u64::from(base.cents());
    let bp = u64::from(rate.basis_point());

    let markup = (base_cents * bp).div_ceil(10_000);
    let price = u32::try_from(base_cents + markup).ok()?;

    Some(PriceCents::from_cents(price))
}

// Base + markup, rounded up to the centavo so fractional centavos never truncate.
// Example: ₱10.00 at 25% -> ₱12.50; ₱10.05 at 2.5% -> ₱10.31; ₱1.00 at 150% -> ₱2.50.
pub fn apply_markup(base: PriceCents, rate: MarkupRate) -> PriceCents {
    checked_apply_markup(base, rate).expect("price overflow")
}

pub fn checked_round_up_to_peso(price: PriceCents) -> Option<PriceCents> {
    let cents = u64::from(price.cents());

    let rounded = cents.div_ceil(100) * 100;
    let rounded = u32::try_from(rounded).ok()?;

    Some(PriceCents::from_cents(rounded))
}

// Round a price up to the next whole peso. ₱76.50 -> ₱77.00, ₱51.00 -> ₱51.00.
pub fn round_up_to_peso(price: PriceCents) -> PriceCents {
    checked_round_up_to_peso(price).expect("price overflow")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_markup_cases() {
        let zero = MarkupRate::ZERO;
        let two_pct = MarkupRate::try_from("2").unwrap();
        let two_half_pct = MarkupRate::try_from("2.5").unwrap();
        let twenty_five_pct = MarkupRate::try_from("25").unwrap();
        let one_fifty_pct = MarkupRate::try_from("150").unwrap();

        // Zero markup leaves fractional pesos unchanged.
        assert_eq!(
            apply_markup(PriceCents::try_from("12.50").unwrap(), zero),
            PriceCents::try_from("12.50").unwrap()
        );
        // Exact centavo results.
        assert_eq!(
            apply_markup(PriceCents::try_from("10.00").unwrap(), twenty_five_pct),
            PriceCents::try_from("12.50").unwrap()
        );
        assert_eq!(
            apply_markup(PriceCents::try_from("75.00").unwrap(), two_pct),
            PriceCents::try_from("76.50").unwrap()
        );
        // Fractional centavo rounds up: 1005 * 250 / 10_000 = 25.125 -> 26 cents.
        assert_eq!(
            apply_markup(PriceCents::try_from("10.05").unwrap(), two_half_pct),
            PriceCents::try_from("10.31").unwrap()
        );
        // Over-100% product markups work.
        assert_eq!(
            apply_markup(PriceCents::try_from("1.00").unwrap(), one_fifty_pct),
            PriceCents::try_from("2.50").unwrap()
        );
        assert_eq!(
            apply_markup(PriceCents::try_from("0.80").unwrap(), one_fifty_pct),
            PriceCents::try_from("2.00").unwrap()
        );
    }

    #[test]
    fn round_up_to_peso_cases() {
        assert_eq!(round_up_to_peso(PriceCents::ZERO), PriceCents::ZERO);
        assert_eq!(
            round_up_to_peso(PriceCents::try_from("51.00").unwrap()),
            PriceCents::try_from("51.00").unwrap()
        );
        assert_eq!(
            round_up_to_peso(PriceCents::try_from("76.50").unwrap()),
            PriceCents::try_from("77.00").unwrap()
        );
        assert_eq!(
            round_up_to_peso(PriceCents::try_from("10.01").unwrap()),
            PriceCents::try_from("11.00").unwrap()
        );
    }

    #[test]
    fn checked_pricing_returns_none_on_overflow() {
        let max = PriceCents::from_cents(u32::MAX);
        let two_pct = MarkupRate::try_from("2").unwrap();

        assert_eq!(checked_apply_markup(max, two_pct), None);
        assert_eq!(checked_round_up_to_peso(max), None);
        assert_eq!(
            checked_round_up_to_peso(PriceCents::from_cents(u32::MAX - 95)),
            Some(PriceCents::from_cents(u32::MAX - 95))
        );
    }
}
