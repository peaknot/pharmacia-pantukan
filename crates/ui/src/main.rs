use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use pharmacia_core::db;
use pharmacia_ui::app::DatabaseSettingsConfig;
use pharmacia_ui::eload::ELoadController;
use pharmacia_ui::inventory::InventoryController;
use pharmacia_ui::lock::{InstanceLock, LockError};
use pharmacia_ui::paths::AppDirs;
use pharmacia_ui::pos::PosController;
use pharmacia_ui::sales::SalesController;
use pharmacia_ui::time::Clock;
use pharmacia_ui::{AlreadyRunningWindow, MainWindow, app, demo, settings};
use slint::{ComponentHandle, SharedString};

#[derive(Debug, Clone, PartialEq, Eq)]
enum DbTarget {
    File(PathBuf),
    InMemory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliOptions {
    db: DbTarget,
    settings: PathBuf,
    seed_demo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    Run(CliOptions),
    Help,
}

enum RunError {
    AlreadyRunning,
    Message(String),
}

impl<E: std::fmt::Display> From<E> for RunError {
    fn from(err: E) -> Self {
        Self::Message(err.to_string())
    }
}

fn main() -> ExitCode {
    let env_db = std::env::var_os("PHARMACIA_DB")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let env_settings = std::env::var_os("PHARMACIA_SETTINGS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let default_dirs = AppDirs::system();

    let action = match parse_args(
        std::env::args_os().skip(1),
        env_db,
        env_settings,
        &default_dirs,
    ) {
        Ok(action) => action,
        Err(msg) => {
            eprintln!("error: {msg}");
            eprintln!("{}", help_text());
            return ExitCode::FAILURE;
        }
    };

    let opts = match action {
        CliAction::Help => {
            println!("{}", help_text());
            return ExitCode::SUCCESS;
        }
        CliAction::Run(opts) => opts,
    };

    match run(opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(RunError::AlreadyRunning) => ExitCode::FAILURE,
        Err(RunError::Message(err)) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(opts: CliOptions) -> Result<(), RunError> {
    let initial_settings = match settings::load(&opts.settings) {
        Ok((loaded, warnings)) => {
            for warning in warnings {
                eprintln!("warning: {}: {warning}", opts.settings.display());
            }
            loaded
        }
        Err(err) => {
            eprintln!("warning: {err}; using default settings");
            settings::Settings::default()
        }
    };

    let _instance_lock = match &opts.db {
        DbTarget::File(path) => match InstanceLock::acquire_for_db(path) {
            Ok(lock) => Some(lock),
            Err(LockError::AlreadyRunning { db_path, .. }) => {
                eprintln!(
                    "error: another instance of Pharmacia Pantukan is already using {}",
                    db_path.display()
                );
                show_already_running_prompt(&db_path, &initial_settings);
                return Err(RunError::AlreadyRunning);
            }
            Err(err) => return Err(RunError::Message(err.to_string())),
        },
        DbTarget::InMemory => None,
    };

    let clock = Clock::system();
    let mut conn = match &opts.db {
        DbTarget::InMemory => db::open_in_memory()?,
        DbTarget::File(path) => db::open(path)?,
    };

    if opts.seed_demo {
        demo::seed_demo_if_empty_with_clock(&mut conn, clock)?;
    }

    let (db_label, backups_dir, initial_warning) = match &opts.db {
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
                    let msg = format!("Daily backup failed: {err}");
                    eprintln!("warning: {msg}");
                    Some(SharedString::from(msg))
                }
            };
            (
                SharedString::from(path.display().to_string()),
                Some(backups_dir),
                warning,
            )
        }
    };

    let shared = Rc::new(RefCell::new(conn));
    let pos_controller = PosController::new(shared.clone())?;
    let sales_controller = SalesController::new(shared.clone())?;
    let inventory_controller = InventoryController::from_shared(shared.clone())?;
    let eload_controller = ELoadController::new(shared.clone())?;
    let ui = MainWindow::new()?;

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
            backups_dir,
            initial_warning,
            clock,
        },
    );

    ui.run()?;
    Ok(())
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

fn help_text() -> &'static str {
    "Usage: pharmacia-pantukan [--db <path> | --in-memory] [--settings <path>] [--seed-demo] [--help]"
}

