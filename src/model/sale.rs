use std::fmt;

use chrono::{DateTime, Utc};

use super::eload::{LoadBrand, PhoneNumber, PromoId};
use super::money::PriceCents;
use super::product::{ProductId, SortDir};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SaleId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SaleStatusKind {
    New,
    OnGoing,
    Paused,
    Completed,
    Cancelled,
}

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
pub struct SaleSummary {
    pub id: SaleId,
    pub created_at: DateTime<Utc>,
    pub status: SaleStatus,
    pub total: PriceCents,
    pub goods_lines: u32,
    pub load_lines: u32,
    pub pending_loads: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleFilter {
    pub statuses: Option<Vec<SaleStatusKind>>,
    pub created_from: Option<DateTime<Utc>>,
    pub created_to: Option<DateTime<Utc>>,
    pub sort_dir: SortDir,
}

impl Default for SaleFilter {
    fn default() -> Self {
        Self {
            statuses: None,
            created_from: None,
            created_to: None,
            sort_dir: SortDir::Desc,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoodsLine {
    pub product_id: ProductId,
    pub qty: u32,
    pub unit_price: PriceCents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoadKind {
    Regular { amount: PriceCents },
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ELoadLine {
    pub id: ELoadLineId,
    pub brand: LoadBrand,
    pub kind: LoadKind,
    pub recipient: PhoneNumber,
    pub price: PriceCents,
    pub status: LoadStatus,
}

impl fmt::Display for ELoadLineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sale_filter_defaults_to_unfiltered_newest_first() {
        let filter = SaleFilter::default();

        assert_eq!(filter.statuses, None);
        assert_eq!(filter.created_from, None);
        assert_eq!(filter.created_to, None);
        assert_eq!(filter.sort_dir, SortDir::Desc);
    }
}
