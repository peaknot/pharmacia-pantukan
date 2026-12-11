use std::fmt;
use std::num::NonZeroU32;

use chrono::{DateTime, Utc};
use thiserror::Error;

use crate::SortDir;
use crate::eload::{LoadBrand, PhoneNumber, PromoId};
use crate::money::PriceCents;
use crate::product::ProductId;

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

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SaleError {
    #[error("sale is already closed")]
    Closed,
    #[error("sale is paused; resume before editing")]
    Paused,
    #[error("quantity must be greater than zero")]
    InvalidQty,
    #[error("quantity overflow")]
    QtyOverflow,
    #[error("sale total exceeds maximum supported amount")]
    TotalOverflow,
    #[error("product {0} not found in sale")]
    GoodsNotFound(ProductId),
    #[error("cannot complete a sale with no goods or sent loads")]
    EmptySale,
    #[error("mark every load sent or failed before completing")]
    PendingLoads,
    #[error("cannot cancel a sale with sent loads")]
    HasSentLoads,
    #[error("load line {0} not found")]
    LoadNotFound(ELoadLineId),
    #[error("load line {0} is already resolved")]
    LoadNotPending(ELoadLineId),
    #[error("cannot move sale from {from} to {to}")]
    InvalidTransition {
        from: &'static str,
        to: &'static str,
    },
}

fn status_name(status: &SaleStatus) -> &'static str {
    match status {
        SaleStatus::New => "new",
        SaleStatus::OnGoing => "ongoing",
        SaleStatus::Paused => "paused",
        SaleStatus::Completed { .. } => "completed",
        SaleStatus::Cancelled { .. } => "cancelled",
    }
}

pub fn get_goods_line(sale: &Sale, id: ProductId) -> Option<&GoodsLine> {
    sale.goods.iter().find(|gl| gl.product_id == id)
}

pub fn is_closed(sale: &Sale) -> bool {
    matches!(
        sale.status,
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. }
    )
}

fn ensure_editable(sale: &Sale) -> Result<(), SaleError> {
    match sale.status {
        SaleStatus::New | SaleStatus::OnGoing => Ok(()),
        SaleStatus::Paused => Err(SaleError::Paused),
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
    }
}

fn status_after_item_added(status: SaleStatus) -> SaleStatus {
    match status {
        SaleStatus::New => SaleStatus::OnGoing,
        other => other,
    }
}

pub fn has_pending_loads(sale: &Sale) -> bool {
    sale.loads
        .iter()
        .any(|line| matches!(line.status, LoadStatus::Pending))
}

pub fn has_sent_loads(sale: &Sale) -> bool {
    sale.loads
        .iter()
        .any(|line| matches!(line.status, LoadStatus::Sent { .. }))
}

pub fn is_empty_for_completion(sale: &Sale) -> bool {
    sale.goods.is_empty() && !has_sent_loads(sale)
}

pub fn try_compute_total(sale: &Sale) -> Option<PriceCents> {
    let mut total = PriceCents::ZERO;

    for line in &sale.goods {
        let subtotal = line.unit_price.checked_mul(line.qty)?;
        total = total.checked_add(subtotal)?;
    }

    for line in &sale.loads {
        if !matches!(line.status, LoadStatus::Failed { .. }) {
            total = total.checked_add(line.price)?;
        }
    }

    Some(total)
}

pub fn compute_total(sale: &Sale) -> PriceCents {
    try_compute_total(sale).expect("sale total overflow")
}

pub fn add_goods(mut sale: Sale, line: GoodsLine) -> Result<Sale, SaleError> {
    ensure_editable(&sale)?;
    if line.qty == 0 {
        return Err(SaleError::InvalidQty);
    }

    // check if the new goods line being added is already in the current Sale transaction
    // if so, merge the new and the existing
    // otherwise stores the new goods line
    if let Some(existing) = sale
        .goods
        .iter_mut()
        .find(|g| g.product_id == line.product_id)
    {
        existing.qty = existing
            .qty
            .checked_add(line.qty)
            .ok_or(SaleError::QtyOverflow)?;
    } else {
        sale.goods.push(line);
    }

    sale.status = status_after_item_added(sale.status);
    try_compute_total(&sale).ok_or(SaleError::TotalOverflow)?;
    Ok(sale)
}

pub fn set_goods_qty(mut sale: Sale, product_id: ProductId, qty: u32) -> Result<Sale, SaleError> {
    ensure_editable(&sale)?;
    if qty == 0 {
        return Err(SaleError::InvalidQty);
    }

    let Some(existing) = sale.goods.iter_mut().find(|g| g.product_id == product_id) else {
        return Err(SaleError::GoodsNotFound(product_id));
    };

    existing.qty = qty;

    try_compute_total(&sale).ok_or(SaleError::TotalOverflow)?;
    Ok(sale)
}

