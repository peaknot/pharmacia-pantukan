use chrono::{DateTime, Utc};
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};

use crate::eload::{LoadBrand, Network, PhoneNumber, PhoneParseError, PromoId, PromoStatus};
use crate::money::{MarkupRate, PriceCents};
use crate::product::{Category, CategoryKind, Drug, ProductId, ProductStatus};
use crate::refund::RefundId;
use crate::sale::{ELoadLineId, LoadKind, LoadStatus, SaleId, SaleStatus, SaleStatusKind};
use crate::stock::{BatchDiscard, BatchId};

macro_rules! impl_id_to_sql {
    ($ty:ty) => {
        impl ToSql for $ty {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(ToSqlOutput::from(self.get()))
            }
        }

        impl FromSql for $ty {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                i64::column_result(value).map(Self::new)
            }
        }
    };
}

impl_id_to_sql!(ProductId);
impl_id_to_sql!(BatchId);
impl_id_to_sql!(SaleId);
impl_id_to_sql!(PromoId);
impl_id_to_sql!(RefundId);

impl ToSql for ELoadLineId {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.get()))
    }
}

impl FromSql for ELoadLineId {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let line_no = u32::column_result(value)?;
        Self::new(line_no).ok_or(FromSqlError::OutOfRange(0))
    }
}

impl ToSql for PriceCents {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.cents()))
    }
}

impl FromSql for PriceCents {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        u32::column_result(value).map(Self::from_cents)
    }
}

impl ToSql for MarkupRate {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.basis_point()))
    }
}

impl FromSql for MarkupRate {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let basis_points = u32::column_result(value)?;

        Self::from_basis_point(basis_points)
            .ok_or(FromSqlError::OutOfRange(i64::from(basis_points)))
    }
}

impl From<PhoneParseError> for FromSqlError {
    fn from(err: PhoneParseError) -> Self {
        Self::other(err)
    }
}

impl ToSql for PhoneNumber {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.as_str()))
    }
}

impl FromSql for PhoneNumber {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Ok(Self::parse(value.as_str()?)?)
    }
}

impl ToSql for ProductStatus {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let s = match self {
            Self::Active => "active",
            Self::Inactive => "inactive",
        };
        Ok(ToSqlOutput::from(s))
    }
}

impl FromSql for ProductStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "active" => Ok(Self::Active),
            "inactive" => Ok(Self::Inactive),
            other => Err(FromSqlError::Other(
                format!("unknown product status: {other}").into(),
            )),
        }
    }
}

impl ToSql for PromoStatus {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let s = match self {
            Self::Active => "active",
            Self::Inactive => "inactive",
        };
        Ok(ToSqlOutput::from(s))
    }
}

impl FromSql for PromoStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "active" => Ok(Self::Active),
            "inactive" => Ok(Self::Inactive),
            other => Err(FromSqlError::Other(
                format!("unknown promo status: {other}").into(),
            )),
        }
    }
}

impl ToSql for CategoryKind {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let s = match self {
            Self::Medicine => "medicine",
            Self::Cosmetics => "cosmetics",
            Self::Food => "food",
            Self::Beverage => "beverage",
            Self::Misc => "misc",
        };
        Ok(ToSqlOutput::from(s))
    }
}

impl FromSql for CategoryKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "medicine" => Ok(Self::Medicine),
            "cosmetics" => Ok(Self::Cosmetics),
            "food" => Ok(Self::Food),
            "beverage" => Ok(Self::Beverage),
            "misc" => Ok(Self::Misc),
            other => Err(FromSqlError::Other(
                format!("unknown category: {other}").into(),
            )),
        }
    }
}

impl ToSql for LoadBrand {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let s = match self {
            Self::Smart => "smart",
            Self::Tnt => "tnt",
            Self::Globe => "globe",
            Self::Tm => "tm",
        };

        Ok(ToSqlOutput::from(s))
    }
}

impl FromSql for LoadBrand {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "smart" => Ok(Self::Smart),
            "tnt" => Ok(Self::Tnt),
            "globe" => Ok(Self::Globe),
            "tm" => Ok(Self::Tm),
            other => Err(FromSqlError::Other(
                format!("unknown load brand: {other}").into(),
            )),
        }
    }
}

