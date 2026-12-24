use std::cell::RefCell;
use std::rc::Rc;

use chrono::{DateTime, Days, NaiveDate, Utc};
use pharmacia_core::SortDir;
use pharmacia_core::db::DbError;
use pharmacia_core::db::product::{self, get_product, list_products};
use pharmacia_core::db::stock::{discard_expired_batch, list_product_batches, receive_stock_batch};
use pharmacia_core::product::{
    ExpiryFilter, Product, ProductFilter, ProductId, ProductSortBy, ProductWithStock,
};
use pharmacia_core::stock::{BatchId, NewStockBatch, StockBatch, next_fefo_batch_id};
use rusqlite::Connection;
use slint::SharedString;

use crate::SharedConn;
use crate::format::{
    self, EXPIRING_SOON_DAYS, ProductFormValues, filter_category_from_index,
    filter_status_from_index,
};
use crate::time::Clock;
use crate::{BatchRow, ProductRow, SelectedProductDetail};

const EXPIRING_EXTENDED_DAYS: u64 = 90;

#[derive(Debug, Clone, PartialEq)]
pub struct InventorySnapshot {
    pub products: Vec<ProductRow>,
    pub selected_row: i32,
    pub detail: SelectedProductDetail,
    pub batches: Vec<BatchRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StockPreset {
    All,
    OutOfStock,
    Expired,
    Expiring30Days,
    Expiring90Days,
}

impl StockPreset {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::OutOfStock,
            2 => Self::Expired,
            3 => Self::Expiring30Days,
            4 => Self::Expiring90Days,
            _ => Self::All,
        }
    }

    // TODO: convert return type into a struct
    fn stock_and_expiry(
        self,
        today: NaiveDate,
    ) -> (Option<u32>, Option<u32>, Option<ExpiryFilter>) {
        match self {
            Self::All => (None, None, None),
            Self::OutOfStock => (None, Some(0), None),
            Self::Expired => (Some(1), None, Some(ExpiryFilter::Expired { as_of: today })),
            Self::Expiring30Days => (
                Some(1),
                None,
                Some(ExpiryFilter::ExpiringBy {
                    cutoff: add_days(today, EXPIRING_SOON_DAYS),
                }),
            ),
            Self::Expiring90Days => (
                Some(1),
                None,
                Some(ExpiryFilter::ExpiringBy {
                    cutoff: add_days(today, EXPIRING_EXTENDED_DAYS),
                }),
            ),
        }
    }
}

// NOTE: Can be expressed by bitflags
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOption {
    NameAsc,
    NameDesc,
    StockAsc,
    StockDesc,
    NextExpiryAsc,
    PriceAsc,
    PriceDesc,
}

impl SortOption {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::NameDesc,
            2 => Self::StockAsc,
            3 => Self::StockDesc,
            4 => Self::NextExpiryAsc,
            5 => Self::PriceAsc,
            6 => Self::PriceDesc,
            _ => Self::NameAsc,
        }
    }

    pub fn to_core(self) -> (ProductSortBy, SortDir) {
        match self {
            Self::NameAsc => (ProductSortBy::Name, SortDir::Asc),
            Self::NameDesc => (ProductSortBy::Name, SortDir::Desc),
            Self::StockAsc => (ProductSortBy::Stock, SortDir::Asc),
            Self::StockDesc => (ProductSortBy::Stock, SortDir::Desc),
            Self::NextExpiryAsc => (ProductSortBy::NextExpiry, SortDir::Asc),
            Self::PriceAsc => (ProductSortBy::Price, SortDir::Asc),
            Self::PriceDesc => (ProductSortBy::Price, SortDir::Desc),
        }
    }
}

pub struct InventoryController {
    conn: SharedConn,
    query: String,
    category_index: i32,
    status_index: i32,
    preset_index: i32,
    sort_index: i32,
    products: Vec<ProductWithStock>,
    selected_id: Option<ProductId>,
    batches: Vec<StockBatch>,
    pending_discard_batch: Option<BatchId>,
    clock: Clock,
}

