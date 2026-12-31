use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Utc};
use pharmacia_core::db::open_in_memory;
use pharmacia_core::db::product::list_products;
use pharmacia_core::db::sale::{add_goods, create_sale};
use pharmacia_core::product::ProductFilter;
use pharmacia_ui::demo::seed_demo_if_empty_with_clock;
use pharmacia_ui::eload::ELoadController;
use pharmacia_ui::inventory::InventoryController;
use pharmacia_ui::pos::PosController;
use pharmacia_ui::sales::SalesController;
use pharmacia_ui::settings::{
    self, LayoutChoice, NotificationTimeout as SettingTimeout, Settings, ThemeChoice,
};
use pharmacia_ui::time::Clock;
use pharmacia_ui::{
    AppActions, AppScreen, BadgeTone, ELoadActions, ELoadState, InventoryActions, InventoryState,
    Layout, MainWindow, NotificationTimeout, PosActions, PosState, SalesActions, SalesState,
    SettingsActions, SettingsState, SharedConn, app,
};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model, PhysicalSize, Rgb8Pixel};

static TEST_LOCK: Mutex<()> = Mutex::new(());
static NOW_MS: AtomicU64 = AtomicU64::new(1_000);

thread_local! {
    static LAST_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct VirtualClockHeadlessPlatform;

impl Platform for VirtualClockHeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        LAST_WINDOW.with(|slot| *slot.borrow_mut() = Some(window.clone()));
        Ok(window)
    }

    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(NOW_MS.load(Ordering::SeqCst))
    }
}

fn ensure_headless_platform() {
    let _ = slint::platform::set_platform(Box::new(VirtualClockHeadlessPlatform));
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

fn render_frame_pixels(msw: &MinimalSoftwareWindow) -> (u32, u32, Vec<Rgb8Pixel>) {
    let size = msw.size();
    let width = size.width.max(1);
    let height = size.height.max(1);
    let mut buffer = vec![Rgb8Pixel::new(0, 0, 0); (width * height) as usize];
    msw.request_redraw();
    msw.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, width as usize);
    });
    (width, height, buffer)
}

fn advance_ms(msw: &MinimalSoftwareWindow, delta_ms: u64) {
    NOW_MS.fetch_add(delta_ms, Ordering::SeqCst);
    slint::platform::update_timers_and_animations();
    render_frame(msw);
}

fn click_at(msw: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    msw.dispatch_event(WindowEvent::PointerMoved { position });
    msw.dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    msw.dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
    slint::platform::update_timers_and_animations();
    render_frame(msw);
}

fn setup_app(
    size: PhysicalSize,
    layout_choice: LayoutChoice,
    initial_settings: Settings,
    before_bind: impl FnOnce(&SharedConn, Clock),
) -> (MainWindow, Rc<MinimalSoftwareWindow>, SharedConn) {
    ensure_headless_platform();
    let clock = fixed_clock_pht();
    let mut conn = open_in_memory().expect("in-memory sqlite db");
    seed_demo_if_empty_with_clock(&mut conn, clock).expect("seed demo data");
    let shared = Rc::new(RefCell::new(conn));
    before_bind(&shared, clock);

    let pos_ctrl = PosController::with_local_clock(shared.clone(), clock).expect("pos ctrl");
    let sales_ctrl = SalesController::with_local_clock(shared.clone(), clock).expect("sales ctrl");
    let inv_ctrl =
        InventoryController::with_shared_local_clock(shared.clone(), clock).expect("inv ctrl");
    let eload_ctrl = ELoadController::new(shared.clone()).expect("eload ctrl");

    let ui = MainWindow::new().expect("main window");
    let msw = LAST_WINDOW
        .with(|slot| slot.borrow_mut().take())
        .expect("MinimalSoftwareWindow created");
    msw.set_size(size);
    settings::apply(
        &ui,
        &Settings {
            layout: layout_choice,
            ..initial_settings
        },
    );
    app::bind(&ui, pos_ctrl, sales_ctrl, inv_ctrl, eload_ctrl);
    ui.show().expect("show headless window");
    slint::platform::update_timers_and_animations();
    render_frame(&msw);
    (ui, msw, shared)
}

