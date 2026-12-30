use std::cell::RefCell;
use std::rc::Rc;

use chrono::{DateTime, FixedOffset, Utc};
use pharmacia_core::db::open_in_memory;
use pharmacia_core::db::product::list_products;
use pharmacia_core::db::stock::list_product_batches;
use pharmacia_core::product::ProductFilter;
use pharmacia_ui::demo::seed_demo_if_empty_with_clock;
use pharmacia_ui::eload::ELoadController;
use pharmacia_ui::inventory::InventoryController;
use pharmacia_ui::pos::PosController;
use pharmacia_ui::sales::SalesController;
use pharmacia_ui::time::Clock;
use pharmacia_ui::{
    AppActions, AppScreen, Layout, LayoutChoice, MainWindow, Nav, PosActions, PosModalKind,
    PosState, SalesState, SharedConn, app,
};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{
    Key, Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent,
};
use slint::{ComponentHandle, LogicalPosition, Model, PhysicalSize, Rgb8Pixel, SharedString};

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

fn drag_horizontally(msw: &MinimalSoftwareWindow, from_x: f32, to_x: f32, y: f32) {
    let start = LogicalPosition::new(from_x, y);
    msw.dispatch_event(WindowEvent::PointerMoved { position: start });
    msw.dispatch_event(WindowEvent::PointerPressed {
        position: start,
        button: PointerEventButton::Left,
    });
    let steps = 10;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let x = from_x + (to_x - from_x) * t;
        msw.dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
    }
    msw.dispatch_event(WindowEvent::PointerReleased {
        position: LogicalPosition::new(to_x, y),
        button: PointerEventButton::Left,
    });
    slint::platform::update_timers_and_animations();
    render_frame(msw);
}

fn send_key(msw: &MinimalSoftwareWindow, text: impl Into<SharedString>) {
    let key: SharedString = text.into();
    msw.dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
    msw.dispatch_event(WindowEvent::KeyReleased { text: key });
    slint::platform::update_timers_and_animations();
}

fn type_text(msw: &MinimalSoftwareWindow, s: &str) {
    for ch in s.chars() {
        send_key(msw, ch.to_string());
    }
}

fn press_tabs(msw: &MinimalSoftwareWindow, count: usize) {
    for _ in 0..count {
        send_key(msw, Key::Tab);
    }
}

fn setup_app(
    size: PhysicalSize,
    layout_choice: LayoutChoice,
) -> (MainWindow, Rc<MinimalSoftwareWindow>, SharedConn, Clock) {
    ensure_headless_platform();
    let clock = fixed_clock_pht();
    let mut conn = open_in_memory().expect("open in-memory db");
    seed_demo_if_empty_with_clock(&mut conn, clock).expect("seed demo data");

    let shared: SharedConn = Rc::new(RefCell::new(conn));
    let pos_ctrl = PosController::with_local_clock(shared.clone(), clock).expect("pos ctrl");
    let sales_ctrl = SalesController::with_local_clock(shared.clone(), clock).expect("sales ctrl");
    let inv_ctrl =
        InventoryController::with_shared_local_clock(shared.clone(), clock).expect("inv ctrl");
    let eload_ctrl = ELoadController::new(shared.clone()).expect("eload ctrl");

    let ui = MainWindow::new().expect("create MainWindow");
    let msw = LAST_WINDOW
        .with(|slot| slot.borrow_mut().take())
        .expect("MinimalSoftwareWindow created by HeadlessPlatform");
    msw.set_size(size);
    ui.global::<Layout>().set_choice(layout_choice);

    app::bind(&ui, pos_ctrl, sales_ctrl, inv_ctrl, eload_ctrl);
    ui.show().expect("show headless window");
    msw.dispatch_event(WindowEvent::WindowActiveChanged(true));
    msw.request_redraw();
    render_frame(&msw);

    (ui, msw, shared, clock)
}

