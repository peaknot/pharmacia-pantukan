use chrono::{DateTime, Utc};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, ToSql, params};

use crate::SortDir;
use crate::db::query::{like_contains_patterns, push_param};
use crate::db::{DbError, sql_types};
use crate::eload::PromoId;
use crate::money::PriceCents;
use crate::sale::{
    ELoadLine, ELoadLineId, GoodsLine, Sale, SaleFilter, SaleId, SaleStatus, SaleSummary,
};

const SUMMARY_BASE_SELECT: &str = "\
SELECT s.id,
       s.created_at,
       s.status,
       s.closed_at,
       st.goods_cents,
       st.total_cents,
       st.refunded_cents,
       (SELECT COUNT(*) FROM goods_line gl WHERE gl.sale_id = s.id) AS goods_lines,
       (SELECT COUNT(*) FROM eload_line el WHERE el.sale_id = s.id) AS load_lines,
       (SELECT COUNT(*) FROM eload_line el WHERE el.sale_id = s.id AND el.status = 'pending') AS pending_loads
FROM sale s
JOIN sale_total st ON st.sale_id = s.id";

pub fn get_sale(conn: &Connection, id: SaleId) -> Result<Option<Sale>, DbError> {
    if conn.is_autocommit() {
        let tx = conn.unchecked_transaction()?;
        let sale = load_sale(&tx, id)?;
        tx.commit()?;
        Ok(sale)
    } else {
        load_sale(conn, id)
    }
}