fn first_sellable_pos_row(ui: &MainWindow) -> i32 {
    let products = ui.global::<PosState>().get_products();
    (0..products.row_count())
        .find(|&i| products.row_data(i).is_some_and(|p| p.can_add))
        .expect("demo catalog has a sellable product") as i32
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "pharmacia-banner-test-{}-{}-{n}",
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

#[test]
fn default_5s_auto_dismisses_routine_confirmations_and_rejections_across_all_screens() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (ui, msw, _shared) = setup_app(
        PhysicalSize::new(1180, 760),
        LayoutChoice::Wide,
        Settings {
            theme: ThemeChoice::Light,
            ..Settings::default()
        },
        |_, _| {},
    );
    assert_eq!(
        ui.global::<SettingsState>().get_notification_timeout(),
        NotificationTimeout::Sec5
    );

    let pos = ui.global::<PosState>();
    let pos_actions = ui.global::<PosActions>();
    let row = first_sellable_pos_row(&ui);

    // POS: Complete sale
    pos_actions.invoke_add_product(row);
    pos_actions.invoke_complete_sale();
    assert!(pos.get_banner_text().contains("Completed Sale"));
    advance_ms(&msw, 4_999);
    assert!(pos.get_banner_text().contains("Completed Sale"));
    advance_ms(&msw, 1);
    assert_eq!(pos.get_banner_text().as_str(), "");

    // POS: Hold sale
    pos_actions.invoke_add_product(row);
    pos_actions.invoke_hold_sale();
    assert_eq!(pos.get_banner_text().as_str(), "Sale placed on hold");
    advance_ms(&msw, 4_999);
    assert_eq!(pos.get_banner_text().as_str(), "Sale placed on hold");
    advance_ms(&msw, 1);
    assert_eq!(pos.get_banner_text().as_str(), "");

    // POS: Cancel sale
    pos_actions.invoke_add_product(row);
    pos_actions.invoke_cancel_sale();
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");
    advance_ms(&msw, 4_999);
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");
    advance_ms(&msw, 1);
    assert_eq!(pos.get_banner_text().as_str(), "");

    // POS: Short-cash action rejection
    pos_actions.invoke_add_product(row);
    pos.set_cash_input("1".into());
    pos_actions.invoke_complete_sale();
    assert_eq!(pos.get_banner_tone(), BadgeTone::Danger);
    assert!(pos.get_banner_text().contains("short"));
    advance_ms(&msw, 4_999);
    assert!(pos.get_banner_text().contains("short"));
    advance_ms(&msw, 1);
    assert_eq!(pos.get_banner_text().as_str(), "");

    // Complete a goods sale so Sales refund tests have a fresh completed sale.
    pos.set_cash_input("".into());
    pos_actions.invoke_complete_sale();
    pos_actions.invoke_dismiss_banner();

    // Inventory: Create product, receive batch, and reject non-expired batch discard
    ui.global::<AppActions>()
        .invoke_select_screen(AppScreen::Inventory);
    let inv = ui.global::<InventoryState>();
    let inv_actions = ui.global::<InventoryActions>();
    inv_actions.invoke_open_create_product();
    inv.set_form_name("Cetirizine Banner".into());
    inv.set_form_strength("10 mg".into());
    inv.set_form_markup("25".into());
    inv_actions.invoke_submit_product_form();
    assert_eq!(inv.get_banner_text().as_str(), "Added Cetirizine Banner");
    advance_ms(&msw, 4_999);
    assert_eq!(inv.get_banner_text().as_str(), "Added Cetirizine Banner");
    advance_ms(&msw, 1);
    assert_eq!(inv.get_banner_text().as_str(), "");

    // Select the newly created product and receive a valid future batch
    let new_idx = (0..inv.get_products().row_count())
        .find(|&i| {
            inv.get_products()
                .row_data(i)
                .is_some_and(|p| p.name.contains("Cetirizine Banner"))
        })
        .expect("newly created product in inventory list") as i32;
    inv_actions.invoke_row_selected(new_idx);
    inv_actions.invoke_open_receive_batch();
    inv.set_batch_qty("10".into());
    inv.set_batch_total_cost("50".into());
    inv.set_batch_expiry("2027-06-01".into());
    inv_actions.invoke_submit_batch_form();
    assert!(inv.get_banner_text().contains("Received 10 units"));
    advance_ms(&msw, 4_999);
    assert!(inv.get_banner_text().contains("Received 10 units"));
    advance_ms(&msw, 1);
    assert_eq!(inv.get_banner_text().as_str(), "");

    inv_actions.invoke_open_discard_batch(0);
    assert_eq!(inv.get_banner_tone(), BadgeTone::Danger);
    assert!(!inv.get_banner_text().is_empty());
    advance_ms(&msw, 4_999);
    assert!(!inv.get_banner_text().is_empty());
    advance_ms(&msw, 1);
    assert_eq!(inv.get_banner_text().as_str(), "");

    // E-Load: Save markup and create promo
    ui.global::<AppActions>()
        .invoke_select_screen(AppScreen::Eload);
    let eload = ui.global::<ELoadState>();
    let eload_actions = ui.global::<ELoadActions>();
    eload_actions.invoke_save_smart_markup();
    assert!(eload.get_banner_text().contains("Saved Smart & TNT markup"));
    advance_ms(&msw, 4_999);
    assert!(eload.get_banner_text().contains("Saved Smart & TNT markup"));
    advance_ms(&msw, 1);
    assert_eq!(eload.get_banner_text().as_str(), "");

    eload_actions.invoke_open_create_promo();
    eload.set_form_code("BANNER99".into());
    eload.set_form_description("Test promo".into());
    eload.set_form_load_amount("99".into());
    eload_actions.invoke_submit_promo_form();
    assert_eq!(eload.get_banner_text().as_str(), "Added promo BANNER99");
    advance_ms(&msw, 4_999);
    assert_eq!(eload.get_banner_text().as_str(), "Added promo BANNER99");
    advance_ms(&msw, 1);
    assert_eq!(eload.get_banner_text().as_str(), "");

    // Sales: Submit full refund and reject second refund on same sale
    ui.global::<AppActions>()
        .invoke_select_screen(AppScreen::Sales);
    let sales = ui.global::<SalesState>();
    let sales_actions = ui.global::<SalesActions>();
    sales_actions.invoke_select_sale(0);
    sales_actions.invoke_open_refund();
    sales_actions.invoke_increment_refund_qty(0);
    sales.set_refund_reason("Damaged".into());
    sales_actions.invoke_submit_refund();
    assert!(sales.get_banner_text().contains("Refunded"));
    advance_ms(&msw, 4_999);
    assert!(sales.get_banner_text().contains("Refunded"));
    advance_ms(&msw, 1);
    assert_eq!(sales.get_banner_text().as_str(), "");

    sales_actions.invoke_open_refund();
    assert_eq!(sales.get_banner_tone(), BadgeTone::Danger);
    assert!(!sales.get_banner_text().is_empty());
    advance_ms(&msw, 4_999);
    assert!(!sales.get_banner_text().is_empty());
    advance_ms(&msw, 1);
    assert_eq!(sales.get_banner_text().as_str(), "");
}