impl InventoryController {
    pub fn new(conn: Connection) -> Result<Self, DbError> {
        Self::from_shared(Rc::new(RefCell::new(conn)))
    }

    pub fn from_shared(conn: SharedConn) -> Result<Self, DbError> {
        Self::with_shared_local_clock(conn, Clock::system())
    }

    pub fn with_clock(conn: Connection, clock: fn() -> DateTime<Utc>) -> Result<Self, DbError> {
        Self::with_shared_conn(Rc::new(RefCell::new(conn)), clock)
    }

    pub fn with_shared_conn(
        conn: SharedConn,
        clock: fn() -> DateTime<Utc>,
    ) -> Result<Self, DbError> {
        Self::with_shared_local_clock(conn, Clock::utc(clock))
    }

    pub fn with_shared_local_clock(conn: SharedConn, clock: Clock) -> Result<Self, DbError> {
        let mut ctrl = Self {
            conn,
            query: String::new(),
            category_index: 0,
            status_index: 0,
            preset_index: 0,
            sort_index: 0,
            products: Vec::new(),
            selected_id: None,
            batches: Vec::new(),
            pending_discard_batch: None,
            clock,
        };
        ctrl.refresh()?;
        Ok(ctrl)
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn category_index(&self) -> i32 {
        self.category_index
    }

    pub fn status_index(&self) -> i32 {
        self.status_index
    }

    pub fn preset_index(&self) -> i32 {
        self.preset_index
    }

    pub fn sort_index(&self) -> i32 {
        self.sort_index
    }

    pub fn set_query(&mut self, query: String) -> Result<(), DbError> {
        self.query = query;
        self.refresh()
    }

    pub fn set_category_index(&mut self, index: i32) -> Result<(), DbError> {
        self.category_index = index;
        self.refresh()
    }

    pub fn set_status_index(&mut self, index: i32) -> Result<(), DbError> {
        self.status_index = index;
        self.refresh()
    }

    pub fn set_preset_index(&mut self, index: i32) -> Result<(), DbError> {
        self.preset_index = index;
        self.refresh()
    }

    pub fn set_sort_index(&mut self, index: i32) -> Result<(), DbError> {
        self.sort_index = index;
        self.refresh()
    }

    pub fn clear_filters(&mut self) -> Result<(), DbError> {
        self.query.clear();
        self.category_index = 0;
        self.status_index = 0;
        self.preset_index = 0;
        self.refresh()
    }

    pub fn select_row(&mut self, row: usize) -> Result<(), DbError> {
        let Some(item) = self.products.get(row) else {
            return Ok(());
        };
        self.selected_id = Some(item.product.id);
        self.pending_discard_batch = None;
        self.batches = list_product_batches(&self.conn.borrow(), item.product.id)?;
        Ok(())
    }

    pub fn edit_form_for_selected(&self) -> Option<ProductFormValues> {
        self.selected_item()
            .map(|item| ProductFormValues::from_product(&item.product))
    }

    pub fn has_selection(&self) -> bool {
        self.selected_item().is_some()
    }

    pub fn create_product(&mut self, form: &ProductFormValues) -> Result<Product, String> {
        let new_product = format::parse_product_form(form)?;
        let created = {
            let mut conn = self.conn.borrow_mut();
            product::create_product(&mut conn, new_product).map_err(|e| e.to_string())?
        };
        self.selected_id = Some(created.id);
        self.refresh().map_err(|e| e.to_string())?;
        Ok(created)
    }

    pub fn update_selected_product(&mut self, form: &ProductFormValues) -> Result<Product, String> {
        let id = self
            .selected_id
            .ok_or_else(|| "Select a product first.".to_owned())?;
        let valid = format::parse_product_form(form)?;
        let updated = {
            let mut conn = self.conn.borrow_mut();
            product::update_product(
                &mut conn,
                Product {
                    id,
                    name: valid.name,
                    size: valid.size,
                    markup: valid.markup,
                    price_override: valid.price_override,
                    category: valid.category,
                    status: valid.status,
                },
            )
            .map_err(|e| e.to_string())?
        };
        self.refresh().map_err(|e| e.to_string())?;
        Ok(updated)
    }

    pub fn receive_batch_for_selected(
        &mut self,
        qty_raw: &str,
        cost_raw: &str,
        expiry_raw: &str,
    ) -> Result<StockBatch, String> {
        let product_id = self
            .selected_id
            .ok_or_else(|| "Select a product first.".to_owned())?;
        let (qty_received, total_cost, expiry) =
            format::parse_batch_form(qty_raw, cost_raw, expiry_raw)?;
        let batch = {
            let mut conn = self.conn.borrow_mut();
            receive_stock_batch(
                &mut conn,
                NewStockBatch {
                    product_id,
                    qty_received,
                    total_cost,
                    expiry,
                    received_at: self.clock.now_utc(),
                },
            )
            .map_err(|e| e.to_string())?
        };
        self.refresh().map_err(|e| e.to_string())?;
        Ok(batch)
    }

    pub fn open_discard_batch(&mut self, batch_row: usize) -> Result<SharedString, String> {
        let item = self
            .selected_item()
            .ok_or_else(|| "Select a product first.".to_owned())?;
        let batch = self
            .batches
            .get(batch_row)
            .ok_or_else(|| "Select an expired batch to discard.".to_owned())?;

        if batch.qty_on_hand == 0 {
            return Err("Batch has no remaining stock to discard.".to_owned());
        }
        let today = self.clock.today();
        let Some(exp) = batch.expiry.filter(|&d| d < today) else {
            return Err("Only expired batches can be discarded.".to_owned());
        };

        let name = item.product.name.clone();
        let qty = batch.qty_on_hand;
        let unit_word = if qty == 1 { "unit" } else { "units" };
        self.pending_discard_batch = Some(batch.id);
        Ok(slint::format!("{name} · {qty} expired {unit_word} · Exp {exp}"))
    }

    pub fn cancel_discard_batch(&mut self) {
        self.pending_discard_batch = None;
    }

    pub fn confirm_discard_batch(&mut self) -> Result<StockBatch, String> {
        let batch_id = self
            .pending_discard_batch
            .take()
            .ok_or_else(|| "Select an expired batch to discard.".to_owned())?;
        let now = self.clock.now_utc();
        let today = self.clock.tz().date(now);
        let discarded = {
            let mut conn = self.conn.borrow_mut();
            discard_expired_batch(&mut conn, batch_id, now, today)
                .map_err(|e| e.to_string())?
        };
        self.refresh().map_err(|e| e.to_string())?;
        Ok(discarded)
    }

    pub fn snapshot(&self) -> InventorySnapshot {
        let now = self.clock.now_utc();
        let tz = self.clock.tz();
        let today = tz.date(now);
        let products = self
            .products
            .iter()
            .map(|item| format::to_product_row(item, today))
            .collect();
        let selected_idx = self.selected_index();
        let selected_row = selected_idx
            .and_then(|idx| i32::try_from(idx).ok())
            .unwrap_or(-1);
        let selected_item = selected_idx.and_then(|idx| self.products.get(idx));
        let detail = format::to_selected_detail(selected_item, today);
        let next_fefo = self
            .selected_id
            .and_then(|id| next_fefo_batch_id(&self.batches, id, today));
        let batches = format::to_batch_rows(&self.batches, next_fefo, today, tz);

        InventorySnapshot {
            products,
            selected_row,
            detail,
            batches,
        }
    }

    pub fn refresh(&mut self) -> Result<(), DbError> {
        let today = self.clock.today();
        let (min_stock, max_stock, expiry) =
            StockPreset::from_index(self.preset_index).stock_and_expiry(today);
        let (sort_by, sort_dir) = SortOption::from_index(self.sort_index).to_core();
        let query = self.query.trim();

        let filter = ProductFilter {
            query: (!query.is_empty()).then(|| query.to_owned()),
            category: filter_category_from_index(self.category_index),
            status: filter_status_from_index(self.status_index),
            min_price: None,
            max_price: None,
            min_stock,
            max_stock,
            expiry,
            sort_by,
            sort_dir,
        };

        let conn = self.conn.borrow();
        self.products = list_products(&conn, &filter, today)?;

        let keep_selected = self
            .selected_id
            .is_some_and(|id| self.products.iter().any(|item| item.product.id == id));
        if !keep_selected {
            self.selected_id = self.products.first().map(|item| item.product.id);
            self.pending_discard_batch = None;
        }

        self.batches = match self.selected_id {
            Some(id) => {
                // Ensure deleted/absent IDs clear safely even if a caller queries directly.
                if get_product(&conn, id, today)?.is_some() {
                    list_product_batches(&conn, id)?
                } else {
                    Vec::new()
                }
            }
            None => Vec::new(),
        };

        if let Some(bid) = self.pending_discard_batch
            && !self
                .batches
                .iter()
                .any(|b| b.id == bid && b.qty_on_hand > 0)
        {
            self.pending_discard_batch = None;
        }
        Ok(())
    }

    fn selected_index(&self) -> Option<usize> {
        let id = self.selected_id?;
        self.products.iter().position(|item| item.product.id == id)
    }

    fn selected_item(&self) -> Option<&ProductWithStock> {
        self.selected_index().and_then(|idx| self.products.get(idx))
    }
}

fn add_days(date: NaiveDate, days: u64) -> NaiveDate {
    date.checked_add_days(Days::new(days))
        .unwrap_or(NaiveDate::MAX)
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use pharmacia_core::db::open_in_memory;
    use pharmacia_core::db::product::create_product;
    use pharmacia_core::db::stock::receive_stock_batch;
    use pharmacia_core::money::{MarkupRate, PriceCents};
    use pharmacia_core::product::{Category, Drug, NewProduct, ProductStatus};
    use pharmacia_core::stock::NewStockBatch;

    use super::*;
    use crate::demo::seed_demo_if_empty;

    fn fixed_now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 27, 9, 0, 0).unwrap()
    }

    fn cents(s: &str) -> PriceCents {
        PriceCents::try_from(s).unwrap()
    }

    fn pct(s: &str) -> MarkupRate {
        MarkupRate::try_from(s).unwrap()
    }

    #[test]
    fn presets_and_filters_match_out_of_stock_expired_and_expiring_windows() {
        let mut conn = open_in_memory().unwrap();
        assert!(seed_demo_if_empty(&mut conn, fixed_now()).unwrap());

        let mut ctrl = InventoryController::with_clock(conn, fixed_now).unwrap();
        let all_active = ctrl.snapshot();
        assert!(all_active.products.len() >= 5);
        assert_eq!(all_active.selected_row, 0);

        // Out of stock preset (index 1)
        ctrl.set_preset_index(1).unwrap();
        let oos = ctrl.snapshot();
        assert!(!oos.products.is_empty());
        assert!(oos.products.iter().all(|r| r.on_hand == "0"));

        // Expired preset (index 2)
        ctrl.set_preset_index(2).unwrap();
        let expired = ctrl.snapshot();
        assert!(!expired.products.is_empty());
        assert!(
            expired
                .products
                .iter()
                .all(|r| r.expiry_text.starts_with("Expired "))
        );

        // Expiring <= 30d (index 3) vs <= 90d (index 4)
        ctrl.set_preset_index(3).unwrap();
        let exp_30_count = ctrl.snapshot().products.len();
        ctrl.set_preset_index(4).unwrap();
        let exp_90_count = ctrl.snapshot().products.len();
        assert!(exp_30_count >= 1);
        assert!(exp_90_count > exp_30_count);

        // Clear filters restores active list and resets filter indices
        ctrl.clear_filters().unwrap();
        assert_eq!(ctrl.preset_index(), 0);
        assert_eq!(ctrl.category_index(), 0);
        assert_eq!(ctrl.status_index(), 0);
        assert_eq!(ctrl.query(), "");
        assert_eq!(ctrl.snapshot().products.len(), all_active.products.len());
    }

    #[test]
    fn selection_persists_when_visible_and_falls_back_when_filtered_out() {
        let mut conn = open_in_memory().unwrap();
        create_product(
            &mut conn,
            NewProduct {
                name: "Biogesic".into(),
                size: None,
                markup: pct("35"),
                price_override: None,
                category: Category::Medicine(Drug {
                    brand_name: Some("Biogesic".into()),
                    strength: "500 mg".into(),
                }),
                status: ProductStatus::Active,
            },
        )
        .unwrap();
        create_product(
            &mut conn,
            NewProduct {
                name: "SkyFlakes".into(),
                size: Some("25g".into()),
                markup: pct("40"),
                price_override: None,
                category: Category::Food,
                status: ProductStatus::Active,
            },
        )
        .unwrap();

        let mut ctrl = InventoryController::with_clock(conn, fixed_now).unwrap();
        ctrl.select_row(1).unwrap();
        assert_eq!(ctrl.snapshot().detail.name, "SkyFlakes");

        // Re-sorting keeps SkyFlakes selected even if its row index moves to 0.
        ctrl.set_sort_index(1).unwrap(); // NameDesc
        let resorted = ctrl.snapshot();
        assert_eq!(resorted.selected_row, 0);
        assert_eq!(resorted.detail.name, "SkyFlakes");

        // Filtering to Medicine hides SkyFlakes and falls back to Biogesic.
        ctrl.set_category_index(1).unwrap();
        let filtered = ctrl.snapshot();
        assert_eq!(filtered.selected_row, 0);
        assert_eq!(filtered.detail.name, "Biogesic");

        // Query matching nothing yields no selection (-1).
        ctrl.set_query("no-such-item".into()).unwrap();
        let empty = ctrl.snapshot();
        assert_eq!(empty.selected_row, -1);
        assert!(!empty.detail.has_selection);
    }

    #[test]
    fn create_update_and_receive_batch_refresh_snapshot_and_next_fefo() {
        let mut conn = open_in_memory().unwrap();
        let p = create_product(
            &mut conn,
            NewProduct {
                name: "Seeded Item".into(),
                size: None,
                markup: pct("50"),
                price_override: None,
                category: Category::Misc,
                status: ProductStatus::Active,
            },
        )
        .unwrap();
        receive_stock_batch(
            &mut conn,
            NewStockBatch {
                product_id: p.id,
                qty_received: 5,
                total_cost: cents("5.00"),
                expiry: None,
                received_at: fixed_now(),
            },
        )
        .unwrap();

        let mut ctrl = InventoryController::with_clock(conn, fixed_now).unwrap();
        assert!(ctrl.has_selection());

        let missing_strength = ctrl
            .create_product(&ProductFormValues {
                category_index: 0,
                name: "Cetirizine".into(),
                brand: "".into(),
                strength: "   ".into(),
                size: "".into(),
                markup: "50".into(),
                price_override: "".into(),
                status_index: 0,
            })
            .unwrap_err();
        assert!(missing_strength.contains("Strength is required."));

        let created = ctrl
            .create_product(&ProductFormValues {
                category_index: 0,
                name: " Cetirizine ".into(),
                brand: "Alnix".into(),
                strength: "10 mg".into(),
                size: "10s".into(),
                markup: "50".into(),
                price_override: "".into(),
                status_index: 0,
            })
            .unwrap();
        let initial_snap = ctrl.snapshot();
        assert_eq!(initial_snap.detail.name, "Cetirizine");
        assert_eq!(initial_snap.detail.cost, "—");
        assert_eq!(initial_snap.detail.price, "—");
        assert_eq!(initial_snap.detail.markup, "50.00%");
        assert!(!initial_snap.detail.has_price_override);

        // Receive an undated batch (10 units, ₱80.00 -> ₱8.00/unit -> ₱12.00 price),
        // then a dated batch (6 units, ₱49.50 -> ₱8.25/unit -> ₱12.38 -> ₱13.00 price).
        ctrl.receive_batch_for_selected("10", "80.00", "").unwrap();
        ctrl.receive_batch_for_selected("6", "49.50", "2027-03-01")
            .unwrap();

        let snap = ctrl.snapshot();
        assert_eq!(snap.detail.on_hand, "16");
        assert_eq!(snap.detail.cost, "₱8.25");
        assert_eq!(snap.detail.price, "₱13.00");
        assert!(!snap.detail.has_price_override);
        assert_eq!(snap.batches.len(), 2);
        assert_eq!(snap.batches[0].tag_text, "NEXT FEFO");
        assert!(snap.batches[0].is_next_fefo);
        assert_eq!(snap.batches[0].expiry_text, "Exp 2027-03-01");
        assert_eq!(snap.batches[0].unit_cost, "₱8.25/unit (₱49.50)");

        // Edit selected Medicine -> Food and set a manual price override.
        let mut edit_form = ctrl.edit_form_for_selected().unwrap();
        edit_form.category_index = 2;
        edit_form.name = "Cetirizine Snack".into();
        edit_form.price_override = "11.50".into();
        let updated = ctrl.update_selected_product(&edit_form).unwrap();
        assert_eq!(updated.id, created.id);
        assert_eq!(updated.category, Category::Food);
        let after_edit = ctrl.snapshot();
        assert_eq!(after_edit.detail.category_label, "Food");
        assert_eq!(after_edit.detail.price, "₱11.50");
        assert!(after_edit.detail.has_price_override);
    }

    #[test]
    fn receiving_valid_batch_on_expired_product_updates_status_keeps_expired_filter_until_discarded()
    {
        let mut conn = open_in_memory().unwrap();
        assert!(seed_demo_if_empty(&mut conn, fixed_now()).unwrap());

        let mut ctrl = InventoryController::with_clock(conn, fixed_now).unwrap();

        // Amoxicillin is row 0 in default NameAsc active list and starts expired-only (4 units).
        let before = ctrl.snapshot();
        assert_eq!(before.detail.name, "Amoxicillin");
        assert_eq!(before.detail.on_hand, "4");
        assert!(before.detail.next_expiry_text.starts_with("Expired "));
        assert_eq!(before.detail.expired_warning_text, "");
        assert!(before.products[0].expiry_text.starts_with("Expired "));
        assert_eq!(before.products[0].expired_warning_text, "");
        assert_eq!(before.batches.len(), 1);
        assert!(before.batches[0].can_discard);

        // Receive 20 valid units expiring 2027-06-01.
        ctrl.receive_batch_for_selected("20", "140.00", "2027-06-01")
            .unwrap();

        let after_restock = ctrl.snapshot();
        assert_eq!(after_restock.detail.on_hand, "24");
        assert_eq!(after_restock.detail.next_expiry_text, "2027-06-01");
        assert_eq!(after_restock.detail.expired_warning_text, "4 expired");
        assert_eq!(after_restock.products[0].on_hand, "24");
        assert_eq!(after_restock.products[0].expiry_text, "Exp 2027-06-01");
        assert_eq!(after_restock.products[0].expired_warning_text, "4 expired");
        assert_eq!(after_restock.batches.len(), 2);
        assert_eq!(after_restock.batches[0].tag_text, "EXPIRED");
        assert!(after_restock.batches[0].can_discard);
        assert_eq!(after_restock.batches[1].tag_text, "NEXT FEFO");
        assert!(!after_restock.batches[1].can_discard);

        // Rejects discarding the valid NEXT FEFO batch.
        assert!(ctrl.open_discard_batch(1).is_err());

        // Switching to the Expired preset still shows Amoxicillin while expired units remain.
        ctrl.set_preset_index(2).unwrap();
        let in_expired = ctrl.snapshot();
        assert_eq!(in_expired.products.len(), 1);
        assert_eq!(in_expired.products[0].name, "Amoxicillin");
        assert_eq!(in_expired.products[0].expiry_text, "Exp 2027-06-01");
        assert_eq!(in_expired.products[0].expired_warning_text, "4 expired");

        // Open and confirm discarding the expired batch.
        let summary = ctrl.open_discard_batch(0).unwrap();
        assert!(summary.contains("Amoxicillin · 4 expired units · Exp "));
        let discarded = ctrl.confirm_discard_batch().unwrap();
        assert_eq!(discarded.qty_on_hand, 0);
        assert_eq!(discarded.discarded.unwrap().qty, 4);

        // Amoxicillin leaves the Expired preset once its expired batch is discarded.
        assert!(ctrl.snapshot().products.is_empty());

        // Back in All, Amoxicillin shows 20 valid units, no expired warning, and DISCARDED history.
        ctrl.set_preset_index(0).unwrap();
        let after_discard = ctrl.snapshot();
        assert_eq!(after_discard.detail.name, "Amoxicillin");
        assert_eq!(after_discard.detail.on_hand, "20");
        assert_eq!(after_discard.detail.next_expiry_text, "2027-06-01");
        assert_eq!(after_discard.detail.expired_warning_text, "");
        assert_eq!(after_discard.products[0].expiry_text, "Exp 2027-06-01");
        assert_eq!(after_discard.products[0].expired_warning_text, "");
        assert_eq!(after_discard.batches.len(), 2);
        assert_eq!(after_discard.batches[0].tag_text, "NEXT FEFO");
        assert!(!after_discard.batches[0].can_discard);
        assert_eq!(after_discard.batches[1].qty_text, "4 / 4 discarded");
        assert_eq!(after_discard.batches[1].tag_text, "DISCARDED");
        assert!(after_discard.batches[1].depleted);
        assert!(!after_discard.batches[1].can_discard);
        assert!(!after_discard.batches[1].received_text.contains("Discarded"));

        // Rejects discarding an already-discarded batch.
        assert!(ctrl.open_discard_batch(1).is_err());
    }

    #[test]
    fn expiry_and_batch_received_date_follow_local_midnight_before_0800() {
        use pharmacia_core::db::open_in_memory;
        use pharmacia_core::product::{Category, NewProduct, ProductStatus};

        fn now_0730_ph() -> DateTime<Utc> {
            // 2026-12-12 07:30 +08:00 (still 2026-12-11 in UTC)
            chrono::TimeZone::with_ymd_and_hms(&Utc, 2026, 12, 11, 23, 30, 0).unwrap()
        }

        let mut conn = open_in_memory().unwrap();
        let prod = product::create_product(
            &mut conn,
            NewProduct {
                name: "Cetirizine".into(),
                size: None,
                markup: pct("25"),
                price_override: None,
                category: Category::Misc,
                status: ProductStatus::Active,
            },
        )
        .unwrap();
        receive_stock_batch(
            &mut conn,
            NewStockBatch {
                product_id: prod.id,
                qty_received: 5,
                total_cost: cents("25.00"),
                expiry: NaiveDate::from_ymd_opt(2026, 12, 11),
                received_at: now_0730_ph() - chrono::TimeDelta::days(10),
            },
        )
        .unwrap();

        let tz = crate::time::LocalTz::fixed_east_opt(8 * 3600).unwrap();
        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl =
            InventoryController::with_shared_local_clock(shared, Clock::with_tz(now_0730_ph, tz))
                .unwrap();

        let snap = ctrl.snapshot();
        assert_eq!(snap.batches[0].tag_text.as_str(), "EXPIRED");
        assert!(snap.batches[0].can_discard);

        ctrl.open_discard_batch(0).unwrap();
        ctrl.confirm_discard_batch().unwrap();

        ctrl.receive_batch_for_selected("10", "50.00", "").unwrap();
        let after_receive = ctrl.snapshot();
        assert_eq!(
            after_receive.batches[0].received_text.as_str(),
            "Received 2026-12-12"
        );
    }
}
