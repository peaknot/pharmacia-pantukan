use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use chrono::{DateTime, TimeDelta, Utc};
use pharmacia_core::SortDir;
use pharmacia_core::db::DbError;
use pharmacia_core::db::eload::list_promos;
use pharmacia_core::db::product::get_product;
use pharmacia_core::db::refund::{RefundOpError, create_refund, list_refunds_for_sale};
use pharmacia_core::db::sale::{get_sale, list_sales};
use pharmacia_core::eload::{Promo, PromoFilter, PromoId};
use pharmacia_core::money::PriceCents;
use pharmacia_core::product::{Product, ProductId};
use pharmacia_core::refund::{
    NewRefund, NewRefundLine, Refund, RefundError, RefundLine, is_within_refund_window,
    refunded_qty_by_product, try_compute_refund_total,
};
use pharmacia_core::sale::{Sale, SaleFilter, SaleId, SaleStatus, SaleStatusKind, SaleSummary};
use rusqlite::Connection;
use slint::SharedString;

use crate::SharedConn;
use crate::format::{
    SalesDateFilter, format_timestamp, parse_refund_qty_input, sale_refund_badge,
    sales_date_filter_from_index, to_completed_sale_row, to_sale_detail_goods_row,
    to_sale_detail_load_row, to_sale_refund_history_row,
};
use crate::time::{Clock, LocalTz};
use crate::{
    BadgeTone, CompletedSaleRow, RefundDraftRow, SaleDetailGoodsRow, SaleDetailLoadRow,
    SaleRefundHistoryRow, SelectedSaleDetail,
};

#[derive(Debug, Clone, PartialEq)]
pub struct SalesSnapshot {
    pub sales: Vec<CompletedSaleRow>,
    pub selected_row: i32,
    pub has_active_filters: bool,
    pub detail: SelectedSaleDetail,
    pub detail_goods: Vec<SaleDetailGoodsRow>,
    pub detail_loads: Vec<SaleDetailLoadRow>,
    pub detail_refunds: Vec<SaleRefundHistoryRow>,
    pub refund_rows: Vec<RefundDraftRow>,
    pub refund_total_preview: SharedString,
}

#[derive(Debug, Clone)]
struct DraftItem {
    product_id: ProductId,
    name: String,
    sold_qty: u32,
    remaining_qty: u32,
    unit_price: PriceCents,
    qty_text: String,
    parsed_qty: Option<u32>,
}

pub struct SalesController {
    conn: SharedConn,
    query: String,
    date_filter_index: i32,
    summaries: Vec<SaleSummary>,
    selected_sale_id: Option<SaleId>,
    selected_sale: Option<Sale>,
    selected_refunds: Vec<Refund>,
    products_cache: HashMap<ProductId, Product>,
    promos_cache: HashMap<PromoId, Promo>,
    draft_items: Vec<DraftItem>,
    clock: Clock,
}

impl SalesController {
    pub fn new(conn: SharedConn) -> Result<Self, DbError> {
        Self::with_local_clock(conn, Clock::system())
    }

    pub fn from_connection(conn: Connection) -> Result<Self, DbError> {
        Self::new(Rc::new(RefCell::new(conn)))
    }

    pub fn with_clock(conn: SharedConn, clock: fn() -> DateTime<Utc>) -> Result<Self, DbError> {
        Self::with_local_clock(conn, Clock::utc(clock))
    }