#[test]
fn system_settings_presets_3s_8s_off_persist_and_reschedule_live_banners() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDirGuard::new("presets");
    let conf_path = dir.path().join("pharmacia.conf");

    let (ui, msw, _shared) = setup_app(
        PhysicalSize::new(1180, 760),
        LayoutChoice::Wide,
        Settings {
            theme: ThemeChoice::Light,
            ..Settings::default()
        },
        |_, _| {},
    );
    app::bind_settings(&ui, conf_path.clone());
    app::bind_updates(&ui, false, |_| Ok(()));

    let settings_state = ui.global::<SettingsState>();
    let settings_actions = ui.global::<SettingsActions>();
    let pos = ui.global::<PosState>();
    let pos_actions = ui.global::<PosActions>();
    let row = first_sellable_pos_row(&ui);

    // 3s preset persisted via System tab click
    settings_state.invoke_open_system();
    render_frame(&msw);
    // In 1180x760 modal (card-width 460, x=360..820), System pane Notifications SegmentedControl sits near y=220.
    // Verify via explicit preset apply + save, and confirm SegmentedControl click saves the config.
    settings_state.set_notification_timeout(NotificationTimeout::Sec3);
    settings_actions.invoke_notification_timeout_changed();
    settings_actions.invoke_save();
    let (loaded, warnings) = settings::load(&conf_path).expect("load conf");
    assert!(warnings.is_empty());
    assert_eq!(loaded.notification_timeout, SettingTimeout::Sec3);

    pos_actions.invoke_add_product(row);
    pos_actions.invoke_hold_sale();
    assert_eq!(pos.get_banner_text().as_str(), "Sale placed on hold");
    advance_ms(&msw, 2_999);
    assert_eq!(pos.get_banner_text().as_str(), "Sale placed on hold");
    advance_ms(&msw, 1);
    assert_eq!(pos.get_banner_text().as_str(), "");

    // 8s preset
    settings_state.set_notification_timeout(NotificationTimeout::Sec8);
    settings_actions.invoke_notification_timeout_changed();
    settings_actions.invoke_save();
    let (loaded, warnings) = settings::load(&conf_path).expect("load conf");
    assert!(warnings.is_empty());
    assert_eq!(loaded.notification_timeout, SettingTimeout::Sec8);

    pos_actions.invoke_add_product(row);
    pos_actions.invoke_cancel_sale();
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");
    advance_ms(&msw, 7_999);
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");
    advance_ms(&msw, 1);
    assert_eq!(pos.get_banner_text().as_str(), "");

    // Off preset
    settings_state.set_notification_timeout(NotificationTimeout::Off);
    settings_actions.invoke_notification_timeout_changed();
    settings_actions.invoke_save();
    let (loaded, warnings) = settings::load(&conf_path).expect("load conf");
    assert!(warnings.is_empty());
    assert_eq!(loaded.notification_timeout, SettingTimeout::Off);

    pos_actions.invoke_add_product(row);
    pos_actions.invoke_hold_sale();
    advance_ms(&msw, 60_000);
    assert_eq!(pos.get_banner_text().as_str(), "Sale placed on hold");
    pos_actions.invoke_dismiss_banner();

    // Live mid-countdown switch: 5s -> Off -> 3s
    settings_state.set_notification_timeout(NotificationTimeout::Sec5);
    settings_actions.invoke_notification_timeout_changed();
    pos_actions.invoke_add_product(row);
    pos_actions.invoke_cancel_sale();
    advance_ms(&msw, 2_000);
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");

    settings_state.set_notification_timeout(NotificationTimeout::Off);
    settings_actions.invoke_notification_timeout_changed();
    advance_ms(&msw, 10_000);
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");

    settings_state.set_notification_timeout(NotificationTimeout::Sec3);
    settings_actions.invoke_notification_timeout_changed();
    advance_ms(&msw, 2_999);
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");
    advance_ms(&msw, 1);
    assert_eq!(pos.get_banner_text().as_str(), "");

    // Click inside Settings > System > Notifications "Off" segment to confirm UI wiring
    settings_state.invoke_open_system();
    render_frame(&msw);
    click_at(&msw, 740.0, 260.0);
    assert_eq!(
        settings_state.get_notification_timeout(),
        NotificationTimeout::Off
    );
    let (loaded, warnings) = settings::load(&conf_path).expect("load conf");
    assert!(warnings.is_empty());
    assert_eq!(loaded.notification_timeout, SettingTimeout::Off);
}