impl ToSql for Network {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let s = match self {
            Self::Smart => "smart",
            Self::Globe => "globe",
        };

        Ok(ToSqlOutput::from(s))
    }
}

impl FromSql for Network {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "smart" => Ok(Self::Smart),
            "globe" => Ok(Self::Globe),
            other => Err(FromSqlError::Other(
                format!("unknown network: {other}").into(),
            )),
        }
    }
}

impl ToSql for SaleStatusKind {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let s = match self {
            Self::New => "new",
            Self::OnGoing => "ongoing",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        };
        Ok(ToSqlOutput::from(s))
    }
}

impl FromSql for SaleStatusKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "new" => Ok(Self::New),
            "ongoing" => Ok(Self::OnGoing),
            "paused" => Ok(Self::Paused),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(FromSqlError::Other(
                format!("unknown sale status: {other}").into(),
            )),
        }
    }
}

pub(super) fn sale_status_to_sql(status: &SaleStatus) -> (&'static str, Option<DateTime<Utc>>) {
    match *status {
        SaleStatus::New => ("new", None),
        SaleStatus::OnGoing => ("ongoing", None),
        SaleStatus::Paused => ("paused", None),
        SaleStatus::Completed { completed_at } => ("completed", Some(completed_at)),
        SaleStatus::Cancelled { cancelled_at } => ("cancelled", Some(cancelled_at)),
    }
}

pub(super) fn sale_status_from_sql(
    status: &str,
    closed_at: Option<DateTime<Utc>>,
) -> Result<SaleStatus, FromSqlError> {
    match (status, closed_at) {
        ("new", None) => Ok(SaleStatus::New),
        ("ongoing", None) => Ok(SaleStatus::OnGoing),
        ("paused", None) => Ok(SaleStatus::Paused),
        ("completed", Some(completed_at)) => Ok(SaleStatus::Completed { completed_at }),
        ("cancelled", Some(cancelled_at)) => Ok(SaleStatus::Cancelled { cancelled_at }),
        _ => Err(FromSqlError::Other(
            format!("invalid sale status ({status}, closed_at={closed_at:?})").into(),
        )),
    }
}

pub(super) fn load_kind_from_sql(
    promo_id: Option<PromoId>,
    load_amount: PriceCents,
) -> Result<LoadKind, FromSqlError> {
    if load_amount == PriceCents::ZERO {
        return Err(FromSqlError::Other(
            "eload line load_amount_cents must be positive".into(),
        ));
    }

    match promo_id {
        None => Ok(LoadKind::Regular {
            amount: load_amount,
        }),
        Some(id) => Ok(LoadKind::Promo(id)),
    }
}

pub(super) fn load_status_to_sql(
    status: &LoadStatus,
) -> (&'static str, Option<DateTime<Utc>>, Option<&str>) {
    match status {
        LoadStatus::Pending => ("pending", None, None),
        LoadStatus::Sent { at, reference } => ("sent", Some(*at), reference.as_deref()),
        LoadStatus::Failed { at } => ("failed", Some(*at), None),
    }
}

pub(super) fn load_status_from_sql(
    status: &str,
    resolved_at: Option<DateTime<Utc>>,
    reference: Option<String>,
) -> Result<LoadStatus, FromSqlError> {
    match (status, resolved_at, reference) {
        ("pending", None, None) => Ok(LoadStatus::Pending),
        ("sent", Some(at), reference) => Ok(LoadStatus::Sent { at, reference }),
        ("failed", Some(at), None) => Ok(LoadStatus::Failed { at }),
        (s, r, rf) => Err(FromSqlError::Other(
            format!("invalid load status ({s}, resolved_at={r:?}, reference={rf:?})").into(),
        )),
    }
}

pub(super) fn category_to_sql(category: &Category) -> (CategoryKind, Option<&str>, Option<&str>) {
    match category {
        Category::Medicine(drug) => (
            CategoryKind::Medicine,
            drug.brand_name.as_deref(),
            Some(drug.strength.as_str()),
        ),
        Category::Cosmetics => (CategoryKind::Cosmetics, None, None),
        Category::Food => (CategoryKind::Food, None, None),
        Category::Beverage => (CategoryKind::Beverage, None, None),
        Category::Misc => (CategoryKind::Misc, None, None),
    }
}

