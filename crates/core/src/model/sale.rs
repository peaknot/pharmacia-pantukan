use chrono::{DateTime, Utc};
use std::fmt;
use std::num::NonZeroU32;

use super::eload::{LoadBrand, PhoneNumber, PromoId};
use super::money::PriceCents;
use super::product::{ProductId, SortDir};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SaleId(i64);

impl SaleId {
    pub const fn new(id: i64) -> Self {
        Self(id)
    }

    pub const fn get(self) -> i64 {
        self.0
    }
}

impl fmt::Display for SaleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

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
    pub goods_total: PriceCents,
    pub total: PriceCents,
    pub refunded: PriceCents,
    pub goods_lines: u32,
    pub load_lines: u32,
    pub pending_loads: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleFilter {
    pub statuses: Option<Vec<SaleStatusKind>>,
    pub created_from: Option<DateTime<Utc>>,
    pub created_to: Option<DateTime<Utc>>,
    pub query: Option<String>,
    pub sort_dir: SortDir,
}

impl Default for SaleFilter {
    fn default() -> Self {
        Self {
            statuses: None,
            created_from: None,
            created_to: None,
            query: None,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ELoadLineId(NonZeroU32);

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

impl ELoadLineId {
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    pub const fn new(line_no: u32) -> Option<Self> {
        match NonZeroU32::new(line_no) {
            Some(n) => Some(Self(n)),
            None => None,
        }
    }

    pub const fn next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(n) => Some(Self(n)),
            None => None,
        }
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }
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
        assert_eq!(filter.query, None);
        assert_eq!(filter.sort_dir, SortDir::Desc);
    }

    #[test]
    fn eload_line_id_rejects_zero_and_advances() {
        assert_eq!(ELoadLineId::new(0), None);
        assert_eq!(ELoadLineId::new(1), Some(ELoadLineId::FIRST));
        assert_eq!(ELoadLineId::FIRST.get(), 1);
        assert_eq!(ELoadLineId::FIRST.next(), ELoadLineId::new(2));
        assert_eq!(ELoadLineId::new(u32::MAX).unwrap().next(), None);
    }
}
