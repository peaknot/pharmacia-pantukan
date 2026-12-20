use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, ToSql, TransactionBehavior, params};
use thiserror::Error;

use crate::db::{DbError, sql_types};
use crate::money::{MarkupRate, PriceCents, checked_selling_price};
use crate::product::ProductId;
use crate::stock::{self, BatchId, NewStockBatch, StockBatch, StockError};

pub(super) const STOCK_BATCH_SELECT: &str = "\
SELECT id, product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at, qty_discarded, discarded_at
FROM stock_batch";

#[derive(Debug, Error)]
pub enum StockOpError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Stock(#[from] StockError),
    #[error("product {0} not found")]
    ProductNotFound(ProductId),
    #[error("stock batch {0} not found")]
    BatchNotFound(BatchId),
    #[error("computed selling price overflows maximum price")]
    PriceOverflow,
}

impl From<rusqlite::Error> for StockOpError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(DbError::Sqlite(err))
    }
}

pub fn receive_stock_batch(
    conn: &mut Connection,
    new_batch: NewStockBatch,
) -> Result<StockBatch, StockOpError> {
    let (valid, unit_cost) = stock::validate_new_batch(new_batch)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let pricing: Option<(MarkupRate, Option<PriceCents>)> = tx
        .query_row(
            "SELECT markup_bp, price_override_cents FROM product WHERE id = ?1",
            params![valid.product_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;

    let (markup, price_override) =
        pricing.ok_or(StockOpError::ProductNotFound(valid.product_id))?;

    if price_override.is_none() && checked_selling_price(unit_cost, markup).is_none() {
        return Err(StockOpError::PriceOverflow);
    }

    let qty_on_hand = valid.qty_received;
    tx.execute(
        "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            valid.product_id,
            valid.qty_received,
            qty_on_hand,
            valid.total_cost,
            unit_cost,
            valid.expiry,
            valid.received_at,
        ],
    )?;

    let id = BatchId::new(tx.last_insert_rowid());
    tx.commit()?;

    let expiry_str = format_expiry(valid.expiry);
    tracing::info!(
        batch_id = id.get(),
        product_id = valid.product_id.get(),
        qty_received = valid.qty_received,
        total_cost_cents = valid.total_cost.cents(),
        unit_cost_cents = unit_cost.cents(),
        expiry = expiry_str.as_str(),
        "stock batch received",
    );

    Ok(StockBatch {
        id,
        product_id: valid.product_id,
        qty_received: valid.qty_received,
        qty_on_hand,
        total_cost: valid.total_cost,
        unit_cost,
        expiry: valid.expiry,
        received_at: valid.received_at,
        discarded: None,
    })
}

pub fn list_product_batches(
    conn: &Connection,
    product_id: ProductId,
) -> Result<Vec<StockBatch>, DbError> {
    let sql = format!("{STOCK_BATCH_SELECT} WHERE product_id = ?1");
    let mut stmt = conn.prepare(&sql)?;

    let mut batches = stmt
        .query_map(params![product_id], map_stock_batch_row)?
        .collect::<Result<Vec<_>, _>>()?;

    // if qty_on_hand == 0 is true, then it will be sorted last
    batches.sort_by_key(|b| (b.qty_on_hand == 0, stock::fefo_key(b)));
    Ok(batches)
}

pub fn discard_expired_batch(
    conn: &mut Connection,
    batch_id: BatchId,
    now: DateTime<Utc>,
    today: NaiveDate,
) -> Result<StockBatch, StockOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let sql = format!("{STOCK_BATCH_SELECT} WHERE id = ?1");
    let batch = tx
        .query_row(&sql, params![batch_id], map_stock_batch_row)
        .optional()?
        .ok_or(StockOpError::BatchNotFound(batch_id))?;

    let discarded_batch = stock::discard_expired_batch(batch, now, today)?;
    let discard_info = discarded_batch
        .discarded
        .expect("discard_expired_batch always sets discarded");

    tx.execute(
        "UPDATE stock_batch
         SET qty_on_hand = 0,
             qty_discarded = ?1,
             discarded_at = ?2
         WHERE id = ?3",
        params![discard_info.qty, discard_info.discarded_at, batch_id],
    )?;

    tx.commit()?;

    let expiry_str = format_expiry(discarded_batch.expiry);
    tracing::info!(
        batch_id = discarded_batch.id.get(),
        product_id = discarded_batch.product_id.get(),
        qty_discarded = discard_info.qty,
        expiry = expiry_str.as_str(),
        "expired batch discarded",
    );

    Ok(discarded_batch)
}

