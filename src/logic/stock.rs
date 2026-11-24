use chrono::NaiveDate;
use thiserror::Error;

use crate::model::{BatchDeduction, ProductId, StockBatch};

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum StockError {
    #[error("quantity must be greater than zero")]
    InvalidQty,
    #[error(
        "insufficient stock for product {}: requested {requested}, available {available}",
        product_id.0
    )]
    InsufficientStock {
        product_id: ProductId,
        requested: u32,
        available: u32,
    },
}

pub fn allocate_fefo(
    product_id: ProductId,
    batches: &[StockBatch],
    needed: u32,
    today: NaiveDate,
) -> Result<Vec<BatchDeduction>, StockError> {
    if needed == 0 {
        return Err(StockError::InvalidQty);
    }

    let avialable = check_elgibility_and_availability(batches, product_id, needed, today)?;

    let mut remaining = needed;
    let mut deductions = Vec::new();
    for batch in avialable {
        if remaining == 0 {
            break;
        }

        let take = u32::min(remaining, batch.qty_on_hand);

        deductions.push(BatchDeduction {
            batch_id: batch.id,
            qty: take,
        });

        remaining -= take;
    }

    Ok(deductions)
}
fn check_elgibility_and_availability(
    batches: &[StockBatch],
    product_id: ProductId,
    needed: u32,
    today: NaiveDate,
) -> Result<Vec<&StockBatch>, StockError> {
    let mut eligible: Vec<&StockBatch> = batches
        .iter()
        .filter(|b| {
            b.product_id == product_id && b.qty_on_hand > 0 && b.expiry.is_none_or(|d| d >= today)
        })
        .collect();

    eligible.sort_by_key(|b| (b.expiry.is_none(), b.expiry, b.received_at, b.id.0));

    let available: u64 = eligible.iter().map(|b| u64::from(b.qty_on_hand)).sum();
    if available < u64::from(needed) {
        return Err(StockError::InsufficientStock {
            product_id,
            requested: needed,
            available: u32::try_from(available).unwrap_or(u32::MAX),
        });
    }
    Ok(eligible)
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};

    use super::*;
    use crate::model::{BatchId, PriceCents};

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn ts(hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 1, hour, 0, 0).unwrap()
    }

    fn batch(
        id: i64,
        product_id: i64,
        qty_on_hand: u32,
        expiry: Option<NaiveDate>,
        received_at: DateTime<Utc>,
    ) -> StockBatch {
        StockBatch {
            id: BatchId(id),
            product_id: ProductId(product_id),
            qty_received: qty_on_hand.max(1),
            qty_on_hand,
            unit_cost: PriceCents::from_cents(100),
            expiry,
            received_at,
        }
    }

    #[test]
    fn rejects_zero_needed() {
        let b = vec![batch(1, 10, 5, Some(date(2026, 12, 1)), ts(8))];
        assert_eq!(
            allocate_fefo(ProductId(10), &b, 0, date(2026, 11, 24)),
            Err(StockError::InvalidQty)
        );
    }

    #[test]
    fn single_batch_exact_and_partial() {
        let b = vec![batch(1, 10, 5, Some(date(2026, 12, 1)), ts(8))];

        assert_eq!(
            allocate_fefo(ProductId(10), &b, 3, date(2026, 11, 24)),
            Ok(vec![BatchDeduction {
                batch_id: BatchId(1),
                qty: 3,
            }])
        );
        assert_eq!(
            allocate_fefo(ProductId(10), &b, 5, date(2026, 11, 24)),
            Ok(vec![BatchDeduction {
                batch_id: BatchId(1),
                qty: 5,
            }])
        );
    }

    #[test]
    fn fefo_splits_across_multiple_batches_earliest_expiry_first() {
        let batches = vec![
            batch(1, 10, 5, Some(date(2027, 6, 1)), ts(8)),
            batch(2, 10, 3, Some(date(2026, 12, 1)), ts(10)),
            batch(3, 10, 4, Some(date(2027, 2, 1)), ts(9)),
        ];

        assert_eq!(
            allocate_fefo(ProductId(10), &batches, 6, date(2026, 11, 24)),
            Ok(vec![
                BatchDeduction {
                    batch_id: BatchId(2),
                    qty: 3,
                },
                BatchDeduction {
                    batch_id: BatchId(3),
                    qty: 3,
                },
            ])
        );
    }

    #[test]
    fn skips_expired_batches_and_uses_expiring_today() {
        let today = date(2026, 11, 24);
        let batches = vec![
            batch(1, 10, 10, Some(date(2026, 11, 23)), ts(8)),
            batch(2, 10, 2, Some(today), ts(9)),
            batch(3, 10, 5, Some(date(2026, 11, 25)), ts(10)),
        ];

        assert_eq!(
            allocate_fefo(ProductId(10), &batches, 4, today),
            Ok(vec![
                BatchDeduction {
                    batch_id: BatchId(2),
                    qty: 2,
                },
                BatchDeduction {
                    batch_id: BatchId(3),
                    qty: 2,
                },
            ])
        );
    }

    #[test]
    fn undated_batches_used_after_dated_batches() {
        let today = date(2026, 11, 24);
        let batches = vec![
            batch(1, 10, 5, None, ts(7)),
            batch(2, 10, 3, Some(date(2027, 1, 1)), ts(9)),
        ];

        assert_eq!(
            allocate_fefo(ProductId(10), &batches, 5, today),
            Ok(vec![
                BatchDeduction {
                    batch_id: BatchId(2),
                    qty: 3,
                },
                BatchDeduction {
                    batch_id: BatchId(1),
                    qty: 2,
                },
            ])
        );
    }

    #[test]
    fn same_expiry_tiebreaks_by_received_at_then_id() {
        let today = date(2026, 11, 24);
        let same_exp = Some(date(2027, 1, 1));

        let batches = vec![
            batch(3, 10, 2, same_exp, ts(9)),
            batch(2, 10, 2, same_exp, ts(8)),
            batch(1, 10, 2, same_exp, ts(8)),
        ];

        assert_eq!(
            allocate_fefo(ProductId(10), &batches, 5, today),
            Ok(vec![
                BatchDeduction {
                    batch_id: BatchId(1),
                    qty: 2,
                },
                BatchDeduction {
                    batch_id: BatchId(2),
                    qty: 2,
                },
                BatchDeduction {
                    batch_id: BatchId(3),
                    qty: 1,
                },
            ])
        );
    }

    #[test]
    fn ignores_other_products_and_empty_batches() {
        let today = date(2026, 11, 24);
        let batches = vec![
            batch(1, 99, 10, Some(date(2026, 12, 1)), ts(8)),
            batch(2, 10, 0, Some(date(2026, 12, 1)), ts(8)),
            batch(3, 10, 4, Some(date(2027, 1, 1)), ts(9)),
        ];

        assert_eq!(
            allocate_fefo(ProductId(10), &batches, 4, today),
            Ok(vec![BatchDeduction {
                batch_id: BatchId(3),
                qty: 4,
            }])
        );
    }

    #[test]
    fn insufficient_stock_reports_usable_available_excluding_expired() {
        let today = date(2026, 11, 24);
        let batches = vec![
            batch(1, 10, 10, Some(date(2026, 11, 23)), ts(8)),
            batch(2, 10, 2, Some(date(2026, 12, 1)), ts(9)),
            batch(3, 10, 1, None, ts(10)),
        ];

        assert_eq!(
            allocate_fefo(ProductId(10), &batches, 5, today),
            Err(StockError::InsufficientStock {
                product_id: ProductId(10),
                requested: 5,
                available: 3,
            })
        );
    }
}
