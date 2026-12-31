use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Mutex;

use chrono::{DateTime, FixedOffset, Utc};
use pharmacia_core::db::open_in_memory;
use pharmacia_ui::demo::seed_demo_if_empty_with_clock;
use pharmacia_ui::eload::ELoadController;
use pharmacia_ui::inventory::InventoryController;
use pharmacia_ui::pos::PosController;
use pharmacia_ui::sales::SalesController;
use pharmacia_ui::settings::{self, LayoutChoice, Settings};
use pharmacia_ui::time::Clock;
use pharmacia_ui::{
    AppActions, AppScreen, AppState, ELoadActions, ELoadModalKind, ELoadState, InventoryActions,
    InventoryState, Layout, MainWindow, ModalKind, Nav, PosActions, PosModalKind, PosState,
    SalesActions, SalesModalKind, SalesState, SettingsState, SharedConn, app,
};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{
    Key, Platform, PlatformError, WindowAdapter, WindowEvent, WindowEventDispatchResult,
};
use slint::{ComponentHandle, Model, PhysicalSize, Rgb8Pixel, SharedString};

const DEFAULT_EXIT_PROMPT: &str =
    "Close the app? Saved sales and inventory changes stay on this device.";

static TEST_LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    static LAST_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct HeadlessPlatform;

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        LAST_WINDOW.with(|slot| *slot.borrow_mut() = Some(window.clone()));
        Ok(window)
    }
}

fn ensure_headless_platform() {
    let _ = slint::platform::set_platform(Box::new(HeadlessPlatform));
}

fn fixed_clock_pht() -> Clock {
    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z")
            .unwrap()
            .to_utc()
    }
    Clock::with_offset(now, FixedOffset::east_opt(8 * 3600).unwrap())
}

fn render_frame(msw: &MinimalSoftwareWindow) {
    let size = msw.size();
    let width = size.width.max(1);
    let height = size.height.max(1);
    let mut buffer = vec![Rgb8Pixel::new(0, 0, 0); (width * height) as usize];
    msw.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, width as usize);
    });
}

fn setup_app(
    size: PhysicalSize,
    layout_choice: LayoutChoice,
) -> (MainWindow, Rc<MinimalSoftwareWindow>, Rc<Cell<usize>>) {
    ensure_headless_platform();
    let clock = fixed_clock_pht();
    let mut conn = open_in_memory().expect("in-memory sqlite db");
    seed_demo_if_empty_with_clock(&mut conn, clock).expect("seed demo data");
    let shared: SharedConn = Rc::new(RefCell::new(conn));

    let pos_ctrl = PosController::with_local_clock(shared.clone(), clock).expect("pos ctrl");
    let sales_ctrl = SalesController::with_local_clock(shared.clone(), clock).expect("sales ctrl");
    let inv_ctrl =
        InventoryController::with_shared_local_clock(shared.clone(), clock).expect("inv ctrl");
    let eload_ctrl = ELoadController::new(shared).expect("eload ctrl");

    let ui = MainWindow::new().expect("create MainWindow");
    let msw = LAST_WINDOW
        .with(|slot| slot.borrow().clone())
        .expect("headless window adapter");

    let initial_settings = Settings {
        layout: layout_choice,
        ..Settings::default()
    };
    settings::apply(&ui, &initial_settings);
    app::bind(&ui, pos_ctrl, sales_ctrl, inv_ctrl, eload_ctrl);

    let exit_count = Rc::new(Cell::new(0));
    let exit_counter = exit_count.clone();
    app::bind_exit_action(&ui, move || {
        exit_counter.set(exit_counter.get() + 1);
    });

    msw.set_size(size);
    ui.show().expect("show MainWindow");
    render_frame(&msw);

    (ui, msw, exit_count)
}

fn add_first_sellable_product(ui: &MainWindow, msw: &MinimalSoftwareWindow) {
    let pos_state = ui.global::<PosState>();
    let products = pos_state.get_products();
    let idx = (0..products.row_count())
        .find(|&i| products.row_data(i).is_some_and(|p| p.can_add))
        .expect("seeded catalog should have a sellable product");
    ui.global::<PosActions>().invoke_add_product(idx as i32);
    render_frame(msw);
    assert!(
        pos_state.get_goods().row_count() > 0,
        "expected adding product row {idx} to populate cart"
    );
}