#[test]
fn back_to_back_banners_reset_timer_and_manual_dismiss_cancels_timer() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (ui, msw, _shared) = setup_app(
        PhysicalSize::new(1180, 760),
        LayoutChoice::Wide,
        Settings::default(),
        |_, _| {},
    );
    let pos = ui.global::<PosState>();
    let pos_actions = ui.global::<PosActions>();
    let row = first_sellable_pos_row(&ui);

    // Trigger first banner, wait 3s, trigger second banner -> full 5s from second banner.
    pos_actions.invoke_add_product(row);
    pos_actions.invoke_hold_sale();
    assert_eq!(pos.get_banner_text().as_str(), "Sale placed on hold");
    advance_ms(&msw, 3_000);
    pos_actions.invoke_add_product(row);
    pos_actions.invoke_cancel_sale();
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");

    advance_ms(&msw, 2_500); // past first banner's 5s deadline
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");
    advance_ms(&msw, 2_499);
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");
    advance_ms(&msw, 1);
    assert_eq!(pos.get_banner_text().as_str(), "");

    // Manual dismiss cancels timer so next banner keeps its full 5s.
    pos_actions.invoke_add_product(row);
    pos_actions.invoke_hold_sale();
    advance_ms(&msw, 1_000);
    pos_actions.invoke_dismiss_banner();
    assert_eq!(pos.get_banner_text().as_str(), "");

    pos_actions.invoke_add_product(row);
    pos_actions.invoke_cancel_sale();
    advance_ms(&msw, 4_500); // past first banner's original 5s deadline
    assert_eq!(pos.get_banner_text().as_str(), "Sale cancelled");
    advance_ms(&msw, 500);
    assert_eq!(pos.get_banner_text().as_str(), "");
}

