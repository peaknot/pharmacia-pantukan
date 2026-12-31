use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use chrono::{DateTime, Utc};
use pharmacia_core::db::DbError;
use pharmacia_core::db::eload::{list_markups, list_promos};
use pharmacia_core::db::product::{get_product, list_sellable_products};
use pharmacia_core::db::sale::{
    self, add_goods, add_load, cancel_sale, complete_sale, create_sale, get_sale, list_sales,
    pause_sale, remove_goods, remove_load, resolve_load, resume_sale, set_goods_qty,
};
use pharmacia_core::db::stock::list_product_batches;
use pharmacia_core::eload::{
    NetworkMarkup, Promo, PromoFilter, PromoId, PromoStatus, checked_brand_load_price,
};
use pharmacia_core::money::PriceCents;
use pharmacia_core::product::{ProductId, ProductStatus, SellableProduct};
use pharmacia_core::sale::{
    ELoadLineId, LoadKind, LoadOutcome, LoadStatus, NewELoadLine, Sale, SaleFilter, SaleId,
    SaleStatus, SaleStatusKind, SaleSummary, has_pending_loads, has_sent_loads, is_closed,
    is_empty_for_completion, try_compute_total,
};
use pharmacia_core::stock::{expired_qty, next_sellable_expiry, sellable_qty};
use rusqlite::Connection;
use slint::SharedString;

use crate::SharedConn;
use crate::format::{
    CashEvaluation, evaluate_cash, filter_category_from_index, format_subtitle,
    load_brand_from_index, load_brand_label, parse_promo_phone, parse_regular_load_form,
    to_pos_product_row,
};
use crate::time::Clock;
use crate::{
    BadgeTone, CartGoodsRow, CartLoadRow, HeldSaleRow, PosProductRow, PromoOptionRow,
};

#[derive(Debug, Clone, PartialEq)]
pub struct PosSnapshot {
    pub products: Vec<PosProductRow>,
    pub sale_label: SharedString,
    pub sale_status_text: SharedString,
    pub sale_status_tone: BadgeTone,
    pub has_active_sale: bool,
    pub can_hold: bool,
    pub can_cancel: bool,
    pub can_complete: bool,
    pub checkout_hint: SharedString,
    pub goods: Vec<CartGoodsRow>,
    pub loads: Vec<CartLoadRow>,
    pub held_count: i32,
    pub total_text: SharedString,
    pub change_text: SharedString,
    pub change_tone: BadgeTone,
    pub promos: Vec<PromoOptionRow>,
    pub held_sales: Vec<HeldSaleRow>,
}

pub struct PosController {
    conn: SharedConn,
    query: String,
    category_index: i32,
    load_brand_index: i32,
    cash_input: String,
    catalog: Vec<SellableProduct>,
    markups: Vec<NetworkMarkup>,
    all_promos: HashMap<PromoId, Promo>,
    brand_promos: Vec<Promo>,
    current_sale: Option<Sale>,
    cart_products: HashMap<ProductId, SellableProduct>,
    draft_goods_qty: HashMap<ProductId, String>,
    held_summaries: Vec<SaleSummary>,
    startup_banner: Option<(SharedString, BadgeTone)>,
    clock: Clock,
}

