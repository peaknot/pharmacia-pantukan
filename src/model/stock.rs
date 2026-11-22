use chrono::{DateTime, NaiveDate, Utc};

use super::money::PriceCents;
use super::product::ProductId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BatchId(pub i64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewStockBatch {
    pub product_id: ProductId,
    pub qty_received: i32,
    pub unit_cost: PriceCents,
    pub expiry: Option<NaiveDate>,
    pub received_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockBatch {
    pub id: BatchId,
    pub product_id: ProductId,
    pub qty_received: i32,
    pub qty_on_hand: i32,
    pub unit_cost: PriceCents,
    pub expiry: Option<NaiveDate>,
    pub received_at: DateTime<Utc>,
}
