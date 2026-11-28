use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use thiserror::Error;

use crate::db::operations::map_stock_batch_row;
use crate::db::{DbError, sql_types};
use crate::logic;
use crate::logic::product::ProductError;
use crate::logic::stock::StockError;
use crate::model::{BatchId, NewProduct, NewStockBatch, Product, ProductId, StockBatch};

pub use super::get::get_product;
pub use super::list::list_products;

#[derive(Debug, Error)]
pub enum ProductOpError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Product(#[from] ProductError),
    #[error(transparent)]
    Stock(#[from] StockError),
    #[error("product {} not found", .0.0)]
    ProductNotFound(ProductId),
}

impl From<rusqlite::Error> for ProductOpError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(DbError::Sqlite(err))
    }
}

pub fn create_product(
    conn: &mut Connection,
    new_product: NewProduct,
) -> Result<Product, ProductOpError> {
    let valid = logic::product::validate_new_product(new_product)?;
    let (kind, brand_name, strength) = sql_types::category_to_sql(&valid.category);

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO product (name, category, brand_name, strength, size, cost_cents, price_cents, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            &valid.name,
            kind,
            brand_name,
            strength,
            valid.size.as_deref(),
            valid.cost,
            valid.price,
            valid.status,
        ],
    )?;

    let id = ProductId(tx.last_insert_rowid());
    tx.commit()?;

    Ok(Product {
        id,
        name: valid.name,
        size: valid.size,
        cost: valid.cost,
        price: valid.price,
        category: valid.category,
        status: valid.status,
    })
}

pub fn update_product(conn: &mut Connection, product: Product) -> Result<Product, ProductOpError> {
    let valid = logic::product::validate_product(product)?;
    let (kind, brand_name, strength) = sql_types::category_to_sql(&valid.category);

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE product
         SET name = ?1,
             category = ?2,
             brand_name = ?3,
             strength = ?4,
             size = ?5,
             cost_cents = ?6,
             price_cents = ?7,
             status = ?8
         WHERE id = ?9",
        params![
            &valid.name,
            kind,
            brand_name,
            strength,
            valid.size.as_deref(),
            valid.cost,
            valid.price,
            valid.status,
            valid.id,
        ],
    )?;

    if changed == 0 {
        return Err(ProductOpError::ProductNotFound(valid.id));
    }

    tx.commit()?;
    Ok(valid)
}

pub fn receive_stock_batch(
    conn: &mut Connection,
    new_batch: NewStockBatch,
) -> Result<StockBatch, ProductOpError> {
    let (valid, unit_cost) = logic::stock::validate_new_batch(new_batch)?;

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists = tx
        .query_row(
            "SELECT 1 FROM product WHERE id = ?1",
            params![valid.product_id],
            |_| Ok(()),
        )
        .optional()?;

    if exists.is_none() {
        return Err(ProductOpError::ProductNotFound(valid.product_id));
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

    let id = BatchId(tx.last_insert_rowid());
    tx.commit()?;

    Ok(StockBatch {
        id,
        product_id: valid.product_id,
        qty_received: valid.qty_received,
        qty_on_hand,
        total_cost: valid.total_cost,
        unit_cost,
        expiry: valid.expiry,
        received_at: valid.received_at,
    })
}

pub fn list_product_batches(
    conn: &Connection,
    product_id: ProductId,
) -> Result<Vec<StockBatch>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT id, product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at
         FROM stock_batch
         WHERE product_id = ?1",
    )?;

    let mut batches = stmt
        .query_map(params![product_id], map_stock_batch_row)?
        .collect::<Result<Vec<_>, _>>()?;

    // if qty_on_hand == 0 is true, then it will be sorted last
    batches.sort_by_key(|b| (b.qty_on_hand == 0, logic::stock::fefo_key(b)));
    Ok(batches)
}