fn dispatch_back(ui: &MainWindow, msw: &MinimalSoftwareWindow) {
    let text: SharedString = Key::Back.into();
    let pressed = ui
        .window()
        .dispatch_event_with_result(WindowEvent::KeyPressed { text: text.clone() })
        .expect("dispatch KeyPressed Back");
    assert_eq!(pressed, WindowEventDispatchResult::Accepted);

    let released = ui
        .window()
        .dispatch_event_with_result(WindowEvent::KeyReleased { text })
        .expect("dispatch KeyReleased Back");
    assert_eq!(released, WindowEventDispatchResult::Accepted);

    slint::platform::update_timers_and_animations();
    render_frame(msw);
}

fn dispatch_escape(ui: &MainWindow, msw: &MinimalSoftwareWindow) -> WindowEventDispatchResult {
    let text: SharedString = Key::Escape.into();
    let pressed = ui
        .window()
        .dispatch_event_with_result(WindowEvent::KeyPressed { text: text.clone() })
        .expect("dispatch KeyPressed Escape");
    let _ = ui
        .window()
        .dispatch_event_with_result(WindowEvent::KeyReleased { text })
        .expect("dispatch KeyReleased Escape");
    slint::platform::update_timers_and_animations();
    render_frame(msw);
    pressed
}

#[test]
fn touch_startup_handles_back_repeat_cancel_and_confirm_exit() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (ui, msw, exit_count) = setup_app(PhysicalSize::new(390, 844), LayoutChoice::Compact);

    assert!(ui.global::<Layout>().get_touch());
    assert!(!ui.global::<AppState>().get_exit_modal_open());

    // Back #1 right after touch startup (no input focused) opens ExitConfirmModal.
    dispatch_back(&ui, &msw);
    let app_state = ui.global::<AppState>();
    assert!(app_state.get_exit_modal_open());
    assert_eq!(app_state.get_exit_modal_detail().as_str(), DEFAULT_EXIT_PROMPT);
    assert_eq!(exit_count.get(), 0);

    // Repeated Back key events are swallowed without dismissing or toggling the dialog.
    let repeat_res = ui
        .window()
        .dispatch_event_with_result(WindowEvent::KeyPressRepeated {
            text: Key::Back.into(),
        })
        .expect("dispatch KeyPressRepeated Back");
    assert_eq!(repeat_res, WindowEventDispatchResult::Accepted);
    assert!(app_state.get_exit_modal_open());
    assert_eq!(exit_count.get(), 0);

    // Back #2 dismisses ExitConfirmModal and keeps the app open.
    dispatch_back(&ui, &msw);
    assert!(!app_state.get_exit_modal_open());
    assert_eq!(exit_count.get(), 0);

    // Back #3 reopens ExitConfirmModal; confirming invokes the exit callback once.
    dispatch_back(&ui, &msw);
    assert!(app_state.get_exit_modal_open());
    ui.global::<AppActions>().invoke_confirm_exit();
    render_frame(&msw);
    assert!(!app_state.get_exit_modal_open());
    assert_eq!(exit_count.get(), 1);
}