pub fn remove_goods(mut sale: Sale, product_id: ProductId) -> Result<Sale, SaleError> {
    ensure_editable(&sale)?;

    let Some(pos) = sale.goods.iter().position(|g| g.product_id == product_id) else {
        return Err(SaleError::GoodsNotFound(product_id));
    };

    sale.goods.remove(pos);
    Ok(sale)
}

pub fn add_load(mut sale: Sale, line: NewELoadLine, price: PriceCents) -> Result<Sale, SaleError> {
    ensure_editable(&sale)?;

    let next_id = match sale.loads.iter().map(|l| l.id).max() {
        Some(max_id) => max_id.next().ok_or(SaleError::QtyOverflow)?,
        None => ELoadLineId::FIRST,
    };

    sale.loads.push(ELoadLine {
        id: next_id,
        brand: line.brand,
        kind: line.kind,
        recipient: line.recipient,
        price,
        status: LoadStatus::Pending,
    });
    sale.status = status_after_item_added(sale.status);

    try_compute_total(&sale).ok_or(SaleError::TotalOverflow)?;
    Ok(sale)
}

pub fn remove_load(mut sale: Sale, id: ELoadLineId) -> Result<Sale, SaleError> {
    ensure_editable(&sale)?;

    let pos = validate_eload_line_id(&sale, id)?;
    sale.loads.remove(pos);

    Ok(sale)
}

pub fn resolve_load(
    mut sale: Sale,
    id: ELoadLineId,
    outcome: LoadOutcome,
    now: DateTime<Utc>,
) -> Result<Sale, SaleError> {
    if is_closed(&sale) {
        return Err(SaleError::Closed);
    }

    let pos = validate_eload_line_id(&sale, id)?;

    sale.loads[pos].status = match outcome {
        LoadOutcome::Sent { reference } => LoadStatus::Sent { at: now, reference },
        LoadOutcome::Failed => LoadStatus::Failed { at: now },
    };

    Ok(sale)
}

fn validate_eload_line_id(sale: &Sale, id: ELoadLineId) -> Result<usize, SaleError> {
    let Some(pos) = sale.loads.iter().position(|line| line.id == id) else {
        return Err(SaleError::LoadNotFound(id));
    };

    if !matches!(sale.loads[pos].status, LoadStatus::Pending) {
        return Err(SaleError::LoadNotPending(id));
    }
    Ok(pos)
}

pub fn pause(mut sale: Sale) -> Result<Sale, SaleError> {
    match sale.status {
        SaleStatus::OnGoing => {
            sale.status = SaleStatus::Paused;
            Ok(sale)
        }
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
        _ => Err(SaleError::InvalidTransition {
            from: status_name(&sale.status),
            to: "paused",
        }),
    }
}

pub fn resume(mut sale: Sale) -> Result<Sale, SaleError> {
    match sale.status {
        SaleStatus::New | SaleStatus::Paused => {
            sale.status = SaleStatus::OnGoing;
            Ok(sale)
        }
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
        _ => Err(SaleError::InvalidTransition {
            from: status_name(&sale.status),
            to: "ongoing",
        }),
    }
}

pub fn complete(mut sale: Sale, now: DateTime<Utc>) -> Result<Sale, SaleError> {
    match sale.status {
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
        SaleStatus::OnGoing => {
            if has_pending_loads(&sale) {
                Err(SaleError::PendingLoads)
            } else if is_empty_for_completion(&sale) {
                Err(SaleError::EmptySale)
            } else {
                sale.status = SaleStatus::Completed { completed_at: now };
                Ok(sale)
            }
        }
        _ => Err(SaleError::InvalidTransition {
            from: status_name(&sale.status),
            to: "completed",
        }),
    }
}

