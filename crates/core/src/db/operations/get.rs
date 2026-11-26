use rusqlite::{Connection, OptionalExtension, params};

use crate::db::DbError;
use crate::db::operations::{BASE_SELECT, map_product_row};
use crate::model::{ProductId, ProductWithStock};

pub fn get_product(conn: &Connection, id: ProductId) -> Result<Option<ProductWithStock>, DbError> {
    let sql = format!("{BASE_SELECT} WHERE p.id = ?1");
    let product = conn
        .query_row(&sql, params![id], map_product_row)
        .optional()?;
    Ok(product)
}