    pub fn with_local_clock(conn: SharedConn, clock: Clock) -> Result<Self, DbError> {
        let mut ctrl = Self {
            conn,
            query: String::new(),
            date_filter_index: 1,
            summaries: Vec::new(),
            selected_sale_id: None,
            selected_sale: None,
            selected_refunds: Vec::new(),
            products_cache: HashMap::new(),
            promos_cache: HashMap::new(),
            draft_items: Vec::new(),
            clock,
        };
        ctrl.refresh()?;
        Ok(ctrl)
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn date_filter_index(&self) -> i32 {
        self.date_filter_index
    }

    pub fn refresh(&mut self) -> Result<(), DbError> {
        let now = self.clock.now_utc();
        let (created_from, created_to) = date_bounds(self.date_filter_index, now, self.clock.tz());
        let trimmed = self.query.trim();
        let filter = SaleFilter {
            statuses: Some(vec![SaleStatusKind::Completed]),
            created_from,
            created_to,
            query: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
            sort_dir: SortDir::Desc,
        };

        {
            let conn = self.conn.borrow();
            self.summaries = list_sales(&conn, &filter)?;
        }

        let target_id = self
            .selected_sale_id
            .filter(|id| self.summaries.iter().any(|s| s.id == *id))
            .or_else(|| self.summaries.first().map(|s| s.id));
        self.selected_sale_id = target_id;
        self.load_selected_details()
    }

    pub fn set_query(&mut self, query: &str) -> Result<(), DbError> {
        self.query = query.to_owned();
        self.refresh()
    }

    pub fn set_date_filter_index(&mut self, index: i32) -> Result<(), DbError> {
        self.date_filter_index = index;
        self.refresh()
    }

    pub fn clear_filters(&mut self) -> Result<(), DbError> {
        self.query.clear();
        self.date_filter_index = 1;
        self.refresh()
    }

    pub fn select_row(&mut self, row: i32) -> Result<(), DbError> {
        let Ok(idx) = usize::try_from(row) else {
            return Ok(());
        };
        let Some(summary) = self.summaries.get(idx) else {
            return Ok(());
        };
        self.selected_sale_id = Some(summary.id);
        self.load_selected_details()
    }

    pub fn cancel_modal(&mut self) {
        self.draft_items.clear();
    }

    pub fn open_refund_draft(&mut self) -> Result<(), String> {
        let Some(sale) = self.selected_sale.as_ref() else {
            return Err("Select a completed sale first.".to_owned());
        };

        let now = self.clock.now_utc();
        if let Some(reason) = refund_block_reason(sale, &self.selected_refunds, now) {
            return Err(reason.to_owned());
        }

        let prior_qty = refunded_qty_by_product(&self.selected_refunds);
        let mut items = Vec::new();
        for line in &sale.goods {
            let refunded = prior_qty.get_unchecked_owned(&line.product_id);
            let remaining = line.qty.saturating_sub(refunded);
            if remaining == 0 {
                continue;
            }
            let name = self
                .products_cache
                .get(&line.product_id)
                .map_or_else(|| format!("Product #{}", line.product_id), |p| p.name.clone());
            items.push(DraftItem {
                product_id: line.product_id,
                name,
                sold_qty: line.qty,
                remaining_qty: remaining,
                unit_price: line.unit_price,
                qty_text: "0".to_owned(),
                parsed_qty: Some(0),
            });
        }

        if items.is_empty() {
            return Err("All goods refunded".to_owned());
        }

        self.draft_items = items;
        Ok(())
    }

    pub fn increment_draft_qty(&mut self, row: usize) -> Result<(), String> {
        let item = self
            .draft_items
            .get_mut(row)
            .ok_or_else(|| "Refund line not found.".to_owned())?;
        let current = item.parsed_qty.unwrap_or(0);
        if current >= item.remaining_qty {
            return Err(format!(
                "Cannot refund more than {} remaining unit(s).",
                item.remaining_qty
            ));
        }
        let next = current + 1;
        item.parsed_qty = Some(next);
        item.qty_text = next.to_string();
        Ok(())
    }

    pub fn decrement_draft_qty(&mut self, row: usize) -> Result<(), String> {
        let item = self
            .draft_items
            .get_mut(row)
            .ok_or_else(|| "Refund line not found.".to_owned())?;
        let current = item.parsed_qty.unwrap_or(0);
        let next = current.saturating_sub(1);
        item.parsed_qty = Some(next);
        item.qty_text = next.to_string();
        Ok(())
    }

    pub fn set_draft_qty_text(&mut self, row: usize, raw: &str) -> Result<(), String> {
        let item = self
            .draft_items
            .get_mut(row)
            .ok_or_else(|| "Refund line not found.".to_owned())?;
        item.qty_text = raw.to_owned();
        match parse_refund_qty_input(raw, item.remaining_qty) {
            Ok(qty) => {
                item.parsed_qty = Some(qty);
                Ok(())
            }
            Err(err) => {
                item.parsed_qty = None;
                Err(err)
            }
        }
    }

    pub fn draft_row(&self, row: usize) -> Option<RefundDraftRow> {
        self.draft_items.get(row).map(to_draft_row)
    }

    pub fn refund_total_preview(&self) -> SharedString {
        let lines: Vec<RefundLine> = self
            .draft_items
            .iter()
            .filter_map(|item| {
                let qty = item.parsed_qty?;
                (qty > 0).then_some(RefundLine {
                    product_id: item.product_id,
                    qty,
                    unit_price: item.unit_price,
                })
            })
            .collect();

        try_compute_refund_total(&lines)
            .map_or_else(|| "—".into(), |total| total.to_string().into())
    }

    pub fn submit_refund(&mut self, reason: &str) -> Result<SharedString, String> {
        let sale_id = self
            .selected_sale
            .as_ref()
            .map(|s| s.id)
            .ok_or_else(|| "Select a completed sale first.".to_owned())?;

        let mut lines = Vec::new();
        for item in &self.draft_items {
            let qty = parse_refund_qty_input(&item.qty_text, item.remaining_qty)?;
            if qty > 0 {
                lines.push(NewRefundLine {
                    product_id: item.product_id,
                    qty,
                });
            }
        }

        if lines.is_empty() {
            return Err("Select at least one item to refund.".to_owned());
        }

        if reason.trim().is_empty() {
            return Err("Refund reason is required.".to_owned());
        }

        let created = {
            let mut conn = self.conn.borrow_mut();
            create_refund(
                &mut conn,
                NewRefund {
                    sale_id,
                    reason: reason.to_owned(),
                    lines,
                },
                self.clock.now_utc(),
            )
            .map_err(format_refund_op_error)?
        };

        let refund_total = try_compute_refund_total(&created.lines).unwrap_or(PriceCents::ZERO);
        self.draft_items.clear();
        self.refresh().map_err(|e| e.to_string())?;
        Ok(slint::format!("Refunded {refund_total} for Sale #{sale_id}"))
    }

    pub fn snapshot(&self) -> SalesSnapshot {
        let now = self.clock.now_utc();
        let tz = self.clock.tz();
        let sales: Vec<CompletedSaleRow> = self
            .summaries
            .iter()
            .map(|s| to_completed_sale_row(s, tz))
            .collect();
        let selected_row = self
            .selected_sale_id
            .and_then(|id| self.summaries.iter().position(|s| s.id == id))
            .and_then(|idx| i32::try_from(idx).ok())
            .unwrap_or(-1);
        let has_active_filters = !self.query.trim().is_empty() || self.date_filter_index != 1;

        let (detail, detail_goods, detail_loads, detail_refunds) = match self.selected_sale.as_ref()
        {
            Some(sale) => {
                let summary = self.summaries.iter().find(|s| s.id == sale.id);
                let goods_total = summary.map_or(PriceCents::ZERO, |s| s.goods_total);
                let gross_total = summary.map_or(PriceCents::ZERO, |s| s.total);
                let refunded_total = summary.map_or(PriceCents::ZERO, |s| s.refunded);
                let net_total = PriceCents::from_cents(
                    gross_total.cents().saturating_sub(refunded_total.cents()),
                );

                let (status_text, status_tone) = sale_refund_badge(goods_total, refunded_total);
                let completed_at = match sale.status {
                    SaleStatus::Completed { completed_at } => {
                        slint::format!("Completed {}", format_timestamp(completed_at, tz))
                    }
                    _ => slint::format!("Created {}", format_timestamp(sale.created_at, tz)),
                };

                let block_reason = refund_block_reason(sale, &self.selected_refunds, now);
                let detail = SelectedSaleDetail {
                    has_selection: true,
                    title: slint::format!("Sale #{}", sale.id),
                    completed_at,
                    status_text: status_text.into(),
                    status_tone,
                    gross_total: gross_total.to_string().into(),
                    refunded_total: refunded_total.to_string().into(),
                    net_total: net_total.to_string().into(),
                    can_refund: block_reason.is_none(),
                    refund_hint: block_reason.unwrap_or_default().into(),
                };

                let prior_qty = refunded_qty_by_product(&self.selected_refunds);
                let goods = sale
                    .goods
                    .iter()
                    .map(|line| {
                        to_sale_detail_goods_row(
                            self.products_cache.get(&line.product_id),
                            line.product_id,
                            line.qty,
                            line.unit_price,
                            prior_qty.get_unchecked_owned(&line.product_id),
                        )
                    })
                    .collect();

                let loads = sale
                    .loads
                    .iter()
                    .map(|line| to_sale_detail_load_row(line, &self.promos_cache))
                    .collect();

                let refunds = self
                    .selected_refunds
                    .iter()
                    .map(|r| to_sale_refund_history_row(r, &self.products_cache, tz))
                    .collect();

                (detail, goods, loads, refunds)
            }
            None => (
                SelectedSaleDetail {
                    status_tone: BadgeTone::Neutral,
                    ..Default::default()
                },
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ),
        };

        let refund_rows = self.draft_items.iter().map(to_draft_row).collect();

        SalesSnapshot {
            sales,
            selected_row,
            has_active_filters,
            detail,
            detail_goods,
            detail_loads,
            detail_refunds,
            refund_rows,
            refund_total_preview: self.refund_total_preview(),
        }
    }

    fn load_selected_details(&mut self) -> Result<(), DbError> {
        let Some(sale_id) = self.selected_sale_id else {
            self.selected_sale = None;
            self.selected_refunds.clear();
            self.products_cache.clear();
            return Ok(());
        };

        let today = self.clock.today();
        let conn = self.conn.borrow();
        let sale = get_sale(&conn, sale_id)?;
        let refunds = if sale.is_some() {
            list_refunds_for_sale(&conn, sale_id)?
        } else {
            Vec::new()
        };

        let promos = list_promos(
            &conn,
            &PromoFilter {
                brand: None,
                status: None,
                query: None,
            },
        )?;
        self.promos_cache = promos.into_iter().map(|p| (p.id, p)).collect();

        let mut product_ids: HashSet<ProductId> = HashSet::new();
        if let Some(sale_ref) = sale.as_ref() {
            for line in &sale_ref.goods {
                product_ids.insert(line.product_id);
            }
        }
        for r in &refunds {
            for line in &r.lines {
                product_ids.insert(line.product_id);
            }
        }

        self.products_cache.clear();
        for pid in product_ids {
            if let Some(item) = get_product(&conn, pid, today)? {
                self.products_cache.insert(pid, item.product);
            }
        }

        self.selected_sale = sale;
        self.selected_refunds = refunds;
        Ok(())
    }
}

fn date_bounds(
    date_filter_index: i32,
    now: DateTime<Utc>,
    tz: LocalTz,
) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    match sales_date_filter_from_index(date_filter_index) {
        SalesDateFilter::Today => {
            let (start, end) = tz.day_bounds_utc(tz.date(now));
            (Some(start), Some(end))
        }
        SalesDateFilter::Last7Days => (Some(now - TimeDelta::days(7)), None),
        SalesDateFilter::All => (None, None),
    }
}