impl PosController {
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
            category_index: 0,
            load_brand_index: 0,
            cash_input: String::new(),
            catalog: Vec::new(),
            markups: Vec::new(),
            all_promos: HashMap::new(),
            brand_promos: Vec::new(),
            current_sale: None,
            cart_products: HashMap::new(),
            draft_goods_qty: HashMap::new(),
            held_summaries: Vec::new(),
            startup_banner: None,
            clock,
        };

        {
            let conn_ref = ctrl.conn.borrow();
            let ongoing = list_sales(
                &conn_ref,
                &SaleFilter {
                    statuses: Some(vec![SaleStatusKind::OnGoing]),
                    ..Default::default()
                },
            )?;
            if let Some(newest) = ongoing.first() {
                ctrl.current_sale = get_sale(&conn_ref, newest.id)?;
            }
        }

        if let Some(sale) = ctrl.current_sale.as_ref() {
            let pending_loads = sale
                .loads
                .iter()
                .filter(|l| matches!(l.status, LoadStatus::Pending))
                .count();
            let sent_loads = sale
                .loads
                .iter()
                .filter(|l| matches!(l.status, LoadStatus::Sent { .. }))
                .count();
            let msg = if pending_loads > 0 {
                slint::format!(
                    "Recovered unfinished Sale #{} with pending e-load — check loader phone SMS before resending.",
                    sale.id
                )
            } else if sent_loads > 0 {
                slint::format!(
                    "Recovered unfinished Sale #{} with sent e-load — collect payment and complete sale.",
                    sale.id
                )
            } else {
                slint::format!(
                    "Recovered unfinished Sale #{} — review cart items to complete or cancel.",
                    sale.id
                )
            };
            tracing::info!(
                target: "pharmacia_ui::pos",
                sale_id = sale.id.get(),
                goods_lines = sale.goods.len(),
                sent_loads,
                pending_loads,
                "recovered unfinished ongoing sale",
            );
            ctrl.startup_banner = Some((msg, BadgeTone::Warn));
        }

        ctrl.refresh()?;
        Ok(ctrl)
    }

    pub fn take_startup_banner(&mut self) -> Option<(SharedString, BadgeTone)> {
        self.startup_banner.take()
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn category_index(&self) -> i32 {
        self.category_index
    }

    pub fn load_brand_index(&self) -> i32 {
        self.load_brand_index
    }

    pub fn cash_input(&self) -> &str {
        &self.cash_input
    }

    pub fn set_query(&mut self, query: String) -> Result<(), DbError> {
        self.query = query;
        self.refresh()
    }

    pub fn set_category_index(&mut self, index: i32) -> Result<(), DbError> {
        self.category_index = index;
        self.refresh()
    }

    pub fn clear_filters(&mut self) -> Result<(), DbError> {
        self.query.clear();
        self.category_index = 0;
        self.refresh()
    }

    pub fn set_load_brand_index(&mut self, index: i32) -> Result<(), String> {
        load_brand_from_index(index)?;
        self.load_brand_index = index;
        self.sync_brand_promos();
        Ok(())
    }

    pub fn set_cash_input(&mut self, cash: String) {
        self.cash_input = cash;
    }

    pub fn regular_price_preview(&self, amount_raw: &str) -> SharedString {
        let cleaned = amount_raw.trim().strip_prefix('₱').unwrap_or(amount_raw).trim();
        let Some(amount) = PriceCents::try_from(cleaned)
            .ok()
            .filter(|&a| a > PriceCents::ZERO)
        else {
            return "—".into();
        };
        let Ok(brand) = load_brand_from_index(self.load_brand_index) else {
            return "—".into();
        };
        checked_brand_load_price(&self.markups, brand, amount)
            .map_or_else(|| "—".into(), |p| p.to_string().into())
    }

    pub fn load_summary_for_row(&self, row: usize) -> Option<SharedString> {
        let sale = self.current_sale.as_ref()?;
        let line = sale.loads.get(row)?;
        let brand = load_brand_label(line.brand);
        let desc = self.describe_load_kind(line.kind);
        Some(slint::format!(
            "{brand} · {desc} → {} ({})",
            line.recipient,
            line.price
        ))
    }

    pub fn refresh(&mut self) -> Result<(), DbError> {
        let today = self.clock.today();
        let trimmed = self.query.trim();
        let query_opt = (!trimmed.is_empty()).then_some(trimmed);
        let category = filter_category_from_index(self.category_index);

        {
            let conn = self.conn.borrow();
            self.catalog = list_sellable_products(&conn, query_opt, category, today)?;
            self.markups = list_markups(&conn)?;

            let promos = list_promos(
                &conn,
                &PromoFilter {
                    brand: None,
                    status: None,
                    query: None,
                },
            )?;
            self.all_promos = promos.into_iter().map(|p| (p.id, p)).collect();

            if let Some(sale) = self.current_sale.as_ref() {
                self.current_sale = get_sale(&conn, sale.id)?;
            }

            let current_id = self.current_sale.as_ref().map(|s| s.id);
            let open_sales = list_sales(
                &conn,
                &SaleFilter {
                    statuses: Some(vec![SaleStatusKind::OnGoing, SaleStatusKind::Paused]),
                    ..Default::default()
                },
            )?;
            self.held_summaries = open_sales
                .into_iter()
                .filter(|summary| Some(summary.id) != current_id)
                .collect();

            self.cart_products.clear();
            if let Some(sale) = self.current_sale.as_ref() {
                for line in &sale.goods {
                    if let Some(item) = self.catalog.iter().find(|p| p.product.id == line.product_id) {
                        self.cart_products.insert(line.product_id, item.clone());
                    } else if let Some(with_stock) = get_product(&conn, line.product_id, today)? {
                        let batches = list_product_batches(&conn, line.product_id)?;
                        let sellable = SellableProduct {
                            product: with_stock.product,
                            unit_cost: with_stock.unit_cost,
                            price: with_stock.price,
                            sellable_on_hand: sellable_qty(&batches, line.product_id, today),
                            expired_on_hand: expired_qty(&batches, line.product_id, today),
                            next_sellable_expiry: next_sellable_expiry(
                                &batches,
                                line.product_id,
                                today,
                            ),
                        };
                        self.cart_products.insert(line.product_id, sellable);
                    }
                }
            }
        }

        self.sync_brand_promos();
        Ok(())
    }

    pub fn add_product_row(&mut self, row: usize) -> Result<(), String> {
        let item = self
            .catalog
            .get(row)
            .ok_or_else(|| "Select a valid product row.".to_owned())?
            .clone();

        if item.sellable_on_hand == 0 || item.price.is_none() {
            return Err(format!("{} has no sellable stock.", item.product.name));
        }

        let existing_qty = self
            .current_sale
            .as_ref()
            .and_then(|s| s.goods.iter().find(|g| g.product_id == item.product.id))
            .map_or(0, |g| g.qty);
        if existing_qty >= item.sellable_on_hand {
            return Err(format!(
                "Only {} sellable units of {} available.",
                item.sellable_on_hand, item.product.name
            ));
        }

        let sale_id = self.ensure_open_sale()?;
        let today = self.clock.today();
        let updated = {
            let mut conn = self.conn.borrow_mut();
            add_goods(&mut conn, sale_id, item.product.id, 1, today).map_err(|e| e.to_string())?
        };
        self.current_sale = Some(updated);
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn has_goods_row(&self, row: usize) -> bool {
        self.current_sale
            .as_ref()
            .is_some_and(|s| row < s.goods.len())
    }

    pub fn add_first_sellable_match(&mut self) -> Result<SharedString, String> {
        if self.query.trim().is_empty() {
            return Err("Type a product search before pressing Enter to add.".to_owned());
        }
        let Some((row, item)) = self
            .catalog
            .iter()
            .enumerate()
            .find(|(_, item)| item.sellable_on_hand > 0 && item.price.is_some())
        else {
            return Err("No sellable matching product to add.".to_owned());
        };
        let name = item.product.name.clone();
        self.add_product_row(row)?;
        Ok(slint::format!("Added {name}"))
    }

    pub fn edit_goods_row_qty_draft(&mut self, row: usize, raw: &str) {
        let Some(sale) = self.current_sale.as_ref() else {
            return;
        };
        let Some(line) = sale.goods.get(row) else {
            return;
        };
        if raw == line.qty.to_string() {
            self.draft_goods_qty.remove(&line.product_id);
        } else {
            self.draft_goods_qty.insert(line.product_id, raw.to_owned());
        }
    }

    pub fn flush_goods_qty_drafts(&mut self) -> Result<(), String> {
        if self.draft_goods_qty.is_empty() {
            return Ok(());
        }
        let Some(sale) = self.current_sale.as_ref() else {
            self.draft_goods_qty.clear();
            return Ok(());
        };
        if sale.status == SaleStatus::Paused {
            return Err("Sale is paused; resume before editing.".to_owned());
        }
        let sale_id = sale.id;
        self.draft_goods_qty
            .retain(|pid, _| sale.goods.iter().any(|g| g.product_id == *pid));
        let pending: Vec<(ProductId, u32, String)> = sale
            .goods
            .iter()
            .filter_map(|line| {
                self.draft_goods_qty
                    .get(&line.product_id)
                    .map(|raw| (line.product_id, line.qty, raw.clone()))
            })
            .collect();
        for (product_id, current_qty, raw) in pending {
            let qty: u32 = raw
                .trim()
                .parse()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| "Quantity must be a whole number greater than zero.".to_owned())?;
            if qty != current_qty {
                self.apply_goods_qty(sale_id, product_id, qty)?;
            }
            self.draft_goods_qty.remove(&product_id);
        }
        Ok(())
    }

    pub fn increment_goods_row(&mut self, row: usize) -> Result<(), String> {
        let (sale_id, product_id, qty) = self.goods_line_target(row)?;
        let next_qty = qty
            .checked_add(1)
            .ok_or_else(|| "Quantity overflow.".to_owned())?;
        self.apply_goods_qty(sale_id, product_id, next_qty)?;
        self.draft_goods_qty.remove(&product_id);
        Ok(())
    }

    pub fn decrement_goods_row(&mut self, row: usize) -> Result<(), String> {
        let (sale_id, product_id, qty) = self.goods_line_target(row)?;
        if qty <= 1 {
            let updated = {
                let mut conn = self.conn.borrow_mut();
                remove_goods(&mut conn, sale_id, product_id).map_err(|e| e.to_string())?
            };
            self.current_sale = Some(updated);
            self.draft_goods_qty.remove(&product_id);
            self.refresh().map_err(|e| e.to_string())
        } else {
            let updated = {
                let mut conn = self.conn.borrow_mut();
                set_goods_qty(&mut conn, sale_id, product_id, qty - 1)
                    .map_err(|e| e.to_string())?
            };
            self.current_sale = Some(updated);
            self.draft_goods_qty.remove(&product_id);
            self.refresh().map_err(|e| e.to_string())
        }
    }

    pub fn set_goods_row_qty(&mut self, row: usize, qty_raw: &str) -> Result<(), String> {
        let (sale_id, product_id, _) = self.goods_line_target(row)?;
        self.draft_goods_qty.insert(product_id, qty_raw.to_owned());
        let qty: u32 = qty_raw
            .trim()
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| "Quantity must be a whole number greater than zero.".to_owned())?;
        self.apply_goods_qty(sale_id, product_id, qty)?;
        self.draft_goods_qty.remove(&product_id);
        Ok(())
    }

    pub fn remove_goods_row(&mut self, row: usize) -> Result<(), String> {
        let (sale_id, product_id, _) = self.goods_line_target(row)?;
        let updated = {
            let mut conn = self.conn.borrow_mut();
            remove_goods(&mut conn, sale_id, product_id).map_err(|e| e.to_string())?
        };
        self.current_sale = Some(updated);
        self.draft_goods_qty.remove(&product_id);
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn add_regular_load(&mut self, phone_raw: &str, amount_raw: &str) -> Result<(), String> {
        let (brand, recipient, amount) =
            parse_regular_load_form(self.load_brand_index, phone_raw, amount_raw)?;

        let sale_id = self.ensure_open_sale()?;
        let updated = {
            let mut conn = self.conn.borrow_mut();
            add_load(
                &mut conn,
                sale_id,
                NewELoadLine {
                    brand,
                    kind: LoadKind::Regular { amount },
                    recipient,
                },
            )
            .map_err(|e| e.to_string())?
        };
        self.current_sale = Some(updated);
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn add_promo_load(&mut self, promo_row: usize, phone_raw: &str) -> Result<(), String> {
        let promo = self
            .brand_promos
            .get(promo_row)
            .ok_or_else(|| "Select a promo first.".to_owned())?
            .clone();
        let recipient = parse_promo_phone(phone_raw)?;

        let sale_id = self.ensure_open_sale()?;
        let updated = {
            let mut conn = self.conn.borrow_mut();
            add_load(
                &mut conn,
                sale_id,
                NewELoadLine {
                    brand: promo.brand,
                    kind: LoadKind::Promo(promo.id),
                    recipient,
                },
            )
            .map_err(|e| e.to_string())?
        };
        self.current_sale = Some(updated);
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn resolve_load_sent(&mut self, row: usize, ref_raw: &str) -> Result<(), String> {
        let (sale_id, line_id) = self.load_line_target(row)?;
        let trimmed = ref_raw.trim();
        let reference = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        let now = self.clock.now_utc();
        let updated = {
            let mut conn = self.conn.borrow_mut();
            resolve_load(
                &mut conn,
                sale_id,
                line_id,
                LoadOutcome::Sent { reference },
                now,
            )
            .map_err(|e| e.to_string())?
        };
        self.current_sale = Some(updated);
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn resolve_load_failed(&mut self, row: usize) -> Result<(), String> {
        let (sale_id, line_id) = self.load_line_target(row)?;
        let now = self.clock.now_utc();
        let updated = {
            let mut conn = self.conn.borrow_mut();
            resolve_load(&mut conn, sale_id, line_id, LoadOutcome::Failed, now)
                .map_err(|e| e.to_string())?
        };
        self.current_sale = Some(updated);
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn remove_load_row(&mut self, row: usize) -> Result<(), String> {
        let (sale_id, line_id) = self.load_line_target(row)?;
        let updated = {
            let mut conn = self.conn.borrow_mut();
            remove_load(&mut conn, sale_id, line_id).map_err(|e| e.to_string())?
        };
        self.current_sale = Some(updated);
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn hold_current_sale(&mut self) -> Result<(), String> {
        self.flush_goods_qty_drafts()?;
        let sale = self
            .current_sale
            .as_ref()
            .ok_or_else(|| "No active sale to hold.".to_owned())?;
        if sale.goods.is_empty() && sale.loads.is_empty() {
            return Err("Add an item or e-load before holding a sale.".to_owned());
        }
        {
            let mut conn = self.conn.borrow_mut();
            pause_sale(&mut conn, sale.id).map_err(|e| e.to_string())?;
        }
        self.current_sale = None;
        self.draft_goods_qty.clear();
        self.cash_input.clear();
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn resume_held_row(&mut self, row: usize) -> Result<(), String> {
        let summary = self
            .held_summaries
            .get(row)
            .ok_or_else(|| "Select a valid held sale.".to_owned())?
            .clone();

        if self.current_sale.as_ref().is_some_and(|s| s.id == summary.id) {
            return Ok(());
        }

        self.park_current_sale()?;

        let loaded = {
            let mut conn = self.conn.borrow_mut();
            match summary.status {
                SaleStatus::Paused => resume_sale(&mut conn, summary.id).map_err(|e| e.to_string())?,
                SaleStatus::OnGoing => get_sale(&conn, summary.id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("sale {} not found", summary.id))?,
                _ => return Err("Only ongoing or paused sales can be resumed.".to_owned()),
            }
        };
        self.current_sale = Some(loaded);
        self.cash_input.clear();
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn cancel_current_sale(&mut self) -> Result<(), String> {
        let sale = self
            .current_sale
            .as_ref()
            .ok_or_else(|| "No active sale to cancel.".to_owned())?;
        let now = self.clock.now_utc();
        {
            let mut conn = self.conn.borrow_mut();
            cancel_sale(&mut conn, sale.id, now).map_err(|e| e.to_string())?;
        }
        self.current_sale = None;
        self.draft_goods_qty.clear();
        self.cash_input.clear();
        self.refresh().map_err(|e| e.to_string())
    }

    pub fn complete_current_sale(&mut self) -> Result<SharedString, String> {
        self.flush_goods_qty_drafts()?;
        let sale = self
            .current_sale
            .as_ref()
            .ok_or_else(|| "Add at least one product or e-load first.".to_owned())?;
        let total = try_compute_total(sale)
            .ok_or_else(|| "Sale total exceeds maximum supported amount.".to_owned())?;

        let change = match evaluate_cash(total, &self.cash_input) {
            CashEvaluation::Exact => None,
            CashEvaluation::Change(c) => Some(c),
            CashEvaluation::Short(s) => return Err(format!("Cash received is short by {s}.")),
            CashEvaluation::Invalid(msg) => return Err(msg),
        };

        let now = self.clock.now_utc();
        let today = self.clock.tz().date(now);
        let completed = {
            let mut conn = self.conn.borrow_mut();
            complete_sale(&mut conn, sale.id, now, today).map_err(|e| e.to_string())?
        };

        self.current_sale = None;
        self.draft_goods_qty.clear();
        self.cash_input.clear();
        self.refresh().map_err(|e| e.to_string())?;

        let banner = match change {
            Some(c) => slint::format!("Completed Sale #{} ({total}, change {c})", completed.id),
            None => slint::format!("Completed Sale #{} ({total})", completed.id),
        };
        Ok(banner)
    }

    pub fn sellable_on_hand(&self, product_name: &str) -> Option<u32> {
        self.catalog
            .iter()
            .find(|item| item.product.name == product_name)
            .map(|item| item.sellable_on_hand)
    }

    pub fn sellable_on_hand_at(&self, row: usize) -> Option<u32> {
        self.catalog.get(row).map(|item| item.sellable_on_hand)
    }

    pub fn active_exit_prompt(&self) -> Option<SharedString> {
        let sale = self.current_sale.as_ref()?;
        if sale.goods.is_empty() && sale.loads.is_empty() {
            return None;
        }
        if has_pending_loads(sale) {
            Some(slint::format!(
                "Sale #{} has a pending e-load in the cart. It stays saved and will resume next time you open the app.",
                sale.id
            ))
        } else {
            Some(slint::format!(
                "Sale #{} is still open in the cart. Your items stay saved and will resume next time you open the app.",
                sale.id
            ))
        }
    }

    pub fn snapshot(&self) -> PosSnapshot {
        let products = self.catalog.iter().map(to_pos_product_row).collect();

        let sale = self.current_sale.as_ref();
        let has_active_sale = sale.is_some();
        let sale_label = match sale {
            Some(s) => slint::format!("Sale #{}", s.id),
            None => "New Sale".into(),
        };
        let (sale_status_text, sale_status_tone) = match sale.map(|s| s.status) {
            None | Some(SaleStatus::New) => ("Ready".into(), BadgeTone::Neutral),
            Some(SaleStatus::OnGoing) => ("Ongoing".into(), BadgeTone::Good),
            Some(SaleStatus::Paused) => ("Paused".into(), BadgeTone::Warn),
            Some(SaleStatus::Completed { .. }) => ("Completed".into(), BadgeTone::Good),
            Some(SaleStatus::Cancelled { .. }) => ("Cancelled".into(), BadgeTone::Muted),
        };

        let goods: Vec<CartGoodsRow> = sale
            .map(|s| {
                s.goods
                    .iter()
                    .map(|line| {
                        let meta = self.cart_products.get(&line.product_id);
                        let (name, subtitle, can_increment) = match meta {
                            Some(item) => (
                                SharedString::from(item.product.name.as_str()),
                                format_subtitle(&item.product),
                                item.product.status == ProductStatus::Active
                                    && line.qty < item.sellable_on_hand,
                            ),
                            None => (
                                slint::format!("Product #{}", line.product_id),
                                SharedString::new(),
                                false,
                            ),
                        };
                        let line_total = line
                            .unit_price
                            .checked_mul(line.qty)
                            .map_or_else(|| "Overflow".into(), |p| p.to_string().into());
                        let qty_text = self
                            .draft_goods_qty
                            .get(&line.product_id)
                            .map_or_else(|| slint::format!("{}", line.qty), |raw| raw.as_str().into());
                        CartGoodsRow {
                            name,
                            subtitle,
                            unit_price: line.unit_price.to_string().into(),
                            qty_text,
                            line_total,
                            can_increment,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let loads: Vec<CartLoadRow> = sale
            .map(|s| {
                s.loads
                    .iter()
                    .map(|line| {
                        let (status_text, status_tone, is_pending, is_failed) = match &line.status {
                            LoadStatus::Pending => ("PENDING".into(), BadgeTone::Warn, true, false),
                            LoadStatus::Sent {
                                reference: Some(r), ..
                            } => (slint::format!("SENT · {r}"), BadgeTone::Good, false, false),
                            LoadStatus::Sent {
                                reference: None, ..
                            } => ("SENT".into(), BadgeTone::Good, false, false),
                            LoadStatus::Failed { .. } => {
                                ("FAILED".into(), BadgeTone::Danger, false, true)
                            }
                        };
                        CartLoadRow {
                            brand_label: load_brand_label(line.brand).into(),
                            description: self.describe_load_kind(line.kind),
                            recipient: line.recipient.as_str().into(),
                            price: line.price.to_string().into(),
                            status_text,
                            status_tone,
                            is_pending,
                            is_failed,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let total = sale
            .and_then(try_compute_total)
            .unwrap_or(PriceCents::ZERO);
        let cash_eval = evaluate_cash(total, &self.cash_input);
        let (change_text, change_tone, cash_ok) = match &cash_eval {
            CashEvaluation::Exact => ("Exact cash".into(), BadgeTone::Neutral, true),
            CashEvaluation::Change(c) => (c.to_string().into(), BadgeTone::Good, true),
            CashEvaluation::Short(s) => (slint::format!("Short {s}"), BadgeTone::Danger, false),
            CashEvaluation::Invalid(_) => ("Invalid cash".into(), BadgeTone::Danger, false),
        };

        let has_lines = sale.is_some_and(|s| !s.goods.is_empty() || !s.loads.is_empty());
        let can_hold = sale.is_some_and(|s| s.status == SaleStatus::OnGoing && has_lines);
        let can_cancel =
            sale.is_some_and(|s| !is_closed(s) && !has_sent_loads(s));

        let (can_complete, checkout_hint) = match sale {
            None => (false, SharedString::new()),
            Some(s) if s.goods.is_empty() && s.loads.is_empty() => (false, SharedString::new()),
            Some(s) if s.status == SaleStatus::Paused => {
                (false, "Resume paused sale before completing.".into())
            }
            Some(s) if has_pending_loads(s) => {
                (false, "Resolve pending e-loads before completing.".into())
            }
            Some(s) if is_empty_for_completion(s) => (
                false,
                "Add a product or a sent e-load before completing.".into(),
            ),
            Some(_) if !cash_ok => {
                let hint = match cash_eval {
                    CashEvaluation::Short(s) => slint::format!("Cash received is short by {s}."),
                    CashEvaluation::Invalid(msg) => msg.into(),
                    _ => SharedString::new(),
                };
                (false, hint)
            }
            Some(_) => (true, SharedString::new()),
        };

        let promos = self
            .brand_promos
            .iter()
            .map(|p| PromoOptionRow {
                code: p.code.as_str().into(),
                description: p.description.as_deref().unwrap_or_default().into(),
                load_amount: p.load_amount.to_string().into(),
                price: checked_brand_load_price(&self.markups, p.brand, p.load_amount)
                    .map_or_else(|| "—".into(), |price| price.to_string().into()),
            })
            .collect();

        let held_sales: Vec<HeldSaleRow> = self
            .held_summaries
            .iter()
            .map(|summary| {
                let (status_text, status_tone) = match summary.status {
                    SaleStatus::Paused => ("Paused".into(), BadgeTone::Warn),
                    SaleStatus::OnGoing => ("Ongoing".into(), BadgeTone::Good),
                    _ => ("Open".into(), BadgeTone::Neutral),
                };
                HeldSaleRow {
                    title: slint::format!("Sale #{}", summary.id),
                    summary: slint::format!(
                        "{} goods · {} loads",
                        summary.goods_lines,
                        summary.load_lines
                    ),
                    total: summary.total.to_string().into(),
                    status_text,
                    status_tone,
                }
            })
            .collect();

        let held_count = i32::try_from(held_sales.len()).unwrap_or(i32::MAX);

        PosSnapshot {
            products,
            sale_label,
            sale_status_text,
            sale_status_tone,
            has_active_sale,
            can_hold,
            can_cancel,
            can_complete,
            checkout_hint,
            goods,
            loads,
            held_count,
            total_text: total.to_string().into(),
            change_text,
            change_tone,
            promos,
            held_sales,
        }
    }

    fn ensure_open_sale(&mut self) -> Result<SaleId, String> {
        if let Some(sale) = self.current_sale.as_ref() {
            return Ok(sale.id);
        }
        let now = self.clock.now_utc();
        let created = {
            let mut conn = self.conn.borrow_mut();
            create_sale(&mut conn, now).map_err(|e| e.to_string())?
        };
        let id = created.id;
        self.current_sale = Some(created);
        Ok(id)
    }

    fn park_current_sale(&mut self) -> Result<(), String> {
        let Some(sale) = self.current_sale.take() else {
            self.draft_goods_qty.clear();
            return Ok(());
        };
        let mut conn = self.conn.borrow_mut();
        match sale.status {
            SaleStatus::OnGoing if !sale.goods.is_empty() || !sale.loads.is_empty() => {
                pause_sale(&mut conn, sale.id).map_err(|e| e.to_string())?;
            }
            SaleStatus::New | SaleStatus::OnGoing => {
                cancel_sale(&mut conn, sale.id, self.clock.now_utc()).map_err(|e| e.to_string())?;
            }
            SaleStatus::Paused | SaleStatus::Completed { .. } | SaleStatus::Cancelled { .. } => {}
        }
        self.draft_goods_qty.clear();
        Ok(())
    }

    fn goods_line_target(&self, row: usize) -> Result<(SaleId, ProductId, u32), String> {
        let sale = self
            .current_sale
            .as_ref()
            .ok_or_else(|| "No active sale.".to_owned())?;
        let line = sale
            .goods
            .get(row)
            .ok_or_else(|| "Product line not found in cart.".to_owned())?;
        Ok((sale.id, line.product_id, line.qty))
    }

    fn load_line_target(&self, row: usize) -> Result<(SaleId, ELoadLineId), String> {
        let sale = self
            .current_sale
            .as_ref()
            .ok_or_else(|| "No active sale.".to_owned())?;
        let line = sale
            .loads
            .get(row)
            .ok_or_else(|| "E-load line not found in cart.".to_owned())?;
        Ok((sale.id, line.id))
    }

    fn apply_goods_qty(
        &mut self,
        sale_id: SaleId,
        product_id: ProductId,
        qty: u32,
    ) -> Result<(), String> {
        if let Some(item) = self.cart_products.get(&product_id) {
            if item.product.status != ProductStatus::Active {
                return Err(format!("{} is inactive.", item.product.name));
            }
            if qty > item.sellable_on_hand {
                return Err(format!(
                    "Only {} sellable units of {} available.",
                    item.sellable_on_hand, item.product.name
                ));
            }
        }
        let updated = {
            let mut conn = self.conn.borrow_mut();
            sale::set_goods_qty(&mut conn, sale_id, product_id, qty).map_err(|e| e.to_string())?
        };
        self.current_sale = Some(updated);
        self.refresh().map_err(|e| e.to_string())
    }

    fn sync_brand_promos(&mut self) {
        let Ok(brand) = load_brand_from_index(self.load_brand_index) else {
            self.brand_promos.clear();
            return;
        };
        let mut promos: Vec<Promo> = self
            .all_promos
            .values()
            .filter(|p| p.status == PromoStatus::Active && p.brand == brand)
            .cloned()
            .collect();
        promos.sort_by(|a, b| {
            a.code
                .to_ascii_lowercase()
                .cmp(&b.code.to_ascii_lowercase())
                .then_with(|| a.id.get().cmp(&b.id.get()))
        });
        self.brand_promos = promos;
    }

    fn describe_load_kind(&self, kind: LoadKind) -> SharedString {
        match kind {
            LoadKind::Regular { amount } => slint::format!("Regular {amount}"),
            LoadKind::Promo(promo_id) => match self.all_promos.get(&promo_id) {
                Some(promo) => slint::format!("Promo {}", promo.code),
                None => slint::format!("Promo #{promo_id}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use pharmacia_core::db::open_in_memory;
    use pharmacia_core::db::product::{create_product, get_product, update_product};
    use pharmacia_core::db::sale::{add_load, create_sale, pause_sale, resolve_load};
    use pharmacia_core::db::stock::receive_stock_batch;
    use pharmacia_core::eload::{LoadBrand, PhoneNumber};
    use pharmacia_core::money::{MarkupRate, PriceCents};
    use pharmacia_core::product::{Category, NewProduct, Product, ProductStatus};
    use pharmacia_core::sale::{LoadKind, LoadOutcome, NewELoadLine};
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
    fn startup_recovers_open_ongoing_sale_with_sent_load_and_handles_hold_resume() {
        let mut conn = open_in_memory().unwrap();
        seed_demo_if_empty(&mut conn, fixed_now()).unwrap();

        let sale = create_sale(&mut conn, fixed_now()).unwrap();
        let sale = add_load(
            &mut conn,
            sale.id,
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
            sale.id,
            sale.loads[0].id,
            LoadOutcome::Sent {
                reference: Some("SM1".into()),
            },
            fixed_now(),
        )
        .unwrap();

        let mut paused_other = create_sale(&mut conn, fixed_now()).unwrap();
        paused_other = add_load(
            &mut conn,
            paused_other.id,
            NewELoadLine {
                brand: LoadBrand::Globe,
                kind: LoadKind::Regular {
                    amount: cents("20.00"),
                },
                recipient: PhoneNumber::parse("09171234567").unwrap(),
            },
        )
        .unwrap();
        pause_sale(&mut conn, paused_other.id).unwrap();

        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();
        let snap = ctrl.snapshot();
        assert!(snap.has_active_sale);
        assert_eq!(snap.loads.len(), 1);
        assert_eq!(snap.loads[0].status_text, "SENT · SM1");
        assert!(!snap.can_cancel);
        assert!(snap.can_complete);
        assert_eq!(snap.held_count, 1);

        // Hold current sale parks and clears the active cart -> Resume held sale.
        ctrl.hold_current_sale().unwrap();
        let fresh = ctrl.snapshot();
        assert!(!fresh.has_active_sale);
        assert_eq!(fresh.held_count, 2);

        ctrl.resume_held_row(0).unwrap();
        assert!(ctrl.snapshot().has_active_sale);
    }

    #[test]
    fn sellable_stock_caps_pos_add_and_blocks_expired_only_items() {
        let mut conn = open_in_memory().unwrap();
        let today = fixed_now().date_naive();
        seed_demo_if_empty(&mut conn, fixed_now()).unwrap();

        let mixed = create_product(
            &mut conn,
            NewProduct {
                name: "Zinc Tab".into(),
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
                product_id: mixed.id,
                qty_received: 4,
                total_cost: cents("40.00"),
                expiry: Some(today.pred_opt().unwrap()),
                received_at: fixed_now(),
            },
        )
        .unwrap();
        receive_stock_batch(
            &mut conn,
            NewStockBatch {
                product_id: mixed.id,
                qty_received: 3,
                total_cost: cents("30.00"),
                expiry: Some(today.succ_opt().unwrap()),
                received_at: fixed_now(),
            },
        )
        .unwrap();

        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();

        let amox_idx = ctrl
            .snapshot()
            .products
            .iter()
            .position(|p| p.name == "Amoxicillin")
            .unwrap();
        assert!(!ctrl.snapshot().products[amox_idx].can_add);
        assert!(ctrl.add_product_row(amox_idx).is_err());

        let zinc_idx = ctrl
            .snapshot()
            .products
            .iter()
            .position(|p| p.name == "Zinc Tab")
            .unwrap();
        ctrl.add_product_row(zinc_idx).unwrap();
        ctrl.increment_goods_row(0).unwrap();
        ctrl.increment_goods_row(0).unwrap();
        assert!(!ctrl.snapshot().goods[0].can_increment);
        assert!(ctrl.increment_goods_row(0).is_err());
        assert!(ctrl.set_goods_row_qty(0, "4").is_err());
    }

    #[test]
    fn deactivated_product_can_be_removed_or_decremented_to_zero_while_complete_fails() {
        let mut conn = open_in_memory().unwrap();
        let prod = create_product(
            &mut conn,
            NewProduct {
                name: "Saline".into(),
                size: None,
                markup: pct("50"),
                price_override: Some(cents("25.00")),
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
                total_cost: cents("50.00"),
                expiry: None,
                received_at: fixed_now(),
            },
        )
        .unwrap();

        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = PosController::with_clock(shared.clone(), fixed_now).unwrap();
        ctrl.add_product_row(0).unwrap();

        update_product(
            &mut shared.borrow_mut(),
            Product {
                status: ProductStatus::Inactive,
                ..prod.clone()
            },
        )
        .unwrap();
        ctrl.refresh().unwrap();

        assert!(ctrl.complete_current_sale().is_err());
        assert!(!ctrl.snapshot().goods[0].can_increment);
        assert!(ctrl.increment_goods_row(0).is_err());
        assert_eq!(ctrl.snapshot().goods.len(), 1);
        // Decrementing from qty == 1 delegates to remove_goods and succeeds even when inactive.
        ctrl.decrement_goods_row(0).unwrap();
        assert!(ctrl.snapshot().goods.is_empty());

        // Re-activate, add qty 2, deactivate again -> remove_goods_row recovers cleanly.
        update_product(
            &mut shared.borrow_mut(),
            Product {
                status: ProductStatus::Active,
                ..prod.clone()
            },
        )
        .unwrap();
        ctrl.refresh().unwrap();
        ctrl.add_product_row(0).unwrap();
        ctrl.increment_goods_row(0).unwrap();
        update_product(
            &mut shared.borrow_mut(),
            Product {
                status: ProductStatus::Inactive,
                ..prod
            },
        )
        .unwrap();
        ctrl.refresh().unwrap();
        ctrl.remove_goods_row(0).unwrap();
        assert!(ctrl.snapshot().goods.is_empty());

        ctrl.cancel_current_sale().unwrap();
    }

    #[test]
    fn pending_sent_and_failed_loads_enforce_completion_cancellation_and_totals() {
        let mut conn = open_in_memory().unwrap();
        seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();

        assert_eq!(ctrl.regular_price_preview("50"), "₱52.00");
        ctrl.add_regular_load("09181234567", "50").unwrap();
        ctrl.set_load_brand_index(2).unwrap();
        ctrl.add_promo_load(0, "09171234567").unwrap();

        let pending_snap = ctrl.snapshot();
        assert!(!pending_snap.can_complete);
        assert!(pending_snap.can_cancel);
        assert_eq!(pending_snap.total_text, "₱104.00");
        assert!(ctrl.complete_current_sale().is_err());

        ctrl.resolve_load_sent(0, "REF-100").unwrap();
        ctrl.resolve_load_failed(1).unwrap();
        let resolved_snap = ctrl.snapshot();
        assert!(resolved_snap.can_complete);
        assert!(!resolved_snap.can_cancel);
        assert_eq!(resolved_snap.total_text, "₱52.00");
        assert!(resolved_snap.loads[1].is_failed);
        assert!(ctrl.cancel_current_sale().is_err());

        let msg = ctrl.complete_current_sale().unwrap();
        assert!(msg.contains("₱52.00"));
        assert!(!ctrl.snapshot().has_active_sale);
    }

    #[test]
    fn cash_validation_and_fefo_checkout_update_sellable_stock() {
        let mut conn = open_in_memory().unwrap();
        seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();

        let para_idx = ctrl
            .snapshot()
            .products
            .iter()
            .position(|p| p.name == "Paracetamol")
            .unwrap();
        assert_eq!(ctrl.sellable_on_hand("Paracetamol"), Some(35));

        ctrl.add_product_row(para_idx).unwrap();
        ctrl.increment_goods_row(0).unwrap();

        ctrl.set_cash_input("abc".into());
        assert!(!ctrl.snapshot().can_complete);
        assert!(ctrl.complete_current_sale().is_err());

        ctrl.set_cash_input("5".into());
        assert_eq!(ctrl.snapshot().change_text, "Short ₱5.00");
        assert!(!ctrl.snapshot().can_complete);
        assert!(ctrl.complete_current_sale().is_err());

        ctrl.set_cash_input("20".into());
        assert_eq!(ctrl.snapshot().change_text, "₱10.00");
        assert!(ctrl.snapshot().can_complete);
        let msg = ctrl.complete_current_sale().unwrap();
        assert!(msg.contains("change ₱10.00"));

        assert_eq!(ctrl.sellable_on_hand("Paracetamol"), Some(33));
    }

    #[test]
    fn higher_cost_batch_received_mid_sale_preserves_cart_line_unit_price() {
        let mut conn = open_in_memory().unwrap();
        let today = fixed_now().date_naive();
        let prod = create_product(
            &mut conn,
            NewProduct {
                name: "Vitamin C".into(),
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
                product_id: prod.id,
                qty_received: 5,
                total_cost: cents("20.00"),
                expiry: None,
                received_at: fixed_now(),
            },
        )
        .unwrap();

        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = PosController::with_clock(shared.clone(), fixed_now).unwrap();
        ctrl.add_product_row(0).unwrap();
        assert_eq!(ctrl.snapshot().goods[0].unit_price, "₱6.00");

        receive_stock_batch(
            &mut shared.borrow_mut(),
            NewStockBatch {
                product_id: prod.id,
                qty_received: 5,
                total_cost: cents("50.00"),
                expiry: None,
                received_at: fixed_now(),
            },
        )
        .unwrap();
        ctrl.refresh().unwrap();

        let snap = ctrl.snapshot();
        assert_eq!(
            get_product(&shared.borrow(), prod.id, today)
                .unwrap()
                .unwrap()
                .price,
            Some(cents("15.00"))
        );
        assert_eq!(snap.products[0].price, "₱15.00");
        assert_eq!(snap.goods[0].unit_price, "₱6.00");
        assert_eq!(snap.total_text, "₱6.00");
    }

    #[test]
    fn local_midnight_blocks_batch_expired_in_local_tz_before_utc_midnight() {
        use chrono::NaiveDate;
        use pharmacia_core::stock::NewStockBatch;

        fn now_0730_ph() -> DateTime<Utc> {
            // 2026-12-12 07:30 +08:00 (still 2026-12-11 in UTC)
            Utc.with_ymd_and_hms(2026, 12, 11, 23, 30, 0).unwrap()
        }

        let mut conn = open_in_memory().unwrap();
        let prod = create_product(
            &mut conn,
            NewProduct {
                name: "Amoxicillin".into(),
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
            PosController::with_local_clock(shared, Clock::with_tz(now_0730_ph, tz)).unwrap();

        let snap = ctrl.snapshot();
        assert_eq!(ctrl.sellable_on_hand_at(0), Some(0));
        assert!(!snap.products[0].can_add);
        let err = ctrl.add_product_row(0).unwrap_err();
        assert!(err.contains("no sellable stock"), "unexpected err: {err}");
    }

    #[test]
    fn startup_recovery_banner_distinguishes_pending_load_sent_load_and_goods_only_sales() {
        // 1. Clean DB (plus a paused sale) has no startup recovery banner.
        {
            let mut conn = open_in_memory().unwrap();
            seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
            let paused = create_sale(&mut conn, fixed_now()).unwrap();
            let paused = add_load(
                &mut conn,
                paused.id,
                NewELoadLine {
                    brand: LoadBrand::Smart,
                    kind: LoadKind::Regular {
                        amount: cents("20.00"),
                    },
                    recipient: PhoneNumber::parse("09171234567").unwrap(),
                },
            )
            .unwrap();
            pause_sale(&mut conn, paused.id).unwrap();

            let shared = Rc::new(RefCell::new(conn));
            let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();
            assert_eq!(ctrl.take_startup_banner(), None);
        }

        // 2. Pending e-load warns to check loader phone SMS before resending.
        {
            let mut conn = open_in_memory().unwrap();
            seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
            let sale = create_sale(&mut conn, fixed_now()).unwrap();
            add_load(
                &mut conn,
                sale.id,
                NewELoadLine {
                    brand: LoadBrand::Smart,
                    kind: LoadKind::Regular {
                        amount: cents("50.00"),
                    },
                    recipient: PhoneNumber::parse("09181234567").unwrap(),
                },
            )
            .unwrap();

            let shared = Rc::new(RefCell::new(conn));
            let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();
            let (msg, tone) = ctrl
                .take_startup_banner()
                .expect("expected pending recovery banner");
            assert_eq!(tone, BadgeTone::Warn);
            assert!(msg.contains("Sale #"), "unexpected msg: {msg}");
            assert!(
                msg.contains("pending e-load — check loader phone SMS before resending"),
                "unexpected msg: {msg}"
            );
            assert_eq!(ctrl.take_startup_banner(), None);
        }

        // 3. Sent e-load (no pending) warns to collect payment and disables cancel.
        {
            let mut conn = open_in_memory().unwrap();
            seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
            let sale = create_sale(&mut conn, fixed_now()).unwrap();
            let sale = add_load(
                &mut conn,
                sale.id,
                NewELoadLine {
                    brand: LoadBrand::Smart,
                    kind: LoadKind::Regular {
                        amount: cents("50.00"),
                    },
                    recipient: PhoneNumber::parse("09171234567").unwrap(),
                },
            )
            .unwrap();
            resolve_load(
                &mut conn,
                sale.id,
                sale.loads[0].id,
                LoadOutcome::Sent {
                    reference: Some("SMS-1".into()),
                },
                fixed_now(),
            )
            .unwrap();

            let shared = Rc::new(RefCell::new(conn));
            let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();
            let (msg, tone) = ctrl
                .take_startup_banner()
                .expect("expected sent recovery banner");
            assert_eq!(tone, BadgeTone::Warn);
            assert!(msg.contains("Sale #"), "unexpected msg: {msg}");
            assert!(
                msg.contains("sent e-load — collect payment and complete sale"),
                "unexpected msg: {msg}"
            );
            assert!(!ctrl.snapshot().can_cancel);
            assert_eq!(ctrl.take_startup_banner(), None);
        }

        // 4. Goods-only unfinished sale warns with generic recovery copy.
        {
            let mut conn = open_in_memory().unwrap();
            seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
            let prod = create_product(
                &mut conn,
                NewProduct {
                    name: "Alcohol".into(),
                    size: None,
                    markup: pct("25"),
                    price_override: Some(cents("30.00")),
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
                    total_cost: cents("50.00"),
                    expiry: None,
                    received_at: fixed_now(),
                },
            )
            .unwrap();
            let sale = create_sale(&mut conn, fixed_now()).unwrap();
            add_goods(&mut conn, sale.id, prod.id, 1, fixed_now().date_naive()).unwrap();

            let shared = Rc::new(RefCell::new(conn));
            let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();
            let (msg, tone) = ctrl
                .take_startup_banner()
                .expect("expected goods-only recovery banner");
            assert_eq!(tone, BadgeTone::Warn);
            assert!(
                msg.contains("Recovered unfinished Sale #"),
                "unexpected msg: {msg}"
            );
            assert_eq!(ctrl.take_startup_banner(), None);
        }
    }

    #[test]
    fn uncommitted_cart_qty_draft_flushes_on_complete_and_hold_and_rejects_invalid_text() {
        let mut conn = open_in_memory().unwrap();
        seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();

        let para_idx = ctrl
            .snapshot()
            .products
            .iter()
            .position(|p| p.name == "Paracetamol")
            .unwrap();
        ctrl.add_product_row(para_idx).unwrap();
        assert_eq!(ctrl.snapshot().goods[0].qty_text, "1");

        // Clearing the field mid-typing ("1" -> "") does not delete the row.
        ctrl.edit_goods_row_qty_draft(0, "");
        assert_eq!(ctrl.snapshot().goods.len(), 1);
        assert_eq!(ctrl.snapshot().goods[0].qty_text, "");

        // Completing without pressing Enter flushes "3" and deducts 3 units.
        ctrl.edit_goods_row_qty_draft(0, "3");
        let msg = ctrl.complete_current_sale().unwrap();
        assert!(msg.contains("₱15.00"), "unexpected msg: {msg}");
        assert_eq!(ctrl.sellable_on_hand("Paracetamol"), Some(32));

        // Holding flushes a valid uncommitted draft quantity and parks the sale.
        let para_idx = ctrl
            .snapshot()
            .products
            .iter()
            .position(|p| p.name == "Paracetamol")
            .unwrap();
        ctrl.add_product_row(para_idx).unwrap();
        ctrl.edit_goods_row_qty_draft(0, "2");
        ctrl.hold_current_sale().unwrap();
        let held = ctrl.snapshot();
        assert!(!held.has_active_sale);
        assert_eq!(held.held_count, 1);
        assert_eq!(held.held_sales[0].total, "₱10.00");

        // Resuming restores the flushed 2-unit line; invalid text blocks both complete and hold.
        ctrl.resume_held_row(0).unwrap();
        let resumed = ctrl.snapshot();
        assert_eq!(resumed.goods[0].qty_text, "2");
        assert_eq!(resumed.total_text, "₱10.00");
        ctrl.edit_goods_row_qty_draft(0, "abc");
        assert!(ctrl.complete_current_sale().is_err());
        assert!(ctrl.hold_current_sale().is_err());
        assert_eq!(ctrl.snapshot().goods[0].qty_text, "abc");

        // Over-stock text also blocks complete.
        ctrl.edit_goods_row_qty_draft(0, "999");
        assert!(ctrl.complete_current_sale().is_err());
        assert_eq!(ctrl.snapshot().goods[0].qty_text, "999");

        ctrl.cancel_current_sale().unwrap();
        assert!(!ctrl.snapshot().has_active_sale);
    }

    #[test]
    fn add_first_sellable_match_skips_out_of_stock_and_requires_non_empty_search() {
        let mut conn = open_in_memory().unwrap();
        seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();

        assert!(ctrl.add_first_sellable_match().is_err());

        ctrl.set_query("mineral".into()).unwrap();
        assert_eq!(
            ctrl.add_first_sellable_match().unwrap_err(),
            "No sellable matching product to add."
        );

        ctrl.set_query("para".into()).unwrap();
        let msg = ctrl.add_first_sellable_match().unwrap();
        assert!(msg.contains("Paracetamol"), "unexpected msg: {msg}");
        let snap = ctrl.snapshot();
        assert_eq!(snap.goods.len(), 1);
        assert_eq!(snap.goods[0].name, "Paracetamol");
        assert_eq!(snap.goods[0].qty_text, "1");
    }

    #[test]
    fn active_exit_prompt_reflects_empty_open_goods_pending_load_and_closed_states() {
        let mut conn = open_in_memory().unwrap();
        seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
        let shared = Rc::new(RefCell::new(conn));
        let mut ctrl = PosController::with_clock(shared, fixed_now).unwrap();

        assert_eq!(ctrl.active_exit_prompt(), None);

        let para_idx = ctrl
            .snapshot()
            .products
            .iter()
            .position(|p| p.name == "Paracetamol")
            .unwrap();
        ctrl.add_product_row(para_idx).unwrap();
        let goods_prompt = ctrl
            .active_exit_prompt()
            .expect("open sale with goods should prompt");
        assert!(
            goods_prompt.contains("is still open in the cart"),
            "unexpected prompt: {goods_prompt}"
        );

        ctrl.add_regular_load("09171234567", "50").unwrap();
        let pending_prompt = ctrl
            .active_exit_prompt()
            .expect("open sale with pending load should prompt");
        assert!(
            pending_prompt.contains("has a pending e-load in the cart"),
            "unexpected prompt: {pending_prompt}"
        );

        ctrl.resolve_load_sent(0, "REF-1").unwrap();
        let resolved_prompt = ctrl
            .active_exit_prompt()
            .expect("open sale with resolved load should prompt");
        assert!(
            resolved_prompt.contains("is still open in the cart"),
            "unexpected prompt: {resolved_prompt}"
        );

        ctrl.hold_current_sale().unwrap();
        assert_eq!(ctrl.active_exit_prompt(), None);

        ctrl.resume_held_row(0).unwrap();
        assert!(ctrl.active_exit_prompt().is_some());
        ctrl.complete_current_sale().unwrap();
        assert_eq!(ctrl.active_exit_prompt(), None);

        ctrl.add_product_row(para_idx).unwrap();
        assert!(ctrl.active_exit_prompt().is_some());
        ctrl.cancel_current_sale().unwrap();
        assert_eq!(ctrl.active_exit_prompt(), None);
    }
}
