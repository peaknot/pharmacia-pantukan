use std::fmt;

use chrono::{DateTime, NaiveDate, Utc};
use thiserror::Error;

use crate::money::{PriceCents, batch_unit_cost};
use crate::product::ProductId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BatchId(i64);

impl BatchId {
    pub const fn new(id: i64) -> Self {
        Self(id)
    }

    pub const fn get(self) -> i64 {
        self.0
    }
}

impl fmt::Display for BatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchDiscard {
    pub qty: u32,
    pub discarded_at: DateTime<Utc>,
}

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
    pub discarded: Option<BatchDiscard>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchAllocation {
    pub product_id: ProductId,
    pub batch_id: BatchId,
    pub qty: u32,
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum StockError {
    #[error("quantity must be greater than zero")]
    InvalidQty,
    #[error(
        "insufficient stock for product {product_id}: requested {requested}, available {available}"
    )]
    InsufficientStock {
        product_id: ProductId,
        requested: u32,
        available: u32,
    },
    #[error("batch {batch_id} is not expired")]
    BatchNotExpired { batch_id: BatchId },
    #[error("batch {batch_id} has no remaining stock to discard")]
    BatchEmpty { batch_id: BatchId },
}

pub fn validate_new_batch(batch: NewStockBatch) -> Result<(NewStockBatch, PriceCents), StockError> {
    let unit_cost =
        batch_unit_cost(batch.total_cost, batch.qty_received).ok_or(StockError::InvalidQty)?;
    Ok((batch, unit_cost))
}

pub fn next_fefo_batch_id(
    batches: &[StockBatch],
    product_id: ProductId,
    today: NaiveDate,
) -> Option<BatchId> {
    batches
        .iter()
        .filter(|b| is_eligible(b, product_id, today))
        .min_by_key(|b| fefo_key(b))
        .map(|b| b.id)
}

pub fn sellable_qty(batches: &[StockBatch], product_id: ProductId, today: NaiveDate) -> u32 {
    let sum: u64 = batches
        .iter()
        .filter(|b| is_eligible(b, product_id, today))
        .map(|b| u64::from(b.qty_on_hand))
        .sum();
    // NOTE: why u32 max
    u32::try_from(sum).unwrap_or(u32::MAX)
}

pub fn expired_qty(batches: &[StockBatch], product_id: ProductId, today: NaiveDate) -> u32 {
    let sum: u64 = batches
        .iter()
        .filter(|b| {
            b.product_id == product_id && b.qty_on_hand > 0 && b.expiry.is_some_and(|d| d < today)
        })
        .map(|b| u64::from(b.qty_on_hand))
        .sum();
    u32::try_from(sum).unwrap_or(u32::MAX)
}

pub fn next_sellable_expiry(
    batches: &[StockBatch],
    product_id: ProductId,
    today: NaiveDate,
) -> Option<NaiveDate> {
    batches
        .iter()
        .filter(|b| is_eligible(b, product_id, today))
        .filter_map(|b| b.expiry)
        .min()
}

pub fn effective_next_expiry(
    batches: &[StockBatch],
    product_id: ProductId,
    today: NaiveDate,
) -> Option<NaiveDate> {
    let has_eligible = batches.iter().any(|b| is_eligible(b, product_id, today));

    if has_eligible {
        next_sellable_expiry(batches, product_id, today)
    } else {
        batches
            .iter()
            .filter(|b| b.product_id == product_id && b.qty_on_hand > 0)
            .filter_map(|b| b.expiry)
            .min()
    }
}

pub fn discard_expired_batch(
    batch: StockBatch,
    now: DateTime<Utc>,
    today: NaiveDate,
) -> Result<StockBatch, StockError> {
    if batch.qty_on_hand == 0 {
        return Err(StockError::BatchEmpty { batch_id: batch.id });
    }

    if batch.expiry.is_none_or(|d| d >= today) {
        return Err(StockError::BatchNotExpired { batch_id: batch.id });
    }

    let prev_discarded = batch.discarded.map_or(0, |d| d.qty);
    Ok(StockBatch {
        qty_on_hand: 0,
        discarded: Some(BatchDiscard {
            qty: prev_discarded + batch.qty_on_hand,
            discarded_at: now,
        }),
        ..batch
    })
}