pub(super) fn category_from_sql(
    kind: CategoryKind,
    brand_name: Option<String>,
    strength: Option<String>,
) -> Result<Category, FromSqlError> {
    match (kind, brand_name, strength) {
        (CategoryKind::Medicine, brand_name, Some(strength)) => {
            validate_medicine(brand_name.as_deref(), &strength)?;

            Ok(Category::Medicine(Drug {
                brand_name,
                strength,
            }))
        }

        (CategoryKind::Cosmetics, None, None) => Ok(Category::Cosmetics),
        (CategoryKind::Food, None, None) => Ok(Category::Food),
        (CategoryKind::Beverage, None, None) => Ok(Category::Beverage),
        (CategoryKind::Misc, None, None) => Ok(Category::Misc),
        (kind, brand_name, strength) => Err(FromSqlError::Other(
            format!(
                "invalid category columns (kind={kind:?}, brand_name={brand_name:?}, strength={strength:?})"
            )
            .into(),
        )),
    }
}

fn validate_medicine(brand_name: Option<&str>, strength: &str) -> Result<(), FromSqlError> {
    if brand_name.is_some_and(|s| s.trim().is_empty()) {
        return Err(FromSqlError::Other(
            "medicine brand_name cannot be blank".into(),
        ));
    }

    if strength.trim().is_empty() {
        return Err(FromSqlError::Other(
            "medicine strength cannot be blank".into(),
        ));
    }
    Ok(())
}

