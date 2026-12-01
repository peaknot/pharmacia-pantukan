use std::cmp::Reverse;

use chrono::NaiveDate;
use rusqlite::{Connection, ToSql};

use crate::db::DbError;
use crate::db::operations::{
    BASE_SELECT, PRODUCT_SELECT, build_product_with_stock, build_sellable_product,
    like_contains_patterns, load_batches_for_products, map_product_base_row, map_product_columns,
    order_by_clause, push_param,
};
use crate::model::{
    CategoryKind, ExpiryFilter, ProductFilter, ProductId, ProductSortBy, ProductStatus,
    ProductWithStock, SellableProduct, SortDir,
};

pub fn list_products(
    conn: &Connection,
    filter: &ProductFilter,
    today: NaiveDate,
) -> Result<Vec<ProductWithStock>, DbError> {
    if conn.is_autocommit() {
        let tx = conn.unchecked_transaction()?;
        let items = load_products(&tx, filter, today)?;
        tx.commit()?;
        Ok(items)
    } else {
        load_products(conn, filter, today)
    }
}

pub fn list_sellable_products(
    conn: &Connection,
    query: Option<&str>,
    category: Option<CategoryKind>,
    today: NaiveDate,
) -> Result<Vec<SellableProduct>, DbError> {
    if conn.is_autocommit() {
        let tx = conn.unchecked_transaction()?;
        let items = load_sellable_products(&tx, query, category, today)?;
        tx.commit()?;
        Ok(items)
    } else {
        load_sellable_products(conn, query, category, today)
    }
}