#[test]
fn ten_consecutive_keyboard_checkouts_cover_search_eload_modals_draft_qty_hold_and_escape() {
    let (ui, msw, shared, clock) = setup_app(PhysicalSize::new(1180, 760), LayoutChoice::Auto);
    assert!(!ui.global::<Layout>().get_touch());

    let pos = ui.global::<PosState>();
    let actions = ui.global::<PosActions>();

    // Checkout 1: 1 x Paracetamol (P5.00), cash 20 -> change P15.00
    type_text(&msw, "para");
    assert_eq!(pos.get_search_query().as_str(), "para");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_goods().row_count(), 1);
    assert_eq!(pos.get_total_text().as_str(), "₱5.00");
    send_key(&msw, Key::Escape);
    assert_eq!(pos.get_search_query().as_str(), "");
    render_frame(&msw);

    press_tabs(&msw, 12);
    type_text(&msw, "20");
    assert_eq!(pos.get_cash_input().as_str(), "20");
    assert_eq!(pos.get_change_text().as_str(), "₱15.00");
    send_key(&msw, Key::Return);
    assert!(!pos.get_has_active_sale());
    assert!(
        pos.get_banner_text().contains("Sale #1"),
        "unexpected banner: {}",
        pos.get_banner_text()
    );

    // Checkout 2: 1 x Ibuprofen (P6.00), cash 10 -> change P4.00
    // Verifies post-checkout focus returned automatically to pos-search-input.
    type_text(&msw, "ibu");
    assert_eq!(pos.get_search_query().as_str(), "ibu");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_total_text().as_str(), "₱6.00");
    send_key(&msw, Key::Escape);
    render_frame(&msw);

    press_tabs(&msw, 12);
    type_text(&msw, "10");
    assert_eq!(pos.get_change_text().as_str(), "₱4.00");
    send_key(&msw, Key::Return);
    assert!(!pos.get_has_active_sale());
    assert!(pos.get_banner_text().contains("Sale #2"));

    // Checkout 3: 1 x SkyFlakes Crackers (P10.00), cash 50 -> change P40.00
    type_text(&msw, "sky");
    assert_eq!(pos.get_search_query().as_str(), "sky");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_total_text().as_str(), "₱10.00");
    send_key(&msw, Key::Escape);
    render_frame(&msw);

    press_tabs(&msw, 12);
    type_text(&msw, "50");
    assert_eq!(pos.get_change_text().as_str(), "₱40.00");
    send_key(&msw, Key::Return);
    assert!(!pos.get_has_active_sale());
    assert!(pos.get_banner_text().contains("Sale #3"));

    // Checkout 4: Uncommitted cart qty draft ("1" -> "" -> "3") flushed on Complete Sale
    type_text(&msw, "para");
    send_key(&msw, Key::Return);
    send_key(&msw, Key::Escape);
    render_frame(&msw);

    press_tabs(&msw, 9);
    send_key(&msw, Key::End);
    send_key(&msw, Key::Backspace);
    assert_eq!(pos.get_goods().row_count(), 1);
    type_text(&msw, "3");
    // Draft has not been committed via Enter or blur yet.
    assert_eq!(pos.get_total_text().as_str(), "₱5.00");
    actions.invoke_complete_sale();
    assert!(!pos.get_has_active_sale());
    assert!(
        pos.get_banner_text().contains("₱15.00"),
        "expected flushed qty total P15.00, got: {}",
        pos.get_banner_text()
    );

    // Checkout 5: Keyboard AddLoadModal + ResolveLoadModal flow (Smart Regular P50 -> P52.00)
    press_tabs(&msw, 1);
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::AddLoad);
    render_frame(&msw);

    type_text(&msw, "09171234567");
    assert_eq!(pos.get_load_phone().as_str(), "09171234567");
    send_key(&msw, Key::Return);
    type_text(&msw, "50");
    assert_eq!(pos.get_load_amount().as_str(), "50");
    assert_eq!(pos.get_load_price_preview().as_str(), "₱52.00");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::None);
    assert_eq!(pos.get_loads().row_count(), 1);

    actions.invoke_open_mark_sent(0);
    assert_eq!(pos.get_modal(), PosModalKind::ResolveLoad);
    render_frame(&msw);
    type_text(&msw, "REF-05");
    assert_eq!(pos.get_resolve_reference().as_str(), "REF-05");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::None);
    assert!(pos.get_can_complete());
    assert!(!pos.get_can_cancel());
    actions.invoke_complete_sale();
    assert!(!pos.get_has_active_sale());
    assert!(pos.get_banner_text().contains("₱52.00"));

    // Checkout 6: Escape cancels AddLoadModal; PrimaryButton Tab + Enter completes checkout
    press_tabs(&msw, 1);
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::AddLoad);
    render_frame(&msw);
    type_text(&msw, "0917");
    send_key(&msw, Key::Escape);
    assert_eq!(pos.get_modal(), PosModalKind::None);
    assert_eq!(pos.get_loads().row_count(), 0);

    // After modal unmount focus resets to none; 4 Tabs reach pos-search-input
    // (Held Sales, + New Sale, Settings gear, search input).
    press_tabs(&msw, 4);
    type_text(&msw, "ibu");
    assert_eq!(pos.get_search_query().as_str(), "ibu");
    send_key(&msw, Key::Return);
    send_key(&msw, Key::Escape);
    render_frame(&msw);

    press_tabs(&msw, 13);
    send_key(&msw, Key::Return);
    assert!(!pos.get_has_active_sale());
    assert!(pos.get_banner_text().contains("Sale #6"));

    // Checkouts 7 & 8: Hold Sale #7 (2 x SkyFlakes = P20.00), complete Sale #8 (Herbal Shampoo = P120.00),
    // then resume held Sale #7 via HeldSalesModal (Tab + Enter) and complete it.
    type_text(&msw, "sky");
    send_key(&msw, Key::Return);
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_sale_label().as_str(), "Sale #7");
    assert_eq!(pos.get_total_text().as_str(), "₱20.00");
    send_key(&msw, Key::Escape);

    actions.invoke_hold_sale();
    assert!(pos.get_is_paused());
    actions.invoke_new_sale();
    assert_eq!(pos.get_held_count(), 1);
    assert!(!pos.get_has_active_sale());

    type_text(&msw, "herb");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_sale_label().as_str(), "Sale #8");
    assert_eq!(pos.get_total_text().as_str(), "₱120.00");
    send_key(&msw, Key::Escape);
    render_frame(&msw);

    press_tabs(&msw, 12);
    type_text(&msw, "150");
    assert_eq!(pos.get_change_text().as_str(), "₱30.00");
    send_key(&msw, Key::Return);
    assert!(!pos.get_has_active_sale());
    assert!(pos.get_banner_text().contains("Sale #8"));

    actions.invoke_open_held_sales();
    assert_eq!(pos.get_modal(), PosModalKind::HeldSales);
    assert_eq!(pos.get_held_sales().row_count(), 1);
    render_frame(&msw);
    // 1st Tab focuses the modal Close X button; 2nd Tab focuses the row Resume button.
    press_tabs(&msw, 2);
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::None);
    assert_eq!(pos.get_sale_label().as_str(), "Sale #7");
    assert_eq!(pos.get_total_text().as_str(), "₱20.00");
    actions.invoke_complete_sale();
    assert!(!pos.get_has_active_sale());
    assert!(pos.get_banner_text().contains("Sale #7"));

    // Checkout 9: Mixed 1 x Paracetamol + Smart GIGA50 promo (P57.00), exact cash
    type_text(&msw, "para");
    send_key(&msw, Key::Return);
    send_key(&msw, Key::Escape);
    press_tabs(&msw, 1);
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::AddLoad);
    render_frame(&msw);
    actions.invoke_load_mode_changed(true);
    type_text(&msw, "09181234567");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::None);
    assert_eq!(pos.get_loads().row_count(), 1);

    actions.invoke_open_mark_sent(0);
    render_frame(&msw);
    type_text(&msw, "PROMO-09");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_cash_input().as_str(), "");
    assert_eq!(pos.get_change_text().as_str(), "Exact cash");
    assert_eq!(pos.get_total_text().as_str(), "₱57.00");
    actions.invoke_complete_sale();
    assert!(!pos.get_has_active_sale());
    assert!(pos.get_banner_text().contains("Sale #9"));

    // Checkout 10: Mixed 2 x Ibuprofen + Globe GO50 promo (P64.00), cash 100 -> change P36.00
    type_text(&msw, "ibu");
    send_key(&msw, Key::Return);
    send_key(&msw, Key::Return);
    send_key(&msw, Key::Escape);
    press_tabs(&msw, 1);
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::AddLoad);
    render_frame(&msw);
    actions.invoke_load_brand_changed(2);
    actions.invoke_load_mode_changed(true);
    type_text(&msw, "09179876543");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::None);

    actions.invoke_open_mark_sent(0);
    render_frame(&msw);
    type_text(&msw, "PROMO-10");
    send_key(&msw, Key::Return);
    render_frame(&msw);
    assert_eq!(pos.get_total_text().as_str(), "₱64.00");

    // ResolveLoadModal unmounted -> focus is none; 4 Tabs to search + 11 Tabs to cash-input
    // (Cancel is disabled because this sale has a Sent e-load).
    press_tabs(&msw, 15);
    type_text(&msw, "100");
    assert_eq!(pos.get_cash_input().as_str(), "100");
    assert_eq!(pos.get_change_text().as_str(), "₱36.00");
    send_key(&msw, Key::Return);
    assert!(!pos.get_has_active_sale());
    assert!(pos.get_banner_text().contains("Sale #10"));

    // Verify search input is ready for customer #11 without clicking.
    type_text(&msw, "para");
    assert_eq!(pos.get_search_query().as_str(), "para");

    // Verify all 10 completed sales and exact totals.
    let mut sales = SalesController::with_local_clock(shared.clone(), clock).expect("sales ctrl");
    sales.set_date_filter_index(2).expect("all sales");
    let snap = sales.snapshot();
    assert_eq!(snap.sales.len(), 10);

    let mut totals: Vec<String> = snap.sales.iter().map(|s| s.total.to_string()).collect();
    totals.sort();
    let mut expected = vec![
        "₱5.00", "₱6.00", "₱6.00", "₱10.00", "₱15.00", "₱20.00", "₱52.00", "₱57.00", "₱64.00",
        "₱120.00",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(totals, expected);

    // Verify FEFO stock deductions across all completed sales.
    let conn = shared.borrow();
    let products = list_products(&conn, &ProductFilter::default(), clock.today()).unwrap();
    let find_product = |name: &str| {
        products
            .iter()
            .find(|p| p.product.name == name)
            .unwrap_or_else(|| panic!("product {name} not found"))
    };

    let para = find_product("Paracetamol");
    let para_batches = list_product_batches(&conn, para.product.id).unwrap();
    assert_eq!(para_batches[0].qty_on_hand, 15, "earliest valid batch deducted 5");
    assert_eq!(para_batches[1].qty_on_hand, 15, "later valid batch untouched");

    assert_eq!(find_product("Ibuprofen").on_hand, 20);
    assert_eq!(find_product("SkyFlakes Crackers").on_hand, 12);
    assert_eq!(find_product("Herbal Shampoo").on_hand, 5);
}

