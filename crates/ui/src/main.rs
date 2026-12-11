use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use pharmacia_core::db;
use pharmacia_ui::eload::ELoadController;
use pharmacia_ui::inventory::InventoryController;
use pharmacia_ui::pos::PosController;
use pharmacia_ui::sales::SalesController;
use pharmacia_ui::time::Clock;
use pharmacia_ui::{MainWindow, app, demo, settings};
use slint::ComponentHandle;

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

fn main() -> ExitCode {
    let env_db = std::env::var_os("PHARMACIA_DB")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let env_settings = std::env::var_os("PHARMACIA_SETTINGS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);

    let action = match parse_args(std::env::args_os().skip(1), env_db, env_settings) {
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

    if let Err(err) = run(opts) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn run(opts: CliOptions) -> Result<(), String> {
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

    let mut conn = match &opts.db {
        DbTarget::InMemory => db::open_in_memory().map_err(|e| e.to_string())?,
        DbTarget::File(path) => db::open(path).map_err(|e| e.to_string())?,
    };

    if opts.seed_demo {
        demo::seed_demo_if_empty_with_clock(&mut conn, Clock::system())
            .map_err(|e| e.to_string())?;
    }

    let shared = Rc::new(RefCell::new(conn));
    let pos_controller = PosController::new(shared.clone()).map_err(|e| e.to_string())?;
    let sales_controller = SalesController::new(shared.clone()).map_err(|e| e.to_string())?;
    let inventory_controller =
        InventoryController::from_shared(shared.clone()).map_err(|e| e.to_string())?;
    let eload_controller = ELoadController::new(shared).map_err(|e| e.to_string())?;
    let ui = MainWindow::new().map_err(|e| e.to_string())?;

    settings::apply(&ui, &initial_settings);
    app::bind(
        &ui,
        pos_controller,
        sales_controller,
        inventory_controller,
        eload_controller,
    );
    app::bind_settings(&ui, opts.settings);

    ui.run().map_err(|e| e.to_string())
}

fn help_text() -> &'static str {
    "Usage: pharmacia-pantukan [--db <path> | --in-memory] [--settings <path>] [--seed-demo] [--help]"
}

fn parse_args<I, S>(
    args: I,
    env_db: Option<PathBuf>,
    env_settings: Option<PathBuf>,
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

    let db = if in_memory {
        DbTarget::InMemory
    } else {
        DbTarget::File(
            db_path
                .or(env_db)
                .unwrap_or_else(|| PathBuf::from("pharmacia.db")),
        )
    };

    let default_db_path = match &db {
        DbTarget::File(path) => Some(path.as_path()),
        DbTarget::InMemory => None,
    };
    let settings = settings_path
        .or(env_settings)
        .unwrap_or_else(|| settings::default_settings_path(default_db_path));

    Ok(CliAction::Run(CliOptions {
        db,
        settings,
        seed_demo,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_resolves_default_env_flag_and_in_memory() {
        let empty: [&str; 0] = [];
        assert_eq!(
            parse_args(empty, None, None),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("pharmacia.db")),
                settings: PathBuf::from("pharmacia.conf"),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(empty, Some(PathBuf::from("data/env.db")), None),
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
            ),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::InMemory,
                settings: PathBuf::from("pharmacia.conf"),
                seed_demo: true,
            }))
        );

        assert_eq!(
            parse_args(["--settings", "custom.conf"], None, None),
            Ok(CliAction::Run(CliOptions {
                db: DbTarget::File(PathBuf::from("pharmacia.db")),
                settings: PathBuf::from("custom.conf"),
                seed_demo: false,
            }))
        );

        assert_eq!(parse_args(["--help"], None, None), Ok(CliAction::Help));
    }

    #[test]
    fn parse_args_rejects_invalid_combinations_and_missing_values() {
        assert!(parse_args(["--db"], None, None).is_err());
        assert!(parse_args(["--db="], None, None).is_err());
        assert!(parse_args(["--settings"], None, None).is_err());
        assert!(parse_args(["--settings="], None, None).is_err());
        assert!(parse_args(["--db", "a.db", "--in-memory"], None, None).is_err());
        assert!(parse_args(["--unknown"], None, None).is_err());
    }
}
