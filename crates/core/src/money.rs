mod decimal;

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, Mul};

pub use decimal::DecimalParseErr;

// Non-negative amount in centavos. Built only by try_from or from_cents.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PriceCents(u32);

impl PriceCents {
    pub const ZERO: Self = Self(0);

    pub const fn from_cents(cents: u32) -> Self {
        Self(cents)
    }

    pub const fn cents(self) -> u32 {
        self.0
    }

    pub const fn checked_add(self, rhs: Self) -> Option<Self> {
        match self.0.checked_add(rhs.0) {
            Some(cents) => Some(Self(cents)),
            None => None,
        }
    }

    pub const fn checked_mul(self, rhs: u32) -> Option<Self> {
        match self.0.checked_mul(rhs) {
            Some(cents) => Some(Self(cents)),
            None => None,
        }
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

impl Mul<u32> for PriceCents {
    type Output = Self;

    fn mul(self, rhs: u32) -> Self::Output {
        Self(self.0 * rhs)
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

        Self::from_basis_point(bp).ok_or(DecimalParseErr::OutOfRange)
    }
}

impl fmt::Display for MarkupRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:02}%", self.0 / 100, self.0 % 100)
    }
}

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
    fn price_parse() {
        assert_eq!(PriceCents::try_from("12").unwrap().cents(), 1200);
        assert_eq!(PriceCents::try_from("12.5").unwrap().cents(), 1250);
        assert_eq!(PriceCents::try_from(" 0.05 ").unwrap().cents(), 5);
        assert_eq!(PriceCents::try_from("12.50").unwrap().to_string(), "₱12.50");
        assert_eq!(
            PriceCents::try_from("42949672.95").unwrap(),
            PriceCents::from_cents(u32::MAX)
        );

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
        assert_eq!(
            PriceCents::try_from("42949672.96"),
            Err(DecimalParseErr::OutOfRange)
        );
        assert_eq!(PriceCents::from_cents(1250).cents(), 1250);
    }

    #[test]
    fn price_checked_arithmetic() {
        let max = PriceCents::from_cents(u32::MAX);
        assert_eq!(max.checked_add(PriceCents::ZERO), Some(max));
        assert_eq!(max.checked_add(PriceCents::from_cents(1)), None);
        assert_eq!(
            PriceCents::from_cents(50_000).checked_mul(100_000),
            None
        );
        assert_eq!(
            PriceCents::from_cents(500).checked_mul(3),
            Some(PriceCents::from_cents(1500))
        );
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
