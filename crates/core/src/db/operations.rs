pub mod eload;
pub mod get;
pub mod list;
pub mod product;
pub mod sale;

use std::collections::HashMap;

use chrono::NaiveDate;
use rusqlite::types::Type;
use rusqlite::{Connection, Row, ToSql, params};

use super::DbError;
use super::sql_types;
use crate::logic;
use crate::model::{
    CategoryKind, Product, ProductId, ProductSortBy, ProductWithStock, SellableProduct, SortDir,
    StockBatch,
};

pub(super) const PRODUCT_SELECT: &str = "\
SELECT p.id,
       p.name,
       p.category,
       p.brand_name,
       p.strength,
       p.size,
       p.markup_bp,
       p.price_override_cents,
       p.status
FROM product p";

pub const BASE_SELECT: &str = "\
SELECT p.id,
       p.name,
       p.category,
       p.brand_name,
       p.strength,
       p.size,
       p.markup_bp,
       p.price_override_cents,
       p.status,
       ps.on_hand,
       ps.next_expiry
FROM product p
JOIN product_stock ps ON ps.product_id = p.id";

// Helper functions

pub(super) fn push_param(params: &mut Vec<Box<dyn ToSql>>, value: impl ToSql + 'static) -> usize {
    params.push(Box::new(value));
    params.len()
}

pub(super) fn like_contains_patterns(raw: &str) -> Vec<String> {
    raw.split_whitespace()
        .map(|token| {
            let mut pattern = String::with_capacity(token.len() + 2);
            pattern.push('%');
            for ch in token.chars() {
                if matches!(ch, '\\' | '%' | '_') {
                    pattern.push('\\');
                }
                pattern.push(ch);
            }
            pattern.push('%');
            pattern
        })
        .collect()
}

pub(super) fn order_by_clause(sort_by: ProductSortBy, sort_dir: SortDir) -> &'static str {
    match (sort_by, sort_dir) {
        (ProductSortBy::Name, SortDir::Asc) => {
            "p.name COLLATE NOCASE ASC, p.brand_name COLLATE NOCASE ASC NULLS FIRST, p.id ASC"
        }
        (ProductSortBy::Name, SortDir::Desc) => {
            "p.name COLLATE NOCASE DESC, p.brand_name COLLATE NOCASE DESC NULLS LAST, p.id ASC"
        }
        (ProductSortBy::Price, SortDir::Asc | SortDir::Desc) => {
            "p.name COLLATE NOCASE ASC, p.brand_name COLLATE NOCASE ASC NULLS FIRST, p.id ASC"
        }
        (ProductSortBy::Stock, SortDir::Asc) => {
            "ps.on_hand ASC, p.name COLLATE NOCASE ASC, p.brand_name COLLATE NOCASE ASC NULLS FIRST, p.id ASC"
        }
        (ProductSortBy::Stock, SortDir::Desc) => {
            "ps.on_hand DESC, p.name COLLATE NOCASE ASC, p.brand_name COLLATE NOCASE ASC NULLS FIRST, p.id ASC"
        }
        (ProductSortBy::NextExpiry, SortDir::Asc) => {
            "ps.next_expiry ASC NULLS LAST, p.name COLLATE NOCASE ASC, p.brand_name COLLATE NOCASE ASC NULLS FIRST, p.id ASC"
        }
        (ProductSortBy::NextExpiry, SortDir::Desc) => {
            "ps.next_expiry DESC NULLS LAST, p.name COLLATE NOCASE ASC, p.brand_name COLLATE NOCASE ASC NULLS FIRST, p.id ASC"
        }
    }
}

pub(super) struct ProductBaseRow {
    product: Product,
    on_hand: u32,
    next_expiry: Option<NaiveDate>,
}

pub(super) fn map_product_columns(row: &Row<'_>) -> rusqlite::Result<Product> {
    let id: ProductId = row.get(0)?;
    let category_kind: CategoryKind = row.get(2)?;
    let brand_name: Option<String> = row.get(3)?;
    let strength: Option<String> = row.get(4)?;

    let category =
        sql_types::category_from_sql(category_kind, brand_name, strength).map_err(|err| {
            let ty = row.get_ref(3).map_or(Type::Null, |v| v.data_type());
            rusqlite::Error::FromSqlConversionFailure(
                3,
                ty,
                format!("product {}: {err}", id.0).into(),
            )
        })?;

    Ok(Product {
        id,
        name: row.get(1)?,
        size: row.get(5)?,
        markup: row.get(6)?,
        price_override: row.get(7)?,
        category,
        status: row.get(8)?,
    })
}

