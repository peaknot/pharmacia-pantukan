use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

use crate::db::operations::{STOCK_BATCH_SELECT, map_stock_batch_row};
use crate::db::operations::sale::SaleOpError;
use crate::db::operations::sale::read::load_sale;
use crate::db::operations::sale::write::update_sale_status;
use crate::logic;
use crate::model::{GoodsBatchRecord, ProductId, ProductStatus, Sale, SaleId, StockBatch};

pub fn complete_sale(
    conn: &mut Connection,
    sale_id: SaleId,
    now: DateTime<Utc>,
    today: NaiveDate,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;
    let completed = logic::sale::complete(sale, now)?;

    let mut deductions: Vec<GoodsBatchRecord> = Vec::new();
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

        deductions.extend(
            logic::stock::allocate_fefo(line.product_id, &batches, line.qty, today)?
                .into_iter()
                .map(|d| GoodsBatchRecord {
                    product_id: line.product_id,
                    batch_id: d.batch_id,
                    qty: d.qty,
                }),
        );
    }

    if !deductions.is_empty() {
        let mut insert_batch_stmt = tx.prepare(
            "INSERT INTO goods_line_batch (sale_id, product_id, batch_id, qty)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        let mut update_stmt =
            tx.prepare("UPDATE stock_batch SET qty_on_hand = qty_on_hand - ?1 WHERE id = ?2")?;
        for d in deductions {
            insert_batch_stmt.execute(params![sale_id, d.product_id, d.batch_id, d.qty])?;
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
    let sql = format!("{STOCK_BATCH_SELECT} WHERE product_id = ?1 AND qty_on_hand > 0");
    let mut stmt = tx.prepare(&sql)?;

    stmt.query_map(params![product_id], map_stock_batch_row)?
        .collect()
}
