use std::collections::HashMap;
use std::fmt;

use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

use crate::money::PriceCents;
use crate::product::ProductId;
use crate::sale::{self, Sale, SaleId, SaleStatus};
use crate::stock::{BatchAllocation, BatchId};

pub const MAX_REFUND_WINDOW: TimeDelta = TimeDelta::days(7);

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

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RefundError {
    #[error("refund sale id {got} does not match loaded sale {expected}")]
    SaleMismatch { expected: SaleId, got: SaleId },
    #[error("only completed sales can be refunded")]
    SaleNotCompleted,
    #[error("refund timestamp precedes sale completion")]
    InvalidTimestamp,
    #[error("7-day refund window has expired")]
    WindowExpired,
    #[error("refund reason cannot be empty")]
    EmptyReason,
    #[error("refund must include at least one item")]
    EmptyRefund,
    #[error("quantity must be greater than zero")]
    InvalidQty,
    #[error("duplicate product {0} in refund")]
    DuplicateProduct(ProductId),
    #[error("product {0} not found in sale")]
    GoodsNotFound(ProductId),
    #[error(
        "refund quantity {requested} exceeds remaining refundable quantity {remaining} for product {product_id}"
    )]
    ExceedsRemainingQty {
        product_id: ProductId,
        remaining: u32,
        requested: u32,
    },
    #[error("batch deductions cannot cover refund for product {0}")]
    BatchAccountingMismatch(ProductId),
    #[error("refund total exceeds maximum supported amount")]
    TotalOverflow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedRefund {
    pub sale_id: SaleId,
    pub created_at: DateTime<Utc>,
    pub reason: String,
    pub lines: Vec<RefundLine>,
    pub batch_restorations: Vec<BatchAllocation>,
    pub total: PriceCents,
}

#[derive(Debug, Default)]
pub struct PriorQtyRefunds {
    map: HashMap<ProductId, u32>,
}

#[derive(Debug, Default)]
struct RestoredSlot {
    inner: HashMap<(ProductId, BatchId), u32>,
}

pub fn is_within_refund_window(completed_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    check_if_within_refund_window(completed_at, now).is_ok()
}

pub fn refunded_qty_by_product(refunds: &[Refund]) -> PriorQtyRefunds {
    let mut totals = PriorQtyRefunds::default();
    for refund in refunds {
        for line in &refund.lines {
            totals
                .map
                .entry(line.product_id)
                .and_modify(|qty| *qty = qty.saturating_add(line.qty))
                .or_insert(line.qty);
        }
    }
    totals
}

pub fn try_compute_refund_total(lines: &[RefundLine]) -> Option<PriceCents> {
    lines.iter().try_fold(PriceCents::ZERO, |total, line| {
        let subtotal = line.unit_price.checked_mul(line.qty)?;
        total.checked_add(subtotal)
    })
}

pub fn compute_refund_total(lines: &[RefundLine]) -> PriceCents {
    try_compute_refund_total(lines).expect("refund total overflow")
}

pub fn plan_refund(
    sale: &Sale,
    prior_refunds: &[Refund],
    sold_batches: &[BatchAllocation],
    restored_batches: &[BatchAllocation],
    draft: NewRefund,
    now: DateTime<Utc>,
) -> Result<PlannedRefund, RefundError> {
    let SaleStatus::Completed { completed_at } = sale.status else {
        return Err(RefundError::SaleNotCompleted);
    };

    check_if_within_refund_window(completed_at, now)?;

    let valid_draft = validate_draft(draft, sale.id)?;

    let mut refund_lines = Vec::with_capacity(valid_draft.lines.len());
    let mut batch_restorations = Vec::new();

    for draft_line in valid_draft.lines {
        let sale_line = sale::get_goods_line(sale, draft_line.product_id)
            .ok_or(RefundError::GoodsNotFound(draft_line.product_id))?;

        check_remaining_refunds(
            draft_line.product_id,
            sale_line.qty,
            draft_line.qty,
            prior_refunds,
        )?;

        let mut goods_to_restore =
            allocate_batch_restorations(&draft_line, sold_batches, restored_batches)?;
        batch_restorations.append(&mut goods_to_restore);

        refund_lines.push(RefundLine {
            product_id: draft_line.product_id,
            qty: draft_line.qty,
            unit_price: sale_line.unit_price,
        });
    }

    let total = try_compute_refund_total(&refund_lines).ok_or(RefundError::TotalOverflow)?;

    Ok(PlannedRefund {
        sale_id: sale.id,
        created_at: now,
        reason: valid_draft.reason,
        lines: refund_lines,
        batch_restorations,
        total,
    })
}

