use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use thiserror::Error;

use crate::db::operations::{STOCK_BATCH_SELECT, map_stock_batch_row};
use crate::db::{DbError, sql_types};
use crate::logic;
use crate::logic::product::ProductError;
use crate::logic::stock::StockError;
use crate::model::{
    BatchId, MarkupRate, NewProduct, NewStockBatch, PriceCents, Product, ProductId, StockBatch,
};

pub use super::get::get_product;
pub use super::list::{list_products, list_sellable_products};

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
    #[error("stock batch {} not found", .0.0)]
    BatchNotFound(BatchId),
    #[error("computed selling price overflows maximum price")]
    PriceOverflow,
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
        "INSERT INTO product (name, category, brand_name, strength, size, markup_bp, price_override_cents, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            &valid.name,
            kind,
            brand_name,
            strength,
            valid.size.as_deref(),
            valid.markup,
            valid.price_override,
            valid.status,
        ],
    )?;

    let id = ProductId(tx.last_insert_rowid());
    tx.commit()?;

    Ok(Product {
        id,
        name: valid.name,
        size: valid.size,
        markup: valid.markup,
        price_override: valid.price_override,
        category: valid.category,
        status: valid.status,
    })
}

pub fn update_product(conn: &mut Connection, product: Product) -> Result<Product, ProductOpError> {
    let valid = logic::product::validate_product(product)?;
    let (kind, brand_name, strength) = sql_types::category_to_sql(&valid.category);

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    if valid.price_override.is_none() {
        let max_cost: Option<PriceCents> = tx.query_row(
            "SELECT MAX(unit_cost_cents) FROM stock_batch WHERE product_id = ?1",
            params![valid.id],
            |row| row.get(0),
        )?;
        if let Some(cost) = max_cost
            && logic::pricing::checked_selling_price(cost, valid.markup).is_none()
        {
            return Err(ProductOpError::PriceOverflow);
        }
    }

    let changed = tx.execute(
        "UPDATE product
         SET name = ?1,
             category = ?2,
             brand_name = ?3,
             strength = ?4,
             size = ?5,
             markup_bp = ?6,
             price_override_cents = ?7,
             status = ?8
         WHERE id = ?9",
        params![
            &valid.name,
            kind,
            brand_name,
            strength,
            valid.size.as_deref(),
            valid.markup,
            valid.price_override,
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

    let pricing: Option<(MarkupRate, Option<PriceCents>)> = tx
        .query_row(
            "SELECT markup_bp, price_override_cents FROM product WHERE id = ?1",
            params![valid.product_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;

    let (markup, price_override) =
        pricing.ok_or(ProductOpError::ProductNotFound(valid.product_id))?;

    if price_override.is_none()
        && logic::pricing::checked_selling_price(unit_cost, markup).is_none()
    {
        return Err(ProductOpError::PriceOverflow);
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
    batches.sort_by_key(|b| (b.qty_on_hand == 0, logic::stock::fefo_key(b)));
    Ok(batches)
}

pub fn discard_expired_batch(
    conn: &mut Connection,
    batch_id: BatchId,
    now: DateTime<Utc>,
    today: NaiveDate,
) -> Result<StockBatch, ProductOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let sql = format!("{STOCK_BATCH_SELECT} WHERE id = ?1");
    let batch = tx
        .query_row(&sql, params![batch_id], map_stock_batch_row)
        .optional()?
        .ok_or(ProductOpError::BatchNotFound(batch_id))?;

    let discarded_batch = logic::stock::discard_expired_batch(batch, now, today)?;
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
    Ok(discarded_batch)
}
