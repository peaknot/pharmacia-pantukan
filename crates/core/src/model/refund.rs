use chrono::{DateTime, Utc};
use std::fmt;

use super::money::PriceCents;
use super::product::ProductId;
use super::sale::SaleId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RefundId(i64);

impl RefundId {
    pub const fn new(id: i64) -> Self {
        Self(id)
    }

    pub const fn get(self) -> i64 {
        self.0
    }
}

impl fmt::Display for RefundId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewRefundLine {
    pub product_id: ProductId,
    pub qty: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRefund {
    pub sale_id: SaleId,
    pub reason: String,
    pub lines: Vec<NewRefundLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefundLine {
    pub product_id: ProductId,
    pub qty: u32,
    pub unit_price: PriceCents,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refund {
    pub id: RefundId,
    pub sale_id: SaleId,
    pub created_at: DateTime<Utc>,
    pub reason: String,
    pub lines: Vec<RefundLine>,
}