fn check_remaining_refunds(
    product_id: ProductId,
    sold_qty: u32,
    requested_qty: u32,
    prior_refunds: &[Refund],
) -> Result<(), RefundError> {
    let prior_qty_refunded = refunded_qty_by_product(prior_refunds);
    let refunded_so_far = prior_qty_refunded.get_unchecked_owned(&product_id);

    if refunded_so_far > sold_qty {
        return Err(RefundError::BatchAccountingMismatch(product_id));
    }

    let remaining = sold_qty - refunded_so_far;
    if requested_qty > remaining {
        return Err(RefundError::ExceedsRemainingQty {
            product_id,
            remaining,
            requested: requested_qty,
        });
    }

    Ok(())
}

fn validate_draft(draft: NewRefund, sale_id: SaleId) -> Result<NewRefund, RefundError> {
    if draft.sale_id != sale_id {
        return Err(RefundError::SaleMismatch {
            expected: sale_id,
            got: draft.sale_id,
        });
    }

    let valid_reason = validate_reason(draft.reason, &draft.lines)?;
    validate_draft_lines(&draft.lines)?;

    Ok(NewRefund {
        reason: valid_reason,
        ..draft
    })
}

fn validate_draft_lines(lines: &[NewRefundLine]) -> Result<(), RefundError> {
    if lines.iter().any(|line| line.qty == 0) {
        return Err(RefundError::InvalidQty);
    }

    let maybe_dup = lines.iter().enumerate().find_map(|(i, current)| {
        lines[i + 1..]
            .iter()
            .find(|other| current.product_id == other.product_id)
    });

    if let Some(dup) = maybe_dup {
        return Err(RefundError::DuplicateProduct(dup.product_id));
    }

    Ok(())
}

fn check_if_within_refund_window(
    completed_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), RefundError> {
    if now < completed_at {
        return Err(RefundError::InvalidTimestamp);
    }

    if now - completed_at > MAX_REFUND_WINDOW {
        return Err(RefundError::WindowExpired);
    }

    Ok(())
}

fn validate_reason(reason: String, draft_line: &[NewRefundLine]) -> Result<String, RefundError> {
    let trimmed_reason = reason.trim();
    if trimmed_reason.is_empty() {
        return Err(RefundError::EmptyReason);
    }

    if draft_line.is_empty() {
        return Err(RefundError::EmptyRefund);
    }
    Ok(trimmed_reason.to_string())
}

// NOTE: think of a better fn name
fn build_restored_by_slot(
    restored_batches: &[BatchAllocation],
) -> Result<RestoredSlot, RefundError> {
    let mut restored_by_slot = RestoredSlot::default();

    for rec in restored_batches {
        let entry = restored_by_slot
            .inner
            .entry((rec.product_id, rec.batch_id))
            .or_insert(0);

        *entry = entry
            .checked_add(rec.qty)
            .ok_or(RefundError::BatchAccountingMismatch(rec.product_id))?;
    }

    Ok(restored_by_slot)
}

fn allocate_batch_restorations(
    draft_line: &NewRefundLine,
    sold_batches: &[BatchAllocation],
    restored_batches: &[BatchAllocation],
) -> Result<Vec<BatchAllocation>, RefundError> {
    let mut to_restore = Vec::with_capacity(sold_batches.len());
    let mut needed = draft_line.qty;

    let restored_by_slot = build_restored_by_slot(restored_batches)?;

    for batch in sold_batches
        .iter()
        .filter(|b| b.product_id == draft_line.product_id)
    {
        let used = restored_by_slot.get_unchecked_owned(&(batch.product_id, batch.batch_id));

        if used > batch.qty {
            return Err(RefundError::BatchAccountingMismatch(draft_line.product_id));
        }

        let avail = batch.qty - used;
        let take = u32::min(needed, avail);
        if take > 0 {
            to_restore.push(BatchAllocation {
                product_id: batch.product_id,
                batch_id: batch.batch_id,
                qty: take,
            });
            needed -= take;
        }
    }

    if needed > 0 {
        return Err(RefundError::BatchAccountingMismatch(draft_line.product_id));
    }

    Ok(to_restore)
}