pub(super) fn map_product_base_row(row: &Row<'_>) -> rusqlite::Result<ProductBaseRow> {
    let product = map_product_columns(row)?;
    let on_hand: u32 = row.get(9)?;
    let next_expiry: Option<NaiveDate> = row.get(10)?;

    Ok(ProductBaseRow {
        product,
        on_hand,
        next_expiry,
    })
}

pub(super) fn build_product_with_stock(
    base_row: ProductBaseRow,
    batches: &[StockBatch],
    today: NaiveDate,
) -> ProductWithStock {
    let unit_cost = logic::stock::derive_unit_cost(batches, base_row.product.id, today);
    let price = logic::pricing::resolve_selling_price(
        unit_cost,
        base_row.product.markup,
        base_row.product.price_override,
    );

    ProductWithStock {
        product: base_row.product,
        unit_cost,
        price,
        on_hand: base_row.on_hand,
        next_expiry: base_row.next_expiry,
    }
}

pub(super) fn build_sellable_product(
    product: Product,
    batches: &[StockBatch],
    today: NaiveDate,
) -> SellableProduct {
    let id = product.id;
    let unit_cost = logic::stock::derive_unit_cost(batches, id, today);
    let price = logic::pricing::resolve_selling_price(unit_cost, product.markup, product.price_override);
    let sellable_on_hand = logic::stock::sellable_qty(batches, id, today);
    let expired_on_hand = logic::stock::expired_qty(batches, id, today);
    let next_sellable_expiry = logic::stock::next_sellable_expiry(batches, id, today);

    SellableProduct {
        product,
        unit_cost,
        price,
        sellable_on_hand,
        expired_on_hand,
        next_sellable_expiry,
    }
}

pub(super) fn load_batches_for_product(
    conn: &Connection,
    product_id: ProductId,
) -> Result<Vec<StockBatch>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT id, product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at
         FROM stock_batch
         WHERE product_id = ?1",
    )?;
    stmt.query_map(params![product_id], map_stock_batch_row)?
        .collect()
}

pub(super) fn load_batches_for_products(
    conn: &Connection,
    product_ids: &[ProductId],
) -> Result<HashMap<ProductId, Vec<StockBatch>>, DbError> {
    if product_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let placeholders: Vec<String> = (1..=product_ids.len()).map(|i| format!("?{i}")).collect();
    let sql = format!(
        "SELECT id, product_id, qty_received, qty_on_hand, total_cost_cents, unit_cost_cents, expiry_date, received_at
         FROM stock_batch
         WHERE product_id IN ({})",
        placeholders.join(", ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let id_params: Vec<&dyn ToSql> = product_ids.iter().map(|id| id as &dyn ToSql).collect();
    let rows = stmt.query_map(id_params.as_slice(), map_stock_batch_row)?;

    let mut grouped: HashMap<ProductId, Vec<StockBatch>> = HashMap::new();
    for batch in rows {
        let batch = batch?;
        grouped.entry(batch.product_id).or_default().push(batch);
    }
    Ok(grouped)
}

pub(super) fn map_stock_batch_row(row: &Row<'_>) -> rusqlite::Result<StockBatch> {
    Ok(StockBatch {
        id: row.get(0)?,
        product_id: row.get(1)?,
        qty_received: row.get(2)?,
        qty_on_hand: row.get(3)?,
        total_cost: row.get(4)?,
        unit_cost: row.get(5)?,
        expiry: row.get(6)?,
        received_at: row.get(7)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_patterns_split_escape_and_trim() {
        assert_eq!(like_contains_patterns(""), Vec::<String>::new());
        assert_eq!(like_contains_patterns("   \t\n "), Vec::<String>::new());
        assert_eq!(
            like_contains_patterns("  Biogesic   500 "),
            vec!["%Biogesic%".to_owned(), "%500%".to_owned()]
        );
        assert_eq!(
            like_contains_patterns(r"50% off_item\test"),
            vec![r"%50\%%".to_owned(), r"%off\_item\\test%".to_owned()]
        );
    }
}
