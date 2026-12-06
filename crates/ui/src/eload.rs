use std::cell::RefCell;
use std::rc::Rc;

use pharmacia_core::db::DbError;
use pharmacia_core::db::operations::eload::{
    self, ELoadOpError, list_markups, list_promos, set_markup,
};
use pharmacia_core::logic::eload::checked_brand_load_price;
use pharmacia_core::model::{
    MarkupRate, Network, NetworkMarkup, PriceCents, Promo, PromoFilter, PromoId,
};
use rusqlite::Connection;
use slint::SharedString;

use crate::ELoadPromoRow;
use crate::SharedConn;
use crate::format::{
    PromoFormValues, filter_load_brand_from_index, filter_status_from_index,
    format_eload_markup_sample, format_markup_editable, load_brand_from_index, load_brand_label,
    parse_eload_markup_field, parse_promo_form, to_eload_promo_row,
};

#[derive(Debug, Clone, PartialEq)]
pub struct ELoadSnapshot {
    pub promos: Vec<ELoadPromoRow>,
    pub smart_markup_display: SharedString,
    pub smart_markup_editable: SharedString,
    pub smart_sample_text: SharedString,
    pub globe_markup_display: SharedString,
    pub globe_markup_editable: SharedString,
    pub globe_sample_text: SharedString,
}

pub struct ELoadController {
    conn: SharedConn,
    query: String,
    brand_index: i32,
    status_index: i32,
    promos: Vec<Promo>,
    markups: Vec<NetworkMarkup>,
    editing_promo_id: Option<PromoId>,
}

impl ELoadController {
    pub fn new(conn: SharedConn) -> Result<Self, DbError> {
        let mut ctrl = Self {
            conn,
            query: String::new(),
            brand_index: 0,
            status_index: 0,
            promos: Vec::new(),
            markups: Vec::new(),
            editing_promo_id: None,
        };
        ctrl.refresh()?;
        Ok(ctrl)
    }

    pub fn from_connection(conn: Connection) -> Result<Self, DbError> {
        Self::new(Rc::new(RefCell::new(conn)))
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn brand_index(&self) -> i32 {
        self.brand_index
    }

    pub fn status_index(&self) -> i32 {
        self.status_index
    }

    pub fn set_query(&mut self, query: String) -> Result<(), DbError> {
        self.query = query;
        self.refresh()
    }

    pub fn set_brand_index(&mut self, index: i32) -> Result<(), DbError> {
        self.brand_index = index;
        self.refresh()
    }

    pub fn set_status_index(&mut self, index: i32) -> Result<(), DbError> {
        self.status_index = index;
        self.refresh()
    }

    pub fn clear_filters(&mut self) -> Result<(), DbError> {
        self.query.clear();
        self.brand_index = 0;
        self.status_index = 0;
        self.refresh()
    }

    pub fn refresh(&mut self) -> Result<(), DbError> {
        let trimmed = self.query.trim();
        let filter = PromoFilter {
            brand: filter_load_brand_from_index(self.brand_index),
            status: filter_status_from_index(self.status_index),
            query: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
        };

        let conn = self.conn.borrow();
        self.promos = list_promos(&conn, &filter)?;
        self.markups = list_markups(&conn)?;
        Ok(())
    }

    pub fn default_form_brand_index(&self) -> i32 {
        if (1..=4).contains(&self.brand_index) {
            self.brand_index - 1
        } else {
            0
        }
    }

    pub fn open_create_promo(&mut self) -> PromoFormValues {
        self.editing_promo_id = None;
        PromoFormValues {
            brand_index: self.default_form_brand_index(),
            code: SharedString::new(),
            description: SharedString::new(),
            load_amount: SharedString::new(),
            status_index: 0,
        }
    }

    pub fn open_edit_promo(&mut self, row: usize) -> Result<PromoFormValues, String> {
        let promo = self
            .promos
            .get(row)
            .ok_or_else(|| "Select a valid promo row.".to_owned())?;
        self.editing_promo_id = Some(promo.id);
        Ok(PromoFormValues::from_promo(promo))
    }

    pub fn cancel_modal(&mut self) {
        self.editing_promo_id = None;
    }

    pub fn create_promo(&mut self, form: &PromoFormValues) -> Result<Promo, String> {
        let new_promo = parse_promo_form(form)?;
        let created = {
            let mut conn = self.conn.borrow_mut();
            eload::create_promo(&mut conn, new_promo).map_err(|e| format_eload_op_error(&e))?
        };
        self.editing_promo_id = None;
        self.refresh().map_err(|e| e.to_string())?;
        Ok(created)
    }

    pub fn update_editing_promo(&mut self, form: &PromoFormValues) -> Result<Promo, String> {
        let id = self
            .editing_promo_id
            .ok_or_else(|| "Select a promo to edit first.".to_owned())?;
        let valid = parse_promo_form(form)?;
        let updated = {
            let mut conn = self.conn.borrow_mut();
            eload::update_promo(
                &mut conn,
                Promo {
                    id,
                    brand: valid.brand,
                    code: valid.code,
                    description: valid.description,
                    load_amount: valid.load_amount,
                    status: valid.status,
                },
            )
            .map_err(|e| format_eload_op_error(&e))?
        };
        self.editing_promo_id = None;
        self.refresh().map_err(|e| e.to_string())?;
        Ok(updated)
    }

    pub fn set_network_markup(
        &mut self,
        network: Network,
        raw: &str,
    ) -> Result<MarkupRate, String> {
        let label = match network {
            Network::Smart => "Smart & TNT markup",
            Network::Globe => "Globe & TM markup",
        };
        let rate = parse_eload_markup_field(label, raw)?;
        let saved = {
            let mut conn = self.conn.borrow_mut();
            set_markup(&mut conn, network, rate).map_err(|e| format_eload_op_error(&e))?
        };
        self.refresh().map_err(|e| e.to_string())?;
        Ok(saved)
    }

    pub fn promo_price_preview(&self, brand_index: i32, amount_raw: &str) -> SharedString {
        let cleaned = amount_raw.trim().strip_prefix('₱').unwrap_or(amount_raw).trim();
        let Some(amount) = PriceCents::try_from(cleaned)
            .ok()
            .filter(|&a| a > PriceCents::ZERO)
        else {
            return "—".into();
        };
        let Ok(brand) = load_brand_from_index(brand_index) else {
            return "—".into();
        };
        checked_brand_load_price(&self.markups, brand, amount)
            .map_or_else(|| "—".into(), |p| p.to_string().into())
    }

    pub fn snapshot(&self) -> ELoadSnapshot {
        let promos = self
            .promos
            .iter()
            .map(|p| to_eload_promo_row(p, &self.markups))
            .collect();
        let smart_rate = self.markup_for(Network::Smart);
        let globe_rate = self.markup_for(Network::Globe);

        ELoadSnapshot {
            promos,
            smart_markup_display: smart_rate.to_string().into(),
            smart_markup_editable: format_markup_editable(smart_rate),
            smart_sample_text: format_eload_markup_sample(smart_rate),
            globe_markup_display: globe_rate.to_string().into(),
            globe_markup_editable: format_markup_editable(globe_rate),
            globe_sample_text: format_eload_markup_sample(globe_rate),
        }
    }

    fn markup_for(&self, network: Network) -> MarkupRate {
        self.markups
            .iter()
            .find(|m| m.network == network)
            .map_or(MarkupRate::ZERO, |m| m.markup)
    }
}

fn format_eload_op_error(err: &ELoadOpError) -> String {
    match err {
        ELoadOpError::DuplicatePromoCode { brand, code } => format!(
            "Promo code '{code}' already exists for {}.",
            load_brand_label(*brand)
        ),
        ELoadOpError::PromoNotFound(_) => "Promo not found.".to_owned(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};
    use pharmacia_core::db::open_in_memory;
    use pharmacia_core::model::{LoadBrand, ProductStatus};

    use super::*;
    use crate::demo::seed_demo_if_empty;
    use crate::pos::PosController;

    fn fixed_now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 2, 10, 0, 0).unwrap()
    }