fn parse_args<I, S>(
    args: I,
    env_db: Option<PathBuf>,
    env_settings: Option<PathBuf>,
    default_dirs: &AppDirs,
) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut db_path: Option<PathBuf> = None;
    let mut settings_path: Option<PathBuf> = None;
    let mut in_memory = false;
    let mut seed_demo = false;

    let mut iter = args.into_iter().map(Into::into);
    while let Some(arg) = iter.next() {
        let Some(s) = arg.to_str() else {
            return Err("command-line arguments must be valid UTF-8".to_owned());
        };

        match s {
            "-h" | "--help" => return Ok(CliAction::Help),
            "--in-memory" => in_memory = true,
            "--seed-demo" => seed_demo = true,
            "--db" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--db requires a file path".to_owned())?;
                if value.is_empty() {
                    return Err("--db requires a non-empty file path".to_owned());
                }
                db_path = Some(PathBuf::from(value));
            }
            _ if s.starts_with("--db=") => {
                let value = &s["--db=".len()..];
                if value.is_empty() {
                    return Err("--db requires a non-empty file path".to_owned());
                }
                db_path = Some(PathBuf::from(value));
            }
            "--settings" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--settings requires a file path".to_owned())?;
                if value.is_empty() {
                    return Err("--settings requires a non-empty file path".to_owned());
                }
                settings_path = Some(PathBuf::from(value));
            }
            _ if s.starts_with("--settings=") => {
                let value = &s["--settings=".len()..];
                if value.is_empty() {
                    return Err("--settings requires a non-empty file path".to_owned());
                }
                settings_path = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if in_memory && db_path.is_some() {
        return Err("cannot combine --db and --in-memory".to_owned());
    }

    let explicit_db = db_path.or(env_db);
    let (db, settings) = if in_memory {
        let settings = settings_path
            .or(env_settings)
            .unwrap_or_else(|| default_dirs.default_settings_path());
        (DbTarget::InMemory, settings)
    } else if let Some(custom_db) = explicit_db {
        let settings = settings_path
            .or(env_settings)
            .unwrap_or_else(|| settings::default_settings_path(Some(&custom_db)));
        (DbTarget::File(custom_db), settings)
    } else {
        let settings = settings_path
            .or(env_settings)
            .unwrap_or_else(|| default_dirs.default_settings_path());
        (DbTarget::File(default_dirs.default_db_path()), settings)
    };

    Ok(CliAction::Run(CliOptions {
        db,
        settings,
        seed_demo,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dirs() -> AppDirs {
        AppDirs {
            data_dir: PathBuf::from("/os/data/pharmacia-pantukan"),
            config_dir: PathBuf::from("/os/cfg/pharmacia-pantukan"),
        }
    }

    #[test]
    fn parse_args_resolves_default_env_flag_and_in_memory() {
        let dirs = test_dirs();
        let empty: [&str; 0] = [];
        assert_eq!(
            parse_args(empty, None, None, &dirs),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("/os/data/pharmacia-pantukan/pharmacia.db")),
                settings: PathBuf::from("/os/cfg/pharmacia-pantukan/pharmacia.conf"),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(empty, Some(PathBuf::from("data/env.db")), None, &dirs),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("data/env.db")),
                settings: PathBuf::from("data/pharmacia.conf"),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(
                ["--db", "custom.db"],
                Some(PathBuf::from("env.db")),
                Some(PathBuf::from("env.conf")),
                &dirs,
            ),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("custom.db")),
                settings: PathBuf::from("env.conf"),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(
                ["--db=inline.db", "--settings=/tmp/ui.conf", "--seed-demo"],
                None,
                Some(PathBuf::from("env.conf")),
                &dirs,
            ),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("inline.db")),
                settings: PathBuf::from("/tmp/ui.conf"),
                seed_demo: true,
            }))
        );

        assert_eq!(
            parse_args(
                ["--in-memory", "--seed-demo"],
                Some(PathBuf::from("data/env.db")),
                None,
                &dirs,
            ),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::InMemory,
                settings: PathBuf::from("/os/cfg/pharmacia-pantukan/pharmacia.conf"),
                seed_demo: true,
            }))
        );

        assert_eq!(
            parse_args(["--settings", "custom.conf"], None, None, &dirs),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("/os/data/pharmacia-pantukan/pharmacia.db")),
                settings: PathBuf::from("custom.conf"),
                seed_demo: false,
            }))
        );

        assert_eq!(parse_args(["--help"], None, None, &dirs), Ok(CliAction::Help));
    }

    #[test]
    fn parse_args_rejects_invalid_combinations_and_missing_values() {
        let dirs = test_dirs();
        assert!(parse_args(["--db"], None, None, &dirs).is_err());
        assert!(parse_args(["--db="], None, None, &dirs).is_err());
        assert!(parse_args(["--settings"], None, None, &dirs).is_err());
        assert!(parse_args(["--settings="], None, None, &dirs).is_err());
        assert!(parse_args(["--db", "a.db", "--in-memory"], None, None, &dirs).is_err());
        assert!(parse_args(["--unknown"], None, None, &dirs).is_err());
    }
}
