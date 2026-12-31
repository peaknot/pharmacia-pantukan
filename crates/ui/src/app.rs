use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use pharmacia_core::db::{self, DbError};
use pharmacia_core::eload::Network;
use slint::{
    CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode,
    VecModel, Weak,
};

use crate::SharedConn;
use crate::eload::ELoadController;
use crate::format::{ProductFormValues, PromoFormValues};
use crate::inventory::InventoryController;
use crate::pos::PosController;
use crate::sales::SalesController;
use crate::settings;
use crate::time::Clock;
use crate::update::{self, UpdateStatus};
use crate::{
    AppActions, AppScreen, AppState, BadgeTone, BatchRow, CartGoodsRow, CartLoadRow,
    CompletedSaleRow, ELoadActions, ELoadModalKind, ELoadPromoRow, ELoadState, HeldSaleRow,
    InventoryActions, InventoryState, Layout, MainWindow, ModalKind, NotificationTimeout,
    PosActions, PosModalKind, PosProductRow, PosState, ProductRow, PromoOptionRow, RefundDraftRow,
    SaleDetailGoodsRow, SaleDetailLoadRow, SaleRefundHistoryRow, SalesActions, SalesModalKind,
    SalesState, SettingsActions, SettingsState, UpdateActions, UpdateState,
};

const DEFAULT_EXIT_PROMPT: &str =
    "Close the app? Saved sales and inventory changes stay on this device.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BannerKind {
    AutoDismiss,
    Pinned,
}

fn active_banner_ttl(ui: &MainWindow) -> Option<Duration> {
    match ui.global::<SettingsState>().get_notification_timeout() {
        NotificationTimeout::Sec3 => Some(Duration::from_secs(3)),
        NotificationTimeout::Sec5 => Some(Duration::from_secs(5)),
        NotificationTimeout::Sec8 => Some(Duration::from_secs(8)),
        NotificationTimeout::Off => None,
    }
}

struct ScreenBanner {
    screen: &'static str,
    timer: Timer,
    kind: Cell<Option<BannerKind>>,
    set_banner: fn(&MainWindow, BadgeTone, SharedString),
    clear_banner: fn(&MainWindow),
}

impl ScreenBanner {
    fn new(
        screen: &'static str,
        set_banner: fn(&MainWindow, BadgeTone, SharedString),
        clear_banner: fn(&MainWindow),
    ) -> Rc<Self> {
        Rc::new(Self {
            screen,
            timer: Timer::default(),
            kind: Cell::new(None),
            set_banner,
            clear_banner,
        })
    }

    fn sync_timer(self: &Rc<Self>, ui: &MainWindow) {
        match (self.kind.get(), active_banner_ttl(ui)) {
            (Some(BannerKind::AutoDismiss), Some(ttl)) => {
                let ui_w = ui.as_weak();
                let banner = Rc::downgrade(self);
                self.timer.start(TimerMode::SingleShot, ttl, move || {
                    if let Some(this) = banner.upgrade() {
                        this.kind.set(None);
                        if let Some(ui) = ui_w.upgrade() {
                            (this.clear_banner)(&ui);
                        }
                    }
                });
            }
            _ => {
                self.timer.stop();
            }
        }
    }

    fn show_auto(self: &Rc<Self>, ui: &MainWindow, tone: BadgeTone, text: SharedString) {
        self.kind.set(Some(BannerKind::AutoDismiss));
        (self.set_banner)(ui, tone, text);
        self.sync_timer(ui);
    }

    fn show_routine(
        self: &Rc<Self>,
        ui: &MainWindow,
        tone: BadgeTone,
        text: impl Into<SharedString>,
    ) {
        self.show_auto(ui, tone, text.into());
    }

    fn show_rejection(self: &Rc<Self>, ui: &MainWindow, message: &str) {
        tracing::debug!(screen = self.screen, message, "ui action rejected");
        self.show_auto(ui, BadgeTone::Danger, message.into());
    }

    fn show_pinned(&self, ui: &MainWindow, tone: BadgeTone, text: impl Into<SharedString>) {
        self.kind.set(Some(BannerKind::Pinned));
        self.timer.stop();
        (self.set_banner)(ui, tone, text.into());
    }

    fn show_db_error(&self, ui: &MainWindow, err: &DbError) {
        tracing::error!(screen = self.screen, error = %err, "ui database operation failed");
        self.show_pinned(ui, BadgeTone::Danger, err.to_string());
    }

    fn dismiss(&self, ui: &MainWindow) {
        self.kind.set(None);
        self.timer.stop();
        (self.clear_banner)(ui);
    }
}

struct InventoryModels {
    products: Rc<VecModel<ProductRow>>,
    batches: Rc<VecModel<BatchRow>>,
}

impl InventoryModels {
    fn new() -> Self {
        Self {
            products: Rc::new(VecModel::default()),
            batches: Rc::new(VecModel::default()),
        }
    }
}

struct PosModels {
    products: Rc<VecModel<PosProductRow>>,
    goods: Rc<VecModel<CartGoodsRow>>,
    loads: Rc<VecModel<CartLoadRow>>,
    promos: Rc<VecModel<PromoOptionRow>>,
    held_sales: Rc<VecModel<HeldSaleRow>>,
}

impl PosModels {
    fn new() -> Self {
        Self {
            products: Rc::new(VecModel::default()),
            goods: Rc::new(VecModel::default()),
            loads: Rc::new(VecModel::default()),
            promos: Rc::new(VecModel::default()),
            held_sales: Rc::new(VecModel::default()),
        }
    }
}

struct ELoadModels {
    promos: Rc<VecModel<ELoadPromoRow>>,
}

impl ELoadModels {
    fn new() -> Self {
        Self {
            promos: Rc::new(VecModel::default()),
        }
    }
}

struct SalesModels {
    sales: Rc<VecModel<CompletedSaleRow>>,
    detail_goods: Rc<VecModel<SaleDetailGoodsRow>>,
    detail_loads: Rc<VecModel<SaleDetailLoadRow>>,
    detail_refunds: Rc<VecModel<SaleRefundHistoryRow>>,
    refund_rows: Rc<VecModel<RefundDraftRow>>,
}

impl SalesModels {
    fn new() -> Self {
        Self {
            sales: Rc::new(VecModel::default()),
            detail_goods: Rc::new(VecModel::default()),
            detail_loads: Rc::new(VecModel::default()),
            detail_refunds: Rc::new(VecModel::default()),
            refund_rows: Rc::new(VecModel::default()),
        }
    }
}

struct AppContext {
    pos_ctrl: Rc<RefCell<PosController>>,
    pos_models: Rc<PosModels>,
    pos_banner: Rc<ScreenBanner>,
    sales_ctrl: Rc<RefCell<SalesController>>,
    sales_models: Rc<SalesModels>,
    sales_banner: Rc<ScreenBanner>,
    inv_ctrl: Rc<RefCell<InventoryController>>,
    inv_models: Rc<InventoryModels>,
    inv_banner: Rc<ScreenBanner>,
    eload_ctrl: Rc<RefCell<ELoadController>>,
    eload_models: Rc<ELoadModels>,
    eload_banner: Rc<ScreenBanner>,
    resolve_row: Rc<Cell<Option<usize>>>,
}

