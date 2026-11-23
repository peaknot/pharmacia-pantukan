use rusqlite::{Connection, ToSql};

use crate::db::DbError;
use crate::db::operations::{
    BASE_SELECT, like_contains_patterns, map_product_row, order_by_clause, push_param,
};
use crate::model::{ExpiryFilter, ProductFilter, ProductWithStock};

pub fn list_products(
    conn: &Connection,
    filter: &ProductFilter,
) -> Result<Vec<ProductWithStock>, DbError> {
    let mut sql = String::from(BASE_SELECT);
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn ToSql>> = Vec::new();

    if let Some(raw) = filter.query.as_deref() {
        for pattern in like_contains_patterns(raw) {
            let i = push_param(&mut params, pattern);
            clauses.push(format!(
                r"(p.name LIKE ?{i} ESCAPE '\' OR p.brand_name LIKE ?{i} ESCAPE '\' OR p.strength LIKE ?{i} ESCAPE '\' OR p.size LIKE ?{i} ESCAPE '\')"
            ));
        }
    }

    resolve_filters(&mut params, &mut clauses, filter);
    resolve_expiry_filter(&mut params, &mut clauses, filter);
    resolve_query_statement(&mut sql, &clauses, filter);

    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn ToSql> = params.iter().map(Box::as_ref).collect();
    let rows = stmt.query_map(param_refs.as_slice(), map_product_row)?;
    let products = rows.collect::<Result<Vec<_>, _>>()?;
    Ok(products)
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

    if let Some(min_price) = filter.min_price {
        let i = push_param(params, min_price);
        clauses.push(format!("p.price_cents >= ?{i}"));
    }

    if let Some(max_price) = filter.max_price {
        let i = push_param(params, max_price);
        clauses.push(format!("p.price_cents <= ?{i}"));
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
            ExpiryFilter::Between { from, to } => {
                let i = push_param(params, from);
                let j = push_param(params, to);
                clauses.push(format!("ps.next_expiry >= ?{i} AND ps.next_expiry <= ?{j}"));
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
