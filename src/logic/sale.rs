use chrono::{DateTime, Utc};
use thiserror::Error;

use crate::model::{
    ELoadLine, ELoadLineId, GoodsLine, LoadOutcome, LoadStatus, PriceCents, ProductId, Sale,
    SaleStatus,
};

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
    #[error("product {} not found in sale", .0.0)]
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

pub fn add_goods(sale: &Sale, line: GoodsLine) -> Result<Sale, SaleError> {
    ensure_editable(sale)?;
    if line.qty == 0 {
        return Err(SaleError::InvalidQty);
    }

    let mut goods = sale.goods.clone();
    // check if the new goods line being added  is already in the current Sale transaction
    // if so, merge the new and the existing
    // otherwise stores the new goods line
    if let Some(existing) = goods.iter_mut().find(|g| g.product_id == line.product_id) {
        existing.qty = existing
            .qty
            .checked_add(line.qty)
            .ok_or(SaleError::QtyOverflow)?;
    } else {
        goods.push(line);
    }

    let updated = Sale {
        status: status_after_item_added(sale.status),
        goods,
        ..sale.clone()
    };

    try_compute_total(&updated).ok_or(SaleError::TotalOverflow)?;
    Ok(updated)
}

pub fn set_goods_qty(sale: &Sale, product_id: ProductId, qty: u32) -> Result<Sale, SaleError> {
    ensure_editable(sale)?;
    if qty == 0 {
        return Err(SaleError::InvalidQty);
    }

    let mut goods = sale.goods.clone();
    let Some(existing) = goods.iter_mut().find(|g| g.product_id == product_id) else {
        return Err(SaleError::GoodsNotFound(product_id));
    };

    existing.qty = qty;

    let updated = Sale {
        goods,
        ..sale.clone()
    };
    try_compute_total(&updated).ok_or(SaleError::TotalOverflow)?;
    Ok(updated)
}

pub fn remove_goods(sale: &Sale, product_id: ProductId) -> Result<Sale, SaleError> {
    ensure_editable(sale)?;

    let Some(pos) = sale.goods.iter().position(|g| g.product_id == product_id) else {
        return Err(SaleError::GoodsNotFound(product_id));
    };

    let mut goods = sale.goods.clone();
    goods.remove(pos);

    Ok(Sale {
        goods,
        ..sale.clone()
    })
}

pub fn add_load(sale: &Sale, line: ELoadLine) -> Result<Sale, SaleError> {
    ensure_editable(sale)?;

    let mut loads = sale.loads.clone();
    loads.push(line);

    let updated = Sale {
        status: status_after_item_added(sale.status),
        loads,
        ..sale.clone()
    };
    try_compute_total(&updated).ok_or(SaleError::TotalOverflow)?;
    Ok(updated)
}

pub fn remove_load(sale: &Sale, id: ELoadLineId) -> Result<Sale, SaleError> {
    ensure_editable(sale)?;

    let pos = validate_eload_line_id(sale, id)?;
    let mut loads = sale.loads.clone();
    loads.remove(pos);

    Ok(Sale {
        loads,
        ..sale.clone()
    })
}