pub fn bind(
    ui: &MainWindow,
    pos_controller: PosController,
    sales_controller: SalesController,
    inventory_controller: InventoryController,
    eload_controller: ELoadController,
) {
    let pos_ctrl = Rc::new(RefCell::new(pos_controller));
    let sales_ctrl = Rc::new(RefCell::new(sales_controller));
    let inv_ctrl = Rc::new(RefCell::new(inventory_controller));
    let eload_ctrl = Rc::new(RefCell::new(eload_controller));
    let pos_models = Rc::new(PosModels::new());
    let sales_models = Rc::new(SalesModels::new());
    let inv_models = Rc::new(InventoryModels::new());
    let eload_models = Rc::new(ELoadModels::new());
    let pos_banner = ScreenBanner::new(
        "pos",
        |ui, tone, text| {
            let state = ui.global::<PosState>();
            state.set_banner_tone(tone);
            state.set_banner_text(text);
        },
        |ui| ui.global::<PosState>().set_banner_text(SharedString::new()),
    );
    let sales_banner = ScreenBanner::new(
        "sales",
        |ui, tone, text| {
            let state = ui.global::<SalesState>();
            state.set_banner_tone(tone);
            state.set_banner_text(text);
        },
        |ui| ui.global::<SalesState>().set_banner_text(SharedString::new()),
    );
    let inv_banner = ScreenBanner::new(
        "inventory",
        |ui, tone, text| {
            let state = ui.global::<InventoryState>();
            state.set_banner_tone(tone);
            state.set_banner_text(text);
        },
        |ui| {
            ui.global::<InventoryState>()
                .set_banner_text(SharedString::new())
        },
    );
    let eload_banner = ScreenBanner::new(
        "eload",
        |ui, tone, text| {
            let state = ui.global::<ELoadState>();
            state.set_banner_tone(tone);
            state.set_banner_text(text);
        },
        |ui| ui.global::<ELoadState>().set_banner_text(SharedString::new()),
    );
    let resolve_row = Rc::new(Cell::new(None));

    {
        let ui_w = ui.as_weak();
        let (pos_b, sales_b, inv_b, eload_b) = (
            pos_banner.clone(),
            sales_banner.clone(),
            inv_banner.clone(),
            eload_banner.clone(),
        );
        ui.global::<SettingsActions>()
            .on_notification_timeout_changed(move || {
                let Some(ui) = ui_w.upgrade() else { return };
                pos_b.sync_timer(&ui);
                sales_b.sync_timer(&ui);
                inv_b.sync_timer(&ui);
                eload_b.sync_timer(&ui);
            });
    }

    {
        let state = ui.global::<PosState>();
        state.set_products(ModelRc::from(pos_models.products.clone()));
        state.set_goods(ModelRc::from(pos_models.goods.clone()));
        state.set_loads(ModelRc::from(pos_models.loads.clone()));
        state.set_promos(ModelRc::from(pos_models.promos.clone()));
        state.set_held_sales(ModelRc::from(pos_models.held_sales.clone()));

        let mut c = pos_ctrl.borrow_mut();
        state.set_search_query(c.query().into());
        state.set_category_index(c.category_index());
        state.set_load_brand_index(c.load_brand_index());
        state.set_cash_input(c.cash_input().into());
        state.set_load_price_preview("—".into());
        let startup_banner = c.take_startup_banner();
        sync_pos_ui(ui, &c, &pos_models);
        if let Some((text, tone)) = startup_banner {
            pos_banner.show_pinned(ui, tone, text);
        }
    }

    {
        let state = ui.global::<InventoryState>();
        state.set_products(ModelRc::from(inv_models.products.clone()));
        state.set_batches(ModelRc::from(inv_models.batches.clone()));
        sync_inventory_ui(ui, &inv_ctrl.borrow(), &inv_models);
    }

    {
        let state = ui.global::<ELoadState>();
        state.set_promos(ModelRc::from(eload_models.promos.clone()));
        let c = eload_ctrl.borrow();
        state.set_search_query(c.query().into());
        state.set_brand_index(c.brand_index());
        state.set_status_index(c.status_index());
        state.set_markup_error(SharedString::new());
        sync_eload_ui(ui, &c, &eload_models);
        sync_eload_markup_inputs(ui, &c);
    }

    {
        let state = ui.global::<SalesState>();
        state.set_sales(ModelRc::from(sales_models.sales.clone()));
        state.set_detail_goods(ModelRc::from(sales_models.detail_goods.clone()));
        state.set_detail_loads(ModelRc::from(sales_models.detail_loads.clone()));
        state.set_detail_refunds(ModelRc::from(sales_models.detail_refunds.clone()));
        state.set_refund_rows(ModelRc::from(sales_models.refund_rows.clone()));
        let c = sales_ctrl.borrow();
        state.set_search_query(c.query().into());
        state.set_date_filter_index(c.date_filter_index());
        state.set_refund_reason(SharedString::new());
        state.set_form_error(SharedString::new());
        sync_sales_ui(ui, &c, &sales_models);
    }

    bind_app_actions(
        ui,
        AppContext {
            pos_ctrl: pos_ctrl.clone(),
            pos_models: pos_models.clone(),
            pos_banner: pos_banner.clone(),
            sales_ctrl: sales_ctrl.clone(),
            sales_models: sales_models.clone(),
            sales_banner: sales_banner.clone(),
            inv_ctrl: inv_ctrl.clone(),
            inv_models: inv_models.clone(),
            inv_banner: inv_banner.clone(),
            eload_ctrl: eload_ctrl.clone(),
            eload_models: eload_models.clone(),
            eload_banner: eload_banner.clone(),
            resolve_row: resolve_row.clone(),
        },
    );
    bind_pos_actions(ui, &pos_ctrl, &pos_models, &pos_banner, &resolve_row);
    bind_sales_actions(
        ui,
        &sales_ctrl,
        &sales_models,
        &sales_banner,
        &pos_ctrl,
        &pos_models,
        &inv_ctrl,
        &inv_models,
    );
    bind_inventory_actions(ui, &inv_ctrl, &inv_models, &inv_banner);
    bind_eload_actions(ui, &eload_ctrl, &eload_models, &eload_banner);
    bind_exit_action(ui, || {
        let _ = slint::quit_event_loop();
    });
}

pub fn bind_exit_action(ui: &MainWindow, quit_fn: impl Fn() + 'static) {
    let ui_w = ui.as_weak();
    ui.global::<AppActions>().on_confirm_exit(move || {
        if let Some(ui) = ui_w.upgrade() {
            ui.global::<AppState>().set_exit_modal_open(false);
        }
        quit_fn();
    });
}