pub fn cancel(mut sale: Sale, now: DateTime<Utc>) -> Result<Sale, SaleError> {
    match sale.status {
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
        _ if has_sent_loads(&sale) => Err(SaleError::HasSentLoads),
        SaleStatus::New | SaleStatus::OnGoing | SaleStatus::Paused => {
            sale.status = SaleStatus::Cancelled { cancelled_at: now };
            Ok(sale)
        }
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

    fn sample_sale(status: SaleStatus) -> Sale {
        Sale {
            id: SaleId::new(1),
            created_at: Utc::now(),
            status,
            goods: vec![],
            loads: vec![],
        }
    }

    fn new_load() -> NewELoadLine {
        NewELoadLine {
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: PriceCents::try_from("50").unwrap(),
            },
            recipient: PhoneNumber::parse("09171234567").unwrap(),
        }
    }

    fn cents(s: &str) -> PriceCents {
        PriceCents::try_from(s).unwrap()
    }

    fn line_id(n: u32) -> ELoadLineId {
        ELoadLineId::new(n).unwrap()
    }

    #[test]
    fn sale_total_excludes_failed_loads() {
        let now = Utc::now();
        let mut sale = sample_sale(SaleStatus::OnGoing);

        // goods price = 25 (12.50 * 2)
        sale = add_goods(
            sale,
            GoodsLine {
                product_id: ProductId::new(1),
                qty: 2,
                unit_price: cents("12.50"),
            },
        )
        .unwrap();

        // load price = 52
        // total = 77 (52 + 25)
        sale = add_load(sale, new_load(), cents("52")).unwrap();
        sale = resolve_load(
            sale,
            line_id(1),
            LoadOutcome::Sent {
                reference: Some("REF1".into()),
            },
            now,
        )
        .unwrap();

        sale = add_load(sale, new_load(), cents("52")).unwrap();
        sale = resolve_load(sale, line_id(2), LoadOutcome::Failed, now).unwrap();

        assert_eq!(compute_total(&sale), cents("77.00"));
    }

    #[test]
    fn sale_complete_rules_and_immutability() {
        let now = Utc::now();

        let ongoing = sample_sale(SaleStatus::OnGoing);
        let with_pending = add_load(ongoing, new_load(), cents("52")).unwrap();
        assert_eq!(
            complete(with_pending.clone(), now),
            Err(SaleError::PendingLoads)
        );

        let with_sent = resolve_load(
            with_pending,
            line_id(1),
            LoadOutcome::Sent {
                reference: Some("ABC".into()),
            },
            now,
        )
        .unwrap();

        let with_second = add_load(with_sent, new_load(), cents("52")).unwrap();
        let with_failed = resolve_load(with_second, line_id(2), LoadOutcome::Failed, now).unwrap();

        let snapshot = with_failed.clone();
        let completed = complete(with_failed, now).unwrap();

        assert_eq!(completed.id, snapshot.id);
        assert_eq!(completed.created_at, snapshot.created_at);
        assert_eq!(completed.goods, snapshot.goods);
        assert_eq!(completed.loads, snapshot.loads);

        assert_eq!(
            completed.status,
            SaleStatus::Completed { completed_at: now }
        );

        assert_eq!(complete(completed, now), Err(SaleError::Closed));
    }

    #[test]
    fn sale_cancel_and_add() {
        let now = Utc::now();

        let ongoing = sample_sale(SaleStatus::OnGoing);
        let cancelled = cancel(ongoing.clone(), now).unwrap();

        let line = GoodsLine {
            product_id: ProductId::new(1),
            qty: 1,
            unit_price: cents("10"),
        };

        assert_eq!(add_goods(cancelled, line.clone()), Err(SaleError::Closed));

        let ongoing_with_item = add_goods(ongoing, line).unwrap();
        let completed = complete(ongoing_with_item, now).unwrap();
        assert_eq!(cancel(completed, now), Err(SaleError::Closed));
    }

    #[test]
    fn resolve_load_rules() {
        let now = Utc::now();

        let sale = add_load(sample_sale(SaleStatus::OnGoing), new_load(), cents("52")).unwrap();

        let resolved = resolve_load(
            sale.clone(),
            line_id(1),
            LoadOutcome::Sent {
                reference: Some("TX123".into()),
            },
            now,
        )
        .unwrap();
        assert_eq!(
            resolved.loads[0].status,
            LoadStatus::Sent {
                at: now,
                reference: Some("TX123".into())
            }
        );

        assert_eq!(
            resolve_load(resolved, line_id(1), LoadOutcome::Failed, now),
            Err(SaleError::LoadNotPending(line_id(1)))
        );
        assert_eq!(
            resolve_load(sale, line_id(99), LoadOutcome::Failed, now),
            Err(SaleError::LoadNotFound(line_id(99)))
        );
    }

    #[test]
    fn add_goods_merges_duplicate_product_preserves_price_and_promotes_new() {
        let new_sale = sample_sale(SaleStatus::New);
        let first = GoodsLine {
            product_id: ProductId::new(1),
            qty: 2,
            unit_price: cents("5.00"),
        };
        let after_first = add_goods(new_sale, first).unwrap();
        assert_eq!(after_first.status, SaleStatus::OnGoing);
        assert_eq!(after_first.goods.len(), 1);
        assert_eq!(after_first.goods[0].qty, 2);

        let second = GoodsLine {
            product_id: ProductId::new(1),
            qty: 3,
            unit_price: cents("9.99"),
        };
        let after_merge = add_goods(after_first, second).unwrap();
        assert_eq!(after_merge.goods.len(), 1);
        assert_eq!(after_merge.goods[0].qty, 5);
        assert_eq!(after_merge.goods[0].unit_price, cents("5.00"));
    }

    #[test]
    fn add_goods_rejects_zero_qty_overflow_and_paused() {
        let ongoing = sample_sale(SaleStatus::OnGoing);
        assert_eq!(
            add_goods(
                ongoing.clone(),
                GoodsLine {
                    product_id: ProductId::new(1),
                    qty: 0,
                    unit_price: PriceCents::from_cents(100),
                },
            ),
            Err(SaleError::InvalidQty)
        );

        let maxed = add_goods(
            ongoing,
            GoodsLine {
                product_id: ProductId::new(1),
                qty: u32::MAX,
                unit_price: PriceCents::from_cents(1),
            },
        )
        .unwrap();
        assert_eq!(
            add_goods(
                maxed,
                GoodsLine {
                    product_id: ProductId::new(1),
                    qty: 1,
                    unit_price: PriceCents::from_cents(1),
                },
            ),
            Err(SaleError::QtyOverflow)
        );

        let paused = sample_sale(SaleStatus::Paused);
        assert_eq!(
            add_goods(
                paused,
                GoodsLine {
                    product_id: ProductId::new(1),
                    qty: 1,
                    unit_price: PriceCents::from_cents(100),
                },
            ),
            Err(SaleError::Paused)
        );
    }

    #[test]
    fn set_goods_qty_and_remove_goods_rules() {
        let sale = add_goods(
            sample_sale(SaleStatus::New),
            GoodsLine {
                product_id: ProductId::new(1),
                qty: 2,
                unit_price: PriceCents::from_cents(500),
            },
        )
        .unwrap();

        let updated = set_goods_qty(sale, ProductId::new(1), 7).unwrap();
        assert_eq!(updated.goods[0].qty, 7);

        assert_eq!(
            set_goods_qty(updated.clone(), ProductId::new(1), 0),
            Err(SaleError::InvalidQty)
        );
        assert_eq!(
            set_goods_qty(updated.clone(), ProductId::new(99), 2),
            Err(SaleError::GoodsNotFound(ProductId::new(99)))
        );

        let paused = pause(updated.clone()).unwrap();
        assert_eq!(
            set_goods_qty(paused.clone(), ProductId::new(1), 3),
            Err(SaleError::Paused)
        );
        assert_eq!(
            remove_goods(paused, ProductId::new(1)),
            Err(SaleError::Paused)
        );

        let removed = remove_goods(updated, ProductId::new(1)).unwrap();
        assert!(removed.goods.is_empty());
        assert_eq!(
            remove_goods(removed, ProductId::new(1)),
            Err(SaleError::GoodsNotFound(ProductId::new(1)))
        );
    }

    #[test]
    fn add_load_promotes_new_and_rejects_paused() {
        let new_sale = sample_sale(SaleStatus::New);
        let after_load = add_load(new_sale, new_load(), cents("52")).unwrap();
        assert_eq!(after_load.status, SaleStatus::OnGoing);
        assert_eq!(after_load.loads[0].id, ELoadLineId::FIRST);
        assert_eq!(after_load.loads[0].status, LoadStatus::Pending);

        let paused = pause(after_load).unwrap();
        assert_eq!(
            add_load(paused, new_load(), cents("52")),
            Err(SaleError::Paused)
        );
    }

    #[test]
    fn remove_load_allows_only_pending_and_rejects_paused() {
        let now = Utc::now();
        let sale = add_load(sample_sale(SaleStatus::OnGoing), new_load(), cents("52")).unwrap();
        let sale = add_load(sale, new_load(), cents("52")).unwrap();
        let sale =
            resolve_load(sale, line_id(2), LoadOutcome::Sent { reference: None }, now).unwrap();
        let sale = add_load(sale, new_load(), cents("52")).unwrap();
        let sale = resolve_load(sale, line_id(3), LoadOutcome::Failed, now).unwrap();

        let paused = pause(sale.clone()).unwrap();
        assert_eq!(remove_load(paused, line_id(1)), Err(SaleError::Paused));

        assert_eq!(
            remove_load(sale.clone(), line_id(2)),
            Err(SaleError::LoadNotPending(line_id(2)))
        );
        assert_eq!(
            remove_load(sale.clone(), line_id(3)),
            Err(SaleError::LoadNotPending(line_id(3)))
        );
        assert_eq!(
            remove_load(sale.clone(), line_id(99)),
            Err(SaleError::LoadNotFound(line_id(99)))
        );

        let removed = remove_load(sale, line_id(1)).unwrap();
        assert_eq!(removed.loads.len(), 2);
        assert!(removed.loads.iter().all(|l| l.id != line_id(1)));

        let readded = add_load(removed, new_load(), cents("52")).unwrap();
        assert_eq!(readded.loads.last().unwrap().id, line_id(4));
    }

    #[test]
    fn resolve_load_allowed_while_paused() {
        let now = Utc::now();
        let sale = add_load(sample_sale(SaleStatus::New), new_load(), cents("52")).unwrap();
        let paused = pause(sale).unwrap();

        let resolved = resolve_load(
            paused,
            line_id(1),
            LoadOutcome::Sent {
                reference: Some("OK".into()),
            },
            now,
        )
        .unwrap();
        assert_eq!(resolved.status, SaleStatus::Paused);
        assert_eq!(
            resolved.loads[0].status,
            LoadStatus::Sent {
                at: now,
                reference: Some("OK".into()),
            }
        );
    }

    #[test]
    fn complete_rejects_empty_and_all_failed_loads() {
        let now = Utc::now();
        let empty = sample_sale(SaleStatus::OnGoing);
        assert_eq!(complete(empty.clone(), now), Err(SaleError::EmptySale));

        let failed_only = add_load(empty, new_load(), cents("52")).unwrap();
        let failed_only = resolve_load(failed_only, line_id(1), LoadOutcome::Failed, now).unwrap();
        assert_eq!(complete(failed_only, now), Err(SaleError::EmptySale));

        let new_sale = sample_sale(SaleStatus::New);
        assert_eq!(
            complete(new_sale, now),
            Err(SaleError::InvalidTransition {
                from: "new",
                to: "completed",
            })
        );
    }

    #[test]
    fn cancel_rejects_sent_loads_but_allows_pending_or_failed() {
        let now = Utc::now();
        let with_two = add_load(
            add_load(sample_sale(SaleStatus::OnGoing), new_load(), cents("52")).unwrap(),
            new_load(),
            cents("52"),
        )
        .unwrap();
        let with_pending_and_failed =
            resolve_load(with_two, line_id(2), LoadOutcome::Failed, now).unwrap();
        let cancelled = cancel(with_pending_and_failed, now).unwrap();
        assert_eq!(
            cancelled.status,
            SaleStatus::Cancelled { cancelled_at: now }
        );

        let with_sent = resolve_load(
            add_load(sample_sale(SaleStatus::OnGoing), new_load(), cents("52")).unwrap(),
            line_id(1),
            LoadOutcome::Sent { reference: None },
            now,
        )
        .unwrap();
        assert_eq!(cancel(with_sent, now), Err(SaleError::HasSentLoads));
    }

    #[test]
    fn rejects_line_and_sale_total_overflow() {
        let ongoing = sample_sale(SaleStatus::OnGoing);

        // Single goods line subtotal overflow (barcode scanned into qty field)
        assert_eq!(
            add_goods(
                ongoing.clone(),
                GoodsLine {
                    product_id: ProductId::new(1),
                    qty: 100_000,
                    unit_price: cents("500.00"),
                },
            ),
            Err(SaleError::TotalOverflow)
        );

        // Cross-line sum overflow on add_goods
        let big = add_goods(
            ongoing,
            GoodsLine {
                product_id: ProductId::new(1),
                qty: 1,
                unit_price: PriceCents::from_cents(u32::MAX - 100),
            },
        )
        .unwrap();
        assert_eq!(
            add_goods(
                big.clone(),
                GoodsLine {
                    product_id: ProductId::new(2),
                    qty: 1,
                    unit_price: PriceCents::from_cents(200),
                },
            ),
            Err(SaleError::TotalOverflow)
        );

        // set_goods_qty overflow
        assert_eq!(
            set_goods_qty(big.clone(), ProductId::new(1), 2),
            Err(SaleError::TotalOverflow)
        );

        // add_load pushing total past u32::MAX
        assert_eq!(
            add_load(big, new_load(), cents("2.00")),
            Err(SaleError::TotalOverflow)
        );
    }
}