    #[test]
    fn filters_by_brand_status_and_query_and_clears() {
        let mut conn = open_in_memory().unwrap();
        seed_demo_if_empty(&mut conn, fixed_now()).unwrap();

        let mut ctrl = ELoadController::from_connection(conn).unwrap();
        let initial = ctrl.snapshot();
        assert_eq!(initial.promos.len(), 4);
        assert_eq!(initial.smart_markup_display, "4.00%");
        assert_eq!(initial.smart_markup_editable, "4");
        assert_eq!(
            initial.smart_sample_text,
            "₱50.00 → ₱52.00 · ₱100.00 → ₱104.00"
        );

        ctrl.set_brand_index(2).unwrap(); // TNT
        let tnt_snap = ctrl.snapshot();
        assert_eq!(
            tnt_snap
                .promos
                .iter()
                .map(|p| p.code.as_str())
                .collect::<Vec<_>>(),
            vec!["SURFSAYA20"]
        );
        assert_eq!(tnt_snap.promos[0].price, "₱21.00");

        ctrl.set_brand_index(0).unwrap();
        ctrl.set_status_index(1).unwrap(); // Inactive
        let inactive_snap = ctrl.snapshot();
        assert_eq!(
            inactive_snap
                .promos
                .iter()
                .map(|p| p.code.as_str())
                .collect::<Vec<_>>(),
            vec!["GO90_OLD"]
        );
        assert_eq!(inactive_snap.promos[0].price, "₱94.00");

        ctrl.set_status_index(2).unwrap(); // All statuses
        assert_eq!(ctrl.snapshot().promos.len(), 5);

        ctrl.set_query("unli".to_owned()).unwrap();
        assert_eq!(ctrl.snapshot().promos.len(), 3);

        ctrl.clear_filters().unwrap();
        assert_eq!(ctrl.query(), "");
        assert_eq!(ctrl.brand_index(), 0);
        assert_eq!(ctrl.status_index(), 0);
        assert_eq!(ctrl.snapshot().promos.len(), 4);
    }

