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

// Derives per-unit cost from total batch cost and quantity received, rounded up to the centavo.
// Returns None when qty_received == 0.
pub fn batch_unit_cost(total_cost: PriceCents, qty_received: u32) -> Option<PriceCents> {
    (qty_received > 0).then(|| PriceCents::from_cents(total_cost.cents().div_ceil(qty_received)))
}

// Applies markup and rounds up to the next whole peso (₱0.00 stays ₱0.00; ₱4.52 -> ₱5.00).
// Returns None on u32 centavo overflow.
pub fn checked_selling_price(unit_cost: PriceCents, markup: MarkupRate) -> Option<PriceCents> {
    checked_apply_markup(unit_cost, markup).and_then(checked_round_up_to_peso)
}

// Resolves a product's effective selling price: manual override wins if present;
// otherwise computes whole-peso selling price from unit_cost and markup.
pub fn resolve_selling_price(
    unit_cost: Option<PriceCents>,
    markup: MarkupRate,
    price_override: Option<PriceCents>,
) -> Option<PriceCents> {
    price_override.or_else(|| unit_cost.and_then(|cost| checked_selling_price(cost, markup)))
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

    #[test]
    fn batch_unit_cost_divides_evenly_rounds_up_remainder_and_rejects_zero_qty() {
        assert_eq!(
            batch_unit_cost(PriceCents::try_from("350.00").unwrap(), 100),
            Some(PriceCents::try_from("3.50").unwrap())
        );
        assert_eq!(
            batch_unit_cost(PriceCents::try_from("100.00").unwrap(), 3),
            Some(PriceCents::try_from("33.34").unwrap())
        );
        assert_eq!(
            batch_unit_cost(PriceCents::try_from("0.01").unwrap(), 10),
            Some(PriceCents::try_from("0.01").unwrap())
        );
        assert_eq!(
            batch_unit_cost(PriceCents::ZERO, 10),
            Some(PriceCents::ZERO)
        );
        assert_eq!(
            batch_unit_cost(PriceCents::try_from("100.00").unwrap(), 0),
            None
        );
    }

    #[test]
    fn selling_price_rounds_up_to_peso_and_respects_override() {
        let thirty_pct = MarkupRate::try_from("30").unwrap();
        let twenty_pct = MarkupRate::try_from("20").unwrap();
        let fifty_pct = MarkupRate::try_from("50").unwrap();
        let two_pct = MarkupRate::try_from("2").unwrap();

        assert_eq!(
            checked_selling_price(PriceCents::try_from("3.47").unwrap(), thirty_pct),
            Some(PriceCents::try_from("5.00").unwrap())
        );
        assert_eq!(
            checked_selling_price(PriceCents::try_from("10.00").unwrap(), twenty_pct),
            Some(PriceCents::try_from("12.00").unwrap())
        );
        assert_eq!(
            checked_selling_price(PriceCents::ZERO, fifty_pct),
            Some(PriceCents::ZERO)
        );

        assert_eq!(
            resolve_selling_price(
                Some(PriceCents::try_from("3.47").unwrap()),
                thirty_pct,
                Some(PriceCents::try_from("4.50").unwrap())
            ),
            Some(PriceCents::try_from("4.50").unwrap())
        );
        assert_eq!(
            resolve_selling_price(
                None,
                thirty_pct,
                Some(PriceCents::try_from("15.00").unwrap())
            ),
            Some(PriceCents::try_from("15.00").unwrap())
        );
        assert_eq!(resolve_selling_price(None, thirty_pct, None), None);
        assert_eq!(
            resolve_selling_price(Some(PriceCents::from_cents(u32::MAX)), two_pct, None),
            None
        );
    }
}
