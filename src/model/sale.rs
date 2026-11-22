use std::fmt;

use chrono::{DateTime, Utc};

use super::eload::{LoadBrand, PhoneNumber, PromoId};
use super::money::PriceCents;
use super::product::ProductId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SaleId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaleStatus {
    New,
    OnGoing,
    Paused,
    Completed { completed_at: DateTime<Utc> },
    Cancelled { cancelled_at: DateTime<Utc> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sale {
    pub id: SaleId,
    pub created_at: DateTime<Utc>,
    pub status: SaleStatus,
    pub goods: Vec<GoodsLine>,
    pub loads: Vec<ELoadLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoodsLine {
    pub product_id: ProductId,
    pub qty: i32,
    pub unit_cost: PriceCents,
    pub unit_price: PriceCents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoadKind {
    Regular,
    Promo(PromoId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadStatus {
    Pending,
    Sent {
        at: DateTime<Utc>,
        reference: Option<String>,
    },
    Failed {
        at: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    Sent { reference: Option<String> },
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ELoadLineId(pub i64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewELoadLine {
    pub brand: LoadBrand,
    pub kind: LoadKind,
    pub recipient: PhoneNumber,
    pub load_amount: PriceCents,
    pub price: PriceCents,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ELoadLine {
    pub id: ELoadLineId,
    pub brand: LoadBrand,
    pub kind: LoadKind,
    pub recipient: PhoneNumber,
    pub load_amount: PriceCents,
    pub price: PriceCents,
    pub status: LoadStatus,
}
impl fmt::Display for ELoadLineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
