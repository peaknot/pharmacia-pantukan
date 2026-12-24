use std::cell::RefCell;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use pharmacia_core::db;
use slint::{ComponentHandle, SharedString};

use crate::app::{self, DatabaseSettingsConfig};
use crate::eload::ELoadController;
use crate::inventory::InventoryController;
use crate::lock::{InstanceLock, LockError};
use crate::logging::{self, LogConfig, LogInitOutcome};
use crate::paths::{AppDirs, Platform};
use crate::pos::PosController;
use crate::sales::SalesController;
use crate::time::Clock;
use crate::update;
use crate::{AlreadyRunningWindow, MainWindow, demo, scale, settings};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SeedMode {
    #[default]
    None,
    Demo,
    Scale,
}

impl SeedMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Demo => "demo",
            Self::Scale => "scale",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbTarget {
    File(PathBuf),
    InMemory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupOptions {
    pub db: DbTarget,
    pub settings: PathBuf,
    pub logs_dir: Option<PathBuf>,
    pub seed: SeedMode,
}

impl StartupOptions {
    pub fn from_app_dirs(dirs: &AppDirs) -> Self {
        Self {
            db: DbTarget::File(dirs.default_db_path()),
            settings: dirs.default_settings_path(),
            logs_dir: Some(dirs.default_logs_dir()),
            seed: SeedMode::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupError {
    AlreadyRunning,
    Fatal(String),
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => f.write_str("application is already running"),
            Self::Fatal(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for StartupError {}

fn fatal(err: impl fmt::Display) -> StartupError {
    StartupError::Fatal(err.to_string())
}

pub fn run_app(opts: StartupOptions) -> Result<(), StartupError> {
    let clock = Clock::system();
    let log_outcome = logging::init(LogConfig {
        logs_dir: opts.logs_dir.clone(),
        filter_override: logging::resolve_filter_from_env(),
        clock,
    });
    logging::install_panic_hook();

    let platform_str = match Platform::current() {
        Platform::Linux => "linux",
        Platform::Windows => "windows",
        Platform::Android => "android",
    };
    let (db_mode, db_path_str) = match &opts.db {
        DbTarget::File(path) => ("file", path.display().to_string()),
        DbTarget::InMemory => ("in_memory", ":memory:".to_owned()),
    };
    let settings_path_str = opts.settings.display().to_string();
    let logs_dir_str = log_outcome
        .active_logs_dir
        .as_ref()
        .map_or_else(|| "stderr".to_owned(), |d| d.display().to_string());
    tracing::info!(
        target: "pharmacia_ui",
        version = env!("CARGO_PKG_VERSION"),
        platform = platform_str,
        db_mode,
        db_path = db_path_str.as_str(),
        settings_path = settings_path_str.as_str(),
        logs_dir = logs_dir_str.as_str(),
        seed_mode = opts.seed.as_str(),
        "app starting",
    );

    match run_inner(opts, clock, log_outcome) {
        Ok(()) => {
            tracing::info!(target: "pharmacia_ui", exit_code = 0, "app exiting");
            Ok(())
        }
        Err(StartupError::AlreadyRunning) => {
            tracing::info!(target: "pharmacia_ui", exit_code = 1, "app exiting");
            Err(StartupError::AlreadyRunning)
        }
        Err(StartupError::Fatal(err)) => {
            tracing::error!(
                target: "pharmacia_ui",
                error = err.as_str(),
                "fatal application error",
            );
            tracing::info!(target: "pharmacia_ui", exit_code = 1, "app exiting");
            Err(StartupError::Fatal(err))
        }
    }
}

fn run_inner(
    opts: StartupOptions,
    clock: Clock,
    log_outcome: LogInitOutcome,
) -> Result<(), StartupError> {
    let settings_path_str = opts.settings.display().to_string();
    let initial_settings = match settings::load(&opts.settings) {
        Ok((loaded, warnings)) => {
            for warning in warnings {
                tracing::warn!(
                    target: "pharmacia_ui",
                    path = settings_path_str.as_str(),
                    warning = warning.as_str(),
                    "settings parse warning",
                );
            }
            loaded
        }
        Err(err) => {
            tracing::warn!(
                target: "pharmacia_ui",
                path = settings_path_str.as_str(),
                error = %err,
                "settings load failed, using defaults",
            );
            settings::Settings::default()
        }
    };

    let _instance_lock = match &opts.db {
        DbTarget::File(path) => match InstanceLock::acquire_for_db(path) {
            Ok(lock) => Some(lock),
            Err(LockError::AlreadyRunning { db_path, lock_path }) => {
                let db_str = db_path.display().to_string();
                let lock_str = lock_path.display().to_string();
                tracing::warn!(
                    target: "pharmacia_ui",
                    db_path = db_str.as_str(),
                    lock_path = lock_str.as_str(),
                    "double launch blocked",
                );
                show_already_running_prompt(&db_path, &initial_settings);
                return Err(StartupError::AlreadyRunning);
            }
            Err(err) => return Err(fatal(err)),
        },
        DbTarget::InMemory => None,
    };

    let mut conn = match &opts.db {
        DbTarget::InMemory => db::open_in_memory().map_err(fatal)?,
        DbTarget::File(path) => db::open(path).map_err(fatal)?,
    };

    match opts.seed {
        SeedMode::None => {}
        SeedMode::Demo => {
            demo::seed_demo_if_empty_with_clock(&mut conn, clock).map_err(fatal)?;
        }
        SeedMode::Scale => {
            scale::seed_scale_if_empty_with_clock(&mut conn, clock).map_err(fatal)?;
        }
    }

    let (db_label, backups_dir, backup_warning) = match &opts.db {
        DbTarget::InMemory => (
            SharedString::from("In-memory database (temporary session)"),
            None,
            None,
        ),
        DbTarget::File(path) => {
            let backups_dir = db::default_backups_dir(path);
            let warning = match db::ensure_daily_backup(
                &conn,
                &backups_dir,
                clock.today(),
                db::DEFAULT_DAILY_BACKUP_KEEP,
            ) {
                Ok(_) => None,
                Err(err) => {
                    tracing::warn!(
                        target: "pharmacia_ui",
                        error = %err,
                        "daily backup failed at startup",
                    );
                    Some(format!("Daily backup failed: {err}"))
                }
            };
            (
                SharedString::from(path.display().to_string()),
                Some(backups_dir),
                warning,
            )
        }
    };

    let log_dir_label = format_log_dir_label(&log_outcome);
    let initial_warning = combine_startup_warnings(backup_warning, log_outcome.warning);

    let shared = Rc::new(RefCell::new(conn));
    let pos_controller = PosController::new(shared.clone()).map_err(fatal)?;
    let sales_controller = SalesController::new(shared.clone()).map_err(fatal)?;
    let inventory_controller = InventoryController::from_shared(shared.clone()).map_err(fatal)?;
    let eload_controller = ELoadController::new(shared.clone()).map_err(fatal)?;
    let ui = MainWindow::new().map_err(fatal)?;

    settings::apply(&ui, &initial_settings);
    app::bind(
        &ui,
        pos_controller,
        sales_controller,
        inventory_controller,
        eload_controller,
    );
    app::bind_settings(&ui, opts.settings);
    app::bind_database_settings(
        &ui,
        DatabaseSettingsConfig {
            conn: shared,
            db_label,
            log_dir_label,
            backups_dir,
            initial_warning,
            clock,
        },
    );
    app::bind_updates(&ui, initial_settings.update_check, update::open_in_browser);
    match &opts.db {
        DbTarget::InMemory => {
            app::set_update_in_memory_status(&ui);
        }
        DbTarget::File(_) if initial_settings.update_check => {
            let _ = update::spawn_check(
                ui.as_weak(),
                update::manifest_url(),
                update::fetch_manifest,
            );
        }
        DbTarget::File(_) => {}
    }

    ui.run().map_err(fatal)?;
    Ok(())
}

fn format_log_dir_label(outcome: &LogInitOutcome) -> SharedString {
    if let Some(dir) = &outcome.active_logs_dir {
        SharedString::from(dir.display().to_string())
    } else if outcome.warning.is_some() {
        SharedString::from("Console only (file logging unavailable)")
    } else {
        SharedString::from("Console only (in-memory session)")
    }
}

fn combine_startup_warnings(
    backup_warning: Option<String>,
    log_warning: Option<String>,
) -> Option<SharedString> {
    match (backup_warning, log_warning) {
        (Some(a), Some(b)) => Some(SharedString::from(format!("{a}\n{b}"))),
        (Some(w), None) | (None, Some(w)) => Some(SharedString::from(w)),
        (None, None) => None,
    }
}

fn show_already_running_prompt(db_path: &Path, initial_settings: &settings::Settings) {
    let Ok(dialog) = AlreadyRunningWindow::new() else {
        return;
    };
    settings::apply_to_already_running(&dialog, initial_settings);
    dialog.set_db_path(db_path.display().to_string().into());
    let dialog_weak = dialog.as_weak();
    dialog.on_close_requested(move || {
        if let Some(dialog) = dialog_weak.upgrade() {
            let _ = dialog.hide();
        }
    });
    let _ = dialog.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_app_dirs_builds_default_file_db_settings_and_logs_paths() {
        let desktop_dirs = AppDirs {
            data_dir: PathBuf::from("/os/data/pharmacia-pantukan"),
            config_dir: PathBuf::from("/os/cfg/pharmacia-pantukan"),
        };
        assert_eq!(
            StartupOptions::from_app_dirs(&desktop_dirs),
            StartupOptions {
                db: DbTarget::File(PathBuf::from("/os/data/pharmacia-pantukan/pharmacia.db")),
                settings: PathBuf::from("/os/cfg/pharmacia-pantukan/pharmacia.conf"),
                logs_dir: Some(PathBuf::from("/os/data/pharmacia-pantukan/logs")),
                seed: SeedMode::None,
            }
        );

        let android_dirs =
            AppDirs::from_single_dir("/data/user/0/com.pharmacia.pantukan/files");
        assert_eq!(
            StartupOptions::from_app_dirs(&android_dirs),
            StartupOptions {
                db: DbTarget::File(PathBuf::from(
                    "/data/user/0/com.pharmacia.pantukan/files/pharmacia.db"
                )),
                settings: PathBuf::from(
                    "/data/user/0/com.pharmacia.pantukan/files/pharmacia.conf"
                ),
                logs_dir: Some(PathBuf::from(
                    "/data/user/0/com.pharmacia.pantukan/files/logs"
                )),
                seed: SeedMode::None,
            }
        );
    }

    #[test]
    fn startup_labels_and_warnings_cover_all_modes() {
        assert_eq!(
            format_log_dir_label(&LogInitOutcome {
                active_logs_dir: Some(PathBuf::from("/tmp/logs")),
                warning: None,
            })
            .as_str(),
            "/tmp/logs"
        );
        assert_eq!(
            format_log_dir_label(&LogInitOutcome {
                active_logs_dir: None,
                warning: Some("permission denied".to_owned()),
            })
            .as_str(),
            "Console only (file logging unavailable)"
        );
        assert_eq!(
            format_log_dir_label(&LogInitOutcome {
                active_logs_dir: None,
                warning: None,
            })
            .as_str(),
            "Console only (in-memory session)"
        );

        assert_eq!(combine_startup_warnings(None, None), None);
        assert_eq!(
            combine_startup_warnings(Some("backup warn".to_owned()), None)
                .unwrap()
                .as_str(),
            "backup warn"
        );
        assert_eq!(
            combine_startup_warnings(None, Some("log warn".to_owned()))
                .unwrap()
                .as_str(),
            "log warn"
        );
        assert_eq!(
            combine_startup_warnings(Some("backup warn".to_owned()), Some("log warn".to_owned()))
                .unwrap()
                .as_str(),
            "backup warn\nlog warn"
        );
    }
}