#[test]
fn startup_crash_recovery_and_db_errors_stay_pinned_even_under_3s_preset() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (ui, msw, shared) = setup_app(
        PhysicalSize::new(1180, 760),
        LayoutChoice::Wide,
        Settings {
            notification_timeout: SettingTimeout::Sec3,
            ..Settings::default()
        },
        |shared, clock| {
            let mut conn = shared.borrow_mut();
            let products = list_products(&conn, &ProductFilter::default(), clock.today()).unwrap();
            let sale = create_sale(&mut conn, clock.now_utc()).unwrap();
            add_goods(&mut conn, sale.id, products[0].product.id, 1, clock.today()).unwrap();
        },
    );

    let pos = ui.global::<PosState>();
    let pos_actions = ui.global::<PosActions>();
    assert!(
        pos.get_banner_text().contains("Recovered unfinished Sale"),
        "expected startup recovery banner, got: {}",
        pos.get_banner_text()
    );
    assert_eq!(pos.get_banner_tone(), BadgeTone::Warn);

    advance_ms(&msw, 60_000);
    assert!(pos.get_banner_text().contains("Recovered unfinished Sale"));
    pos_actions.invoke_dismiss_banner();
    assert_eq!(pos.get_banner_text().as_str(), "");

    // Routine banner followed by DB error cancels the 3s timer and keeps DB error pinned.
    let row = first_sellable_pos_row(&ui);
    pos_actions.invoke_add_product(row);
    pos_actions.invoke_hold_sale();
    assert_eq!(pos.get_banner_text().as_str(), "Sale placed on hold");
    advance_ms(&msw, 1_000);

    shared
        .borrow()
        .execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE product;")
        .expect("drop product to simulate DB error");
    pos_actions.invoke_search_edited("bio".into());
    assert_eq!(pos.get_banner_tone(), BadgeTone::Danger);
    let db_err = pos.get_banner_text().to_string();
    assert!(!db_err.is_empty());

    advance_ms(&msw, 60_000);
    assert_eq!(pos.get_banner_text().as_str(), db_err.as_str());
}

#[test]
fn compact_phone_banner_strip_collapses_on_auto_dismiss() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (ui, msw, _shared) = setup_app(
        PhysicalSize::new(390, 844),
        LayoutChoice::Compact,
        Settings {
            theme: ThemeChoice::Light,
            notification_timeout: SettingTimeout::Sec3,
            ..Settings::default()
        },
        |_, _| {},
    );
    assert!(ui.global::<Layout>().get_compact());

    let pos = ui.global::<PosState>();
    let pos_actions = ui.global::<PosActions>();
    let row = first_sellable_pos_row(&ui);
    let good_bg = Rgb8Pixel::new(0xE6, 0xF4, 0xEF);

    pos_actions.invoke_add_product(row);
    pos_actions.invoke_complete_sale();
    render_frame(&msw);
    assert!(pos.get_banner_text().contains("Completed Sale"));

    let (width, _height, pixels) = render_frame_pixels(&msw);
    assert_eq!(
        pixels[766 * width as usize + 8],
        good_bg,
        "BannerStrip should render BadgeTone::Good background right above BottomNav"
    );

    advance_ms(&msw, 2_999);
    assert!(pos.get_banner_text().contains("Completed Sale"));
    advance_ms(&msw, 1);
    assert_eq!(pos.get_banner_text().as_str(), "");

    let (width, _height, pixels) = render_frame_pixels(&msw);
    assert_ne!(
        pixels[766 * width as usize + 8],
        good_bg,
        "BannerStrip must collapse after timeout"
    );
}