fn bind_app_actions(ui: &MainWindow, ctx: AppContext) {
    let actions = ui.global::<AppActions>();
    let ui_w = ui.as_weak();
    let pos_ctrl_for_exit = ctx.pos_ctrl.clone();
    let pos_ctrl_for_close = ctx.pos_ctrl.clone();

    actions.on_select_screen(move |screen| {
        let Some(ui) = ui_w.upgrade() else { return };
        let app_state = ui.global::<AppState>();
        app_state.set_exit_modal_open(false);
        app_state.set_screen(screen);

        ctx.resolve_row.set(None);
        ctx.sales_ctrl.borrow_mut().cancel_modal();
        ctx.inv_ctrl.borrow_mut().cancel_discard_batch();
        ctx.eload_ctrl.borrow_mut().cancel_modal();
        ui.global::<PosState>().set_modal(PosModalKind::None);
        let inv_state = ui.global::<InventoryState>();
        inv_state.set_discard_batch_summary(SharedString::new());
        inv_state.set_modal(ModalKind::None);
        let eload_state = ui.global::<ELoadState>();
        eload_state.set_form_error(SharedString::new());
        eload_state.set_markup_error(SharedString::new());
        eload_state.set_modal(ELoadModalKind::None);
        let sales_state = ui.global::<SalesState>();
        sales_state.set_refund_reason(SharedString::new());
        sales_state.set_form_error(SharedString::new());
        sales_state.set_modal(SalesModalKind::None);

        match screen {
            AppScreen::Sales => {
                let mut c = ctx.sales_ctrl.borrow_mut();
                match c.refresh() {
                    Ok(()) => sync_sales_ui(&ui, &c, &ctx.sales_models),
                    Err(err) => ctx.sales_banner.show_db_error(&ui, &err),
                }
            }
            AppScreen::Pos => {
                let mut c = ctx.pos_ctrl.borrow_mut();
                match c.refresh() {
                    Ok(()) => sync_pos_ui(&ui, &c, &ctx.pos_models),
                    Err(err) => ctx.pos_banner.show_db_error(&ui, &err),
                }
            }
            AppScreen::Inventory => {
                let mut c = ctx.inv_ctrl.borrow_mut();
                match c.refresh() {
                    Ok(()) => sync_inventory_ui(&ui, &c, &ctx.inv_models),
                    Err(err) => ctx.inv_banner.show_db_error(&ui, &err),
                }
            }
            AppScreen::Eload => {
                let mut c = ctx.eload_ctrl.borrow_mut();
                match c.refresh() {
                    Ok(()) => {
                        sync_eload_ui(&ui, &c, &ctx.eload_models);
                        sync_eload_markup_inputs(&ui, &c);
                    }
                    Err(err) => ctx.eload_banner.show_db_error(&ui, &err),
                }
            }
        }
    });

    {
        let ui_w = ui.as_weak();
        actions.on_request_exit(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let detail = pos_ctrl_for_exit
                .borrow()
                .active_exit_prompt()
                .unwrap_or_else(|| SharedString::from(DEFAULT_EXIT_PROMPT));
            let state = ui.global::<AppState>();
            state.set_exit_modal_detail(detail);
            state.set_exit_modal_open(true);
        });
    }

    {
        let ui_w = ui.as_weak();
        actions.on_cancel_exit(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            ui.global::<AppState>().set_exit_modal_open(false);
        });
    }

    {
        let ui_w = ui.as_weak();
        ui.window().on_close_requested(move || {
            let Some(ui) = ui_w.upgrade() else {
                return CloseRequestResponse::HideWindow;
            };
            let state = ui.global::<AppState>();
            if state.get_exit_modal_open() {
                return CloseRequestResponse::KeepWindowShown;
            }
            if let Some(detail) = pos_ctrl_for_close.borrow().active_exit_prompt() {
                state.set_exit_modal_detail(detail);
                state.set_exit_modal_open(true);
                CloseRequestResponse::KeepWindowShown
            } else {
                CloseRequestResponse::HideWindow
            }
        });
    }
}