pub fn resolve_load(
    sale: &Sale,
    id: ELoadLineId,
    outcome: LoadOutcome,
    now: DateTime<Utc>,
) -> Result<Sale, SaleError> {
    if is_closed(sale) {
        return Err(SaleError::Closed);
    }

    let pos = validate_eload_line_id(sale, id)?;

    let mut loads = sale.loads.clone();

    loads[pos].status = match outcome {
        LoadOutcome::Sent { reference } => LoadStatus::Sent { at: now, reference },
        LoadOutcome::Failed => LoadStatus::Failed { at: now },
    };

    Ok(Sale {
        loads,
        ..sale.clone()
    })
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

pub fn pause(sale: &Sale) -> Result<Sale, SaleError> {
    match sale.status {
        SaleStatus::OnGoing => Ok(Sale {
            status: SaleStatus::Paused,
            ..sale.clone()
        }),
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
        _ => Err(SaleError::InvalidTransition {
            from: status_name(&sale.status),
            to: "paused",
        }),
    }
}

pub fn resume(sale: &Sale) -> Result<Sale, SaleError> {
    match sale.status {
        SaleStatus::New | SaleStatus::Paused => Ok(Sale {
            status: SaleStatus::OnGoing,
            ..sale.clone()
        }),
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
        _ => Err(SaleError::InvalidTransition {
            from: status_name(&sale.status),
            to: "ongoing",
        }),
    }
}

pub fn complete(sale: &Sale, now: DateTime<Utc>) -> Result<Sale, SaleError> {
    match sale.status {
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
        SaleStatus::OnGoing => {
            if has_pending_loads(sale) {
                Err(SaleError::PendingLoads)
            } else if is_empty_for_completion(sale) {
                Err(SaleError::EmptySale)
            } else {
                Ok(Sale {
                    status: SaleStatus::Completed { completed_at: now },
                    ..sale.clone()
                })
            }
        }
        _ => Err(SaleError::InvalidTransition {
            from: status_name(&sale.status),
            to: "completed",
        }),
    }
}

pub fn cancel(sale: &Sale, now: DateTime<Utc>) -> Result<Sale, SaleError> {
    match sale.status {
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
        _ if has_sent_loads(sale) => Err(SaleError::HasSentLoads),
        SaleStatus::New | SaleStatus::OnGoing | SaleStatus::Paused => Ok(Sale {
            status: SaleStatus::Cancelled { cancelled_at: now },
            ..sale.clone()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LoadBrand, LoadKind, PhoneNumber, ProductId, SaleId};

    fn sample_sale(status: SaleStatus) -> Sale {
        Sale {
            id: SaleId(1),
            created_at: Utc::now(),
            status,
            goods: vec![],
            loads: vec![],
        }
    }

    fn sample_load(id: i64, price: &str, status: LoadStatus) -> ELoadLine {
        ELoadLine {
            id: ELoadLineId(id),
            brand: LoadBrand::Globe,
            kind: LoadKind::Regular {
                amount: PriceCents::try_from("50").unwrap(),
            },
            recipient: PhoneNumber::parse("09171234567").unwrap(),
            price: PriceCents::try_from(price).unwrap(),
            status,
        }
    }

    #[test]
    fn sale_total_excludes_failed_loads() {
        let now = Utc::now();
        let mut sale = sample_sale(SaleStatus::OnGoing);

        // goods price = 25 (12.50 * 2)
        sale = add_goods(
            &sale,
            GoodsLine {
                product_id: ProductId(1),
                qty: 2,
                unit_price: PriceCents::try_from("12.50").unwrap(),
            },
        )
        .unwrap();

        // load price = 52
        // total = 77 (52 + 25)
        sale = add_load(
            &sale,
            sample_load(
                1,
                "52",
                LoadStatus::Sent {
                    at: now,
                    reference: Some("REF1".into()),
                },
            ),
        )
        .unwrap();

        sale = add_load(&sale, sample_load(2, "52", LoadStatus::Failed { at: now })).unwrap();

        assert_eq!(compute_total(&sale), PriceCents::try_from("77.00").unwrap());
    }

    #[test]
    fn sale_complete_rules_and_immutability() {
        let now = Utc::now();

        let ongoing = sample_sale(SaleStatus::OnGoing);
        let with_pending = add_load(&ongoing, sample_load(1, "52", LoadStatus::Pending)).unwrap();
        assert_eq!(complete(&with_pending, now), Err(SaleError::PendingLoads));

        let with_sent = resolve_load(
            &with_pending,
            ELoadLineId(1),
            LoadOutcome::Sent {
                reference: Some("ABC".into()),
            },
            now,
        )
        .unwrap();

        let with_failed = add_load(
            &with_sent,
            sample_load(2, "52", LoadStatus::Failed { at: now }),
        )
        .unwrap();

        let snapshot = with_failed.clone();
        let completed = complete(&with_failed, now).unwrap();

        assert_eq!(with_failed, snapshot);

        assert_eq!(
            completed.status,
            SaleStatus::Completed { completed_at: now }
        );

        assert_eq!(complete(&completed, now), Err(SaleError::Closed));
    }

    #[test]
    fn sale_cancel_and_add() {
        let now = Utc::now();

        let ongoing = sample_sale(SaleStatus::OnGoing);
        let cancelled = cancel(&ongoing, now).unwrap();

        let line = GoodsLine {
            product_id: ProductId(1),
            qty: 1,
            unit_price: PriceCents::try_from("10").unwrap(),
        };

        assert_eq!(add_goods(&cancelled, line.clone()), Err(SaleError::Closed));

        let ongoing_with_item = add_goods(&ongoing, line).unwrap();
        let completed = complete(&ongoing_with_item, now).unwrap();
        assert_eq!(cancel(&completed, now), Err(SaleError::Closed));
    }

    #[test]
    fn resolve_load_rules() {
        let now = Utc::now();

        let sale = add_load(
            &sample_sale(SaleStatus::OnGoing),
            sample_load(1, "52", LoadStatus::Pending),
        )
        .unwrap();

        let resolved = resolve_load(
            &sale,
            ELoadLineId(1),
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
            resolve_load(&resolved, ELoadLineId(1), LoadOutcome::Failed, now),
            Err(SaleError::LoadNotPending(ELoadLineId(1)))
        );
        assert_eq!(
            resolve_load(&sale, ELoadLineId(99), LoadOutcome::Failed, now),
            Err(SaleError::LoadNotFound(ELoadLineId(99)))
        );
    }

    #[test]
    fn add_goods_merges_duplicate_product_preserves_price_and_promotes_new() {
        let new_sale = sample_sale(SaleStatus::New);
        let first = GoodsLine {
            product_id: ProductId(1),
            qty: 2,
            unit_price: PriceCents::try_from("5.00").unwrap(),
        };
        let after_first = add_goods(&new_sale, first).unwrap();
        assert_eq!(after_first.status, SaleStatus::OnGoing);
        assert_eq!(after_first.goods.len(), 1);
        assert_eq!(after_first.goods[0].qty, 2);

        let second = GoodsLine {
            product_id: ProductId(1),
            qty: 3,
            unit_price: PriceCents::try_from("9.99").unwrap(),
        };
        let after_merge = add_goods(&after_first, second).unwrap();
        assert_eq!(after_merge.goods.len(), 1);
        assert_eq!(after_merge.goods[0].qty, 5);
        assert_eq!(
            after_merge.goods[0].unit_price,
            PriceCents::try_from("5.00").unwrap()
        );
    }

    #[test]
    fn add_goods_rejects_zero_qty_overflow_and_paused() {
        let ongoing = sample_sale(SaleStatus::OnGoing);
        assert_eq!(
            add_goods(
                &ongoing,
                GoodsLine {
                    product_id: ProductId(1),
                    qty: 0,
                    unit_price: PriceCents::from_cents(100),
                },
            ),
            Err(SaleError::InvalidQty)
        );

        let maxed = add_goods(
            &ongoing,
            GoodsLine {
                product_id: ProductId(1),
                qty: u32::MAX,
                unit_price: PriceCents::from_cents(1),
            },
        )
        .unwrap();
        assert_eq!(
            add_goods(
                &maxed,
                GoodsLine {
                    product_id: ProductId(1),
                    qty: 1,
                    unit_price: PriceCents::from_cents(1),
                },
            ),
            Err(SaleError::QtyOverflow)
        );

        let paused = sample_sale(SaleStatus::Paused);
        assert_eq!(
            add_goods(
                &paused,
                GoodsLine {
                    product_id: ProductId(1),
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
            &sample_sale(SaleStatus::New),
            GoodsLine {
                product_id: ProductId(1),
                qty: 2,
                unit_price: PriceCents::from_cents(500),
            },
        )
        .unwrap();

        let updated = set_goods_qty(&sale, ProductId(1), 7).unwrap();
        assert_eq!(updated.goods[0].qty, 7);

        assert_eq!(
            set_goods_qty(&updated, ProductId(1), 0),
            Err(SaleError::InvalidQty)
        );
        assert_eq!(
            set_goods_qty(&updated, ProductId(99), 2),
            Err(SaleError::GoodsNotFound(ProductId(99)))
        );

        let paused = pause(&updated).unwrap();
        assert_eq!(
            set_goods_qty(&paused, ProductId(1), 3),
            Err(SaleError::Paused)
        );
        assert_eq!(remove_goods(&paused, ProductId(1)), Err(SaleError::Paused));

        let removed = remove_goods(&updated, ProductId(1)).unwrap();
        assert!(removed.goods.is_empty());
        assert_eq!(
            remove_goods(&removed, ProductId(1)),
            Err(SaleError::GoodsNotFound(ProductId(1)))
        );
    }

    #[test]
    fn add_load_promotes_new_and_rejects_paused() {
        let new_sale = sample_sale(SaleStatus::New);
        let after_load = add_load(&new_sale, sample_load(1, "52", LoadStatus::Pending)).unwrap();
        assert_eq!(after_load.status, SaleStatus::OnGoing);

        let paused = pause(&after_load).unwrap();
        assert_eq!(
            add_load(&paused, sample_load(2, "52", LoadStatus::Pending)),
            Err(SaleError::Paused)
        );
    }

    #[test]
    fn remove_load_allows_only_pending_and_rejects_paused() {
        let now = Utc::now();
        let sale = add_load(
            &sample_sale(SaleStatus::OnGoing),
            sample_load(1, "52", LoadStatus::Pending),
        )
        .unwrap();
        let sale = add_load(
            &sale,
            sample_load(
                2,
                "52",
                LoadStatus::Sent {
                    at: now,
                    reference: None,
                },
            ),
        )
        .unwrap();
        let sale = add_load(&sale, sample_load(3, "52", LoadStatus::Failed { at: now })).unwrap();

        let paused = pause(&sale).unwrap();
        assert_eq!(remove_load(&paused, ELoadLineId(1)), Err(SaleError::Paused));

        assert_eq!(
            remove_load(&sale, ELoadLineId(2)),
            Err(SaleError::LoadNotPending(ELoadLineId(2)))
        );
        assert_eq!(
            remove_load(&sale, ELoadLineId(3)),
            Err(SaleError::LoadNotPending(ELoadLineId(3)))
        );
        assert_eq!(
            remove_load(&sale, ELoadLineId(99)),
            Err(SaleError::LoadNotFound(ELoadLineId(99)))
        );

        let removed = remove_load(&sale, ELoadLineId(1)).unwrap();
        assert_eq!(removed.loads.len(), 2);
        assert!(removed.loads.iter().all(|l| l.id != ELoadLineId(1)));
    }

    #[test]
    fn resolve_load_allowed_while_paused() {
        let now = Utc::now();
        let sale = add_load(
            &sample_sale(SaleStatus::New),
            sample_load(1, "52", LoadStatus::Pending),
        )
        .unwrap();
        let paused = pause(&sale).unwrap();

        let resolved = resolve_load(
            &paused,
            ELoadLineId(1),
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
        assert_eq!(complete(&empty, now), Err(SaleError::EmptySale));

        let failed_only =
            add_load(&empty, sample_load(1, "52", LoadStatus::Failed { at: now })).unwrap();
        assert_eq!(complete(&failed_only, now), Err(SaleError::EmptySale));

        let new_sale = sample_sale(SaleStatus::New);
        assert_eq!(
            complete(&new_sale, now),
            Err(SaleError::InvalidTransition {
                from: "new",
                to: "completed",
            })
        );
    }

    #[test]
    fn cancel_rejects_sent_loads_but_allows_pending_or_failed() {
        let now = Utc::now();
        let with_pending_and_failed = add_load(
            &add_load(
                &sample_sale(SaleStatus::OnGoing),
                sample_load(1, "52", LoadStatus::Pending),
            )
            .unwrap(),
            sample_load(2, "52", LoadStatus::Failed { at: now }),
        )
        .unwrap();
        let cancelled = cancel(&with_pending_and_failed, now).unwrap();
        assert_eq!(
            cancelled.status,
            SaleStatus::Cancelled { cancelled_at: now }
        );

        let with_sent = add_load(
            &sample_sale(SaleStatus::OnGoing),
            sample_load(
                3,
                "52",
                LoadStatus::Sent {
                    at: now,
                    reference: None,
                },
            ),
        )
        .unwrap();
        assert_eq!(cancel(&with_sent, now), Err(SaleError::HasSentLoads));
    }

    #[test]
    fn rejects_line_and_sale_total_overflow() {
        let ongoing = sample_sale(SaleStatus::OnGoing);

        // Single goods line subtotal overflow (barcode scanned into qty field)
        assert_eq!(
            add_goods(
                &ongoing,
                GoodsLine {
                    product_id: ProductId(1),
                    qty: 100_000,
                    unit_price: PriceCents::try_from("500.00").unwrap(),
                },
            ),
            Err(SaleError::TotalOverflow)
        );

        // Cross-line sum overflow on add_goods
        let big = add_goods(
            &ongoing,
            GoodsLine {
                product_id: ProductId(1),
                qty: 1,
                unit_price: PriceCents::from_cents(u32::MAX - 100),
            },
        )
        .unwrap();
        assert_eq!(
            add_goods(
                &big,
                GoodsLine {
                    product_id: ProductId(2),
                    qty: 1,
                    unit_price: PriceCents::from_cents(200),
                },
            ),
            Err(SaleError::TotalOverflow)
        );

        // set_goods_qty overflow
        assert_eq!(
            set_goods_qty(&big, ProductId(1), 2),
            Err(SaleError::TotalOverflow)
        );

        // add_load pushing total past u32::MAX
        assert_eq!(
            add_load(&big, sample_load(1, "2.00", LoadStatus::Pending)),
            Err(SaleError::TotalOverflow)
        );
    }
}
