use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::SaleOpError;
use super::read::load_sale;
use crate::db::stock::load_batches_for_product;
use crate::db::{DbError, sql_types};
use crate::eload::{self, LoadBrand, PromoId, PromoStatus};
use crate::money::{MarkupRate, PriceCents, resolve_selling_price};
use crate::product::{ProductId, ProductStatus};
use crate::sale::{
    self, ELoadLineId, GoodsLine, LoadKind, LoadOutcome, NewELoadLine, Sale, SaleError, SaleId,
    SaleStatus,
};
use crate::stock;

pub fn create_sale(conn: &mut Connection, now: DateTime<Utc>) -> Result<Sale, DbError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (status, closed_at) = sql_types::sale_status_to_sql(&SaleStatus::New);

    tx.execute(
        "INSERT INTO sale (created_at, status, closed_at) VALUES (?1, ?2, ?3)",
        params![now, status, closed_at],
    )?;

    let id = SaleId::new(tx.last_insert_rowid());
    tx.commit()?;

    tracing::info!(sale_id = id.get(), "sale created");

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

    // TODO: make this into a local data type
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
    let unit_cost = stock::derive_unit_cost(&batches, product_id, today)
        .ok_or(SaleOpError::ProductUnpriced(product_id))?;
    let unit_price = resolve_selling_price(Some(unit_cost), markup, price_override)
        .ok_or(SaleError::TotalOverflow)?;

    let prev_status = sale.status;
    let updated = sale::add_goods(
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
    let updated = sale::set_goods_qty(sale, product_id, qty)?;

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
    let updated = sale::remove_goods(sale, product_id)?;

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
    let updated = sale::add_load(sale, line, price)?;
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

    let added = updated.loads.last().expect("added load line must exist");
    let kind_label = match added.kind {
        LoadKind::Regular { .. } => "regular",
        LoadKind::Promo(_) => "promo",
    };
    let masked_recipient = added.recipient.masked();
    tracing::info!(
        sale_id = sale_id.get(),
        line_id = added.id.get(),
        brand = ?added.brand,
        kind = kind_label,
        price_cents = added.price.cents(),
        recipient = masked_recipient.as_str(),
        "eload line added",
    );

    Ok(updated)
}

pub fn remove_load(
    conn: &mut Connection,
    sale_id: SaleId,
    line_id: ELoadLineId,
) -> Result<Sale, SaleOpError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sale = load_sale(&tx, sale_id)?.ok_or(SaleOpError::SaleNotFound(sale_id))?;
    let updated = sale::remove_load(sale, line_id)?;

    tx.execute(
        "DELETE FROM eload_line WHERE sale_id = ?1 AND line_no = ?2",
        params![sale_id, line_id],
    )?;

    tx.commit()?;

    tracing::info!(
        sale_id = sale_id.get(),
        line_id = line_id.get(),
        "eload line removed",
    );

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
    let updated = sale::resolve_load(sale, line_id, outcome, now)?;

    let resolved = updated
        .loads
        .iter()
        .find(|line| line.id == line_id)
        .expect("resolved load line must exist");
    let (status_str, resolved_at, reference) = sql_types::load_status_to_sql(&resolved.status);
    let has_reference = reference.is_some();

    tx.execute(
        "UPDATE eload_line SET status = ?1, resolved_at = ?2, reference = ?3 WHERE sale_id = ?4 AND line_no = ?5",
        params![status_str, resolved_at, reference, sale_id, line_id],
    )?;

    tx.commit()?;

    tracing::info!(
        sale_id = sale_id.get(),
        line_id = line_id.get(),
        outcome = status_str,
        has_reference,
        "eload line resolved",
    );

    Ok(updated)
}

pub fn pause_sale(conn: &mut Connection, sale_id: SaleId) -> Result<Sale, SaleOpError> {
    let updated = transition_sale(conn, sale_id, sale::pause)?;
    tracing::info!(sale_id = sale_id.get(), "sale paused");
    Ok(updated)
}

pub fn resume_sale(conn: &mut Connection, sale_id: SaleId) -> Result<Sale, SaleOpError> {
    let updated = transition_sale(conn, sale_id, sale::resume)?;
    tracing::info!(sale_id = sale_id.get(), "sale resumed");
    Ok(updated)
}

pub fn cancel_sale(
    conn: &mut Connection,
    sale_id: SaleId,
    now: DateTime<Utc>,
) -> Result<Sale, SaleOpError> {
    let updated = transition_sale(conn, sale_id, |sale| sale::cancel(sale, now))?;
    tracing::info!(sale_id = sale_id.get(), "sale cancelled");
    Ok(updated)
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
    let (promo_id, load_amount) = match line.kind {
        LoadKind::Regular { amount } => {
            if amount == PriceCents::ZERO {
                return Err(SaleOpError::InvalidLoadAmount);
            }

            (None, amount)
        }

        LoadKind::Promo(promo_id) => {
            let (brand, load_amount, status): (LoadBrand, PriceCents, PromoStatus) = tx
                .query_row(
                    "SELECT brand, load_amount_cents, status FROM eload_promo WHERE id = ?1",
                    params![promo_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?
                .ok_or(SaleOpError::PromoNotFound(promo_id))?;

            if status != PromoStatus::Active {
                return Err(SaleOpError::PromoInactive(promo_id));
            }

            if brand != line.brand {
                return Err(SaleOpError::PromoBrandMismatch(promo_id));
            }

            (Some(promo_id), load_amount)
        }
    };

    let network = line.brand.network();
    let rate: MarkupRate = tx.query_row(
        "SELECT rate_bp FROM eload_markup WHERE network = ?1",
        params![network],
        |row| row.get(0),
    )?;

    let price = eload::checked_load_price(rate, load_amount).ok_or(SaleError::TotalOverflow)?;

    Ok((promo_id, load_amount, price))
}
