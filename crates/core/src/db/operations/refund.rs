use std::collections::HashMap;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use thiserror::Error;

use crate::db::DbError;
use crate::db::operations::sale::read::load_sale;
use crate::logic;
use crate::logic::refund::RefundError;
use crate::model::{
    GoodsBatchRecord, NewRefund, Refund, RefundId, RefundLine, SaleId,
};

#[derive(Debug, Error)]
pub enum RefundOpError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Refund(#[from] RefundError),
    #[error("sale {} not found", .0.0)]
    SaleNotFound(SaleId),
}

impl From<rusqlite::Error> for RefundOpError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(DbError::Sqlite(err))
    }
}

pub fn create_refund(
    conn: &mut Connection,
    draft: NewRefund,
    now: DateTime<Utc>,
) -> Result<Refund, RefundOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale_id = draft.sale_id;
    let sale = load_sale(&tx, sale_id)?.ok_or(RefundOpError::SaleNotFound(sale_id))?;
    let prior_refunds = load_refunds_for_sale(&tx, sale_id)?;
    let sold_batches = load_sold_batches(&tx, sale_id)?;
    let restored_batches = load_restored_batches(&tx, sale_id)?;

    let planned = logic::refund::plan_refund(
        &sale,
        &prior_refunds,
        &sold_batches,
        &restored_batches,
        draft,
        now,
    )?;

    tx.execute(
        "INSERT INTO refund (sale_id, created_at, reason) VALUES (?1, ?2, ?3)",
        params![planned.sale_id, planned.created_at, &planned.reason],
    )?;
    let refund_id = RefundId(tx.last_insert_rowid());

    {
        let mut line_stmt = tx.prepare(
            "INSERT INTO refund_line (refund_id, product_id, qty, unit_price_cents)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for line in &planned.lines {
            line_stmt.execute(params![
                refund_id,
                line.product_id,
                line.qty,
                line.unit_price
            ])?;
        }
    }

    {
        let mut batch_stmt = tx.prepare(
            "INSERT INTO refund_line_batch (refund_id, product_id, batch_id, qty)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        let mut restock_stmt = tx.prepare(
            "UPDATE stock_batch SET qty_on_hand = qty_on_hand + ?1 WHERE id = ?2",
        )?;
        for rec in &planned.batch_restorations {
            batch_stmt.execute(params![refund_id, rec.product_id, rec.batch_id, rec.qty])?;
            restock_stmt.execute(params![rec.qty, rec.batch_id])?;
        }
    }

    tx.commit()?;

    Ok(Refund {
        id: refund_id,
        sale_id: planned.sale_id,
        created_at: planned.created_at,
        reason: planned.reason,
        lines: planned.lines,
    })
}

pub fn list_refunds_for_sale(conn: &Connection, sale_id: SaleId) -> Result<Vec<Refund>, DbError> {
    if conn.is_autocommit() {
        let tx = conn.unchecked_transaction()?;
        let refunds = load_refunds_for_sale(&tx, sale_id)?;
        tx.commit()?;
        Ok(refunds)
    } else {
        load_refunds_for_sale(conn, sale_id)
    }
}

fn load_refunds_for_sale(conn: &Connection, sale_id: SaleId) -> Result<Vec<Refund>, DbError> {
    let mut header_stmt = conn.prepare(
        "SELECT id, sale_id, created_at, reason
         FROM refund
         WHERE sale_id = ?1
         ORDER BY created_at ASC, id ASC",
    )?;
    let headers = header_stmt
        .query_map(params![sale_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<(RefundId, SaleId, DateTime<Utc>, String)>, _>>()?;

    if headers.is_empty() {
        return Ok(Vec::new());
    }

    let mut line_stmt = conn.prepare(
        "SELECT rl.refund_id, rl.product_id, rl.qty, rl.unit_price_cents
         FROM refund r
         JOIN refund_line rl ON rl.refund_id = r.id
         WHERE r.sale_id = ?1
         ORDER BY rl.id ASC",
    )?;
    let mut lines_by_refund: HashMap<RefundId, Vec<RefundLine>> = HashMap::new();
    let line_rows = line_stmt.query_map(params![sale_id], |row| {
        Ok((
            row.get::<_, RefundId>(0)?,
            RefundLine {
                product_id: row.get(1)?,
                qty: row.get(2)?,
                unit_price: row.get(3)?,
            },
        ))
    })?;
    for row in line_rows {
        let (refund_id, line) = row?;
        lines_by_refund.entry(refund_id).or_default().push(line);
    }

    Ok(headers
        .into_iter()
        .map(|(id, sale_id, created_at, reason)| Refund {
            id,
            sale_id,
            created_at,
            reason,
            lines: lines_by_refund.remove(&id).unwrap_or_default(),
        })
        .collect())
}

fn load_sold_batches(
    tx: &Transaction<'_>,
    sale_id: SaleId,
) -> Result<Vec<GoodsBatchRecord>, rusqlite::Error> {
    let mut stmt = tx.prepare(
        "SELECT glb.product_id, glb.batch_id, glb.qty
         FROM goods_line_batch glb
         JOIN stock_batch b ON b.id = glb.batch_id
         WHERE glb.sale_id = ?1
         ORDER BY b.expiry_date IS NULL ASC, b.expiry_date ASC, b.received_at ASC, b.id ASC",
    )?;
    stmt.query_map(params![sale_id], |row| {
        Ok(GoodsBatchRecord {
            product_id: row.get(0)?,
            batch_id: row.get(1)?,
            qty: row.get(2)?,
        })
    })?
    .collect()
}

fn load_restored_batches(
    tx: &Transaction<'_>,
    sale_id: SaleId,
) -> Result<Vec<GoodsBatchRecord>, rusqlite::Error> {
    let mut stmt = tx.prepare(
        "SELECT rlb.product_id, rlb.batch_id, rlb.qty
         FROM refund r
         JOIN refund_line_batch rlb ON rlb.refund_id = r.id
         WHERE r.sale_id = ?1
         ORDER BY r.id ASC, rlb.batch_id ASC",
    )?;
    stmt.query_map(params![sale_id], |row| {
        Ok(GoodsBatchRecord {
            product_id: row.get(0)?,
            batch_id: row.get(1)?,
            qty: row.get(2)?,
        })
    })?
    .collect()
}
