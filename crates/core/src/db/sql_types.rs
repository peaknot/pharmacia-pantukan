use chrono::{DateTime, Utc};
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};

use crate::model::{
    BatchDiscard, BatchId, Category, CategoryKind, Drug, ELoadLineId, LoadBrand, LoadKind,
    LoadStatus, MarkupRate, Network, PhoneNumber, PhoneParseError, PriceCents, ProductId,
    ProductStatus, PromoId, SaleId, SaleStatus, SaleStatusKind,
};

macro_rules! impl_id_to_sql {
    ($ty:ty) => {
        impl ToSql for $ty {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(ToSqlOutput::from(self.0))
            }
        }

        impl FromSql for $ty {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                i64::column_result(value).map(Self)
            }
        }
    };
}

impl_id_to_sql!(ProductId);
impl_id_to_sql!(BatchId);
impl_id_to_sql!(SaleId);
impl_id_to_sql!(PromoId);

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

pub fn sale_status_to_sql(status: &SaleStatus) -> (&'static str, Option<DateTime<Utc>>) {
    match *status {
        SaleStatus::New => ("new", None),
        SaleStatus::OnGoing => ("ongoing", None),
        SaleStatus::Paused => ("paused", None),
        SaleStatus::Completed { completed_at } => ("completed", Some(completed_at)),
        SaleStatus::Cancelled { cancelled_at } => ("cancelled", Some(cancelled_at)),
    }
}

pub fn sale_status_from_sql(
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

pub fn load_kind_to_sql(kind: LoadKind) -> (Option<PromoId>, Option<PriceCents>) {
    match kind {
        LoadKind::Regular { amount } => (None, Some(amount)),
        LoadKind::Promo(id) => (Some(id), None),
    }
}

pub fn load_kind_from_sql(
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

pub fn load_status_to_sql(
    status: &LoadStatus,
) -> (&'static str, Option<DateTime<Utc>>, Option<&str>) {
    match status {
        LoadStatus::Pending => ("pending", None, None),
        LoadStatus::Sent { at, reference } => ("sent", Some(*at), reference.as_deref()),
        LoadStatus::Failed { at } => ("failed", Some(*at), None),
    }
}

pub fn load_status_from_sql(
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

pub fn category_to_sql(category: &Category) -> (CategoryKind, Option<&str>, Option<&str>) {
    match category {
        Category::Medicine(drug) => (
            CategoryKind::Medicine,
            drug.brand_name.as_deref(),
            drug.strength.as_deref(),
        ),
        Category::Cosmetics => (CategoryKind::Cosmetics, None, None),
        Category::Food => (CategoryKind::Food, None, None),
        Category::Beverage => (CategoryKind::Beverage, None, None),
        Category::Misc => (CategoryKind::Misc, None, None),
    }
}

pub fn category_from_sql(
    kind: CategoryKind,
    brand_name: Option<String>,
    strength: Option<String>,
) -> Result<Category, FromSqlError> {
    match (kind, brand_name, strength) {
        // TODO: strength shouldn't be optional
        (CategoryKind::Medicine, brand_name, strength) => {
            validate_medicine(brand_name.as_deref(), strength.as_deref())?;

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
fn validate_medicine(brand_name: Option<&str>, strength: Option<&str>) -> Result<(), FromSqlError> {
    if brand_name.is_some_and(|s| s.trim().is_empty()) {
        return Err(FromSqlError::Other(
            "medicine brand_name cannot be blank".into(),
        ));
    }

    if strength.is_some_and(|s| s.trim().is_empty()) {
        return Err(FromSqlError::Other(
            "medicine strength cannot be blank".into(),
        ));
    }
    Ok(())
}

pub fn batch_discard_from_sql(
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