#[test]
fn pos_search_autofocus_respects_touch_mode_while_modals_focus_first_input() {
    let (ui, msw, _shared, _clock) = setup_app(PhysicalSize::new(390, 844), LayoutChoice::Compact);
    assert!(ui.global::<Layout>().get_touch());

    let pos = ui.global::<PosState>();
    let actions = ui.global::<PosActions>();

    // Initial POS open must not steal focus on touch screens.
    type_text(&msw, "x");
    assert_eq!(pos.get_search_query().as_str(), "");

    // User-opened form modals still focus their first input on touch screens.
    actions.invoke_open_add_load();
    assert_eq!(pos.get_modal(), PosModalKind::AddLoad);
    render_frame(&msw);
    type_text(&msw, "09171234567");
    assert_eq!(pos.get_load_phone().as_str(), "09171234567");

    send_key(&msw, Key::Return);
    type_text(&msw, "20");
    send_key(&msw, Key::Return);
    assert_eq!(pos.get_modal(), PosModalKind::None);
    assert_eq!(pos.get_loads().row_count(), 1);

    actions.invoke_open_mark_sent(0);
    render_frame(&msw);
    send_key(&msw, Key::Return);
    actions.invoke_complete_sale();
    assert!(!pos.get_has_active_sale());

    // Post-checkout refocus must also stay suppressed on touch screens.
    type_text(&msw, "y");
    assert_eq!(pos.get_search_query().as_str(), "");
}