fn refund_block_reason(
    sale: &Sale,
    prior_refunds: &[Refund],
    now: DateTime<Utc>,
) -> Option<&'static str> {
    if sale.goods.is_empty() {
        return Some("E-load only sale");
    }

    let prior_qty = refunded_qty_by_product(prior_refunds);
    let has_remaining = sale
        .goods
        .iter()
        .any(|line| prior_qty.get_unchecked_owned(&line.product_id) < line.qty);
    if !has_remaining {
        return Some("All goods refunded");
    }

    match sale.status {
        SaleStatus::Completed { completed_at } if is_within_refund_window(completed_at, now) => {
            None
        }
        SaleStatus::Completed { .. } => Some("7-day refund window ended"),
        _ => Some("Only completed sales can be refunded"),
    }
}

fn to_draft_row(item: &DraftItem) -> RefundDraftRow {
    let line_total: SharedString = item.parsed_qty.map_or_else(
        || "—".into(),
        |qty| {
            item.unit_price
                .checked_mul(qty)
                .map_or_else(|| "—".into(), |t| t.to_string().into())
        },
    );

    RefundDraftRow {
        name: item.name.as_str().into(),
        remaining_text: slint::format!("Remaining {} of {}", item.remaining_qty, item.sold_qty),
        unit_price: item.unit_price.to_string().into(),
        qty_text: item.qty_text.as_str().into(),
        line_total,
        can_decrement: item.parsed_qty.unwrap_or(0) > 0,
        can_increment: item.parsed_qty.is_some_and(|q| q < item.remaining_qty),
    }
}