fn load_sellable_products(
    conn: &Connection,
    query: Option<&str>,
    category: Option<CategoryKind>,
    today: NaiveDate,
) -> Result<Vec<SellableProduct>, DbError> {
    let mut sql = String::from(PRODUCT_SELECT);
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn ToSql>> = Vec::new();

    let status_idx = push_param(&mut params, ProductStatus::Active);
    clauses.push(format!("p.status = ?{status_idx}"));

    if let Some(cat) = category {
        let i = push_param(&mut params, cat);
        clauses.push(format!("p.category = ?{i}"));
    }

    push_search_clauses(&mut params, &mut clauses, query);

    sql.push_str(" WHERE ");
    sql.push_str(&clauses.join(" AND "));
    sql.push_str(" ORDER BY ");
    sql.push_str(order_by_clause(ProductSortBy::Name, SortDir::Asc));

    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn ToSql> = params.iter().map(Box::as_ref).collect();
    let products = stmt
        .query_map(param_refs.as_slice(), map_product_columns)?
        .collect::<Result<Vec<_>, _>>()?;

    let ids: Vec<ProductId> = products.iter().map(|p| p.id).collect();
    let batches_by_product = load_batches_for_products(conn, &ids)?;

    let sellable = products
        .into_iter()
        .map(|product| {
            let batches = batches_by_product
                .get(&product.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            build_sellable_product(product, batches, today)
        })
        .collect();

    Ok(sellable)
}

fn load_products(
    conn: &Connection,
    filter: &ProductFilter,
    today: NaiveDate,
) -> Result<Vec<ProductWithStock>, DbError> {
    let mut sql = String::from(BASE_SELECT);
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn ToSql>> = Vec::new();

    push_search_clauses(&mut params, &mut clauses, filter.query.as_deref());
    resolve_filters(&mut params, &mut clauses, filter);
    resolve_expiry_filter(&mut params, &mut clauses, filter);
    resolve_query_statement(&mut sql, &clauses, filter);

    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn ToSql> = params.iter().map(Box::as_ref).collect();
    let base_rows = stmt
        .query_map(param_refs.as_slice(), map_product_base_row)?
        .collect::<Result<Vec<_>, _>>()?;

    let ids: Vec<ProductId> = base_rows
        .iter()
        .map(|base_row| base_row.product.id)
        .collect();

    let batches_by_product = load_batches_for_products(conn, &ids)?;

    let mut products: Vec<ProductWithStock> = base_rows
        .into_iter()
        .map(|base| {
            let batches = batches_by_product
                .get(&base.product.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            build_product_with_stock(base, batches, today)
        })
        .filter(|item| matches_post_filters(item, filter))
        .collect();

    match (filter.sort_by, filter.sort_dir) {
        (ProductSortBy::Price, SortDir::Asc) => {
            products.sort_by_key(|item| (item.price.is_none(), item.price));
        }
        (ProductSortBy::Price, SortDir::Desc) => {
            products.sort_by_key(|item| (item.price.is_none(), Reverse(item.price)));
        }
        (ProductSortBy::NextExpiry, SortDir::Asc) => {
            products.sort_by_key(|item| (item.next_expiry.is_none(), item.next_expiry));
        }
        (ProductSortBy::NextExpiry, SortDir::Desc) => {
            products.sort_by_key(|item| (item.next_expiry.is_none(), Reverse(item.next_expiry)));
        }
        _ => {}
    }

    Ok(products)
}

fn matches_post_filters(item: &ProductWithStock, filter: &ProductFilter) -> bool {
    if !matches_price_bounds(item, filter) {
        return false;
    }
    if let Some(ExpiryFilter::Between { from, to }) = filter.expiry {
        return item.next_expiry.is_some_and(|d| d >= from && d <= to);
    }
    true
}

fn matches_price_bounds(item: &ProductWithStock, filter: &ProductFilter) -> bool {
    if let Some(min_price) = filter.min_price
        && item.price.is_none_or(|p| p < min_price)
    {
        return false;
    }
    if let Some(max_price) = filter.max_price
        && item.price.is_none_or(|p| p > max_price)
    {
        return false;
    }
    true
}

fn push_search_clauses(
    params: &mut Vec<Box<dyn ToSql>>,
    clauses: &mut Vec<String>,
    query: Option<&str>,
) {
    if let Some(raw) = query {
        for pattern in like_contains_patterns(raw) {
            let i = push_param(params, pattern);
            clauses.push(format!(
                r"(p.name LIKE ?{i} ESCAPE '\' OR p.brand_name LIKE ?{i} ESCAPE '\' OR p.strength LIKE ?{i} ESCAPE '\' OR p.size LIKE ?{i} ESCAPE '\')"
            ));
        }
    }
}

fn resolve_filters(
    params: &mut Vec<Box<dyn ToSql>>,
    clauses: &mut Vec<String>,
    filter: &ProductFilter,
) {
    if let Some(category) = filter.category {
        let i = push_param(params, category);
        clauses.push(format!("p.category = ?{i}"));
    }

    if let Some(status) = filter.status {
        let i = push_param(params, status);
        clauses.push(format!("p.status = ?{i}"));
    }

    if let Some(min_stock) = filter.min_stock {
        let i = push_param(params, min_stock);
        clauses.push(format!("ps.on_hand >= ?{i}"));
    }

    if let Some(max_stock) = filter.max_stock {
        let i = push_param(params, max_stock);
        clauses.push(format!("ps.on_hand <= ?{i}"));
    }
}

fn resolve_expiry_filter(
    params: &mut Vec<Box<dyn ToSql>>,
    clauses: &mut Vec<String>,
    filter: &ProductFilter,
) {
    if let Some(expiry) = filter.expiry {
        match expiry {
            ExpiryFilter::Expired { as_of } => {
                let i = push_param(params, as_of);
                clauses.push(format!("ps.next_expiry < ?{i}"));
            }
            ExpiryFilter::ExpiringBy { cutoff } => {
                let i = push_param(params, cutoff);
                clauses.push(format!("ps.next_expiry <= ?{i}"));
            }
            ExpiryFilter::Between { .. } => {
                // Evaluated in Rust against `ProductWithStock.next_expiry` (`matches_post_filters`)
                // so mixed products (old expired batch + valid batch in range) match their active window.
            }
            ExpiryFilter::NoExpiry => {
                clauses.push("ps.next_expiry IS NULL".to_owned());
            }
        }
    }
}

fn resolve_query_statement(sql: &mut String, clauses: &[String], filter: &ProductFilter) {
    if !clauses.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&clauses.join(" AND "));
    }

    sql.push_str(" ORDER BY ");
    sql.push_str(order_by_clause(filter.sort_by, filter.sort_dir));
}
