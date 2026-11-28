use chrono::{DateTime, NaiveDate, Utc};

use super::money::PriceCents;
use super::product::ProductId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BatchId(pub i64);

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchDeduction {
    pub batch_id: BatchId,
    pub qty: u32,
}
