#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use pharmacia_ui::paths::{self, AppDirs};
use pharmacia_ui::settings;
use pharmacia_ui::startup::{self, DbTarget, StartupOptions};

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    Run(StartupOptions),
    Help,
}

fn main() -> ExitCode {
    let env_db = std::env::var_os("PHARMACIA_DB")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let env_settings = std::env::var_os("PHARMACIA_SETTINGS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let env_log_dir = std::env::var_os("PHARMACIA_LOG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let default_dirs = AppDirs::system();

    let action = match parse_args(
        std::env::args_os().skip(1),
        env_db,
        env_settings,
        env_log_dir,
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

    match startup::run_app(opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn help_text() -> &'static str {
    "Usage: pharmacia-pantukan [--db <path> | --in-memory] [--settings <path>] [--log-dir <path>] [--seed-demo] [--help]"
}

fn parse_args<I, S>(
    args: I,
    env_db: Option<PathBuf>,
    env_settings: Option<PathBuf>,
    env_log_dir: Option<PathBuf>,
    default_dirs: &AppDirs,
) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut db_path: Option<PathBuf> = None;
    let mut settings_path: Option<PathBuf> = None;
    let mut log_dir: Option<PathBuf> = None;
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
            "--log-dir" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--log-dir requires a directory path".to_owned())?;
                if value.is_empty() {
                    return Err("--log-dir requires a non-empty directory path".to_owned());
                }
                log_dir = Some(PathBuf::from(value));
            }
            _ if s.starts_with("--log-dir=") => {
                let value = &s["--log-dir=".len()..];
                if value.is_empty() {
                    return Err("--log-dir requires a non-empty directory path".to_owned());
                }
                log_dir = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if in_memory && db_path.is_some() {
        return Err("cannot combine --db and --in-memory".to_owned());
    }

    let explicit_db = db_path.or(env_db);
    let logs_dir = paths::resolve_logs_dir(
        log_dir,
        env_log_dir,
        in_memory,
        explicit_db.as_deref(),
        default_dirs,
    );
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

    Ok(CliAction::Run(StartupOptions {
        db,
        settings,
        logs_dir,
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
            parse_args(empty, None, None, None, &dirs),
            Ok(CliAction::Run(StartupOptions {
                db: DbTarget::File(PathBuf::from("/os/data/pharmacia-pantukan/pharmacia.db")),
                settings: PathBuf::from("/os/cfg/pharmacia-pantukan/pharmacia.conf"),
                logs_dir: Some(PathBuf::from("/os/data/pharmacia-pantukan/logs")),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(empty, Some(PathBuf::from("data/env.db")), None, None, &dirs),
            Ok(CliAction::Run(StartupOptions {
                db: DbTarget::File(PathBuf::from("data/env.db")),
                settings: PathBuf::from("data/pharmacia.conf"),
                logs_dir: Some(PathBuf::from("data/logs")),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(
                ["--db", "custom.db"],
                Some(PathBuf::from("env.db")),
                Some(PathBuf::from("env.conf")),
                Some(PathBuf::from("/env/logs")),
                &dirs,
            ),
            Ok(CliAction::Run(StartupOptions {
                db: DbTarget::File(PathBuf::from("custom.db")),
                settings: PathBuf::from("env.conf"),
                logs_dir: Some(PathBuf::from("/env/logs")),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(
                [
                    "--db=inline.db",
                    "--settings=/tmp/ui.conf",
                    "--log-dir=/tmp/logs",
                    "--seed-demo",
                ],
                None,
                Some(PathBuf::from("env.conf")),
                Some(PathBuf::from("/env/logs")),
                &dirs,
            ),
            Ok(CliAction::Run(StartupOptions {
                db: DbTarget::File(PathBuf::from("inline.db")),
                settings: PathBuf::from("/tmp/ui.conf"),
                logs_dir: Some(PathBuf::from("/tmp/logs")),
                seed_demo: true,
            }))
        );

        assert_eq!(
            parse_args(
                ["--in-memory", "--seed-demo"],
                Some(PathBuf::from("data/env.db")),
                None,
                None,
                &dirs,
            ),
            Ok(CliAction::Run(StartupOptions {
                db: DbTarget::InMemory,
                settings: PathBuf::from("/os/cfg/pharmacia-pantukan/pharmacia.conf"),
                logs_dir: None,
                seed_demo: true,
            }))
        );

        assert_eq!(
            parse_args(
                ["--in-memory", "--log-dir", "/tmp/training-logs"],
                None,
                None,
                None,
                &dirs,
            ),
            Ok(CliAction::Run(StartupOptions {
                db: DbTarget::InMemory,
                settings: PathBuf::from("/os/cfg/pharmacia-pantukan/pharmacia.conf"),
                logs_dir: Some(PathBuf::from("/tmp/training-logs")),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(["--settings", "custom.conf"], None, None, None, &dirs),
            Ok(CliAction::Run(StartupOptions {
                db: DbTarget::File(PathBuf::from("/os/data/pharmacia-pantukan/pharmacia.db")),
                settings: PathBuf::from("custom.conf"),
                logs_dir: Some(PathBuf::from("/os/data/pharmacia-pantukan/logs")),
                seed_demo: false,
            }))
        );

        assert_eq!(
            parse_args(["--help"], None, None, None, &dirs),
            Ok(CliAction::Help)
        );
        assert!(help_text().contains("--log-dir"));
    }

    #[test]
    fn parse_args_rejects_invalid_combinations_and_missing_values() {
        let dirs = test_dirs();
        assert!(parse_args(["--db"], None, None, None, &dirs).is_err());
        assert!(parse_args(["--db="], None, None, None, &dirs).is_err());
        assert!(parse_args(["--settings"], None, None, None, &dirs).is_err());
        assert!(parse_args(["--settings="], None, None, None, &dirs).is_err());
        assert!(parse_args(["--log-dir"], None, None, None, &dirs).is_err());
        assert!(parse_args(["--log-dir="], None, None, None, &dirs).is_err());
        assert!(parse_args(["--db", "a.db", "--in-memory"], None, None, None, &dirs).is_err());
        assert!(parse_args(["--unknown"], None, None, None, &dirs).is_err());
    }
}