impl PriorQtyRefunds {
    pub fn get(&self, id: &ProductId) -> Option<&u32> {
        self.map.get(id)
    }
    pub fn get_unchecked_owned(&self, id: &ProductId) -> u32 {
        self.get(id).copied().unwrap_or(0)
    }
}

impl RestoredSlot {
    pub fn get(&self, id: &(ProductId, BatchId)) -> Option<&u32> {
        self.inner.get(id)
    }
    pub fn get_unchecked_owned(&self, id: &(ProductId, BatchId)) -> u32 {
        self.get(id).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sale::GoodsLine;
    use chrono::TimeZone;

    fn ts(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
            .unwrap()
    }

    fn cents(s: &str) -> PriceCents {
        PriceCents::try_from(s).unwrap()
    }

    fn completed_sale(completed_at: DateTime<Utc>) -> Sale {
        Sale {
            id: SaleId::new(1),
            created_at: completed_at - TimeDelta::minutes(5),
            status: SaleStatus::Completed { completed_at },
            goods: vec![
                GoodsLine {
                    product_id: ProductId::new(1),
                    qty: 5,
                    unit_price: cents("5.00"),
                },
                GoodsLine {
                    product_id: ProductId::new(2),
                    qty: 2,
                    unit_price: cents("12.50"),
                },
            ],
            loads: Vec::new(),
        }
    }

    #[test]
    fn window_boundary_allows_exact_7_days_and_rejects_past_or_before_completion() {
        let completed_at = ts(2026, 12, 1, 10, 0, 0);
        let sale = completed_sale(completed_at);
        let sold = vec![BatchAllocation {
            product_id: ProductId::new(1),
            batch_id: BatchId::new(10),
            qty: 5,
        }];

        assert!(is_within_refund_window(completed_at, completed_at));
        assert!(is_within_refund_window(
            completed_at,
            completed_at + TimeDelta::days(7)
        ));
        assert!(!is_within_refund_window(
            completed_at,
            completed_at + TimeDelta::days(7) + TimeDelta::seconds(1)
        ));
        assert!(!is_within_refund_window(
            completed_at,
            completed_at - TimeDelta::seconds(1)
        ));

        let exact_7d = plan_refund(
            &sale,
            &[],
            &sold,
            &[],
            NewRefund {
                sale_id: SaleId::new(1),
                reason: "Wrong item".into(),
                lines: vec![NewRefundLine {
                    product_id: ProductId::new(1),
                    qty: 1,
                }],
            },
            completed_at + TimeDelta::days(7),
        );
        assert!(exact_7d.is_ok());

        let expired = plan_refund(
            &sale,
            &[],
            &sold,
            &[],
            NewRefund {
                sale_id: SaleId::new(1),
                reason: "Wrong item".into(),
                lines: vec![NewRefundLine {
                    product_id: ProductId::new(1),
                    qty: 1,
                }],
            },
            completed_at + TimeDelta::days(7) + TimeDelta::seconds(1),
        );
        assert_eq!(expired, Err(RefundError::WindowExpired));

        let before = plan_refund(
            &sale,
            &[],
            &sold,
            &[],
            NewRefund {
                sale_id: SaleId::new(1),
                reason: "Wrong item".into(),
                lines: vec![NewRefundLine {
                    product_id: ProductId::new(1),
                    qty: 1,
                }],
            },
            completed_at - TimeDelta::seconds(1),
        );
        assert_eq!(before, Err(RefundError::InvalidTimestamp));
    }

    #[test]
    fn rejects_sale_mismatch_non_completed_blank_reason_empty_lines_zero_qty_duplicate_and_unknown_goods()
     {
        let now = ts(2026, 12, 2, 10, 0, 0);
        let sale = completed_sale(now - TimeDelta::hours(1));
        let sold = vec![BatchAllocation {
            product_id: ProductId::new(1),
            batch_id: BatchId::new(10),
            qty: 5,
        }];

        assert_eq!(
            plan_refund(
                &sale,
                &[],
                &sold,
                &[],
                NewRefund {
                    sale_id: SaleId::new(99),
                    reason: "reason".into(),
                    lines: vec![NewRefundLine {
                        product_id: ProductId::new(1),
                        qty: 1,
                    }],
                },
                now,
            ),
            Err(RefundError::SaleMismatch {
                expected: SaleId::new(1),
                got: SaleId::new(99),
            })
        );

        for status in [
            SaleStatus::New,
            SaleStatus::OnGoing,
            SaleStatus::Paused,
            SaleStatus::Cancelled { cancelled_at: now },
        ] {
            let mut non_completed = sale.clone();
            non_completed.status = status;
            assert_eq!(
                plan_refund(
                    &non_completed,
                    &[],
                    &sold,
                    &[],
                    NewRefund {
                        sale_id: SaleId::new(1),
                        reason: "reason".into(),
                        lines: vec![NewRefundLine {
                            product_id: ProductId::new(1),
                            qty: 1,
                        }],
                    },
                    now,
                ),
                Err(RefundError::SaleNotCompleted)
            );
        }

        for blank in ["", "   \t\n  "] {
            assert_eq!(
                plan_refund(
                    &sale,
                    &[],
                    &sold,
                    &[],
                    NewRefund {
                        sale_id: SaleId::new(1),
                        reason: blank.into(),
                        lines: vec![NewRefundLine {
                            product_id: ProductId::new(1),
                            qty: 1,
                        }],
                    },
                    now,
                ),
                Err(RefundError::EmptyReason)
            );
        }

        assert_eq!(
            plan_refund(
                &sale,
                &[],
                &sold,
                &[],
                NewRefund {
                    sale_id: SaleId::new(1),
                    reason: "reason".into(),
                    lines: Vec::new(),
                },
                now,
            ),
            Err(RefundError::EmptyRefund)
        );

        assert_eq!(
            plan_refund(
                &sale,
                &[],
                &sold,
                &[],
                NewRefund {
                    sale_id: SaleId::new(1),
                    reason: "reason".into(),
                    lines: vec![NewRefundLine {
                        product_id: ProductId::new(1),
                        qty: 0,
                    }],
                },
                now,
            ),
            Err(RefundError::InvalidQty)
        );

        assert_eq!(
            plan_refund(
                &sale,
                &[],
                &sold,
                &[],
                NewRefund {
                    sale_id: SaleId::new(1),
                    reason: "reason".into(),
                    lines: vec![
                        NewRefundLine {
                            product_id: ProductId::new(1),
                            qty: 1,
                        },
                        NewRefundLine {
                            product_id: ProductId::new(1),
                            qty: 1,
                        },
                    ],
                },
                now,
            ),
            Err(RefundError::DuplicateProduct(ProductId::new(1)))
        );

        assert_eq!(
            plan_refund(
                &sale,
                &[],
                &sold,
                &[],
                NewRefund {
                    sale_id: SaleId::new(1),
                    reason: "reason".into(),
                    lines: vec![NewRefundLine {
                        product_id: ProductId::new(999),
                        qty: 1,
                    }],
                },
                now,
            ),
            Err(RefundError::GoodsNotFound(ProductId::new(999)))
        );
    }

    #[test]
    fn two_partial_refunds_enforce_remaining_qty_trim_reason_and_restore_fefo_batches_in_order() {
        let completed_at = ts(2026, 12, 1, 9, 0, 0);
        let sale = completed_sale(completed_at);
        let sold = vec![
            BatchAllocation {
                product_id: ProductId::new(1),
                batch_id: BatchId::new(10),
                qty: 3,
            },
            BatchAllocation {
                product_id: ProductId::new(1),
                batch_id: BatchId::new(11),
                qty: 2,
            },
        ];

        let plan1 = plan_refund(
            &sale,
            &[],
            &sold,
            &[],
            NewRefund {
                sale_id: SaleId::new(1),
                reason: "  Wrong strength  ".into(),
                lines: vec![NewRefundLine {
                    product_id: ProductId::new(1),
                    qty: 2,
                }],
            },
            completed_at + TimeDelta::hours(1),
        )
        .unwrap();

        assert_eq!(plan1.reason, "Wrong strength");
        assert_eq!(plan1.total, cents("10.00"));
        assert_eq!(
            plan1.batch_restorations,
            vec![BatchAllocation {
                product_id: ProductId::new(1),
                batch_id: BatchId::new(10),
                qty: 2,
            }]
        );

        let r1 = Refund {
            id: RefundId::new(1),
            sale_id: SaleId::new(1),
            created_at: plan1.created_at,
            reason: plan1.reason.clone(),
            lines: plan1.lines.clone(),
        };

        let plan2 = plan_refund(
            &sale,
            std::slice::from_ref(&r1),
            &sold,
            &plan1.batch_restorations,
            NewRefund {
                sale_id: SaleId::new(1),
                reason: "Extra strip".into(),
                lines: vec![NewRefundLine {
                    product_id: ProductId::new(1),
                    qty: 2,
                }],
            },
            completed_at + TimeDelta::hours(2),
        )
        .unwrap();

        assert_eq!(plan2.total, cents("10.00"));
        assert_eq!(
            plan2.batch_restorations,
            vec![
                BatchAllocation {
                    product_id: ProductId::new(1),
                    batch_id: BatchId::new(10),
                    qty: 1,
                },
                BatchAllocation {
                    product_id: ProductId::new(1),
                    batch_id: BatchId::new(11),
                    qty: 1,
                },
            ]
        );

        let r2 = Refund {
            id: RefundId::new(2),
            sale_id: SaleId::new(1),
            created_at: plan2.created_at,
            reason: plan2.reason.clone(),
            lines: plan2.lines.clone(),
        };
        let mut restored_all = plan1.batch_restorations;
        restored_all.extend(plan2.batch_restorations);

        let err = plan_refund(
            &sale,
            &[r1, r2],
            &sold,
            &restored_all,
            NewRefund {
                sale_id: SaleId::new(1),
                reason: "Too many".into(),
                lines: vec![NewRefundLine {
                    product_id: ProductId::new(1),
                    qty: 2,
                }],
            },
            completed_at + TimeDelta::hours(3),
        );
        assert_eq!(
            err,
            Err(RefundError::ExceedsRemainingQty {
                product_id: ProductId::new(1),
                remaining: 1,
                requested: 2,
            })
        );
    }

    #[test]
    fn detects_batch_accounting_mismatch_and_total_overflow() {
        let now = ts(2026, 12, 2, 10, 0, 0);
        let sale = completed_sale(now - TimeDelta::hours(1));

        // Insufficient sold_batches to cover qty 2
        let short_sold = vec![BatchAllocation {
            product_id: ProductId::new(1),
            batch_id: BatchId::new(10),
            qty: 1,
        }];
        assert_eq!(
            plan_refund(
                &sale,
                &[],
                &short_sold,
                &[],
                NewRefund {
                    sale_id: SaleId::new(1),
                    reason: "reason".into(),
                    lines: vec![NewRefundLine {
                        product_id: ProductId::new(1),
                        qty: 2,
                    }],
                },
                now,
            ),
            Err(RefundError::BatchAccountingMismatch(ProductId::new(1)))
        );

        // Over-restored batch slot
        assert_eq!(
            plan_refund(
                &sale,
                &[],
                &short_sold,
                &[BatchAllocation {
                    product_id: ProductId::new(1),
                    batch_id: BatchId::new(10),
                    qty: 2,
                }],
                NewRefund {
                    sale_id: SaleId::new(1),
                    reason: "reason".into(),
                    lines: vec![NewRefundLine {
                        product_id: ProductId::new(1),
                        qty: 1,
                    }],
                },
                now,
            ),
            Err(RefundError::BatchAccountingMismatch(ProductId::new(1)))
        );

        // Total overflow
        let mut pricey_sale = sale;
        pricey_sale.goods = vec![GoodsLine {
            product_id: ProductId::new(1),
            qty: 2,
            unit_price: PriceCents::from_cents(u32::MAX),
        }];
        let sold = vec![BatchAllocation {
            product_id: ProductId::new(1),
            batch_id: BatchId::new(10),
            qty: 2,
        }];
        assert_eq!(
            plan_refund(
                &pricey_sale,
                &[],
                &sold,
                &[],
                NewRefund {
                    sale_id: SaleId::new(1),
                    reason: "reason".into(),
                    lines: vec![NewRefundLine {
                        product_id: ProductId::new(1),
                        qty: 2,
                    }],
                },
                now,
            ),
            Err(RefundError::TotalOverflow)
        );
    }
}
