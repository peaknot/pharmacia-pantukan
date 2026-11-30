use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::db::operations::load_batches_for_product;
use crate::db::operations::sale::SaleOpError;
use crate::db::operations::sale::read::load_sale;
use crate::db::{DbError, sql_types};
use crate::logic;
use crate::logic::sale::SaleError;
use crate::model::{
    ELoadLineId, GoodsLine, LoadBrand, LoadKind, LoadOutcome, MarkupRate, NewELoadLine, PriceCents,
    ProductId, ProductStatus, PromoId, Sale, SaleId, SaleStatus,
};

pub fn create_sale(conn: &mut Connection, now: DateTime<Utc>) -> Result<Sale, DbError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (status, closed_at) = sql_types::sale_status_to_sql(&SaleStatus::New);

    tx.execute(
        "INSERT INTO sale (created_at, status, closed_at) VALUES (?1, ?2, ?3)",
        params![now, status, closed_at],
    )?;

    let id = SaleId(tx.last_insert_rowid());
    tx.commit()?;

    Ok(Sale {
        id,
        created_at: now,
        status: SaleStatus::New,
        goods: Vec::new(),
        loads: Vec::new(),
    })
}

pub fn add_goods(
    conn: &mut Connection,
    sale_id: SaleId,
    product_id: ProductId,
    qty: u32,
    today: NaiveDate,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;

    let (markup, price_override, status): (MarkupRate, Option<PriceCents>, ProductStatus) = tx
        .query_row(
            "SELECT markup_bp, price_override_cents, status FROM product WHERE id = ?1",
            params![product_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .ok_or(SaleOpError::ProductNotFound(product_id))?;

    if status != ProductStatus::Active {
        return Err(SaleOpError::ProductInactive(product_id));
    }

    let batches = load_batches_for_product(&tx, product_id)?;
    let unit_cost = logic::stock::derive_unit_cost(&batches, product_id, today)
        .ok_or(SaleOpError::ProductUnpriced(product_id))?;
    let unit_price =
        logic::pricing::resolve_selling_price(Some(unit_cost), markup, price_override)
            .ok_or(SaleError::TotalOverflow)?;

    let prev_status = sale.status;
    let updated = logic::sale::add_goods(
        sale,
        GoodsLine {
            product_id,
            qty,
            unit_price,
        },
    )?;

    let merged_qty = updated
        .goods
        .iter()
        .find(|line| line.product_id == product_id)
        .expect("added goods line must exist")
        .qty;

    tx.execute(
        "INSERT INTO goods_line (sale_id, product_id, qty, unit_cost_cents, unit_price_cents)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (sale_id, product_id) DO UPDATE SET qty = ?3",
        params![sale_id, product_id, merged_qty, unit_cost, unit_price],
    )?;

    if updated.status != prev_status {
        update_sale_status(&tx, sale_id, &updated.status)?;
    }

    tx.commit()?;
    Ok(updated)
}

pub fn set_goods_qty(
    conn: &mut Connection,
    sale_id: SaleId,
    product_id: ProductId,
    qty: u32,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;
    let updated = logic::sale::set_goods_qty(sale, product_id, qty)?;

    let status: ProductStatus = tx.query_row(
        "SELECT status FROM product WHERE id = ?1",
        params![product_id],
        |row| row.get(0),
    )?;
    if status != ProductStatus::Active {
        return Err(SaleOpError::ProductInactive(product_id));
    }

    tx.execute(
        "UPDATE goods_line SET qty = ?1 WHERE sale_id = ?2 AND product_id = ?3",
        params![qty, sale_id, product_id],
    )?;

    tx.commit()?;
    Ok(updated)
}

pub fn remove_goods(
    conn: &mut Connection,
    sale_id: SaleId,
    product_id: ProductId,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;
    let updated = logic::sale::remove_goods(sale, product_id)?;

    tx.execute(
        "DELETE FROM goods_line WHERE sale_id = ?1 AND product_id = ?2",
        params![sale_id, product_id],
    )?;

    tx.commit()?;
    Ok(updated)
}

pub fn add_load(
    conn: &mut Connection,
    sale_id: SaleId,
    line: NewELoadLine,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;
    let (promo_id, load_amount, price) = resolve_eload_pricing(&tx, &line)?;

    let prev_status = sale.status;
    let updated = logic::sale::add_load(sale, line, price)?;
    let added = updated.loads.last().expect("added load line must exist");

    let (status_str, resolved_at, reference) = sql_types::load_status_to_sql(&added.status);
    tx.execute(
        "INSERT INTO eload_line (sale_id, line_no, brand, promo_id, recipient, load_amount_cents, price_cents, status, reference, resolved_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            sale_id,
            added.id,
            added.brand,
            promo_id,
            &added.recipient,
            load_amount,
            added.price,
            status_str,
            reference,
            resolved_at,
        ],
    )?;

    if updated.status != prev_status {
        update_sale_status(&tx, sale_id, &updated.status)?;
    }

    tx.commit()?;
    Ok(updated)
}

pub fn remove_load(
    conn: &mut Connection,
    sale_id: SaleId,
    line_id: ELoadLineId,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;
    let updated = logic::sale::remove_load(sale, line_id)?;

    tx.execute(
        "DELETE FROM eload_line WHERE sale_id = ?1 AND line_no = ?2",
        params![sale_id, line_id],
    )?;

    tx.commit()?;
    Ok(updated)
}

pub fn resolve_load(
    conn: &mut Connection,
    sale_id: SaleId,
    line_id: ELoadLineId,
    outcome: LoadOutcome,
    now: DateTime<Utc>,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;
    let updated = logic::sale::resolve_load(sale, line_id, outcome, now)?;

    let resolved = updated
        .loads
        .iter()
        .find(|line| line.id == line_id)
        .expect("resolved load line must exist");
    let (status_str, resolved_at, reference) = sql_types::load_status_to_sql(&resolved.status);

    tx.execute(
        "UPDATE eload_line SET status = ?1, resolved_at = ?2, reference = ?3 WHERE sale_id = ?4 AND line_no = ?5",
        params![status_str, resolved_at, reference, sale_id, line_id],
    )?;

    tx.commit()?;
    Ok(updated)
}

pub fn pause_sale(conn: &mut Connection, sale_id: SaleId) -> Result<Sale, SaleOpError> {
    transition_sale(conn, sale_id, logic::sale::pause)
}

pub fn resume_sale(conn: &mut Connection, sale_id: SaleId) -> Result<Sale, SaleOpError> {
    transition_sale(conn, sale_id, logic::sale::resume)
}

pub fn cancel_sale(
    conn: &mut Connection,
    sale_id: SaleId,
    now: DateTime<Utc>,
) -> Result<Sale, SaleOpError> {
    transition_sale(conn, sale_id, |sale| logic::sale::cancel(sale, now))
}

fn transition_sale(
    conn: &mut Connection,
    sale_id: SaleId,
    transition: impl FnOnce(Sale) -> Result<Sale, SaleError>,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;

    let updated = transition(sale)?;
    update_sale_status(&tx, sale_id, &updated.status)?;

    tx.commit()?;

    Ok(updated)
}

pub(super) fn update_sale_status(
    tx: &Transaction<'_>,
    sale_id: SaleId,
    status: &SaleStatus,
) -> Result<(), rusqlite::Error> {
    let (status_str, closed_at) = sql_types::sale_status_to_sql(status);

    tx.execute(
        "UPDATE sale SET status = ?1, closed_at = ?2 WHERE id = ?3",
        params![status_str, closed_at, sale_id],
    )?;

    Ok(())
}

fn resolve_eload_pricing(
    tx: &Transaction<'_>,
    line: &NewELoadLine,
) -> Result<(Option<PromoId>, PriceCents, PriceCents), SaleOpError> {
    match line.kind {
        LoadKind::Regular { amount } => {
            if amount == PriceCents::ZERO {
                return Err(SaleOpError::InvalidLoadAmount);
            }

            let network = logic::eload::network_of(line.brand);
            let rate: MarkupRate = tx.query_row(
                "SELECT rate_bp FROM eload_markup WHERE network = ?1",
                params![network],
                |row| row.get(0),
            )?;

            let price = logic::eload::checked_regular_load_price(rate, amount)
                .ok_or(SaleError::TotalOverflow)?;

            Ok((None, amount, price))
        }

        LoadKind::Promo(promo_id) => {
            let (brand, load_amount, price, status): (
                LoadBrand,
                PriceCents,
                PriceCents,
                ProductStatus,
            ) = tx
                .query_row(
                    "SELECT brand, load_amount_cents, price_cents, status FROM eload_promo WHERE id = ?1",
                    params![promo_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?
                .ok_or(SaleOpError::PromoNotFound(promo_id))?;

            if status != ProductStatus::Active {
                return Err(SaleOpError::PromoInactive(promo_id));
            }

            if brand != line.brand {
                return Err(SaleOpError::PromoBrandMismatch(promo_id));
            }

            Ok((Some(promo_id), load_amount, price))
        }
    }
}