pub(in crate::db) fn load_sale(conn: &Connection, id: SaleId) -> Result<Option<Sale>, DbError> {
    let header = conn
        .query_row(
            "SELECT id, created_at, status, closed_at FROM sale WHERE id = ?1",
            params![id],
            map_sale_header,
        )
        .optional()?;

    let Some((sale_id, created_at, status)) = header else {
        return Ok(None);
    };

    let mut goods_stmt = conn.prepare(
        "SELECT product_id, qty, unit_price_cents
         FROM goods_line
         WHERE sale_id = ?1
         ORDER BY id ASC",
    )?;

    let goods = goods_stmt
        .query_map(params![sale_id], |row| {
            Ok(GoodsLine {
                product_id: row.get(0)?,
                qty: row.get(1)?,
                unit_price: row.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut loads_stmt = conn.prepare(
        "SELECT line_no, brand, promo_id, recipient, load_amount_cents, price_cents, status, reference, resolved_at
         FROM eload_line
         WHERE sale_id = ?1
         ORDER BY line_no ASC",
    )?;

    let loads = loads_stmt
        .query_map(params![sale_id], map_eload_line)?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Some(Sale {
        id: sale_id,
        created_at,
        status,
        goods,
        loads,
    }))
}

pub fn list_sales(conn: &Connection, filter: &SaleFilter) -> Result<Vec<SaleSummary>, DbError> {
    if filter.statuses.as_deref() == Some(&[]) {
        return Ok(Vec::new());
    }

    let mut sql = String::from(SUMMARY_BASE_SELECT);
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn ToSql>> = Vec::new();

    if let Some(statuses) = filter.statuses.as_deref() {
        let placeholders: Vec<String> = statuses
            .iter()
            .map(|&status| format!("?{}", push_param(&mut params, status)))
            .collect();

        clauses.push(format!("s.status IN ({})", placeholders.join(", ")));
    }

    if let Some(from) = filter.created_from {
        let i = push_param(&mut params, from);
        clauses.push(format!("s.created_at >= ?{i}"));
    }

    if let Some(to) = filter.created_to {
        let i = push_param(&mut params, to);
        clauses.push(format!("s.created_at <= ?{i}"));
    }

    if let Some(raw) = filter.query.as_deref()
        && !push_sale_query_clause(&mut params, &mut clauses, raw)
    {
        return Ok(Vec::new());
    }

    if !clauses.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&clauses.join(" AND "));
    }

    let order_by = match filter.sort_dir {
        SortDir::Asc => "s.created_at ASC, s.id ASC",
        SortDir::Desc => "s.created_at DESC, s.id DESC",
    };
    sql.push_str(" ORDER BY ");
    sql.push_str(order_by);

    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn ToSql> = params.iter().map(Box::as_ref).collect();
    let rows = stmt.query_map(param_refs.as_slice(), map_sale_summary)?;

    let summaries = rows.collect::<Result<Vec<_>, _>>()?;
    Ok(summaries)
}

fn map_sale_header(row: &Row<'_>) -> rusqlite::Result<(SaleId, DateTime<Utc>, SaleStatus)> {
    let id: SaleId = row.get(0)?;
    let created_at: DateTime<Utc> = row.get(1)?;
    let raw_status: String = row.get(2)?;
    let closed_at: Option<DateTime<Utc>> = row.get(3)?;

    let status = sql_types::sale_status_from_sql(&raw_status, closed_at).map_err(|err| {
        let ty = row.get_ref(2).map_or(Type::Null, |v| v.data_type());
        rusqlite::Error::FromSqlConversionFailure(2, ty, format!("sale {id}: {err}").into())
    })?;

    Ok((id, created_at, status))
}

fn map_eload_line(row: &Row<'_>) -> rusqlite::Result<ELoadLine> {
    let id: ELoadLineId = row.get(0)?;
    let promo_id: Option<PromoId> = row.get(2)?;
    let load_amount: PriceCents = row.get(4)?;

    let kind = sql_types::load_kind_from_sql(promo_id, load_amount).map_err(|err| {
        let ty = row.get_ref(4).map_or(Type::Null, |v| v.data_type());
        rusqlite::Error::FromSqlConversionFailure(4, ty, format!("eload_line {}: {err}", id).into())
    })?;

    let raw_status: String = row.get(6)?;
    let reference: Option<String> = row.get(7)?;
    let resolved_at: Option<DateTime<Utc>> = row.get(8)?;

    let status =
        sql_types::load_status_from_sql(&raw_status, resolved_at, reference).map_err(|err| {
            let ty = row.get_ref(6).map_or(Type::Null, |v| v.data_type());
            rusqlite::Error::FromSqlConversionFailure(
                6,
                ty,
                format!("eload_line {}: {err}", id).into(),
            )
        })?;

    Ok(ELoadLine {
        id,
        brand: row.get(1)?,
        kind,
        recipient: row.get(3)?,
        price: row.get(5)?,
        status,
    })
}

fn push_sale_query_clause(
    params: &mut Vec<Box<dyn ToSql>>,
    clauses: &mut Vec<String>,
    raw: &str,
) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }

    if let Some(id_str) = trimmed.strip_prefix('#') {
        if let Some(id) = parse_positive_sale_id(id_str) {
            let i = push_param(params, id);
            clauses.push(format!("s.id = ?{i}"));
            return true;
        }
        return false;
    }

    if let Some(id) = parse_positive_sale_id(trimmed) {
        let id_idx = push_param(params, id);
        let pattern = like_contains_patterns(trimmed)
            .into_iter()
            .next()
            .expect("non-empty digits yield one pattern");
        let pat_idx = push_param(params, pattern);
        clauses.push(format!(
            "(s.id = ?{id_idx} OR EXISTS (SELECT 1 FROM goods_line gl JOIN product p ON p.id = gl.product_id WHERE gl.sale_id = s.id AND {}))",
            product_like_clause(pat_idx)
        ));
        return true;
    }

    let token_checks: Vec<String> = like_contains_patterns(trimmed)
        .into_iter()
        .map(|pattern| {
            let idx = push_param(params, pattern);
            product_like_clause(idx)
        })
        .collect();

    clauses.push(format!(
        "EXISTS (SELECT 1 FROM goods_line gl JOIN product p ON p.id = gl.product_id WHERE gl.sale_id = s.id AND {})",
        token_checks.join(" AND ")
    ));
    true
}

fn parse_positive_sale_id(raw: &str) -> Option<SaleId> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<i64>()
        .ok()
        .filter(|&id| id > 0)
        .map(SaleId::new)
}

fn product_like_clause(param_idx: usize) -> String {
    format!(
        r"(p.name LIKE ?{param_idx} ESCAPE '\' OR p.brand_name LIKE ?{param_idx} ESCAPE '\' OR p.strength LIKE ?{param_idx} ESCAPE '\' OR p.size LIKE ?{param_idx} ESCAPE '\')"
    )
}

fn map_sale_summary(row: &Row<'_>) -> rusqlite::Result<SaleSummary> {
    let (id, created_at, status) = map_sale_header(row)?;

    Ok(SaleSummary {
        id,
        created_at,
        status,
        goods_total: row.get(4)?,
        total: row.get(5)?,
        refunded: row.get(6)?,
        goods_lines: row.get(7)?,
        load_lines: row.get(8)?,
        pending_loads: row.get(9)?,
    })
}
