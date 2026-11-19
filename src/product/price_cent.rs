#[derive(Debug, Default)]
pub struct PriceCents(i32);
impl PriceCents {
    pub const ZERO: Self = Self(0);
    pub fn to_price(self) -> f64 {
        self.0 as f64 / 100.0
    }
}

impl From<f64> for PriceCents {
    fn from(value: f64) -> Self {
        // TODO: check for overflow/NaN
        let cents = (value * 100.0).round() as i32;
        PriceCents(cents)
    }
}