#[test]
fn pos_layered_unwind_closes_settings_modal_cart_then_shows_pending_load_exit_prompt() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (ui, msw, exit_count) = setup_app(PhysicalSize::new(390, 844), LayoutChoice::Compact);

    let pos_actions = ui.global::<PosActions>();
    let pos_state = ui.global::<PosState>();
    add_first_sellable_product(&ui, &msw);
    pos_actions.invoke_open_add_load();
    pos_state.set_load_phone("09171234567".into());
    pos_state.set_load_amount("50".into());
    pos_actions.invoke_submit_load_form();
    render_frame(&msw);

    ui.global::<Nav>().set_pos_cart(true);
    render_frame(&msw);
    assert!(ui.global::<Nav>().get_pos_cart_open());

    pos_actions.invoke_open_mark_sent(0);
    render_frame(&msw);
    assert_eq!(pos_state.get_modal(), PosModalKind::ResolveLoad);

    ui.global::<SettingsState>().invoke_open_display();
    render_frame(&msw);
    assert!(ui.global::<SettingsState>().get_open());

    // Back #1: closes SettingsModal.
    dispatch_back(&ui, &msw);
    assert!(!ui.global::<SettingsState>().get_open());
    assert_eq!(pos_state.get_modal(), PosModalKind::ResolveLoad);
    assert!(ui.global::<Nav>().get_pos_cart_open());

    // Back #2: closes ResolveLoadModal.
    dispatch_back(&ui, &msw);
    assert_eq!(pos_state.get_modal(), PosModalKind::None);
    assert!(ui.global::<Nav>().get_pos_cart_open());

    // Back #3: closes compact POS Cart detail view.
    dispatch_back(&ui, &msw);
    assert!(!ui.global::<Nav>().get_pos_cart_open());
    assert!(!ui.global::<AppState>().get_exit_modal_open());

    // Back #4: opens ExitConfirmModal mentioning the pending e-load.
    dispatch_back(&ui, &msw);
    let app_state = ui.global::<AppState>();
    assert!(app_state.get_exit_modal_open());
    let detail = app_state.get_exit_modal_detail();
    assert!(
        detail.contains("pending e-load"),
        "expected pending e-load copy, got: {detail}"
    );
    assert_eq!(exit_count.get(), 0);
}

#[test]
fn non_pos_tabs_unwind_modals_and_detail_panes_then_confirm_exit_on_same_tab() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (ui, msw, exit_count) = setup_app(PhysicalSize::new(390, 844), LayoutChoice::Compact);

    // Seed a completed sale so Sales has a refundable row.
    add_first_sellable_product(&ui, &msw);
    ui.global::<PosActions>().invoke_complete_sale();
    render_frame(&msw);

    let app_actions = ui.global::<AppActions>();
    let app_state = ui.global::<AppState>();
    let nav = ui.global::<Nav>();

    // Inventory: ReceiveBatchModal -> detail -> ExitConfirmModal on Inventory.
    app_actions.invoke_select_screen(AppScreen::Inventory);
    ui.global::<InventoryActions>().invoke_row_selected(0);
    nav.set_inventory_detail(true);
    ui.global::<InventoryActions>().invoke_open_receive_batch();
    render_frame(&msw);
    assert_eq!(
        ui.global::<InventoryState>().get_modal(),
        ModalKind::ReceiveBatch
    );

    dispatch_back(&ui, &msw);
    assert_eq!(ui.global::<InventoryState>().get_modal(), ModalKind::None);
    assert!(nav.get_inventory_detail());

    dispatch_back(&ui, &msw);
    assert!(!nav.get_inventory_detail());
    assert_eq!(app_state.get_screen(), AppScreen::Inventory);
    assert!(!app_state.get_exit_modal_open());

    dispatch_back(&ui, &msw);
    assert!(app_state.get_exit_modal_open());
    assert_eq!(app_state.get_screen(), AppScreen::Inventory);

    dispatch_back(&ui, &msw);
    assert!(!app_state.get_exit_modal_open());

    // Sales: RefundModal -> detail -> ExitConfirmModal on Sales.
    app_actions.invoke_select_screen(AppScreen::Sales);
    ui.global::<SalesActions>().invoke_select_sale(0);
    nav.set_sales_detail(true);
    ui.global::<SalesActions>().invoke_open_refund();
    render_frame(&msw);
    assert_eq!(ui.global::<SalesState>().get_modal(), SalesModalKind::Refund);

    dispatch_back(&ui, &msw);
    assert_eq!(ui.global::<SalesState>().get_modal(), SalesModalKind::None);
    assert!(nav.get_sales_detail());

    dispatch_back(&ui, &msw);
    assert!(!nav.get_sales_detail());
    assert_eq!(app_state.get_screen(), AppScreen::Sales);
    assert!(!app_state.get_exit_modal_open());

    dispatch_back(&ui, &msw);
    assert!(app_state.get_exit_modal_open());
    assert_eq!(app_state.get_screen(), AppScreen::Sales);

    dispatch_back(&ui, &msw);
    assert!(!app_state.get_exit_modal_open());

    // E-Load: PromoModal closes first, then ExitConfirmModal opens directly (Markup stays set).
    app_actions.invoke_select_screen(AppScreen::Eload);
    nav.set_eload_markup(true);
    ui.global::<ELoadActions>().invoke_open_create_promo();
    render_frame(&msw);
    assert_eq!(
        ui.global::<ELoadState>().get_modal(),
        ELoadModalKind::CreatePromo
    );

    dispatch_back(&ui, &msw);
    assert_eq!(ui.global::<ELoadState>().get_modal(), ELoadModalKind::None);
    assert!(nav.get_eload_markup());
    assert!(!app_state.get_exit_modal_open());

    dispatch_back(&ui, &msw);
    assert!(app_state.get_exit_modal_open());
    assert_eq!(app_state.get_screen(), AppScreen::Eload);
    assert!(nav.get_eload_markup());
    assert_eq!(exit_count.get(), 0);
}

