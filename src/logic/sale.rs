use chrono::{DateTime, Utc};
use thiserror::Error;

use crate::model::{
    ELoadLine, ELoadLineId, GoodsLine, LoadOutcome, LoadStatus, PriceCents, Sale, SaleStatus,
};

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SaleError {
    #[error("sale is already closed")]
    Closed,
    #[error("mark every load sent or failed before completing")]
    PendingLoads,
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

pub fn has_pending_loads(sale: &Sale) -> bool {
    sale.loads
        .iter()
        .any(|line| matches!(line.status, LoadStatus::Pending))
}

pub fn compute_total(sale: &Sale) -> PriceCents {
    let goods_total: PriceCents = sale
        .goods
        .iter()
        .map(|line| line.unit_price * u32::try_from(line.qty).expect("qty must be non-negative"))
        .sum();

    let loads_total: PriceCents = sale
        .loads
        .iter()
        .filter(|line| !matches!(line.status, LoadStatus::Failed { .. }))
        .map(|line| line.price)
        .sum();

    goods_total + loads_total
}

pub fn add_goods(sale: &Sale, line: GoodsLine) -> Result<Sale, SaleError> {
    if is_closed(sale) {
        return Err(SaleError::Closed);
    }

    let mut goods = sale.goods.clone();
    goods.push(line);

    Ok(Sale {
        goods,
        ..sale.clone()
    })
}

pub fn add_load(sale: &Sale, line: ELoadLine) -> Result<Sale, SaleError> {
    if is_closed(sale) {
        return Err(SaleError::Closed);
    }
    let mut loads = sale.loads.clone();
    loads.push(line);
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
        _ if has_pending_loads(sale) => Err(SaleError::PendingLoads),
        SaleStatus::OnGoing => Ok(Sale {
            status: SaleStatus::Completed { completed_at: now },
            ..sale.clone()
        }),
        _ => Err(SaleError::InvalidTransition {
            from: status_name(&sale.status),
            to: "completed",
        }),
    }
}

pub fn cancel(sale: &Sale, now: DateTime<Utc>) -> Result<Sale, SaleError> {
    match sale.status {
        SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => Err(SaleError::Closed),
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

        assert_eq!(add_goods(&cancelled, line), Err(SaleError::Closed));

        let completed = complete(&ongoing, now).unwrap();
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
}