#[test]
fn compact_cart_summary_bar_hides_when_empty_and_closes_open_cart_on_clear() {
    let (ui, msw, _shared, _clock) = setup_app(PhysicalSize::new(390, 844), LayoutChoice::Compact);
    assert!(ui.global::<Layout>().get_compact());

    let pos = ui.global::<PosState>();
    let actions = ui.global::<PosActions>();
    let nav = ui.global::<Nav>();
    let accent = Rgb8Pixel::new(0x0E, 0x6B, 0x50);

    // 1. Initial empty state: CartSummaryBar must not be mounted at y=740..792.
    assert_eq!(pos.get_goods().row_count(), 0);
    assert_eq!(pos.get_loads().row_count(), 0);
    assert!(!nav.get_pos_has_items());
    assert!(!nav.get_pos_cart());
    assert!(!nav.get_pos_cart_open());
    assert!(!nav.invoke_detail_open());

    let (width, _height, pixels) = render_frame_pixels(&msw);
    assert_ne!(
        pixels[766 * width as usize + 16],
        accent,
        "empty cart must not render accent CartSummaryBar"
    );

    click_at(&msw, 195.0, 766.0);
    assert!(
        !nav.get_pos_cart(),
        "clicking summary bar region on empty cart must not open cart"
    );
    assert!(!nav.invoke_detail_open());

    // 2. Goods added: CartSummaryBar renders and tapping it opens the compact cart.
    let sellable_idx = (0..pos.get_products().row_count())
        .find(|&i| pos.get_products().row_data(i).is_some_and(|p| p.can_add))
        .expect("demo catalog has at least one sellable product") as i32;
    actions.invoke_add_product(sellable_idx);
    render_frame(&msw);
    assert!(nav.get_pos_has_items());
    assert!(!nav.get_pos_cart());
    assert!(!nav.get_pos_cart_open());

    let (width, _height, pixels) = render_frame_pixels(&msw);
    assert_eq!(
        pixels[766 * width as usize + 16],
        accent,
        "non-empty cart must render accent CartSummaryBar"
    );

    click_at(&msw, 195.0, 766.0);
    assert!(nav.get_pos_cart());
    assert!(nav.get_pos_cart_open());
    assert!(nav.invoke_detail_open());

    // 3. Remove/decrement last item while open: closes immediately and resets Nav.pos-cart.
    actions.invoke_decrement_goods(0);
    assert!(!nav.get_pos_has_items());
    assert!(!nav.get_pos_cart_open());
    assert!(!nav.invoke_detail_open());
    render_frame(&msw);
    slint::platform::update_timers_and_animations();
    assert!(!nav.get_pos_cart());

    // Adding a new item afterwards must stay on the catalog (must not auto-open cart).
    actions.invoke_add_product(sellable_idx);
    render_frame(&msw);
    assert!(nav.get_pos_has_items());
    assert!(!nav.get_pos_cart());
    assert!(!nav.get_pos_cart_open());

    // 4. Complete Sale from open cart closes cart and hides CartSummaryBar.
    click_at(&msw, 195.0, 766.0);
    assert!(nav.get_pos_cart_open());
    actions.invoke_complete_sale();
    render_frame(&msw);
    slint::platform::update_timers_and_animations();
    assert!(!nav.get_pos_has_items());
    assert!(!nav.get_pos_cart());
    assert!(!nav.get_pos_cart_open());
    assert!(!nav.invoke_detail_open());

    actions.invoke_dismiss_banner();
    render_frame(&msw);

    // 5. E-load-only cart shows CartSummaryBar; Cancel Sale closes open cart.
    actions.invoke_open_add_load();
    pos.set_load_phone("09171234567".into());
    pos.set_load_amount("50".into());
    actions.invoke_submit_load_form();
    render_frame(&msw);
    assert_eq!(pos.get_goods().row_count(), 0);
    assert_eq!(pos.get_loads().row_count(), 1);
    assert!(nav.get_pos_has_items());

    click_at(&msw, 195.0, 766.0);
    assert!(nav.get_pos_cart_open());
    actions.invoke_cancel_sale();
    render_frame(&msw);
    slint::platform::update_timers_and_animations();
    assert!(!nav.get_pos_has_items());
    assert!(!nav.get_pos_cart());
    assert!(!nav.get_pos_cart_open());
    assert!(!nav.invoke_detail_open());
}

