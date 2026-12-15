use rusqlite::{Connection, TransactionBehavior, params};

use super::ProductOpError;
use crate::db::sql_types;
use crate::money::{PriceCents, checked_selling_price};
use crate::product::{self, NewProduct, Product, ProductId};

pub fn create_product(
    conn: &mut Connection,
    new_product: NewProduct,
) -> Result<Product, ProductOpError> {
    let valid = product::validate_new_product(new_product)?;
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

    let id = ProductId::new(tx.last_insert_rowid());
    tx.commit()?;

    tracing::info!(
        product_id = id.get(),
        category = ?kind,
        status = ?valid.status,
        markup_bp = valid.markup.basis_point(),
        has_price_override = valid.price_override.is_some(),
        "product created",
    );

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
    let valid = product::validate_product(product)?;
    let (kind, brand_name, strength) = sql_types::category_to_sql(&valid.category);

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    if valid.price_override.is_none() {
        let max_cost: Option<PriceCents> = tx.query_row(
            "SELECT MAX(unit_cost_cents) FROM stock_batch WHERE product_id = ?1",
            params![valid.id],
            |row| row.get(0),
        )?;
        if let Some(cost) = max_cost
            && checked_selling_price(cost, valid.markup).is_none()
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

    tracing::info!(
        product_id = valid.id.get(),
        category = ?kind,
        status = ?valid.status,
        markup_bp = valid.markup.basis_point(),
        has_price_override = valid.price_override.is_some(),
        "product updated",
    );

    Ok(valid)
}