    #[test]
    fn create_edit_and_retry_preserve_editing_id_and_format_duplicate_brand() {
        let conn = open_in_memory().unwrap();
        let mut ctrl = ELoadController::from_connection(conn).unwrap();

        // Pre-selects brand from active filter chip (TNT -> index 1).
        ctrl.set_brand_index(2).unwrap();
        let default_form = ctrl.open_create_promo();
        assert_eq!(default_form.brand_index, 1);

        let tnt_promo = ctrl
            .create_promo(&PromoFormValues {
                brand_index: 1,
                code: " GIGA50 ".into(),
                description: " 2GB + calls ".into(),
                load_amount: "50.00".into(),
                status_index: 0,
            })
            .unwrap();
        assert_eq!(tnt_promo.brand, LoadBrand::Tnt);
        assert_eq!(tnt_promo.code, "GIGA50");

        ctrl.set_brand_index(0).unwrap();
        ctrl.create_promo(&PromoFormValues {
            brand_index: 0, // Smart
            code: "GIGA50".into(),
            description: "".into(),
            load_amount: "50.00".into(),
            status_index: 0,
        })
        .unwrap();

        // Edit TNT GIGA50 (row 1 after Smart GIGA50? 'smart' < 'tnt' alphabetically).
        let tnt_row = ctrl
            .snapshot()
            .promos
            .iter()
            .position(|p| p.brand_label == "TNT" && p.code == "GIGA50")
            .unwrap();
        let edit_form = ctrl.open_edit_promo(tnt_row).unwrap();
        assert_eq!(edit_form.brand_index, 1);

        // Collision with Smart GIGA50 fails with friendly label and preserves editing_promo_id.
        let dup_err = ctrl
            .update_editing_promo(&PromoFormValues {
                brand_index: 0,
                ..edit_form.clone()
            })
            .unwrap_err();
        assert_eq!(dup_err, "Promo code 'GIGA50' already exists for Smart.");

        // Retrying the same edit session succeeds and deactivates the promo.
        let updated = ctrl
            .update_editing_promo(&PromoFormValues {
                description: "   ".into(),
                status_index: 1,
                ..edit_form
            })
            .unwrap();
        assert_eq!(updated.id, tnt_promo.id);
        assert_eq!(updated.description, None);
        assert_eq!(updated.status, ProductStatus::Inactive);
        assert_eq!(ctrl.snapshot().promos.len(), 1);
    }

    #[test]
    fn markup_updates_and_syncs_with_pos_controller_over_shared_conn() {
        let mut conn = open_in_memory().unwrap();
        seed_demo_if_empty(&mut conn, fixed_now()).unwrap();
        let shared = Rc::new(RefCell::new(conn));

        let mut eload = ELoadController::new(shared.clone()).unwrap();
        let mut pos = PosController::new(shared).unwrap();

        // Rejects >100% markup without altering stored rate.
        let err = eload.set_network_markup(Network::Smart, "150").unwrap_err();
        assert_eq!(
            err,
            "Smart & TNT markup: percentage must be between 0% and 100%."
        );
        assert_eq!(eload.snapshot().smart_markup_display, "4.00%");

        // Updates Smart to 6% and Globe to 2.5%, adds a Smart promo, and deactivates GIGA50.
        eload.set_network_markup(Network::Smart, "6%").unwrap();
        eload.set_network_markup(Network::Globe, "2.5").unwrap();
        assert_eq!(eload.promo_price_preview(0, "50"), "₱53.00");
        assert_eq!(eload.promo_price_preview(1, "20"), "₱22.00");
        assert_eq!(eload.promo_price_preview(3, "75"), "₱77.00");
        assert_eq!(eload.promo_price_preview(0, ""), "—");
        assert_eq!(eload.promo_price_preview(0, "0"), "—");
        assert_eq!(eload.promo_price_preview(0, "abc"), "—");
        assert_eq!(eload.promo_price_preview(9, "50"), "—");
        eload
            .create_promo(&PromoFormValues {
                brand_index: 0,
                code: "ALLDATA50".into(),
                description: "2GB shareable".into(),
                load_amount: "50.00".into(),
                status_index: 0,
            })
            .unwrap();

        let giga_row = eload
            .snapshot()
            .promos
            .iter()
            .position(|p| p.brand_label == "Smart" && p.code == "GIGA50")
            .unwrap();
        let giga_form = eload.open_edit_promo(giga_row).unwrap();
        eload
            .update_editing_promo(&PromoFormValues {
                status_index: 1,
                ..giga_form
            })
            .unwrap();

        // POS sees the new 6% Smart markup and ALLDATA50 (without retired GIGA50) on refresh.
        pos.refresh().unwrap();
        pos.set_load_brand_index(0).unwrap();
        assert_eq!(pos.regular_price_preview("50"), "₱53.00");
        let pos_snap = pos.snapshot();
        assert_eq!(
            pos_snap
                .promos
                .iter()
                .map(|p| p.code.as_str())
                .collect::<Vec<_>>(),
            vec!["ALLDATA50"]
        );
        assert_eq!(pos_snap.promos[0].price, "₱53.00");
    }
}