pub(super) fn batch_discard_from_sql(
    qty_discarded: u32,
    discarded_at: Option<DateTime<Utc>>,
) -> Result<Option<BatchDiscard>, FromSqlError> {
    match (qty_discarded, discarded_at) {
        (0, None) => Ok(None),
        (qty, Some(discarded_at)) if qty > 0 => Ok(Some(BatchDiscard { qty, discarded_at })),
        (q, d) => Err(FromSqlError::Other(
            format!("invalid stock_batch discard state (qty_discarded={q}, discarded_at={d:?})")
                .into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::db::open_in_memory;

    #[test]
    fn conversions_round_trip() {
        let conn = open_in_memory().unwrap();
        let now = Utc::now();

        // Round-trip single-column types via SQLite SELECT ?1
        let price = PriceCents::try_from("125.50").unwrap();

        let got_price: PriceCents = conn
            .query_row("SELECT ?1", params![price], |r| r.get(0))
            .unwrap();
        assert_eq!(got_price, price);

        let max_price = PriceCents::from_cents(u32::MAX);
        let got_max_price: PriceCents = conn
            .query_row("SELECT ?1", params![max_price], |r| r.get(0))
            .unwrap();
        assert_eq!(got_max_price, max_price);

        for raw_rate in ["2.5", "150"] {
            let rate = MarkupRate::try_from(raw_rate).unwrap();

            let got_rate: MarkupRate = conn
                .query_row("SELECT ?1", params![rate], |r| r.get(0))
                .unwrap();
            assert_eq!(got_rate, rate);
        }

        let phone = PhoneNumber::parse("+639171234567").unwrap();

        let got_phone: PhoneNumber = conn
            .query_row("SELECT ?1", params![&phone], |r| r.get(0))
            .unwrap();
        assert_eq!(got_phone, phone);

        assert_eq!(
            conn.query_row("SELECT ?1", params![ProductId::new(7)], |r| r
                .get::<_, ProductId>(0))
                .unwrap(),
            ProductId::new(7)
        );

        assert_eq!(
            conn.query_row("SELECT ?1", params![BatchId::new(8)], |r| r
                .get::<_, BatchId>(0))
                .unwrap(),
            BatchId::new(8)
        );

        assert_eq!(
            conn.query_row("SELECT ?1", params![SaleId::new(9)], |r| r
                .get::<_, SaleId>(0))
                .unwrap(),
            SaleId::new(9)
        );

        assert_eq!(
            conn.query_row("SELECT ?1", params![PromoId::new(10)], |r| r
                .get::<_, PromoId>(0))
                .unwrap(),
            PromoId::new(10)
        );

        assert_eq!(
            conn.query_row("SELECT ?1", params![RefundId::new(12)], |r| r
                .get::<_, RefundId>(0))
                .unwrap(),
            RefundId::new(12)
        );

        let line_11 = ELoadLineId::new(11).unwrap();
        assert_eq!(
            conn.query_row("SELECT ?1", params![line_11], |r| r
                .get::<_, ELoadLineId>(0))
                .unwrap(),
            line_11
        );
        assert!(
            conn.query_row("SELECT 0", [], |r| r.get::<_, ELoadLineId>(0))
                .is_err()
        );
        assert!(
            conn.query_row("SELECT -1", [], |r| r.get::<_, ELoadLineId>(0))
                .is_err()
        );

        for status in [ProductStatus::Active, ProductStatus::Inactive] {
            let got: ProductStatus = conn
                .query_row("SELECT ?1", params![status], |r| r.get(0))
                .unwrap();
            assert_eq!(got, status);
        }

        for status in [PromoStatus::Active, PromoStatus::Inactive] {
            let got: PromoStatus = conn
                .query_row("SELECT ?1", params![status], |r| r.get(0))
                .unwrap();
            assert_eq!(got, status);
        }
        let bad_promo_status: Result<PromoStatus, _> =
            conn.query_row("SELECT 'bogus'", [], |r| r.get(0));
        assert!(bad_promo_status.is_err());

        for kind in [
            CategoryKind::Medicine,
            CategoryKind::Cosmetics,
            CategoryKind::Food,
            CategoryKind::Beverage,
            CategoryKind::Misc,
        ] {
            let got: CategoryKind = conn
                .query_row("SELECT ?1", params![kind], |r| r.get(0))
                .unwrap();
            assert_eq!(got, kind);
        }

        for brand in [
            LoadBrand::Smart,
            LoadBrand::Tnt,
            LoadBrand::Globe,
            LoadBrand::Tm,
        ] {
            let got: LoadBrand = conn
                .query_row("SELECT ?1", params![brand], |r| r.get(0))
                .unwrap();
            assert_eq!(got, brand);
        }

        for net in [Network::Smart, Network::Globe] {
            let got: Network = conn
                .query_row("SELECT ?1", params![net], |r| r.get(0))
                .unwrap();
            assert_eq!(got, net);
        }

        for kind in [
            SaleStatusKind::New,
            SaleStatusKind::OnGoing,
            SaleStatusKind::Paused,
            SaleStatusKind::Completed,
            SaleStatusKind::Cancelled,
        ] {
            let got: SaleStatusKind = conn
                .query_row("SELECT ?1", params![kind], |r| r.get(0))
                .unwrap();
            assert_eq!(got, kind);
        }
        let bad_sale_status: Result<SaleStatusKind, _> =
            conn.query_row("SELECT 'bogus'", [], |r| r.get(0));
        assert!(bad_sale_status.is_err());

        // Multi-column helpers
        for sale_status in [
            SaleStatus::New,
            SaleStatus::OnGoing,
            SaleStatus::Paused,
            SaleStatus::Completed { completed_at: now },
            SaleStatus::Cancelled { cancelled_at: now },
        ] {
            let (s, ts) = sale_status_to_sql(&sale_status);
            let (s_out, ts_out): (String, Option<DateTime<Utc>>) = conn
                .query_row("SELECT ?1, ?2", params![s, ts], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap();
            assert_eq!(sale_status_from_sql(&s_out, ts_out).unwrap(), sale_status);
        }

        let load_50 = PriceCents::try_from("50").unwrap();

        // Regular load decodes from (None, load_amount)
        assert_eq!(
            load_kind_from_sql(None, load_50).unwrap(),
            LoadKind::Regular { amount: load_50 }
        );

        // Promo load decodes from (Some(promo_id), load_amount)
        assert_eq!(
            load_kind_from_sql(Some(PromoId::new(42)), load_50).unwrap(),
            LoadKind::Promo(PromoId::new(42))
        );

        for load_status in [
            LoadStatus::Pending,
            LoadStatus::Sent {
                at: now,
                reference: Some("REF99".into()),
            },
            LoadStatus::Sent {
                at: now,
                reference: None,
            },
            LoadStatus::Failed { at: now },
        ] {
            let (s, ts, rf) = load_status_to_sql(&load_status);
            let (s_out, ts_out, rf_out): (String, Option<DateTime<Utc>>, Option<String>) = conn
                .query_row("SELECT ?1, ?2, ?3", params![s, ts, rf], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .unwrap();
            assert_eq!(
                load_status_from_sql(&s_out, ts_out, rf_out).unwrap(),
                load_status
            );
        }

        // Bad values return an error instead of panicking
        let bad_phone: Result<PhoneNumber, _> =
            conn.query_row("SELECT 'not-a-phone'", [], |r| r.get(0));
        assert!(bad_phone.is_err());

        let bad_price: Result<PriceCents, _> = conn.query_row("SELECT -100", [], |r| r.get(0));
        assert!(bad_price.is_err());

        let overflow_price: Result<PriceCents, _> =
            conn.query_row("SELECT ?1", params![i64::from(u32::MAX) + 1], |r| r.get(0));
        assert!(overflow_price.is_err());

        let bad_rate: Result<MarkupRate, _> = conn.query_row("SELECT 100001", [], |r| r.get(0));
        assert!(bad_rate.is_err());

        let negative_rate: Result<MarkupRate, _> = conn.query_row("SELECT -1", [], |r| r.get(0));
        assert!(negative_rate.is_err());

        assert!(sale_status_from_sql("completed", None).is_err());
        assert!(load_status_from_sql("pending", None, Some("REF".into())).is_err());
        assert!(load_kind_from_sql(None, PriceCents::ZERO).is_err());
        assert!(load_kind_from_sql(Some(PromoId::new(42)), PriceCents::ZERO).is_err());

        // Multi-column BatchDiscard conversion
        assert_eq!(batch_discard_from_sql(0, None).unwrap(), None);
        assert_eq!(
            batch_discard_from_sql(3, Some(now)).unwrap(),
            Some(BatchDiscard {
                qty: 3,
                discarded_at: now,
            })
        );
        assert!(batch_discard_from_sql(0, Some(now)).is_err());
        assert!(batch_discard_from_sql(3, None).is_err());

        // Multi-column Category conversion
        for category in [
            Category::Medicine(Drug {
                brand_name: Some("Biogesic".into()),
                strength: "500 mg".into(),
            }),
            Category::Medicine(Drug {
                brand_name: None,
                strength: "200 mg".into(),
            }),
            Category::Cosmetics,
            Category::Food,
            Category::Beverage,
            Category::Misc,
        ] {
            let (kind, brand, strength) = category_to_sql(&category);
            let (kind_out, brand_out, strength_out): (
                CategoryKind,
                Option<String>,
                Option<String>,
            ) = conn
                .query_row("SELECT ?1, ?2, ?3", params![kind, brand, strength], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .unwrap();
            assert_eq!(
                category_from_sql(kind_out, brand_out, strength_out).unwrap(),
                category
            );
        }

        assert!(category_from_sql(CategoryKind::Food, Some("Brand".into()), None).is_err());
        assert!(category_from_sql(CategoryKind::Beverage, None, Some("500 mg".into())).is_err());
        assert!(
            category_from_sql(
                CategoryKind::Misc,
                Some("Brand".into()),
                Some("10 mg".into())
            )
            .is_err()
        );
        assert!(category_from_sql(CategoryKind::Medicine, None, None).is_err());
        assert!(category_from_sql(CategoryKind::Medicine, Some("Biogesic".into()), None).is_err());
        assert!(
            category_from_sql(
                CategoryKind::Medicine,
                Some("   ".into()),
                Some("500 mg".into())
            )
            .is_err()
        );
        assert!(category_from_sql(CategoryKind::Medicine, None, Some("".into())).is_err());
        assert!(category_from_sql(CategoryKind::Medicine, None, Some("   ".into())).is_err());
    }
}
