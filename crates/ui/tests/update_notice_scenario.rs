use std::io::{self, Write};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use pharmacia_ui::settings::{self, Settings};
use pharmacia_ui::update::{self, ReleaseInfo, UpdateStatus, Version};
use pharmacia_ui::{MainWindow, SettingsState, UpdateActions, UpdateState, app};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter};
use slint::{ComponentHandle, SharedString};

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
        Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
    }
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