pub fn derive_unit_cost(
    batches: &[StockBatch],
    product_id: ProductId,
    today: NaiveDate,
) -> Option<PriceCents> {
    let active_max = batches
        .iter()
        .filter(|b| is_eligible(b, product_id, today))
        .map(|b| b.unit_cost)
        .max();

    active_max.or_else(|| {
        batches
            .iter()
            .filter(|b| b.product_id == product_id)
            .max_by_key(|b| (b.received_at, b.id))
            .map(|b| b.unit_cost)
    })
}

pub fn allocate_fefo(
    product_id: ProductId,
    batches: &[StockBatch],
    needed: u32,
    today: NaiveDate,
) -> Result<Vec<BatchAllocation>, StockError> {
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

        deductions.push(BatchAllocation {
            product_id,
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
        .filter(|b| is_eligible(b, product_id, today))
        .collect();

    eligible.sort_by_key(|b| fefo_key(b));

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

fn is_eligible(batch: &StockBatch, product_id: ProductId, today: NaiveDate) -> bool {
    batch.product_id == product_id
        && batch.qty_on_hand > 0
        && batch.expiry.is_none_or(|d| d >= today)
}

pub(crate) fn fefo_key(batch: &StockBatch) -> (bool, Option<NaiveDate>, DateTime<Utc>, i64) {
    (
        // Option<T> orders None < Some, and this would prioritize items that has no expiry.
        // However by checking if a batch does not have expiry (is_none = true;), the boolean
        // ordering is false < true, which means batches that has no expiry
        // will be sorted after the batches that has expiry (false)
        batch.expiry.is_none(),
        batch.expiry,
        batch.received_at,
        batch.id.get(),
    )
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};

    use super::*;

    #[test]
    fn validate_new_batch_rejects_zero_and_accepts_positive_qty() {
        let zero = NewStockBatch {
            product_id: ProductId::new(10),
            qty_received: 0,
            total_cost: PriceCents::from_cents(100),
            expiry: Some(date(2026, 12, 1)),
            received_at: ts(8),
        };
        assert_eq!(validate_new_batch(zero), Err(StockError::InvalidQty));

        for expiry in [Some(date(2026, 12, 1)), Some(date(2026, 1, 1)), None] {
            let valid = NewStockBatch {
                product_id: ProductId::new(10),
                qty_received: 5,
                total_cost: PriceCents::from_cents(1250),
                expiry,
                received_at: ts(9),
            };
            assert_eq!(
                validate_new_batch(valid.clone()),
                Ok((valid, PriceCents::from_cents(250)))
            );
        }

        let uneven = NewStockBatch {
            product_id: ProductId::new(10),
            qty_received: 3,
            total_cost: PriceCents::from_cents(1000),
            expiry: None,
            received_at: ts(10),
        };
        assert_eq!(
            validate_new_batch(uneven.clone()),
            Ok((uneven, PriceCents::from_cents(334)))
        );
    }

    #[test]
    fn next_fefo_picks_earliest_non_expired_and_tiebreaks_like_allocate_fefo() {
        let today = date(2026, 11, 24);
        let batches = vec![
            batch(1, 99, 10, Some(date(2026, 11, 25)), ts(8)),
            batch(2, 10, 10, Some(date(2026, 11, 23)), ts(8)),
            batch(3, 10, 0, Some(today), ts(8)),
            batch(4, 10, 5, Some(date(2026, 12, 1)), ts(10)),
            batch(5, 10, 3, Some(today), ts(9)),
            batch(6, 10, 2, Some(today), ts(8)),
            batch(7, 10, 2, Some(today), ts(8)),
        ];

        let expected = allocate_fefo(ProductId::new(10), &batches, 1, today).unwrap()[0].batch_id;
        assert_eq!(expected, BatchId::new(6));
        assert_eq!(
            next_fefo_batch_id(&batches, ProductId::new(10), today),
            Some(expected)
        );
    }

    #[test]
    fn next_fefo_uses_undated_after_dated_and_returns_none_when_unavailable() {
        let today = date(2026, 11, 24);

        let undated_only = vec![batch(1, 10, 4, None, ts(9)), batch(2, 10, 2, None, ts(8))];
        assert_eq!(
            next_fefo_batch_id(&undated_only, ProductId::new(10), today),
            Some(BatchId::new(2))
        );

        let dated_and_undated = vec![
            batch(2, 10, 2, None, ts(8)),
            batch(3, 10, 1, Some(date(2027, 1, 1)), ts(10)),
        ];
        assert_eq!(
            next_fefo_batch_id(&dated_and_undated, ProductId::new(10), today),
            Some(BatchId::new(3))
        );

        assert_eq!(next_fefo_batch_id(&[], ProductId::new(10), today), None);

        let unavailable = vec![
            batch(1, 10, 0, Some(date(2027, 1, 1)), ts(8)),
            batch(2, 10, 5, Some(date(2026, 11, 23)), ts(9)),
            batch(3, 99, 5, Some(date(2027, 1, 1)), ts(9)),
        ];
        assert_eq!(
            next_fefo_batch_id(&unavailable, ProductId::new(10), today),
            None
        );
    }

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
        let qty_received = qty_on_hand.max(1);
        let unit_cost = PriceCents::from_cents(100);
        StockBatch {
            id: BatchId::new(id),
            product_id: ProductId::new(product_id),
            qty_received,
            qty_on_hand,
            total_cost: unit_cost * qty_received,
            unit_cost,
            expiry,
            received_at,
            discarded: None,
        }
    }

    #[test]
    fn rejects_zero_needed() {
        let b = vec![batch(1, 10, 5, Some(date(2026, 12, 1)), ts(8))];
        assert_eq!(
            allocate_fefo(ProductId::new(10), &b, 0, date(2026, 11, 24)),
            Err(StockError::InvalidQty)
        );
    }

    #[test]
    fn single_batch_exact_and_partial() {
        let b = vec![batch(1, 10, 5, Some(date(2026, 12, 1)), ts(8))];

        assert_eq!(
            allocate_fefo(ProductId::new(10), &b, 3, date(2026, 11, 24)),
            Ok(vec![BatchAllocation {
                product_id: ProductId::new(10),
                batch_id: BatchId::new(1),
                qty: 3,
            }])
        );
        assert_eq!(
            allocate_fefo(ProductId::new(10), &b, 5, date(2026, 11, 24)),
            Ok(vec![BatchAllocation {
                product_id: ProductId::new(10),
                batch_id: BatchId::new(1),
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
            allocate_fefo(ProductId::new(10), &batches, 6, date(2026, 11, 24)),
            Ok(vec![
                BatchAllocation {
                    product_id: ProductId::new(10),
                    batch_id: BatchId::new(2),
                    qty: 3,
                },
                BatchAllocation {
                    product_id: ProductId::new(10),
                    batch_id: BatchId::new(3),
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
            allocate_fefo(ProductId::new(10), &batches, 4, today),
            Ok(vec![
                BatchAllocation {
                    product_id: ProductId::new(10),
                    batch_id: BatchId::new(2),
                    qty: 2,
                },
                BatchAllocation {
                    product_id: ProductId::new(10),
                    batch_id: BatchId::new(3),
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
            allocate_fefo(ProductId::new(10), &batches, 5, today),
            Ok(vec![
                BatchAllocation {
                    product_id: ProductId::new(10),
                    batch_id: BatchId::new(2),
                    qty: 3,
                },
                BatchAllocation {
                    product_id: ProductId::new(10),
                    batch_id: BatchId::new(1),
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
            allocate_fefo(ProductId::new(10), &batches, 5, today),
            Ok(vec![
                BatchAllocation {
                    product_id: ProductId::new(10),
                    batch_id: BatchId::new(1),
                    qty: 2,
                },
                BatchAllocation {
                    product_id: ProductId::new(10),
                    batch_id: BatchId::new(2),
                    qty: 2,
                },
                BatchAllocation {
                    product_id: ProductId::new(10),
                    batch_id: BatchId::new(3),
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
            allocate_fefo(ProductId::new(10), &batches, 4, today),
            Ok(vec![BatchAllocation {
                product_id: ProductId::new(10),
                batch_id: BatchId::new(3),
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
            allocate_fefo(ProductId::new(10), &batches, 5, today),
            Err(StockError::InsufficientStock {
                product_id: ProductId::new(10),
                requested: 5,
                available: 3,
            })
        );
    }

    fn batch_with_cost(
        id: i64,
        product_id: i64,
        qty_on_hand: u32,
        unit_cost_cents: u32,
        expiry: Option<NaiveDate>,
        received_at: DateTime<Utc>,
    ) -> StockBatch {
        let base = batch(id, product_id, qty_on_hand, expiry, received_at);
        let unit_cost = PriceCents::from_cents(unit_cost_cents);
        StockBatch {
            total_cost: unit_cost * base.qty_received,
            unit_cost,
            ..base
        }
    }

    #[test]
    fn derive_unit_cost_picks_highest_eligible_falls_back_to_latest_and_ignores_other_products() {
        let today = date(2026, 11, 24);
        let pid = ProductId::new(10);

        // Empty slice and other-product-only slice -> None.
        assert_eq!(derive_unit_cost(&[], pid, today), None);
        let other_only = vec![batch_with_cost(
            1,
            99,
            10,
            500,
            Some(date(2027, 1, 1)),
            ts(8),
        )];
        assert_eq!(derive_unit_cost(&other_only, pid, today), None);

        // Multiple eligible batches (dated, undated, expiring today) -> highest eligible wins.
        let eligible_mix = vec![
            batch_with_cost(1, 10, 5, 350, Some(date(2026, 12, 1)), ts(8)),
            batch_with_cost(2, 10, 4, 400, Some(date(2027, 3, 1)), ts(9)),
            batch_with_cost(3, 10, 6, 380, None, ts(10)),
            batch_with_cost(4, 10, 2, 390, Some(today), ts(11)),
        ];
        assert_eq!(
            derive_unit_cost(&eligible_mix, pid, today),
            Some(PriceCents::from_cents(400))
        );

        // Batch expiring today counts as eligible when it is the highest remaining.
        let expiring_today_highest = vec![
            batch_with_cost(1, 10, 5, 350, Some(date(2026, 12, 1)), ts(8)),
            batch_with_cost(4, 10, 2, 390, Some(today), ts(11)),
        ];
        assert_eq!(
            derive_unit_cost(&expiring_today_highest, pid, today),
            Some(PriceCents::from_cents(390))
        );

        // Higher-cost expired or depleted batches are ignored while an eligible batch exists.
        let with_expired_and_depleted = vec![
            batch_with_cost(1, 10, 5, 350, Some(date(2026, 12, 1)), ts(8)),
            batch_with_cost(2, 10, 5, 700, Some(date(2026, 11, 23)), ts(9)),
            batch_with_cost(3, 10, 0, 800, Some(date(2027, 6, 1)), ts(10)),
            batch_with_cost(4, 99, 10, 999, Some(date(2027, 6, 1)), ts(11)),
        ];
        assert_eq!(
            derive_unit_cost(&with_expired_and_depleted, pid, today),
            Some(PriceCents::from_cents(350))
        );

        // All batches expired or depleted -> falls back to latest (received_at, id).
        let fallback_by_time = vec![
            batch_with_cost(1, 10, 0, 800, Some(date(2027, 6, 1)), ts(8)),
            batch_with_cost(2, 10, 5, 700, Some(date(2026, 11, 23)), ts(10)),
            batch_with_cost(3, 99, 5, 999, Some(date(2027, 6, 1)), ts(12)),
        ];
        assert_eq!(
            derive_unit_cost(&fallback_by_time, pid, today),
            Some(PriceCents::from_cents(700))
        );

        let fallback_tiebreak_by_id = vec![
            batch_with_cost(5, 10, 0, 600, None, ts(9)),
            batch_with_cost(2, 10, 0, 800, None, ts(9)),
        ];
        assert_eq!(
            derive_unit_cost(&fallback_tiebreak_by_id, pid, today),
            Some(PriceCents::from_cents(600))
        );
    }

    #[test]
    fn sellable_expired_and_next_sellable_expiry_partition_batches_correctly() {
        let today = date(2026, 11, 24);
        let pid = ProductId::new(10);

        assert_eq!(sellable_qty(&[], pid, today), 0);
        assert_eq!(expired_qty(&[], pid, today), 0);
        assert_eq!(next_sellable_expiry(&[], pid, today), None);

        let mixed = vec![
            batch(1, 10, 4, Some(date(2026, 11, 23)), ts(7)), // expired (4)
            batch(2, 10, 0, Some(date(2026, 10, 1)), ts(8)),  // depleted expired (0)
            batch(3, 10, 2, Some(today), ts(9)),              // expiring today -> sellable (2)
            batch(4, 10, 5, Some(date(2027, 1, 15)), ts(10)), // future -> sellable (5)
            batch(5, 10, 3, None, ts(11)),                    // undated -> sellable (3)
            batch(6, 99, 9, Some(date(2026, 11, 20)), ts(12)), // other product
            batch(7, 99, 8, Some(date(2026, 11, 25)), ts(12)), // other product
        ];

        assert_eq!(sellable_qty(&mixed, pid, today), 10);
        assert_eq!(expired_qty(&mixed, pid, today), 4);
        assert_eq!(next_sellable_expiry(&mixed, pid, today), Some(today));

        let undated_only = vec![batch(1, 10, 6, None, ts(8))];
        assert_eq!(sellable_qty(&undated_only, pid, today), 6);
        assert_eq!(expired_qty(&undated_only, pid, today), 0);
        assert_eq!(next_sellable_expiry(&undated_only, pid, today), None);
    }

    #[test]
    fn effective_next_expiry_prefers_valid_stock_and_falls_back_to_expired() {
        let today = date(2026, 11, 24);
        let pid = ProductId::new(10);

        // Out of stock / depleted-only -> None
        assert_eq!(effective_next_expiry(&[], pid, today), None);
        let depleted = vec![batch(1, 10, 0, Some(date(2026, 10, 1)), ts(8))];
        assert_eq!(effective_next_expiry(&depleted, pid, today), None);

        // Expired-only -> earliest expired date, ignoring other products
        let expired_only = vec![
            batch(1, 10, 4, Some(date(2026, 11, 1)), ts(8)),
            batch(2, 10, 2, Some(date(2026, 10, 1)), ts(7)),
            batch(3, 99, 5, Some(date(2026, 9, 1)), ts(6)),
        ];
        assert_eq!(
            effective_next_expiry(&expired_only, pid, today),
            Some(date(2026, 10, 1))
        );

        // Dated valid + expired -> earliest valid date
        let dated_valid_and_expired = vec![
            batch(1, 10, 4, Some(date(2026, 10, 1)), ts(7)),
            batch(2, 10, 20, Some(date(2027, 6, 1)), ts(8)),
            batch(3, 10, 5, None, ts(9)),
        ];
        assert_eq!(
            effective_next_expiry(&dated_valid_and_expired, pid, today),
            Some(date(2027, 6, 1))
        );

        // Undated valid + expired -> None (active sellable stock has no expiry)
        let undated_valid_and_expired = vec![
            batch(1, 10, 4, Some(date(2026, 10, 1)), ts(7)),
            batch(2, 10, 10, None, ts(8)),
        ];
        assert_eq!(
            effective_next_expiry(&undated_valid_and_expired, pid, today),
            None
        );
    }

    #[test]
    fn discard_expired_batch_zeroes_expired_and_rejects_non_expired_or_empty() {
        let today = date(2026, 11, 24);
        let now = ts(12);

        let expired = batch(1, 10, 4, Some(date(2026, 11, 23)), ts(8));
        let discarded = discard_expired_batch(expired, now, today).unwrap();
        assert_eq!(discarded.qty_on_hand, 0);
        assert_eq!(
            discarded.discarded,
            Some(BatchDiscard {
                qty: 4,
                discarded_at: now,
            })
        );

        // Already discarded (qty_on_hand == 0) -> BatchEmpty
        assert_eq!(
            discard_expired_batch(discarded, now, today),
            Err(StockError::BatchEmpty {
                batch_id: BatchId::new(1)
            })
        );

        // Depleted batch -> BatchEmpty
        let depleted = batch(2, 10, 0, Some(date(2026, 10, 1)), ts(8));
        assert_eq!(
            discard_expired_batch(depleted, now, today),
            Err(StockError::BatchEmpty {
                batch_id: BatchId::new(2)
            })
        );

        // Expiring today -> still sellable -> BatchNotExpired
        let expiring_today = batch(3, 10, 5, Some(today), ts(8));
        assert_eq!(
            discard_expired_batch(expiring_today, now, today),
            Err(StockError::BatchNotExpired {
                batch_id: BatchId::new(3)
            })
        );

        // Future dated -> BatchNotExpired
        let future = batch(4, 10, 5, Some(date(2027, 1, 1)), ts(8));
        assert_eq!(
            discard_expired_batch(future, now, today),
            Err(StockError::BatchNotExpired {
                batch_id: BatchId::new(4)
            })
        );

        // Undated -> BatchNotExpired
        let undated = batch(5, 10, 5, None, ts(8));
        assert_eq!(
            discard_expired_batch(undated, now, today),
            Err(StockError::BatchNotExpired {
                batch_id: BatchId::new(5)
            })
        );
    }
}
