use rusqlite::{Connection, OptionalExtension, Row, ToSql, TransactionBehavior, params};
use thiserror::Error;

use crate::db::DbError;
use crate::db::query::{like_contains_patterns, push_param};
use crate::eload::{
    self, ELoadError, LoadBrand, Network, NetworkMarkup, NewPromo, Promo, PromoFilter, PromoId,
};
use crate::money::{MarkupRate, PriceCents};

const PROMO_BASE_SELECT: &str = "\
SELECT id,
       brand,
       code,
       description,
       load_amount_cents,
       status
FROM eload_promo";

#[derive(Debug, Error)]
pub enum ELoadOpError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    ELoad(#[from] ELoadError),
    #[error("promo {0} not found")]
    PromoNotFound(PromoId),
    #[error("promo code '{code}' already exists for {brand:?}")]
    DuplicatePromoCode { brand: LoadBrand, code: String },
    #[error("computed selling price overflows maximum price")]
    PriceOverflow,
}

impl From<rusqlite::Error> for ELoadOpError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(DbError::Sqlite(err))
    }
}

pub fn create_promo(conn: &mut Connection, new_promo: NewPromo) -> Result<Promo, ELoadOpError> {
    let valid = eload::validate_new_promo(new_promo)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let rate = query_network_markup(&tx, valid.brand.network())?;
    if eload::checked_load_price(rate, valid.load_amount).is_none() {
        return Err(ELoadOpError::PriceOverflow);
    }

    tx.execute(
        "INSERT INTO eload_promo (brand, code, description, load_amount_cents, status)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            valid.brand,
            &valid.code,
            valid.description.as_deref(),
            valid.load_amount,
            valid.status,
        ],
    )
    .map_err(|err| map_promo_write_err(err, valid.brand, &valid.code))?;

    let id = PromoId::new(tx.last_insert_rowid());
    tx.commit()?;

    tracing::info!(
        promo_id = id.get(),
        brand = ?valid.brand,
        code = valid.code.as_str(),
        load_amount_cents = valid.load_amount.cents(),
        status = ?valid.status,
        "eload promo created",
    );

    Ok(Promo {
        id,
        brand: valid.brand,
        code: valid.code,
        description: valid.description,
        load_amount: valid.load_amount,
        status: valid.status,
    })
}

pub fn update_promo(conn: &mut Connection, promo: Promo) -> Result<Promo, ELoadOpError> {
    let valid = eload::validate_promo(promo)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let changed = tx
        .execute(
            "UPDATE eload_promo
             SET brand = ?1,
                 code = ?2,
                 description = ?3,
                 load_amount_cents = ?4,
                 status = ?5
             WHERE id = ?6",
            params![
                valid.brand,
                &valid.code,
                valid.description.as_deref(),
                valid.load_amount,
                valid.status,
                valid.id,
            ],
        )
        .map_err(|err| map_promo_write_err(err, valid.brand, &valid.code))?;

    if changed == 0 {
        return Err(ELoadOpError::PromoNotFound(valid.id));
    }

    let rate = query_network_markup(&tx, valid.brand.network())?;
    if eload::checked_load_price(rate, valid.load_amount).is_none() {
        return Err(ELoadOpError::PriceOverflow);
    }

    tx.commit()?;

    tracing::info!(
        promo_id = valid.id.get(),
        brand = ?valid.brand,
        code = valid.code.as_str(),
        load_amount_cents = valid.load_amount.cents(),
        status = ?valid.status,
        "eload promo updated",
    );

    Ok(valid)
}

pub fn get_promo(conn: &Connection, id: PromoId) -> Result<Option<Promo>, DbError> {
    let sql = format!("{PROMO_BASE_SELECT} WHERE id = ?1");
    let promo = conn
        .query_row(&sql, params![id], map_promo_row)
        .optional()?;
    Ok(promo)
}

pub fn list_promos(conn: &Connection, filter: &PromoFilter) -> Result<Vec<Promo>, DbError> {
    let mut sql = String::from(PROMO_BASE_SELECT);
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn ToSql>> = Vec::new();

    if let Some(brand) = filter.brand {
        let i = push_param(&mut params, brand);
        clauses.push(format!("brand = ?{i}"));
    }

    if let Some(status) = filter.status {
        let i = push_param(&mut params, status);
        clauses.push(format!("status = ?{i}"));
    }

    if let Some(raw) = filter.query.as_deref() {
        for pattern in like_contains_patterns(raw) {
            let i = push_param(&mut params, pattern);
            clauses.push(format!(
                r"(code LIKE ?{i} ESCAPE '\' OR description LIKE ?{i} ESCAPE '\')"
            ));
        }
    }

    if !clauses.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&clauses.join(" AND "));
    }

    sql.push_str(" ORDER BY brand ASC, code COLLATE NOCASE ASC, id ASC");

    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn ToSql> = params.iter().map(Box::as_ref).collect();
    let promos = stmt
        .query_map(param_refs.as_slice(), map_promo_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(promos)
}

pub fn get_markup(conn: &Connection, network: Network) -> Result<MarkupRate, DbError> {
    Ok(query_network_markup(conn, network)?)
}

pub fn list_markups(conn: &Connection) -> Result<Vec<NetworkMarkup>, DbError> {
    let mut stmt = conn.prepare("SELECT network, rate_bp FROM eload_markup ORDER BY network ASC")?;
    let markups = stmt
        .query_map([], |row| {
            Ok(NetworkMarkup {
                network: row.get(0)?,
                markup: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(markups)
}

pub fn set_markup(
    conn: &mut Connection,
    network: Network,
    rate: MarkupRate,
) -> Result<MarkupRate, ELoadOpError> {
    let valid = eload::validate_markup(rate)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let [brand_a, brand_b] = network.brands();
    let max_load: Option<PriceCents> = tx.query_row(
        "SELECT MAX(load_amount_cents) FROM eload_promo WHERE brand IN (?1, ?2)",
        params![brand_a, brand_b],
        |row| row.get(0),
    )?;
    if let Some(load_amount) = max_load
        && eload::checked_load_price(valid, load_amount).is_none()
    {
        return Err(ELoadOpError::PriceOverflow);
    }

    tx.execute(
        "INSERT INTO eload_markup (network, rate_bp)
         VALUES (?1, ?2)
         ON CONFLICT (network) DO UPDATE SET rate_bp = excluded.rate_bp",
        params![network, valid],
    )?;

    tx.commit()?;

    tracing::info!(
        network = ?network,
        markup_bp = valid.basis_point(),
        "eload markup updated",
    );

    Ok(valid)
}

fn query_network_markup(conn: &Connection, network: Network) -> rusqlite::Result<MarkupRate> {
    let rate = conn
        .query_row(
            "SELECT rate_bp FROM eload_markup WHERE network = ?1",
            params![network],
            |row| row.get(0),
        )
        .optional()?;
    Ok(rate.unwrap_or(MarkupRate::ZERO))
}

fn map_promo_row(row: &Row<'_>) -> rusqlite::Result<Promo> {
    Ok(Promo {
        id: row.get(0)?,
        brand: row.get(1)?,
        code: row.get(2)?,
        description: row.get(3)?,
        load_amount: row.get(4)?,
        status: row.get(5)?,
    })
}

fn map_promo_write_err(err: rusqlite::Error, brand: LoadBrand, code: &str) -> ELoadOpError {
    if let rusqlite::Error::SqliteFailure(ffi_err, _) = &err
        && ffi_err.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    {
        return ELoadOpError::DuplicatePromoCode {
            brand,
            code: code.to_owned(),
        };
    }
    ELoadOpError::from(err)
}
