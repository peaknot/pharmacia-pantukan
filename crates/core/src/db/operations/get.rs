use chrono::NaiveDate;
use rusqlite::{Connection, OptionalExtension, params};

use crate::db::DbError;
use crate::db::operations::{
    BASE_SELECT, build_product_with_stock, load_batches_for_product, map_product_base_row,
};
use crate::model::{ProductId, ProductWithStock};

pub fn get_product(
    conn: &Connection,
    id: ProductId,
    today: NaiveDate,
) -> Result<Option<ProductWithStock>, DbError> {
    if conn.is_autocommit() {
        let tx = conn.unchecked_transaction()?;
        let item = load_product(&tx, id, today)?;
        tx.commit()?;
        Ok(item)
    } else {
        load_product(conn, id, today)
    }
}

fn load_product(
    conn: &Connection,
    id: ProductId,
    today: NaiveDate,
) -> Result<Option<ProductWithStock>, DbError> {
    let sql = format!("{BASE_SELECT} WHERE p.id = ?1");

    let base = conn
        .query_row(&sql, params![id], map_product_base_row)
        .optional()?;

    let Some(base) = base else {
        return Ok(None);
    };

    let batches = load_batches_for_product(conn, base.product.id)?;
    Ok(Some(build_product_with_stock(base, &batches, today)))
}