fn bind_pos_actions(
    ui: &MainWindow,
    ctrl: &Rc<RefCell<PosController>>,
    models: &Rc<PosModels>,
    banner: &Rc<ScreenBanner>,
    resolve_row: &Rc<Cell<Option<usize>>>,
) {
    let actions = ui.global::<PosActions>();

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_search_edited(move |text| {
            run_pos_db(&ui_w, &ctrl, &models, &banner, |c| {
                c.set_query(text.to_string())
            });
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_submit_search(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            match c.add_first_sellable_match() {
                Ok(msg) => {
                    banner.show_routine(&ui, BadgeTone::Good, msg);
                    sync_pos_ui(&ui, &c, &models);
                }
                Err(msg) => banner.show_rejection(&ui, &msg),
            }
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_clear_filters(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            if let Err(err) = c.clear_filters() {
                banner.show_db_error(&ui, &err);
                return;
            }
            let state = ui.global::<PosState>();
            state.set_search_query(SharedString::new());
            state.set_category_index(c.category_index());
            sync_pos_ui(&ui, &c, &models);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_category_changed(move |idx| {
            run_pos_db(&ui_w, &ctrl, &models, &banner, |c| c.set_category_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_add_product(move |idx| {
            run_pos_row(&ui_w, &ctrl, &models, &banner, idx, PosController::add_product_row);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_increment_goods(move |idx| {
            run_pos_row(&ui_w, &ctrl, &models, &banner, idx, PosController::increment_goods_row);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_decrement_goods(move |idx| {
            run_pos_row(&ui_w, &ctrl, &models, &banner, idx, PosController::decrement_goods_row);
        });
    }

    {
        let ctrl = ctrl.clone();
        actions.on_edit_goods_qty(move |idx, val| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            ctrl.borrow_mut().edit_goods_row_qty_draft(row, &val);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_set_goods_qty(move |idx, val| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            if !c.has_goods_row(row) {
                return;
            }
            if let Err(msg) = c.set_goods_row_qty(row, &val) {
                banner.show_rejection(&ui, &msg);
            }
            sync_pos_ui(&ui, &c, &models);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_remove_goods(move |idx| {
            run_pos_row(&ui_w, &ctrl, &models, &banner, idx, PosController::remove_goods_row);
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_open_add_load(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<PosState>();
            let c = ctrl.borrow();
            state.set_load_brand_index(c.load_brand_index());
            state.set_load_is_promo(false);
            state.set_load_phone(SharedString::new());
            state.set_load_amount(SharedString::new());
            state.set_load_price_preview("—".into());
            state.set_selected_promo_index(0);
            state.set_form_error(SharedString::new());
            sync_pos_ui(&ui, &c, &models);
            state.set_modal(PosModalKind::AddLoad);
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_load_brand_changed(move |idx| {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<PosState>();
            let mut c = ctrl.borrow_mut();
            match c.set_load_brand_index(idx) {
                Ok(()) => {
                    state.set_selected_promo_index(0);
                    state.set_form_error(SharedString::new());
                    let preview = c.regular_price_preview(&state.get_load_amount());
                    state.set_load_price_preview(preview);
                    sync_pos_ui(&ui, &c, &models);
                }
                Err(err) => state.set_form_error(err.into()),
            }
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_load_mode_changed(move |is_promo| {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<PosState>();
            state.set_load_is_promo(is_promo);
            state.set_selected_promo_index(0);
            state.set_form_error(SharedString::new());
            if !is_promo {
                let preview = ctrl
                    .borrow()
                    .regular_price_preview(&state.get_load_amount());
                state.set_load_price_preview(preview);
            }
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_load_amount_edited(move |val| {
            let Some(ui) = ui_w.upgrade() else { return };
            let preview = ctrl.borrow().regular_price_preview(&val);
            ui.global::<PosState>().set_load_price_preview(preview);
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_submit_load_form(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<PosState>();
            let phone = state.get_load_phone();
            let mut c = ctrl.borrow_mut();

            let result = if state.get_load_is_promo() {
                match usize::try_from(state.get_selected_promo_index()) {
                    Ok(row) => c.add_promo_load(row, &phone),
                    Err(_) => Err("Select a promo first.".to_owned()),
                }
            } else {
                c.add_regular_load(&phone, &state.get_load_amount())
            };

            match result {
                Ok(()) => {
                    state.set_modal(PosModalKind::None);
                    state.set_form_error(SharedString::new());
                    sync_pos_ui(&ui, &c, &models);
                }
                Err(err) => state.set_form_error(err.into()),
            }
        });
    }

    {
        let (ui_w, ctrl, resolve_row) = (ui.as_weak(), ctrl.clone(), resolve_row.clone());
        actions.on_open_mark_sent(move |idx| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            let Some(ui) = ui_w.upgrade() else { return };
            let Some(summary) = ctrl.borrow().load_summary_for_row(row) else {
                return;
            };
            resolve_row.set(Some(row));
            let state = ui.global::<PosState>();
            state.set_resolve_target_summary(summary);
            state.set_resolve_reference(SharedString::new());
            state.set_form_error(SharedString::new());
            state.set_modal(PosModalKind::ResolveLoad);
        });
    }

    {
        let (ui_w, ctrl, models, banner, resolve_row) = (
            ui.as_weak(),
            ctrl.clone(),
            models.clone(),
            banner.clone(),
            resolve_row.clone(),
        );
        actions.on_confirm_mark_sent(move || {
            let Some(row) = resolve_row.get() else { return };
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<PosState>();
            let mut c = ctrl.borrow_mut();

            match c.resolve_load_sent(row, &state.get_resolve_reference()) {
                Ok(()) => {
                    resolve_row.set(None);
                    state.set_modal(PosModalKind::None);
                    state.set_form_error(SharedString::new());
                    state.set_resolve_reference(SharedString::new());
                    banner.show_routine(&ui, BadgeTone::Good, "Marked e-load sent");
                    sync_pos_ui(&ui, &c, &models);
                }
                Err(err) => state.set_form_error(err.into()),
            }
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_mark_load_failed(move |idx| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            match c.resolve_load_failed(row) {
                Ok(()) => {
                    banner.show_routine(&ui, BadgeTone::Warn, "Marked e-load failed");
                    sync_pos_ui(&ui, &c, &models);
                }
                Err(msg) => banner.show_rejection(&ui, &msg),
            }
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_remove_load(move |idx| {
            run_pos_row(&ui_w, &ctrl, &models, &banner, idx, PosController::remove_load_row);
        });
    }

    {
        let (ui_w, resolve_row) = (ui.as_weak(), resolve_row.clone());
        actions.on_close_modal(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            resolve_row.set(None);
            let state = ui.global::<PosState>();
            state.set_form_error(SharedString::new());
            state.set_modal(PosModalKind::None);
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_cash_edited(move |val| {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            c.set_cash_input(val.to_string());
            sync_pos_ui(&ui, &c, &models);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_hold_sale(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<PosState>();
            let mut c = ctrl.borrow_mut();
            match c.hold_current_sale() {
                Ok(()) => {
                    banner.show_routine(&ui, BadgeTone::Warn, "Sale placed on hold");
                    sync_pos_ui(&ui, &c, &models);
                    if !ui.global::<Layout>().get_touch() {
                        state.set_search_focus_token(state.get_search_focus_token().wrapping_add(1));
                    }
                }
                Err(msg) => {
                    banner.show_rejection(&ui, &msg);
                    sync_pos_ui(&ui, &c, &models);
                }
            }
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_open_held_sales(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            if let Err(err) = c.refresh() {
                banner.show_db_error(&ui, &err);
                return;
            }
            sync_pos_ui(&ui, &c, &models);
            let state = ui.global::<PosState>();
            state.set_form_error(SharedString::new());
            state.set_modal(PosModalKind::HeldSales);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_resume_held_sale(move |idx| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<PosState>();
            let mut c = ctrl.borrow_mut();
            match c.resume_held_row(row) {
                Ok(()) => {
                    state.set_modal(PosModalKind::None);
                    state.set_form_error(SharedString::new());
                    sync_pos_ui(&ui, &c, &models);
                }
                Err(msg) => {
                    state.set_modal(PosModalKind::None);
                    banner.show_rejection(&ui, &msg);
                }
            }
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_cancel_sale(move || {
            run_pos_banner_op(
                &ui_w,
                &ctrl,
                &models,
                &banner,
                PosController::cancel_current_sale,
                BadgeTone::Neutral,
                "Sale cancelled",
            );
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_complete_sale(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<PosState>();
            let mut c = ctrl.borrow_mut();
            c.set_cash_input(state.get_cash_input().to_string());
            match c.complete_current_sale() {
                Ok(msg) => {
                    banner.show_routine(&ui, BadgeTone::Good, msg);
                    sync_pos_ui(&ui, &c, &models);
                    if !ui.global::<Layout>().get_touch() {
                        state.set_search_focus_token(state.get_search_focus_token().wrapping_add(1));
                    }
                }
                Err(msg) => {
                    banner.show_rejection(&ui, &msg);
                    sync_pos_ui(&ui, &c, &models);
                }
            }
        });
    }

    {
        let (ui_w, banner) = (ui.as_weak(), banner.clone());
        actions.on_dismiss_banner(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            banner.dismiss(&ui);
        });
    }
}

fn bind_inventory_actions(
    ui: &MainWindow,
    ctrl: &Rc<RefCell<InventoryController>>,
    models: &Rc<InventoryModels>,
    banner: &Rc<ScreenBanner>,
) {
    let actions = ui.global::<InventoryActions>();

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_search_edited(move |text| {
            run_inventory_query(&ui_w, &ctrl, &models, &banner, |c| {
                c.set_query(text.to_string())
            });
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_clear_filters(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            if let Err(err) = c.clear_filters() {
                banner.show_db_error(&ui, &err);
                return;
            }
            let state = ui.global::<InventoryState>();
            state.set_search_query(SharedString::new());
            state.set_category_index(c.category_index());
            state.set_status_index(c.status_index());
            state.set_preset_index(c.preset_index());
            sync_inventory_ui(&ui, &c, &models);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_category_changed(move |idx| {
            run_inventory_query(&ui_w, &ctrl, &models, &banner, |c| {
                c.set_category_index(idx)
            });
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_status_changed(move |idx| {
            run_inventory_query(&ui_w, &ctrl, &models, &banner, |c| c.set_status_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_preset_changed(move |idx| {
            run_inventory_query(&ui_w, &ctrl, &models, &banner, |c| c.set_preset_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_sort_changed(move |idx| {
            run_inventory_query(&ui_w, &ctrl, &models, &banner, |c| c.set_sort_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_row_selected(move |idx| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            run_inventory_query(&ui_w, &ctrl, &models, &banner, |c| c.select_row(row));
        });
    }

    {
        let ui_w = ui.as_weak();
        actions.on_open_create_product(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<InventoryState>();
            write_product_form(
                &state,
                &ProductFormValues {
                    category_index: 0,
                    name: SharedString::new(),
                    brand: SharedString::new(),
                    strength: SharedString::new(),
                    size: SharedString::new(),
                    markup: SharedString::new(),
                    price_override: SharedString::new(),
                    status_index: 0,
                },
            );
            state.set_form_error(SharedString::new());
            state.set_modal(ModalKind::CreateProduct);
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_open_edit_product(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let Some(values) = ctrl.borrow().edit_form_for_selected() else {
                return;
            };
            let state = ui.global::<InventoryState>();
            write_product_form(&state, &values);
            state.set_form_error(SharedString::new());
            state.set_modal(ModalKind::EditProduct);
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_open_receive_batch(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            if !ctrl.borrow().has_selection() {
                return;
            }
            let state = ui.global::<InventoryState>();
            state.set_batch_qty(SharedString::new());
            state.set_batch_total_cost(SharedString::new());
            state.set_batch_expiry(SharedString::new());
            state.set_form_error(SharedString::new());
            state.set_modal(ModalKind::ReceiveBatch);
        });
    }

    {
        let (ui_w, ctrl, banner) = (ui.as_weak(), ctrl.clone(), banner.clone());
        actions.on_open_discard_batch(move |idx| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            match c.open_discard_batch(row) {
                Ok(summary) => {
                    let state = ui.global::<InventoryState>();
                    state.set_discard_batch_summary(summary);
                    state.set_form_error(SharedString::new());
                    state.set_modal(ModalKind::DiscardBatch);
                }
                Err(err) => banner.show_rejection(&ui, &err),
            }
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_close_modal(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            ctrl.borrow_mut().cancel_discard_batch();
            let state = ui.global::<InventoryState>();
            state.set_form_error(SharedString::new());
            state.set_discard_batch_summary(SharedString::new());
            state.set_modal(ModalKind::None);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_submit_product_form(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<InventoryState>();
            let form = read_product_form(&state);
            let modal = state.get_modal();

            let mut c = ctrl.borrow_mut();
            let result = match modal {
                ModalKind::CreateProduct => c.create_product(&form).map(|p| format!("Added {}", p.name)),
                ModalKind::EditProduct => {
                    c.update_selected_product(&form).map(|p| format!("Saved {}", p.name))
                }
                _ => return,
            };

            match result {
                Ok(msg) => {
                    state.set_modal(ModalKind::None);
                    state.set_form_error(SharedString::new());
                    banner.show_routine(&ui, BadgeTone::Good, msg);
                    sync_inventory_ui(&ui, &c, &models);
                }
                Err(err) => {
                    state.set_form_error(err.into());
                }
            }
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_submit_batch_form(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<InventoryState>();
            let mut c = ctrl.borrow_mut();

            match c.receive_batch_for_selected(
                &state.get_batch_qty(),
                &state.get_batch_total_cost(),
                &state.get_batch_expiry(),
            ) {
                Ok(batch) => {
                    state.set_modal(ModalKind::None);
                    state.set_form_error(SharedString::new());
                    banner.show_routine(
                        &ui,
                        BadgeTone::Good,
                        slint::format!(
                            "Received {} units ({}/unit)",
                            batch.qty_received,
                            batch.unit_cost
                        ),
                    );
                    sync_inventory_ui(&ui, &c, &models);
                }
                Err(err) => {
                    state.set_form_error(err.into());
                }
            }
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_confirm_discard_batch(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<InventoryState>();
            let mut c = ctrl.borrow_mut();

            match c.confirm_discard_batch() {
                Ok(batch) => {
                    let qty = batch.discarded.map_or(0, |d| d.qty);
                    let unit_word = if qty == 1 { "unit" } else { "units" };
                    state.set_modal(ModalKind::None);
                    state.set_form_error(SharedString::new());
                    state.set_discard_batch_summary(SharedString::new());
                    banner.show_routine(
                        &ui,
                        BadgeTone::Good,
                        slint::format!("Discarded {qty} expired {unit_word}"),
                    );
                    sync_inventory_ui(&ui, &c, &models);
                }
                Err(err) => {
                    state.set_form_error(err.into());
                }
            }
        });
    }

    {
        let (ui_w, banner) = (ui.as_weak(), banner.clone());
        actions.on_dismiss_banner(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            banner.dismiss(&ui);
        });
    }
}

#[tracing::instrument(skip_all, fields(screen = "pos"))]
fn run_pos_db(
    ui_w: &Weak<MainWindow>,
    ctrl: &RefCell<PosController>,
    models: &PosModels,
    banner: &ScreenBanner,
    op: impl FnOnce(&mut PosController) -> Result<(), DbError>,
) {
    let Some(ui) = ui_w.upgrade() else { return };
    let mut c = ctrl.borrow_mut();
    match op(&mut c) {
        Ok(()) => sync_pos_ui(&ui, &c, models),
        Err(err) => banner.show_db_error(&ui, &err),
    }
}

fn run_pos_row(
    ui_w: &Weak<MainWindow>,
    ctrl: &RefCell<PosController>,
    models: &PosModels,
    banner: &Rc<ScreenBanner>,
    idx: i32,
    op: impl FnOnce(&mut PosController, usize) -> Result<(), String>,
) {
    let Ok(row) = usize::try_from(idx) else {
        return;
    };
    let Some(ui) = ui_w.upgrade() else { return };
    let mut c = ctrl.borrow_mut();
    match op(&mut c, row) {
        Ok(()) => sync_pos_ui(&ui, &c, models),
        Err(msg) => banner.show_rejection(&ui, &msg),
    }
}

fn run_pos_banner_op(
    ui_w: &Weak<MainWindow>,
    ctrl: &RefCell<PosController>,
    models: &PosModels,
    banner_ctrl: &Rc<ScreenBanner>,
    op: impl FnOnce(&mut PosController) -> Result<(), String>,
    tone: BadgeTone,
    banner: &str,
) {
    let Some(ui) = ui_w.upgrade() else { return };
    let mut c = ctrl.borrow_mut();
    match op(&mut c) {
        Ok(()) => {
            banner_ctrl.show_routine(&ui, tone, banner);
            sync_pos_ui(&ui, &c, models);
        }
        Err(msg) => banner_ctrl.show_rejection(&ui, &msg),
    }
}

fn sync_pos_ui(ui: &MainWindow, ctrl: &PosController, models: &PosModels) {
    let snap = ctrl.snapshot();
    let product_count = i32::try_from(snap.products.len()).unwrap_or(i32::MAX);
    models.products.set_vec(snap.products);
    models.goods.set_vec(snap.goods);
    models.loads.set_vec(snap.loads);
    models.promos.set_vec(snap.promos);
    models.held_sales.set_vec(snap.held_sales);

    let state = ui.global::<PosState>();
    state.set_product_count(product_count);
    state.set_sale_label(snap.sale_label);
    state.set_sale_status_text(snap.sale_status_text);
    state.set_sale_status_tone(snap.sale_status_tone);
    state.set_has_active_sale(snap.has_active_sale);
    state.set_can_hold(snap.can_hold);
    state.set_can_cancel(snap.can_cancel);
    state.set_can_complete(snap.can_complete);
    state.set_checkout_hint(snap.checkout_hint);
    state.set_held_count(snap.held_count);
    state.set_total_text(snap.total_text);
    state.set_change_text(snap.change_text);
    state.set_change_tone(snap.change_tone);
    if state.get_cash_input().as_str() != ctrl.cash_input() {
        state.set_cash_input(ctrl.cash_input().into());
    }
}

#[tracing::instrument(skip_all, fields(screen = "inventory"))]
fn run_inventory_query(
    ui_w: &Weak<MainWindow>,
    ctrl: &RefCell<InventoryController>,
    models: &InventoryModels,
    banner: &ScreenBanner,
    op: impl FnOnce(&mut InventoryController) -> Result<(), DbError>,
) {
    let Some(ui) = ui_w.upgrade() else { return };
    let mut c = ctrl.borrow_mut();
    match op(&mut c) {
        Ok(()) => sync_inventory_ui(&ui, &c, models),
        Err(err) => banner.show_db_error(&ui, &err),
    }
}

fn sync_inventory_ui(ui: &MainWindow, ctrl: &InventoryController, models: &InventoryModels) {
    let snap = ctrl.snapshot();
    let count = i32::try_from(snap.products.len()).unwrap_or(i32::MAX);
    models.products.set_vec(snap.products);
    models.batches.set_vec(snap.batches);

    let state = ui.global::<InventoryState>();
    state.set_product_count(count);
    state.set_selected_row(snap.selected_row);
    state.set_detail(snap.detail);
}

fn write_product_form(state: &InventoryState<'_>, values: &ProductFormValues) {
    state.set_form_category_index(values.category_index);
    state.set_form_name(values.name.clone());
    state.set_form_brand(values.brand.clone());
    state.set_form_strength(values.strength.clone());
    state.set_form_size(values.size.clone());
    state.set_form_markup(values.markup.clone());
    state.set_form_price_override(values.price_override.clone());
    state.set_form_status_index(values.status_index);
}

fn read_product_form(state: &InventoryState<'_>) -> ProductFormValues {
    ProductFormValues {
        category_index: state.get_form_category_index(),
        name: state.get_form_name(),
        brand: state.get_form_brand(),
        strength: state.get_form_strength(),
        size: state.get_form_size(),
        markup: state.get_form_markup(),
        price_override: state.get_form_price_override(),
        status_index: state.get_form_status_index(),
    }
}

fn bind_eload_actions(
    ui: &MainWindow,
    ctrl: &Rc<RefCell<ELoadController>>,
    models: &Rc<ELoadModels>,
    banner: &Rc<ScreenBanner>,
) {
    let actions = ui.global::<ELoadActions>();

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_search_edited(move |text| {
            run_eload_query(&ui_w, &ctrl, &models, &banner, |c| {
                c.set_query(text.to_string())
            });
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_brand_changed(move |idx| {
            run_eload_query(&ui_w, &ctrl, &models, &banner, |c| c.set_brand_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_status_changed(move |idx| {
            run_eload_query(&ui_w, &ctrl, &models, &banner, |c| c.set_status_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_clear_filters(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            if let Err(err) = c.clear_filters() {
                banner.show_db_error(&ui, &err);
                return;
            }
            let state = ui.global::<ELoadState>();
            state.set_search_query(SharedString::new());
            state.set_brand_index(c.brand_index());
            state.set_status_index(c.status_index());
            sync_eload_ui(&ui, &c, &models);
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_open_create_promo(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            let values = c.open_create_promo();
            let preview = c.promo_price_preview(values.brand_index, &values.load_amount);
            let state = ui.global::<ELoadState>();
            write_promo_form(&state, &values, preview);
            state.set_form_error(SharedString::new());
            state.set_modal(ELoadModalKind::CreatePromo);
        });
    }

    {
        let (ui_w, ctrl, banner) = (ui.as_weak(), ctrl.clone(), banner.clone());
        actions.on_open_edit_promo(move |idx| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            match c.open_edit_promo(row) {
                Ok(values) => {
                    let preview = c.promo_price_preview(values.brand_index, &values.load_amount);
                    let state = ui.global::<ELoadState>();
                    write_promo_form(&state, &values, preview);
                    state.set_form_error(SharedString::new());
                    state.set_modal(ELoadModalKind::EditPromo);
                }
                Err(err) => banner.show_rejection(&ui, &err),
            }
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_form_brand_changed(move |brand_idx| {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<ELoadState>();
            let amount = state.get_form_load_amount();
            let preview = ctrl.borrow().promo_price_preview(brand_idx, &amount);
            state.set_form_price_preview(preview);
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_form_load_amount_edited(move |amount| {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<ELoadState>();
            let brand_idx = state.get_form_brand_index();
            let preview = ctrl.borrow().promo_price_preview(brand_idx, &amount);
            state.set_form_price_preview(preview);
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_close_modal(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            ctrl.borrow_mut().cancel_modal();
            let state = ui.global::<ELoadState>();
            state.set_form_error(SharedString::new());
            state.set_modal(ELoadModalKind::None);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_submit_promo_form(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<ELoadState>();
            let form = read_promo_form(&state);
            let modal = state.get_modal();

            let mut c = ctrl.borrow_mut();
            let result = match modal {
                ELoadModalKind::CreatePromo => {
                    c.create_promo(&form).map(|p| format!("Added promo {}", p.code))
                }
                ELoadModalKind::EditPromo => c
                    .update_editing_promo(&form)
                    .map(|p| format!("Saved promo {}", p.code)),
                _ => return,
            };

            match result {
                Ok(msg) => {
                    state.set_modal(ELoadModalKind::None);
                    state.set_form_error(SharedString::new());
                    banner.show_routine(&ui, BadgeTone::Good, msg);
                    sync_eload_ui(&ui, &c, &models);
                }
                Err(err) => state.set_form_error(err.into()),
            }
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_save_smart_markup(move || {
            save_network_markup(
                &ui_w,
                &ctrl,
                &models,
                &banner,
                Network::Smart,
                "Smart & TNT",
                |s| s.get_smart_markup_input(),
                |s, val| s.set_smart_markup_input(val),
            );
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_save_globe_markup(move || {
            save_network_markup(
                &ui_w,
                &ctrl,
                &models,
                &banner,
                Network::Globe,
                "Globe & TM",
                |s| s.get_globe_markup_input(),
                |s, val| s.set_globe_markup_input(val),
            );
        });
    }

    {
        let (ui_w, banner) = (ui.as_weak(), banner.clone());
        actions.on_dismiss_banner(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            banner.dismiss(&ui);
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn save_network_markup(
    ui_w: &Weak<MainWindow>,
    ctrl: &RefCell<ELoadController>,
    models: &ELoadModels,
    banner: &Rc<ScreenBanner>,
    network: Network,
    label: &str,
    read_input: impl FnOnce(&ELoadState<'_>) -> SharedString,
    write_input: impl FnOnce(&ELoadState<'_>, SharedString),
) {
    let Some(ui) = ui_w.upgrade() else { return };
    let state = ui.global::<ELoadState>();
    let raw = read_input(&state);
    let mut c = ctrl.borrow_mut();

    match c.set_network_markup(network, &raw) {
        Ok(rate) => {
            state.set_markup_error(SharedString::new());
            write_input(&state, crate::format::format_markup_editable(rate));
            banner.show_routine(
                &ui,
                BadgeTone::Good,
                slint::format!("Saved {label} markup ({rate})"),
            );
            sync_eload_ui(&ui, &c, models);
        }
        Err(msg) => state.set_markup_error(msg.into()),
    }
}

#[tracing::instrument(skip_all, fields(screen = "eload"))]
fn run_eload_query(
    ui_w: &Weak<MainWindow>,
    ctrl: &RefCell<ELoadController>,
    models: &ELoadModels,
    banner: &ScreenBanner,
    op: impl FnOnce(&mut ELoadController) -> Result<(), DbError>,
) {
    let Some(ui) = ui_w.upgrade() else { return };
    let mut c = ctrl.borrow_mut();
    match op(&mut c) {
        Ok(()) => sync_eload_ui(&ui, &c, models),
        Err(err) => banner.show_db_error(&ui, &err),
    }
}

fn sync_eload_ui(ui: &MainWindow, ctrl: &ELoadController, models: &ELoadModels) {
    let snap = ctrl.snapshot();
    let count = i32::try_from(snap.promos.len()).unwrap_or(i32::MAX);
    models.promos.set_vec(snap.promos);

    let state = ui.global::<ELoadState>();
    state.set_promo_count(count);
    state.set_smart_markup_display(snap.smart_markup_display);
    state.set_smart_sample_text(snap.smart_sample_text);
    state.set_globe_markup_display(snap.globe_markup_display);
    state.set_globe_sample_text(snap.globe_sample_text);
}

fn sync_eload_markup_inputs(ui: &MainWindow, ctrl: &ELoadController) {
    let snap = ctrl.snapshot();
    let state = ui.global::<ELoadState>();
    state.set_smart_markup_input(snap.smart_markup_editable);
    state.set_globe_markup_input(snap.globe_markup_editable);
}

fn write_promo_form(state: &ELoadState<'_>, values: &PromoFormValues, price_preview: SharedString) {
    state.set_form_brand_index(values.brand_index);
    state.set_form_code(values.code.clone());
    state.set_form_description(values.description.clone());
    state.set_form_load_amount(values.load_amount.clone());
    state.set_form_price_preview(price_preview);
    state.set_form_status_index(values.status_index);
}

fn read_promo_form(state: &ELoadState<'_>) -> PromoFormValues {
    PromoFormValues {
        brand_index: state.get_form_brand_index(),
        code: state.get_form_code(),
        description: state.get_form_description(),
        load_amount: state.get_form_load_amount(),
        status_index: state.get_form_status_index(),
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_sales_actions(
    ui: &MainWindow,
    ctrl: &Rc<RefCell<SalesController>>,
    models: &Rc<SalesModels>,
    banner: &Rc<ScreenBanner>,
    pos_ctrl: &Rc<RefCell<PosController>>,
    pos_models: &Rc<PosModels>,
    inv_ctrl: &Rc<RefCell<InventoryController>>,
    inv_models: &Rc<InventoryModels>,
) {
    let actions = ui.global::<SalesActions>();

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_search_edited(move |text| {
            run_sales_query(&ui_w, &ctrl, &models, &banner, |c| c.set_query(&text));
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_date_filter_changed(move |idx| {
            run_sales_query(&ui_w, &ctrl, &models, &banner, |c| {
                c.set_date_filter_index(idx)
            });
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_clear_filters(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            if let Err(err) = c.clear_filters() {
                banner.show_db_error(&ui, &err);
                return;
            }
            let state = ui.global::<SalesState>();
            state.set_search_query(SharedString::new());
            state.set_date_filter_index(c.date_filter_index());
            sync_sales_ui(&ui, &c, &models);
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_select_sale(move |idx| {
            run_sales_query(&ui_w, &ctrl, &models, &banner, |c| c.select_row(idx));
        });
    }

    {
        let (ui_w, ctrl, models, banner) =
            (ui.as_weak(), ctrl.clone(), models.clone(), banner.clone());
        actions.on_open_refund(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            match c.open_refund_draft() {
                Ok(()) => {
                    let state = ui.global::<SalesState>();
                    state.set_refund_reason(SharedString::new());
                    state.set_form_error(SharedString::new());
                    sync_sales_draft(&ui, &c, &models);
                    state.set_modal(SalesModalKind::Refund);
                }
                Err(msg) => banner.show_rejection(&ui, &msg),
            }
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_increment_refund_qty(move |idx| {
            step_sales_draft(&ui_w, &ctrl, &models, idx, SalesController::increment_draft_qty);
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_decrement_refund_qty(move |idx| {
            step_sales_draft(&ui_w, &ctrl, &models, idx, SalesController::decrement_draft_qty);
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_set_refund_qty(move |idx, val| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            let result = c.set_draft_qty_text(row, &val);
            if let Some(updated) = c.draft_row(row) {
                models.refund_rows.set_row_data(row, updated);
            }
            let state = ui.global::<SalesState>();
            state.set_refund_total_preview(c.refund_total_preview());
            match result {
                Ok(()) => state.set_form_error(SharedString::new()),
                Err(msg) => state.set_form_error(msg.into()),
            }
        });
    }

    {
        let (ui_w, ctrl, models, banner, pos_ctrl, pos_models, inv_ctrl, inv_models) = (
            ui.as_weak(),
            ctrl.clone(),
            models.clone(),
            banner.clone(),
            pos_ctrl.clone(),
            pos_models.clone(),
            inv_ctrl.clone(),
            inv_models.clone(),
        );
        actions.on_submit_refund(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<SalesState>();
            let reason = state.get_refund_reason().to_string();

            let result = {
                let mut c = ctrl.borrow_mut();
                let res = c.submit_refund(&reason);
                if res.is_ok() {
                    sync_sales_ui(&ui, &c, &models);
                }
                res
            };

            match result {
                Ok(msg) => {
                    state.set_modal(SalesModalKind::None);
                    state.set_refund_reason(SharedString::new());
                    state.set_form_error(SharedString::new());
                    banner.show_routine(&ui, BadgeTone::Good, msg);

                    {
                        let mut pos = pos_ctrl.borrow_mut();
                        if let Err(err) = pos.refresh() {
                            banner.show_db_error(&ui, &err);
                        } else {
                            sync_pos_ui(&ui, &pos, &pos_models);
                        }
                    }
                    {
                        let mut inv = inv_ctrl.borrow_mut();
                        if let Err(err) = inv.refresh() {
                            banner.show_db_error(&ui, &err);
                        } else {
                            sync_inventory_ui(&ui, &inv, &inv_models);
                        }
                    }
                }
                Err(msg) => state.set_form_error(msg.into()),
            }
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_close_modal(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            c.cancel_modal();
            sync_sales_draft(&ui, &c, &models);
            let state = ui.global::<SalesState>();
            state.set_refund_reason(SharedString::new());
            state.set_form_error(SharedString::new());
            state.set_modal(SalesModalKind::None);
        });
    }

    {
        let (ui_w, banner) = (ui.as_weak(), banner.clone());
        actions.on_dismiss_banner(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            banner.dismiss(&ui);
        });
    }
}

fn step_sales_draft(
    ui_w: &Weak<MainWindow>,
    ctrl: &RefCell<SalesController>,
    models: &SalesModels,
    idx: i32,
    op: fn(&mut SalesController, usize) -> Result<(), String>,
) {
    let Ok(row) = usize::try_from(idx) else {
        return;
    };
    let Some(ui) = ui_w.upgrade() else { return };
    let mut c = ctrl.borrow_mut();
    let result = op(&mut c, row);
    if let Some(updated) = c.draft_row(row) {
        models.refund_rows.set_row_data(row, updated);
    }
    let state = ui.global::<SalesState>();
    state.set_refund_total_preview(c.refund_total_preview());
    match result {
        Ok(()) => state.set_form_error(SharedString::new()),
        Err(msg) => state.set_form_error(msg.into()),
    }
}

#[tracing::instrument(skip_all, fields(screen = "sales"))]
fn run_sales_query(
    ui_w: &Weak<MainWindow>,
    ctrl: &RefCell<SalesController>,
    models: &SalesModels,
    banner: &ScreenBanner,
    op: impl FnOnce(&mut SalesController) -> Result<(), DbError>,
) {
    let Some(ui) = ui_w.upgrade() else { return };
    let mut c = ctrl.borrow_mut();
    match op(&mut c) {
        Ok(()) => sync_sales_ui(&ui, &c, models),
        Err(err) => banner.show_db_error(&ui, &err),
    }
}

fn sync_sales_ui(ui: &MainWindow, ctrl: &SalesController, models: &SalesModels) {
    let snap = ctrl.snapshot();
    let count = i32::try_from(snap.sales.len()).unwrap_or(i32::MAX);
    models.sales.set_vec(snap.sales);
    models.detail_goods.set_vec(snap.detail_goods);
    models.detail_loads.set_vec(snap.detail_loads);
    models.detail_refunds.set_vec(snap.detail_refunds);
    models.refund_rows.set_vec(snap.refund_rows);

    let state = ui.global::<SalesState>();
    state.set_sale_count(count);
    state.set_selected_row(snap.selected_row);
    state.set_has_active_filters(snap.has_active_filters);
    state.set_detail(snap.detail);
    state.set_refund_total_preview(snap.refund_total_preview);
}

fn sync_sales_draft(ui: &MainWindow, ctrl: &SalesController, models: &SalesModels) {
    let snap = ctrl.snapshot();
    models.refund_rows.set_vec(snap.refund_rows);
    ui.global::<SalesState>()
        .set_refund_total_preview(snap.refund_total_preview);
}

pub fn bind_settings(ui: &MainWindow, settings_path: PathBuf) {
    let ui_weak = ui.as_weak();
    ui.global::<SettingsActions>().on_save(move || {
        let Some(ui) = ui_weak.upgrade() else {
            return;
        };
        let current = settings::read(&ui);
        let state = ui.global::<SettingsState>();
        match settings::save(&settings_path, &current) {
            Ok(()) => state.set_error_text(SharedString::default()),
            Err(err) => {
                let path_str = settings_path.display().to_string();
                tracing::error!(path = path_str.as_str(), error = %err, "settings save failed");
                state.set_error_text(err.to_string().into());
            }
        }
    });
}

pub struct DatabaseSettingsConfig {
    pub conn: SharedConn,
    pub db_label: SharedString,
    pub log_dir_label: SharedString,
    pub backups_dir: Option<PathBuf>,
    pub initial_warning: Option<SharedString>,
    pub clock: Clock,
}

pub fn run_manual_backup(
    conn: &SharedConn,
    backups_dir: Option<&Path>,
    clock: Clock,
) -> (BadgeTone, SharedString) {
    let Some(dir) = backups_dir else {
        return (
            BadgeTone::Warn,
            "Backups are disabled while running an in-memory database.".into(),
        );
    };
    let local_now = clock.tz().to_local(clock.now_utc());
    let conn_ref = conn.borrow();
    match db::create_manual_backup(&conn_ref, dir, local_now) {
        Ok(path) => (
            BadgeTone::Good,
            slint::format!("Saved backup to {}", path.display()),
        ),
        Err(err) => {
            tracing::error!(screen = "settings", error = %err, "ui database operation failed");
            (BadgeTone::Danger, slint::format!("Backup failed: {err}"))
        }
    }
}

pub fn bind_database_settings(ui: &MainWindow, cfg: DatabaseSettingsConfig) {
    let state = ui.global::<SettingsState>();
    state.set_db_path_text(cfg.db_label);
    state.set_log_dir_text(cfg.log_dir_label);
    state.set_can_backup(cfg.backups_dir.is_some());
    if let Some(warning) = cfg.initial_warning {
        state.set_backup_status_tone(BadgeTone::Warn);
        state.set_backup_status_text(warning);
    } else {
        state.set_backup_status_tone(BadgeTone::Neutral);
        state.set_backup_status_text(SharedString::new());
    }

    let ui_weak = ui.as_weak();
    let conn = cfg.conn;
    let backups_dir = cfg.backups_dir;
    let clock = cfg.clock;
    ui.global::<SettingsActions>().on_backup_now(move || {
        let Some(ui) = ui_weak.upgrade() else {
            return;
        };
        let (tone, text) = run_manual_backup(&conn, backups_dir.as_deref(), clock);
        let state = ui.global::<SettingsState>();
        state.set_backup_status_tone(tone);
        state.set_backup_status_text(text);
    });
}

pub fn apply_update_status(ui: &MainWindow, status: &UpdateStatus) {
    let state = ui.global::<UpdateState>();
    match status {
        UpdateStatus::Available(info) => {
            let latest = slint::format!("v{}", info.version);
            let notes_text = if info.notes.is_empty() {
                SharedString::new()
            } else {
                format!("\u{2022} {}", info.notes.join("\n\u{2022} ")).into()
            };
            state.set_available(true);
            state.set_latest_version(latest.clone());
            state.set_notes_text(notes_text);
            state.set_download_url(info.download_url.as_str().into());
            state.set_status_text(slint::format!(
                "Version {latest} is available. Install it after closing time."
            ));
        }
        UpdateStatus::UpToDate(version) => {
            state.set_available(false);
            state.set_latest_version(SharedString::new());
            state.set_notes_text(SharedString::new());
            state.set_download_url(SharedString::new());
            state.set_status_text(slint::format!("Up to date (v{version})."));
        }
        UpdateStatus::CheckFailed(_) => {
            state.set_available(false);
            state.set_latest_version(SharedString::new());
            state.set_notes_text(SharedString::new());
            state.set_download_url(SharedString::new());
            state.set_status_text("Couldn't check for updates.".into());
        }
    }
}

pub fn set_update_in_memory_status(ui: &MainWindow) {
    ui.global::<UpdateState>()
        .set_status_text("Update checks are off for test sessions.".into());
}

pub fn bind_updates(
    ui: &MainWindow,
    check_enabled: bool,
    open_url: fn(&str) -> Result<(), String>,
) {
    let state = ui.global::<UpdateState>();
    state.set_current_version(concat!("v", env!("CARGO_PKG_VERSION")).into());
    state.set_available(false);
    state.set_latest_version(SharedString::new());
    state.set_notes_text(SharedString::new());
    state.set_download_url(SharedString::new());
    state.set_check_enabled(check_enabled);
    state.set_status_text(if check_enabled {
        "Checking for updates\u{2026}".into()
    } else {
        "Update checks are off.".into()
    });

    let ui_weak = ui.as_weak();
    ui.global::<UpdateActions>().on_open_download(move || {
        let Some(ui) = ui_weak.upgrade() else {
            return;
        };
        let url = ui.global::<UpdateState>().get_download_url();
        if url.is_empty() {
            return;
        }
        if !update::is_allowed_download_url(url.as_str(), update::ALLOWED_DOWNLOAD_PREFIX) {
            tracing::warn!(
                target: "pharmacia_ui::update",
                url = url.as_str(),
                "update download blocked",
            );
            return;
        }
        let settings_state = ui.global::<SettingsState>();
        match open_url(url.as_str()) {
            Ok(()) => {
                settings_state.set_error_text(SharedString::default());
                tracing::info!(
                    target: "pharmacia_ui::update",
                    url = url.as_str(),
                    "update download opened",
                );
            }
            Err(err) => {
                tracing::warn!(
                    target: "pharmacia_ui::update",
                    url = url.as_str(),
                    error = err.as_str(),
                    "update download open failed",
                );
                settings_state.set_error_text(slint::format!(
                    "Couldn't open the browser. Download it from: {url}"
                ));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use chrono::{DateTime, NaiveDate, TimeZone, Utc};
    use pharmacia_core::db::product::{create_product, list_products};
    use pharmacia_core::money::MarkupRate;
    use pharmacia_core::product::{Category, NewProduct, ProductFilter, ProductStatus};

    use super::*;
    use crate::time::LocalTz;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "pharmacia-app-test-{}-{}-{n}",
                tag,
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixed_utc() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 14, 1, 55, 9).unwrap()
    }

    #[test]
    fn run_manual_backup_writes_timestamped_snapshot_and_handles_in_memory_and_errors() {
        let dir = TempDirGuard::new("manual-backup");
        let db_path = dir.path().join("pharmacia.db");
        let mut conn = db::open(&db_path).unwrap();
        create_product(
            &mut conn,
            NewProduct {
                name: "Alcohol".into(),
                size: None,
                markup: MarkupRate::try_from("25").unwrap(),
                price_override: None,
                category: Category::Misc,
                status: ProductStatus::Active,
            },
        )
        .unwrap();

        let shared = Rc::new(RefCell::new(conn));
        let tz = LocalTz::fixed_east_opt(8 * 3600).unwrap();
        let clock = Clock::with_tz(fixed_utc, tz);

        // 1) In-memory mode disables backups.
        let (tone, msg) = run_manual_backup(&shared, None, clock);
        assert_eq!(tone, BadgeTone::Warn);
        assert_eq!(
            msg.as_str(),
            "Backups are disabled while running an in-memory database."
        );

        // 2) File-backed DB creates a readable snapshot.
        let backups_dir = db::default_backups_dir(&db_path);
        let (tone, msg) = run_manual_backup(&shared, Some(&backups_dir), clock);
        assert_eq!(tone, BadgeTone::Good);
        assert!(msg.as_str().starts_with("Saved backup to "));
        let expected_path = backups_dir.join("pharmacia-manual-2026-12-14-095509.db");
        assert!(expected_path.exists());
        let snap = db::open(&expected_path).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        assert_eq!(
            list_products(&snap, &ProductFilter::default(), today)
                .unwrap()
                .len(),
            1
        );

        // 3) Unwritable backups_dir returns Danger status.
        let blocked = dir.path().join("blocked");
        fs::write(&blocked, b"file").unwrap();
        let (tone, msg) = run_manual_backup(&shared, Some(&blocked), clock);
        assert_eq!(tone, BadgeTone::Danger);
        assert!(msg.as_str().starts_with("Backup failed: "));
    }
}
