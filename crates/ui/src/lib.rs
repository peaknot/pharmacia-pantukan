slint::include_modules!();

use std::cell::RefCell;
use std::rc::Rc;

use rusqlite::Connection;

pub type SharedConn = Rc<RefCell<Connection>>;

pub mod app;
pub mod demo;
pub mod eload;
pub mod format;
pub mod inventory;
pub mod lock;
pub mod logging;
pub mod paths;
pub mod pos;
pub mod sales;
pub mod scale;
pub mod settings;
pub mod startup;
pub mod time;
pub mod update;

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    let dirs = app
        .internal_data_path()
        .map(paths::AppDirs::from_single_dir)
        .unwrap_or_else(paths::AppDirs::system);
    if let Err(err) = slint::android::init(app) {
        eprintln!("failed to initialize Slint Android backend: {err}");
        return;
    }
    let _ = startup::run_app(startup::StartupOptions::from_app_dirs(&dirs));
}