fn format_expiry(expiry: Option<NaiveDate>) -> String {
    expiry.map_or_else(|| "none".to_owned(), |d| d.to_string())
}

pub(super) fn load_batches_for_product(
    conn: &Connection,
    product_id: ProductId,
) -> Result<Vec<StockBatch>, rusqlite::Error> {
    let sql = format!("{STOCK_BATCH_SELECT} WHERE product_id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    stmt.query_map(params![product_id], map_stock_batch_row)?
        .collect()
}

const BATCH_QUERY_CHUNK_SIZE: usize = 500;

pub(super) fn load_batches_for_products(
    conn: &Connection,
    product_ids: &[ProductId],
) -> Result<HashMap<ProductId, Vec<StockBatch>>, DbError> {
    if product_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut grouped: HashMap<ProductId, Vec<StockBatch>> = HashMap::new();
    for chunk in product_ids.chunks(BATCH_QUERY_CHUNK_SIZE) {
        let placeholders: Vec<String> = (1..=chunk.len()).map(|i| format!("?{i}")).collect();
        let sql = format!(
            "{STOCK_BATCH_SELECT} WHERE product_id IN ({})",
            placeholders.join(", ")
        );
        let mut stmt = conn.prepare(&sql)?;
        let id_params: Vec<&dyn ToSql> = chunk.iter().map(|id| id as &dyn ToSql).collect();
        let rows = stmt.query_map(id_params.as_slice(), map_stock_batch_row)?;

        for batch in rows {
            let batch = batch?;
            grouped.entry(batch.product_id).or_default().push(batch);
        }
    }
    Ok(grouped)
}

pub(super) fn map_stock_batch_row(row: &Row<'_>) -> rusqlite::Result<StockBatch> {
    let discarded = sql_types::batch_discard_from_sql(row.get(8)?, row.get(9)?).map_err(|err| {
        let ty = row.get_ref(8).map_or(Type::Null, |v| v.data_type());
        rusqlite::Error::FromSqlConversionFailure(8, ty, Box::new(err))
    })?;

    Ok(StockBatch {
        id: row.get(0)?,
        product_id: row.get(1)?,
        qty_received: row.get(2)?,
        qty_on_hand: row.get(3)?,
        total_cost: row.get(4)?,
        unit_cost: row.get(5)?,
        expiry: row.get(6)?,
        received_at: row.get(7)?,
        discarded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_in_memory;
    use crate::product::{Category, ProductStatus};

    #[test]
    fn load_batches_for_products_chunks_across_boundaries() {
        assert_eq!(BATCH_QUERY_CHUNK_SIZE, 500);
        let conn = open_in_memory().unwrap();
        let now = Utc::now();
        let expiry = NaiveDate::from_ymd_opt(2027, 6, 1).unwrap();

        let mut ids = Vec::with_capacity(1_100);
        for i in 1..=1_100usize {
            conn.execute(
                "INSERT INTO product (name, category, brand_name, strength, size, markup_bp, price_override_cents, status)
                 VALUES (?1, ?2, NULL, NULL, NULL, 5000, NULL, ?3)",
                params![
                    format!("Item {i:04}"),
                    Category::Misc.kind(),
                    ProductStatus::Active
                ],
            )
            .unwrap();
            let pid = ProductId::new(conn.last_insert_rowid());
            ids.push(pid);

            if matches!(i, 1 | 500 | 501 | 1_000 | 1_001 | 1_050 | 1_100) {
                let qty_on_hand = if i == 1_050 { 0 } else { 5 };
                conn.execute(
                    "INSERT INTO stock_batch (product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at)
                     VALUES (?1, 10, ?2, 10000, 1000, ?3, ?4)",
                    params![pid, qty_on_hand, expiry, now],
                )
                .unwrap();
            }
        }

        assert!(load_batches_for_products(&conn, &[]).unwrap().is_empty());

        let at_500 = load_batches_for_products(&conn, &ids[..500]).unwrap();
        assert_eq!(at_500.len(), 2);
        assert!(at_500.contains_key(&ids[0]));
        assert!(at_500.contains_key(&ids[499]));

        let at_501 = load_batches_for_products(&conn, &ids[..501]).unwrap();
        assert_eq!(at_501.len(), 3);
        assert!(at_501.contains_key(&ids[500]));

        let all = load_batches_for_products(&conn, &ids).unwrap();
        assert_eq!(all.len(), 7);
        assert_eq!(all[&ids[1_049]][0].qty_on_hand, 0);
        assert_eq!(all[&ids[1_049]][0].unit_cost, PriceCents::from_cents(1_000));
    }
}
