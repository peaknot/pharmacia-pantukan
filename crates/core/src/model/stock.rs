use std::fmt;

use chrono::{DateTime, NaiveDate, Utc};

use super::money::PriceCents;
use super::product::ProductId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BatchId(i64);

impl BatchId {
    pub const fn new(id: i64) -> Self {
        Self(id)
    }

    pub const fn get(self) -> i64 {
        self.0
    }
}

impl fmt::Display for BatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchDiscard {
    pub qty: u32,
    pub discarded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewStockBatch {
    pub product_id: ProductId,
    pub qty_received: u32,
    pub total_cost: PriceCents,
    pub expiry: Option<NaiveDate>,
    pub received_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockBatch {
    pub id: BatchId,
    pub product_id: ProductId,
    pub qty_received: u32,
    pub qty_on_hand: u32,
    pub total_cost: PriceCents,
    pub unit_cost: PriceCents,
    pub expiry: Option<NaiveDate>,
    pub received_at: DateTime<Utc>,
    pub discarded: Option<BatchDiscard>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchAllocation {
    pub product_id: ProductId,
    pub batch_id: BatchId,
    pub qty: u32,
}
