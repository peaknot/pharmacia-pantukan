use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use pharmacia_ui::settings::{self, Settings};
use pharmacia_ui::update::{self, ReleaseInfo, UpdateStatus, Version};
use pharmacia_ui::{
    AppScreen, AppState, Layout, LayoutChoice, MainWindow, Nav, SettingsState, SettingsTab,
    TextSize, UpdateActions, UpdateState, app,
};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel, SharedString};

thread_local! {
    static LAST_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

#[derive(Clone, Default)]
struct SharedBuf(Arc<Mutex<Vec<u8>>>);

impl SharedBuf {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

struct BufGuard(Arc<Mutex<Vec<u8>>>);

impl Write for BufGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn capture_logs(f: impl FnOnce()) -> String {
    let buf = SharedBuf::default();
    let writer_buf = buf.0.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_max_level(tracing::Level::INFO)
        .with_writer(move || BufGuard(writer_buf.clone()))
        .finish();
    tracing::subscriber::with_default(subscriber, f);
    buf.text()
}

struct HeadlessPlatform;

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        LAST_WINDOW.with(|slot| *slot.borrow_mut() = Some(window.clone()));
        Ok(window)
    }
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

fn ensure_headless_platform() {
    let _ = slint::platform::set_platform(Box::new(HeadlessPlatform));
}

fn manifest_9_0_0() -> String {
    let prefix = update::ALLOWED_DOWNLOAD_PREFIX;
    format!(
        "version = 9.0.0\nnote = Faster search\nlinux_url = {prefix}v9.0.0/pharmacia-pantukan-linux\nwindows_url = {prefix}v9.0.0/pharmacia-pantukan-windows.exe\nandroid_url = {prefix}v9.0.0/pharmacia-pantukan.apk\n"
    )
}

#[test]
fn available_status_sets_pill_notes_and_url() {
    ensure_headless_platform();
    let ui = MainWindow::new().expect("main window");
    app::bind_updates(&ui, true, |_| Ok(()));

    let state = ui.global::<UpdateState>();
    assert_eq!(state.get_status_text().as_str(), "Checking for updates\u{2026}");
    assert_eq!(
        state.get_current_version().as_str(),
        concat!("v", env!("CARGO_PKG_VERSION"))
    );
    assert!(!state.get_available());
    assert!(state.get_check_enabled());

    let url = "https://github.com/o/r/releases/download/v9.0.0/x.apk";
    app::apply_update_status(
        &ui,
        &UpdateStatus::Available(ReleaseInfo {
            version: Version::new(9, 0, 0),
            notes: vec!["A".into(), "B".into()],
            download_url: url.into(),
        }),
    );

    assert!(state.get_available());
    assert_eq!(state.get_latest_version().as_str(), "v9.0.0");
    assert_eq!(state.get_notes_text().as_str(), "\u{2022} A\n\u{2022} B");
    assert_eq!(state.get_download_url().as_str(), url);
    assert_eq!(
        state.get_status_text().as_str(),
        "Version v9.0.0 is available. Install it after closing time."
    );

    app::apply_update_status(
        &ui,
        &UpdateStatus::Available(ReleaseInfo {
            version: Version::new(9, 0, 0),
            notes: vec![],
            download_url: url.into(),
        }),
    );
    assert_eq!(state.get_notes_text().as_str(), "");
}

#[test]
fn failed_and_up_to_date_hide_pill() {
    ensure_headless_platform();
    let ui = MainWindow::new().expect("main window");
    app::bind_updates(&ui, true, |_| Ok(()));

    app::apply_update_status(
        &ui,
        &UpdateStatus::Available(ReleaseInfo {
            version: Version::new(9, 0, 0),
            notes: vec!["Note".into()],
            download_url: "https://github.com/o/r/releases/download/v9.0.0/x.apk".into(),
        }),
    );

    app::apply_update_status(&ui, &UpdateStatus::CheckFailed("dns".into()));
    let state = ui.global::<UpdateState>();
    assert!(!state.get_available());
    assert_eq!(state.get_latest_version().as_str(), "");
    assert_eq!(state.get_notes_text().as_str(), "");
    assert_eq!(state.get_download_url().as_str(), "");
    assert_eq!(state.get_status_text().as_str(), "Couldn't check for updates.");

    app::apply_update_status(&ui, &UpdateStatus::UpToDate(Version::new(0, 1, 0)));
    assert!(!state.get_available());
    assert_eq!(state.get_download_url().as_str(), "");
    assert_eq!(state.get_status_text().as_str(), "Up to date (v0.1.0).");
}

#[test]
fn bind_updates_reports_disabled() {
    ensure_headless_platform();
    let ui = MainWindow::new().expect("main window");
    app::bind_updates(&ui, false, |_| Ok(()));

    let state = ui.global::<UpdateState>();
    assert_eq!(state.get_status_text().as_str(), "Update checks are off.");
    assert_eq!(
        state.get_current_version().as_str(),
        concat!("v", env!("CARGO_PKG_VERSION"))
    );
    assert!(!state.get_check_enabled());

    app::set_update_in_memory_status(&ui);
    assert_eq!(
        state.get_status_text().as_str(),
        "Update checks are off for test sessions."
    );

    settings::apply(
        &ui,
        &Settings {
            update_check: false,
            ..Settings::default()
        },
    );
    assert!(!settings::read(&ui).update_check);

    settings::apply(
        &ui,
        &Settings {
            update_check: true,
            ..Settings::default()
        },
    );
    assert!(settings::read(&ui).update_check);
}

#[test]
fn update_result_after_window_closed_is_dropped() {
    ensure_headless_platform();
    let ui = MainWindow::new().expect("main window");
    let handle = update::spawn_check(ui.as_weak(), "https://x".into(), |_| Ok(manifest_9_0_0()));
    drop(ui);
    handle
        .join()
        .expect("update-check thread must not panic after window drop");
}

#[test]
fn open_download_ignores_disallowed_url() {
    ensure_headless_platform();
    let ui = MainWindow::new().expect("main window");
    app::bind_updates(&ui, true, |_| {
        panic!("browser must not be called for disallowed or empty URL")
    });

    let empty_logs = capture_logs(|| {
        ui.global::<UpdateActions>().invoke_open_download();
    });
    assert!(
        empty_logs.is_empty(),
        "empty URL should do nothing, got: {empty_logs}"
    );

    ui.global::<UpdateState>()
        .set_download_url(SharedString::from("https://evil.example/x.apk"));
    let blocked_logs = capture_logs(|| {
        ui.global::<UpdateActions>().invoke_open_download();
    });
    assert!(
        blocked_logs.contains("WARN") && blocked_logs.contains("update download blocked"),
        "expected WARN update download blocked log, got: {blocked_logs}"
    );
    assert_eq!(ui.global::<SettingsState>().get_error_text().as_str(), "");
}

#[test]
fn open_download_opens_allowed_url_and_surfaces_browser_error() {
    ensure_headless_platform();
    let ui = MainWindow::new().expect("main window");
    let allowed_url = format!(
        "{}v9.0.0/pharmacia-pantukan.apk",
        update::ALLOWED_DOWNLOAD_PREFIX
    );

    app::bind_updates(&ui, true, |_| Err("xdg-open missing".into()));
    ui.global::<UpdateState>()
        .set_download_url(allowed_url.as_str().into());
    let fail_logs = capture_logs(|| {
        ui.global::<UpdateActions>().invoke_open_download();
    });
    assert!(
        fail_logs.contains("WARN") && fail_logs.contains("update download open failed"),
        "expected WARN update download open failed log, got: {fail_logs}"
    );
    assert_eq!(
        ui.global::<SettingsState>().get_error_text().as_str(),
        format!("Couldn't open the browser. Download it from: {allowed_url}")
    );

    app::bind_updates(&ui, true, |_| Ok(()));
    ui.global::<UpdateState>()
        .set_download_url(allowed_url.as_str().into());
    let ok_logs = capture_logs(|| {
        ui.global::<UpdateActions>().invoke_open_download();
    });
    assert!(
        ok_logs.contains("INFO") && ok_logs.contains("update download opened"),
        "expected INFO update download opened log, got: {ok_logs}"
    );
    assert_eq!(ui.global::<SettingsState>().get_error_text().as_str(), "");
}

#[test]
fn settings_gear_and_update_pill_open_display_vs_system_tabs_and_switch_panes() {
    ensure_headless_platform();
    let ui = MainWindow::new().expect("main window");
    let msw = LAST_WINDOW
        .with(|slot| slot.borrow_mut().take())
        .expect("MinimalSoftwareWindow created by HeadlessPlatform");
    msw.set_size(PhysicalSize::new(1180, 760));
    ui.global::<Layout>().set_choice(LayoutChoice::Auto);
    app::bind_updates(&ui, true, |_| Ok(()));
    ui.show().expect("show headless window");
    render_frame(&msw);

    let state = ui.global::<SettingsState>();

    // Desktop TopBar Settings gear opens Display tab.
    click_at(&msw, 1146.0, 28.0);
    assert!(state.get_open());
    assert_eq!(state.get_tab(), SettingsTab::Display);

    // Close, mark update available, and click TopBar Update pill -> opens System tab.
    state.set_open(false);
    render_frame(&msw);
    app::apply_update_status(
        &ui,
        &UpdateStatus::Available(ReleaseInfo {
            version: Version::new(9, 0, 0),
            notes: vec!["Faster search".into()],
            download_url: format!(
                "{}v9.0.0/pharmacia-pantukan-linux",
                update::ALLOWED_DOWNLOAD_PREFIX
            ),
        }),
    );
    render_frame(&msw);
    click_at(&msw, 1090.0, 28.0);
    assert!(state.get_open());
    assert_eq!(state.get_tab(), SettingsTab::System);

    // Reopening via Settings gear returns to Display tab.
    state.set_open(false);
    render_frame(&msw);
    click_at(&msw, 1146.0, 28.0);
    assert!(state.get_open());
    assert_eq!(state.get_tab(), SettingsTab::Display);

    // Compact mobile CompactAppBar Update pill opens System tab; tabs switch panes.
    msw.set_size(PhysicalSize::new(360, 760));
    ui.global::<Layout>().set_choice(LayoutChoice::Compact);
    state.set_open(false);
    render_frame(&msw);
    click_at(&msw, 270.0, 28.0);
    assert!(state.get_open());
    assert_eq!(state.get_tab(), SettingsTab::System);

    click_at(&msw, 98.0, 107.0);
    assert_eq!(state.get_tab(), SettingsTab::Display);
    click_at(&msw, 262.0, 107.0);
    assert_eq!(state.get_tab(), SettingsTab::System);

    state.set_open(false);
    render_frame(&msw);
    click_at(&msw, 326.0, 28.0);
    assert!(state.get_open());
    assert_eq!(state.get_tab(), SettingsTab::Display);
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

fn has_accent_teal_in_rect(
    pixels: &[Rgb8Pixel],
    width: u32,
    height: u32,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
) -> bool {
    let x_end = x1.min(width);
    let y_end = y1.min(height);
    for y in y0..y_end {
        for x in x0..x_end {
            let p = pixels[(y * width + x) as usize];
            if i16::from(p.g) > i16::from(p.r) + 25 && i16::from(p.b) > i16::from(p.r) + 15 {
                return true;
            }
        }
    }
    false
}

#[test]
fn phone_and_tablet_headers_render_accent_brand_and_keep_right_actions_clickable() {
    ensure_headless_platform();
    let ui = MainWindow::new().expect("create MainWindow");
    let msw = LAST_WINDOW
        .with(|slot| slot.borrow().clone())
        .expect("MinimalSoftwareWindow created by HeadlessPlatform");
    app::bind_updates(&ui, true, |_| Ok(()));
    ui.show().expect("show headless window");

    // Phone compact (360x760): brand shown on POS and Inventory roots, replaced by "‹ Back" in detail.
    msw.set_size(PhysicalSize::new(360, 760));
    ui.global::<Layout>().set_choice(LayoutChoice::Compact);
    ui.global::<AppState>().set_screen(AppScreen::Pos);
    let (w, h, px) = render_frame_pixels(&msw);
    assert!(
        has_accent_teal_in_rect(&px, w, h, 12, 12, 180, 44),
        "expected teal Pharmacia Pantukan brand on phone POS top-left"
    );

    ui.global::<AppState>().set_screen(AppScreen::Inventory);
    let (w, h, px) = render_frame_pixels(&msw);
    assert!(
        has_accent_teal_in_rect(&px, w, h, 12, 12, 180, 44),
        "expected teal Pharmacia Pantukan brand on phone Inventory top-left"
    );

    ui.global::<Nav>().set_inventory_detail(true);
    let (w, h, px) = render_frame_pixels(&msw);
    assert!(
        !has_accent_teal_in_rect(&px, w, h, 12, 12, 180, 44),
        "expected Back button (neutral ink) instead of brand when phone detail view is open"
    );

    // Even with Update pill + Larger text at 360px, right-side Settings gear stays clickable.
    ui.global::<Nav>().set_inventory_detail(false);
    ui.global::<Layout>().set_text_size(TextSize::Larger);
    app::apply_update_status(
        &ui,
        &UpdateStatus::Available(ReleaseInfo {
            version: Version::new(9, 0, 0),
            notes: vec!["Faster search".into()],
            download_url: format!(
                "{}v9.0.0/pharmacia-pantukan-linux",
                update::ALLOWED_DOWNLOAD_PREFIX
            ),
        }),
    );
    render_frame(&msw);
    click_at(&msw, 326.0, 28.0);
    assert!(ui.global::<SettingsState>().get_open());
    assert_eq!(ui.global::<SettingsState>().get_tab(), SettingsTab::Display);

    // Tablet medium (640x900): brand shown top-left with + New, Update, and Settings clickable.
    ui.global::<SettingsState>().set_open(false);
    ui.global::<Layout>().set_text_size(TextSize::Normal);
    msw.set_size(PhysicalSize::new(640, 900));
    ui.global::<Layout>().set_choice(LayoutChoice::Medium);
    ui.global::<AppState>().set_screen(AppScreen::Inventory);
    let (w, h, px) = render_frame_pixels(&msw);
    assert!(
        has_accent_teal_in_rect(&px, w, h, 12, 12, 160, 48),
        "expected teal Pharmacia Pantukan brand on tablet top-left"
    );
    click_at(&msw, 606.0, 30.0);
    assert!(ui.global::<SettingsState>().get_open());
    assert_eq!(ui.global::<SettingsState>().get_tab(), SettingsTab::Display);

    ui.global::<SettingsState>().set_open(false);
    ui.global::<Layout>().set_text_size(TextSize::Larger);
    let (w, h, px) = render_frame_pixels(&msw);
    assert!(
        has_accent_teal_in_rect(&px, w, h, 12, 12, 160, 48),
        "expected teal brand on tablet top-left even under Larger text"
    );
    click_at(&msw, 606.0, 30.0);
    assert!(ui.global::<SettingsState>().get_open());
    assert_eq!(ui.global::<SettingsState>().get_tab(), SettingsTab::Display);
}