#[test]
fn desktop_close_requested_and_stacked_escape_gate_on_active_pos_cart() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (ui, msw, _exit_count) = setup_app(PhysicalSize::new(1280, 800), LayoutChoice::Wide);

    // Empty POS cart closes immediately on desktop CloseRequested.
    let empty_close = ui
        .window()
        .dispatch_event_with_result(WindowEvent::CloseRequested)
        .expect("dispatch CloseRequested with empty cart");
    assert_eq!(empty_close, WindowEventDispatchResult::Accepted);
    assert!(!ui.global::<AppState>().get_exit_modal_open());

    // Re-show window, add an item, and open AddLoadModal.
    ui.show().expect("re-show MainWindow");
    render_frame(&msw);

    add_first_sellable_product(&ui, &msw);
    ui.global::<PosActions>().invoke_open_add_load();
    render_frame(&msw);
    assert_eq!(ui.global::<PosState>().get_modal(), PosModalKind::AddLoad);

    // CloseRequested with an active cart keeps the window open and shows ExitConfirmModal.
    let active_close = ui
        .window()
        .dispatch_event_with_result(WindowEvent::CloseRequested)
        .expect("dispatch CloseRequested with active cart");
    assert_eq!(active_close, WindowEventDispatchResult::Rejected);
    let app_state = ui.global::<AppState>();
    assert!(app_state.get_exit_modal_open());
    assert_eq!(ui.global::<PosState>().get_modal(), PosModalKind::AddLoad);
    let detail = app_state.get_exit_modal_detail();
    assert!(
        detail.contains("is still open in the cart"),
        "expected open cart copy, got: {detail}"
    );

    // A second CloseRequested while ExitConfirmModal is already open keeps it shown.
    let repeat_close = ui
        .window()
        .dispatch_event_with_result(WindowEvent::CloseRequested)
        .expect("dispatch second CloseRequested");
    assert_eq!(repeat_close, WindowEventDispatchResult::Rejected);
    assert!(app_state.get_exit_modal_open());

    // Escape #1 closes ExitConfirmModal only, leaving AddLoadModal open.
    assert_eq!(
        dispatch_escape(&ui, &msw),
        WindowEventDispatchResult::Accepted
    );
    assert!(!app_state.get_exit_modal_open());
    assert_eq!(ui.global::<PosState>().get_modal(), PosModalKind::AddLoad);

    // Escape #2 closes AddLoadModal without opening ExitConfirmModal.
    assert_eq!(
        dispatch_escape(&ui, &msw),
        WindowEventDispatchResult::Accepted
    );
    assert_eq!(ui.global::<PosState>().get_modal(), PosModalKind::None);
    assert!(!app_state.get_exit_modal_open());

    // Escape #3 with no modal open and empty search query does not open ExitConfirmModal.
    let _ = dispatch_escape(&ui, &msw);
    assert!(!app_state.get_exit_modal_open());
}