fn format_refund_op_error(err: RefundOpError) -> String {
    match err {
        RefundOpError::Refund(RefundError::EmptyReason) => "Refund reason is required.".to_owned(),
        RefundOpError::Refund(RefundError::EmptyRefund) => {
            "Select at least one item to refund.".to_owned()
        }
        RefundOpError::Refund(RefundError::WindowExpired) => {
            "7-day refund window ended.".to_owned()
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use chrono::{DateTime, TimeDelta, TimeZone, Utc};
    use pharmacia_core::db::open_in_memory;
    use pharmacia_core::db::product::create_product;
    use pharmacia_core::db::sale::{
        add_goods, add_load, complete_sale, create_sale, resolve_load,
    };
    use pharmacia_core::db::stock::receive_stock_batch;
    use pharmacia_core::eload::{LoadBrand, PhoneNumber};
    use pharmacia_core::money::{MarkupRate, PriceCents};
    use pharmacia_core::product::{Category, Drug, NewProduct, ProductStatus};
    use pharmacia_core::sale::{ELoadLineId, LoadKind, LoadOutcome, NewELoadLine};
    use pharmacia_core::stock::NewStockBatch;
    use rusqlite::Connection;

    use super::*;
    use crate::inventory::InventoryController;
    use crate::pos::PosController;

    fn ts(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
            .unwrap()
    }

    fn fixed_now() -> DateTime<Utc> {
        ts(2026, 12, 15, 14, 0, 0)
    }

    fn cents(s: &str) -> PriceCents {
        PriceCents::try_from(s).unwrap()
    }

    fn pct(s: &str) -> MarkupRate {
        MarkupRate::try_from(s).unwrap()
    }

    fn seed_biogesic(conn: &mut Connection, qty: u32) -> ProductId {
        let prod = create_product(
            conn,
            NewProduct {
                name: "Paracetamol".into(),
                category: Category::Medicine(Drug {
                    brand_name: Some("Biogesic".into()),
                    strength: "500 mg".into(),
                }),
                size: Some("10s".into()),
                markup: pct("25"),
                price_override: None,
                status: ProductStatus::Active,
            },
        )
        .unwrap();
        receive_stock_batch(
            conn,
            NewStockBatch {
                product_id: prod.id,
                qty_received: qty,
                total_cost: cents("4.00") * qty,
                expiry: None,
                received_at: ts(2026, 12, 1, 8, 0, 0),
            },
        )
        .unwrap();
        prod.id
    }

    fn seed_water(conn: &mut Connection, qty: u32) -> ProductId {
        let prod = create_product(
            conn,
            NewProduct {
                name: "Mineral Water".into(),
                category: Category::Beverage,
                size: Some("500 ml".into()),
                markup: pct("50"),
                price_override: None,
                status: ProductStatus::Active,
            },
        )
        .unwrap();
        receive_stock_batch(
            conn,
            NewStockBatch {
                product_id: prod.id,
                qty_received: qty,
                total_cost: cents("10.00") * qty,
                expiry: None,
                received_at: ts(2026, 12, 1, 8, 0, 0),
            },
        )
        .unwrap();
        prod.id
    }

    #[test]
    fn default_7_day_filter_and_query_search_by_hash_id_and_product_name() {
        let mut conn = open_in_memory().unwrap();
        let biogesic = seed_biogesic(&mut conn, 20);
        let water = seed_water(&mut conn, 20);

        let t_old = fixed_now() - TimeDelta::days(10);
        let s_old = create_sale(&mut conn, t_old).unwrap();
        add_goods(&mut conn, s_old.id, biogesic, 1, t_old.date_naive()).unwrap();
        complete_sale(&mut conn, s_old.id, t_old + TimeDelta::minutes(2), t_old.date_naive())
            .unwrap();

        let t_yday = fixed_now() - TimeDelta::days(1);
        let s_yday = create_sale(&mut conn, t_yday).unwrap();
        add_goods(&mut conn, s_yday.id, water, 2, t_yday.date_naive()).unwrap();
        complete_sale(
            &mut conn,
            s_yday.id,
            t_yday + TimeDelta::minutes(2),
            t_yday.date_naive(),
        )
        .unwrap();

        let t_today = fixed_now() - TimeDelta::hours(2);
        let s_today = create_sale(&mut conn, t_today).unwrap();
        add_goods(&mut conn, s_today.id, biogesic, 3, t_today.date_naive()).unwrap();
        complete_sale(
            &mut conn,
            s_today.id,
            t_today + TimeDelta::minutes(2),
            t_today.date_naive(),
        )
        .unwrap();

        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = SalesController::with_clock(shared, fixed_now).unwrap();

        // Default is 7 Days (index 1)
        assert_eq!(ctrl.date_filter_index(), 1);
        let snap = ctrl.snapshot();
        assert!(!snap.has_active_filters);
        assert_eq!(
            snap.sales.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            vec![
                format!("Sale #{}", s_today.id),
                format!("Sale #{}", s_yday.id),
            ]
        );

        // Today (index 0)
        ctrl.set_date_filter_index(0).unwrap();
        let snap = ctrl.snapshot();
        assert!(snap.has_active_filters);
        assert_eq!(
            snap.sales.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            vec![format!("Sale #{}", s_today.id)]
        );

        // All (index 2) -> all 3, select yesterday's sale and verify search preserves selection when visible
        ctrl.set_date_filter_index(2).unwrap();
        assert_eq!(ctrl.snapshot().sales.len(), 3);
        ctrl.select_row(1).unwrap();
        assert_eq!(
            ctrl.snapshot().detail.title.as_str(),
            format!("Sale #{}", s_yday.id)
        );

        ctrl.set_query(&format!("#{}", s_yday.id)).unwrap();
        let snap = ctrl.snapshot();
        assert_eq!(snap.sales.len(), 1);
        assert_eq!(snap.selected_row, 0);
        assert_eq!(
            snap.detail.title.as_str(),
            format!("Sale #{}", s_yday.id)
        );

        ctrl.set_query("Biogesic").unwrap();
        let snap = ctrl.snapshot();
        assert_eq!(
            snap.sales.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            vec![
                format!("Sale #{}", s_today.id),
                format!("Sale #{}", s_old.id),
            ]
        );

        ctrl.clear_filters().unwrap();
        assert_eq!(ctrl.query(), "");
        assert_eq!(ctrl.date_filter_index(), 1);
        assert!(!ctrl.snapshot().has_active_filters);
    }

    #[test]
    fn inspector_refund_button_gates_on_7_day_window_eload_only_and_fully_refunded_mixed_sale() {
        let mut conn = open_in_memory().unwrap();
        let biogesic = seed_biogesic(&mut conn, 20);

        // 1) Sale older than 7 days
        let t_old = fixed_now() - TimeDelta::days(8);
        let s_old = create_sale(&mut conn, t_old).unwrap();
        add_goods(&mut conn, s_old.id, biogesic, 1, t_old.date_naive()).unwrap();
        complete_sale(&mut conn, s_old.id, t_old + TimeDelta::minutes(1), t_old.date_naive())
            .unwrap();

        // 2) E-load-only sale today
        let t_load = fixed_now() - TimeDelta::hours(2);
        let s_load = create_sale(&mut conn, t_load).unwrap();
        add_load(
            &mut conn,
            s_load.id,
            NewELoadLine {
                brand: LoadBrand::Smart,
                kind: LoadKind::Regular {
                    amount: cents("50.00"),
                },
                recipient: PhoneNumber::parse("09181234567").unwrap(),
            },
        )
        .unwrap();
        resolve_load(
            &mut conn,
            s_load.id,
            ELoadLineId::FIRST,
            LoadOutcome::Sent {
                reference: Some("REF1".into()),
            },
            t_load + TimeDelta::seconds(30),
        )
        .unwrap();
        complete_sale(
            &mut conn,
            s_load.id,
            t_load + TimeDelta::minutes(1),
            t_load.date_naive(),
        )
        .unwrap();

        // 3) Mixed goods + sent e-load sale today
        let t_mix = fixed_now() - TimeDelta::hours(1);
        let s_mix = create_sale(&mut conn, t_mix).unwrap();
        add_goods(&mut conn, s_mix.id, biogesic, 2, t_mix.date_naive()).unwrap();
        add_load(
            &mut conn,
            s_mix.id,
            NewELoadLine {
                brand: LoadBrand::Smart,
                kind: LoadKind::Regular {
                    amount: cents("50.00"),
                },
                recipient: PhoneNumber::parse("09181234567").unwrap(),
            },
        )
        .unwrap();
        resolve_load(
            &mut conn,
            s_mix.id,
            ELoadLineId::FIRST,
            LoadOutcome::Sent { reference: None },
            t_mix + TimeDelta::seconds(30),
        )
        .unwrap();
        complete_sale(
            &mut conn,
            s_mix.id,
            t_mix + TimeDelta::minutes(1),
            t_mix.date_naive(),
        )
        .unwrap();

        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = SalesController::with_clock(shared, fixed_now).unwrap();
        ctrl.set_date_filter_index(2).unwrap(); // All

        // Row 0 = s_mix (can refund), refund all goods
        assert!(ctrl.snapshot().detail.can_refund);
        ctrl.open_refund_draft().unwrap();
        ctrl.set_draft_qty_text(0, "2").unwrap();
        ctrl.submit_refund("Returned all goods").unwrap();

        let mix_snap = ctrl.snapshot();
        assert_eq!(mix_snap.detail.status_text.as_str(), "Refunded");
        assert!(!mix_snap.detail.can_refund);
        assert_eq!(mix_snap.detail.refund_hint.as_str(), "All goods refunded");

        // Row 1 = s_load
        ctrl.select_row(1).unwrap();
        let load_snap = ctrl.snapshot();
        assert!(!load_snap.detail.can_refund);
        assert_eq!(load_snap.detail.refund_hint.as_str(), "E-load only sale");

        // Row 2 = s_old
        ctrl.select_row(2).unwrap();
        let old_snap = ctrl.snapshot();
        assert!(!old_snap.detail.can_refund);
        assert_eq!(
            old_snap.detail.refund_hint.as_str(),
            "7-day refund window ended"
        );
        assert_eq!(
            ctrl.open_refund_draft().unwrap_err(),
            "7-day refund window ended"
        );
    }

    #[test]
    fn refund_draft_rejects_all_zero_invalid_qty_and_blank_reason_then_completes_partial_and_remaining_refund()
     {
        let mut conn = open_in_memory().unwrap();
        let biogesic = seed_biogesic(&mut conn, 10);
        let t = fixed_now() - TimeDelta::hours(1);
        let sale = create_sale(&mut conn, t).unwrap();
        add_goods(&mut conn, sale.id, biogesic, 5, t.date_naive()).unwrap();
        complete_sale(&mut conn, sale.id, t + TimeDelta::minutes(1), t.date_naive()).unwrap();

        let shared = Rc::new(RefCell::new(conn));
        let mut sales_ctrl = SalesController::with_clock(shared.clone(), fixed_now).unwrap();
        let mut pos_ctrl = PosController::with_clock(shared.clone(), fixed_now).unwrap();
        let mut inv_ctrl = InventoryController::with_shared_conn(shared, fixed_now).unwrap();

        assert_eq!(pos_ctrl.snapshot().products[0].sellable_text.as_str(), "5");
        assert_eq!(inv_ctrl.snapshot().products[0].on_hand.as_str(), "5");

        sales_ctrl.open_refund_draft().unwrap();
        let snap = sales_ctrl.snapshot();
        assert_eq!(snap.refund_rows.len(), 1);
        assert_eq!(snap.refund_rows[0].qty_text.as_str(), "0");
        assert_eq!(snap.refund_total_preview.as_str(), "₱0.00");

        assert_eq!(
            sales_ctrl.submit_refund("Wrong item").unwrap_err(),
            "Select at least one item to refund."
        );

        assert_eq!(
            sales_ctrl.set_draft_qty_text(0, "two").unwrap_err(),
            "Refund quantity must be a whole number."
        );
        assert_eq!(
            sales_ctrl.submit_refund("Wrong item").unwrap_err(),
            "Refund quantity must be a whole number."
        );

        assert_eq!(
            sales_ctrl.set_draft_qty_text(0, "6").unwrap_err(),
            "Cannot refund more than 5 remaining unit(s)."
        );

        sales_ctrl.set_draft_qty_text(0, "0").unwrap();
        sales_ctrl.increment_draft_qty(0).unwrap();
        sales_ctrl.increment_draft_qty(0).unwrap();
        assert_eq!(sales_ctrl.refund_total_preview().as_str(), "₱10.00");

        assert_eq!(
            sales_ctrl.submit_refund("   ").unwrap_err(),
            "Refund reason is required."
        );

        let banner = sales_ctrl.submit_refund("Bought wrong strength").unwrap();
        assert_eq!(
            banner.as_str(),
            format!("Refunded ₱10.00 for Sale #{}", sale.id)
        );

        let snap_after_r1 = sales_ctrl.snapshot();
        assert_eq!(snap_after_r1.detail.status_text.as_str(), "Partial Refund");
        assert_eq!(snap_after_r1.detail.refunded_total.as_str(), "₱10.00");
        assert_eq!(snap_after_r1.detail.net_total.as_str(), "₱15.00");
        assert_eq!(snap_after_r1.detail_refunds.len(), 1);
        assert!(snap_after_r1.detail.can_refund);

        // Restored stock visible in POS and Inventory over SharedConn
        pos_ctrl.refresh().unwrap();
        inv_ctrl.refresh().unwrap();
        assert_eq!(pos_ctrl.snapshot().products[0].sellable_text.as_str(), "7");
        assert_eq!(inv_ctrl.snapshot().products[0].on_hand.as_str(), "7");

        // Second refund for remaining 3 units
        sales_ctrl.open_refund_draft().unwrap();
        assert_eq!(
            sales_ctrl.snapshot().refund_rows[0].remaining_text.as_str(),
            "Remaining 3 of 5"
        );
        sales_ctrl.set_draft_qty_text(0, "3").unwrap();
        sales_ctrl.submit_refund("Returned rest").unwrap();

        let snap_after_r2 = sales_ctrl.snapshot();
        assert_eq!(snap_after_r2.detail.status_text.as_str(), "Refunded");
        assert_eq!(snap_after_r2.detail.refunded_total.as_str(), "₱25.00");
        assert_eq!(snap_after_r2.detail.net_total.as_str(), "₱0.00");
        assert!(!snap_after_r2.detail.can_refund);
        assert_eq!(snap_after_r2.detail_refunds.len(), 2);
    }

    #[test]
    fn today_filter_and_timestamps_use_local_offset_across_utc_midnight() {
        let mut conn = open_in_memory().unwrap();
        let biogesic = seed_biogesic(&mut conn, 20);

        // 2026-12-11 23:50 +08:00 (local yesterday)
        let t_yesterday_local = Utc.with_ymd_and_hms(2026, 12, 11, 15, 50, 0).unwrap();
        let s_yday = create_sale(&mut conn, t_yesterday_local).unwrap();
        add_goods(&mut conn, s_yday.id, biogesic, 1, t_yesterday_local.date_naive()).unwrap();
        let s_yday = complete_sale(
            &mut conn,
            s_yday.id,
            t_yesterday_local,
            t_yesterday_local.date_naive(),
        )
        .unwrap();

        // 2026-12-12 07:30 +08:00 (local today before 08:00)
        let t_today_morning = Utc.with_ymd_and_hms(2026, 12, 11, 23, 30, 0).unwrap();
        let s_today = create_sale(&mut conn, t_today_morning).unwrap();
        add_goods(&mut conn, s_today.id, biogesic, 2, t_today_morning.date_naive()).unwrap();
        let s_today = complete_sale(
            &mut conn,
            s_today.id,
            t_today_morning,
            t_today_morning.date_naive(),
        )
        .unwrap();

        fn now_10am_ph() -> DateTime<Utc> {
            // 2026-12-12 10:00 +08:00
            Utc.with_ymd_and_hms(2026, 12, 12, 2, 0, 0).unwrap()
        }

        let tz = crate::time::LocalTz::fixed_east_opt(8 * 3600).unwrap();
        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl =
            SalesController::with_local_clock(shared, Clock::with_tz(now_10am_ph, tz)).unwrap();

        ctrl.set_date_filter_index(0).unwrap();
        let snap = ctrl.snapshot();
        assert_eq!(
            snap.sales.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            vec![format!("Sale #{}", s_today.id)]
        );
        assert_ne!(snap.sales[0].title.as_str(), format!("Sale #{}", s_yday.id));
        assert_eq!(snap.sales[0].completed_at.as_str(), "2026-12-12 07:30");
        assert_eq!(
            snap.detail.completed_at.as_str(),
            "Completed 2026-12-12 07:30"
        );

        ctrl.open_refund_draft().unwrap();
        ctrl.set_draft_qty_text(0, "1").unwrap();
        ctrl.submit_refund("Wrong strength").unwrap();
        let snap_refund = ctrl.snapshot();
        assert_eq!(
            snap_refund.detail_refunds[0].header.as_str(),
            "Refund #1 · 2026-12-12 10:00"
        );
    }
}