#[test]
fn compact_filter_bars_stay_single_row_scroll_horizontally_and_switch_filters() {
    let (ui, msw, _shared, _clock) = setup_app(PhysicalSize::new(360, 760), LayoutChoice::Compact);
    assert!(ui.global::<Layout>().get_compact());

    let pos = ui.global::<PosState>();
    let actions = ui.global::<PosActions>();
    let accent_tint = Rgb8Pixel::new(0xE6, 0xF4, 0xEF);

    // 1. Initial POS "All" chip must span min-width 72px (x=12..83, y=124..160).
    let (width, _height, pixels) = render_frame_pixels(&msw);
    assert_eq!(
        pixels[142 * width as usize + 20],
        accent_tint,
        "POS 'All' chip should start at x=12"
    );
    assert_eq!(
        pixels[142 * width as usize + 76],
        accent_tint,
        "POS 'All' chip should have uniform min-width >= 72px (not a narrow circle)"
    );

    // Tap "Medicine" (second chip starts after 12 + 72 + 8 = 92px).
    click_at(&msw, 124.0, 142.0);
    assert_eq!(pos.get_category_index(), 1);

    // Horizontally drag left to reveal "Misc" at the end of the single row, then tap it.
    drag_horizontally(&msw, 320.0, 40.0, 142.0);
    click_at(&msw, 312.0, 142.0);
    assert_eq!(pos.get_category_index(), 5);

    // Clearing filters resets category to 0 and snaps "All" back to x=12..83.
    actions.invoke_clear_filters();
    render_frame(&msw);
    slint::platform::update_timers_and_animations();
    let (width, _height, pixels) = render_frame_pixels(&msw);
    assert_eq!(pos.get_category_index(), 0);
    let px = pixels[142 * width as usize + 20];
    let dr = px.r.abs_diff(accent_tint.r);
    let dg = px.g.abs_diff(accent_tint.g);
    let db = px.b.abs_diff(accent_tint.b);
    assert!(
        dr <= 8 && dg <= 8 && db <= 8,
        "clearing filters should scroll 'All' back into view (got {px:?}, expected ~{accent_tint:?})"
    );

    // 2. AddLoadModal "Load type" uses equal-width SegmentedControl ("Regular Load" | "Promo").
    actions.invoke_open_add_load();
    render_frame(&msw);
    assert!(!pos.get_load_is_promo());
    click_at(&msw, 270.0, 232.0);
    assert!(
        pos.get_load_is_promo(),
        "tapping right half of Load type SegmentedControl should select Promo"
    );
    click_at(&msw, 90.0, 232.0);
    assert!(
        !pos.get_load_is_promo(),
        "tapping left half of Load type SegmentedControl should select Regular Load"
    );
    actions.invoke_close_modal();
    render_frame(&msw);

    // 3. Sales date filter uses equal-width SegmentedControl ("Today" | "7 Days" | "All").
    ui.global::<AppActions>().invoke_select_screen(AppScreen::Sales);
    render_frame(&msw);
    let sales = ui.global::<SalesState>();
    click_at(&msw, 60.0, 140.0);
    assert_eq!(sales.get_date_filter_index(), 0);
    click_at(&msw, 300.0, 140.0);
    assert_eq!(sales.get_date_filter_index(), 2);
}
