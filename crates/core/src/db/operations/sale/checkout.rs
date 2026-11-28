use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

use crate::db::operations::map_stock_batch_row;
use crate::db::operations::sale::SaleOpError;
use crate::db::operations::sale::read::load_sale;
use crate::db::operations::sale::write::update_sale_status;
use crate::logic;
use crate::model::{BatchDeduction, ProductId, ProductStatus, Sale, SaleId, StockBatch};

pub fn complete_sale(
    conn: &mut Connection,
    sale_id: SaleId,
    now: DateTime<Utc>,
    today: NaiveDate,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;
    let completed = logic::sale::complete(sale, now)?;

    let mut deductions: Vec<BatchDeduction> = Vec::new();
    for line in &completed.goods {
        let status: ProductStatus = tx.query_row(
            "SELECT status FROM product WHERE id = ?1",
            params![line.product_id],
            |row| row.get(0),
        )?;

        if status != ProductStatus::Active {
            return Err(SaleOpError::ProductInactive(line.product_id));
        }

        let batches = load_in_stock_batches(&tx, line.product_id)?;

        deductions.extend(logic::stock::allocate_fefo(
            line.product_id,
            &batches,
            line.qty,
            today,
        )?);
    }

    if !deductions.is_empty() {
        let mut update_stmt =
            tx.prepare("UPDATE stock_batch SET qty_on_hand = qty_on_hand - ?1 WHERE id = ?2")?;
        for d in deductions {
            update_stmt.execute(params![d.qty, d.batch_id])?;
        }
    }

    update_sale_status(&tx, sale_id, &completed.status)?;
    tx.commit()?;

    Ok(completed)
}

fn load_in_stock_batches(
    tx: &Transaction<'_>,
    product_id: ProductId,
) -> Result<Vec<StockBatch>, rusqlite::Error> {
    let mut stmt = tx.prepare(
        "SELECT id, product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at
         FROM stock_batch
         WHERE product_id = ?1 AND qty_on_hand > 0",
    )?;

    stmt.query_map(params![product_id], map_stock_batch_row)?
        .collect()
}
