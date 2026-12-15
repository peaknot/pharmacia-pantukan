use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const APP_DIR_NAME: &str = "pharmacia-pantukan";
pub const DEFAULT_DB_FILENAME: &str = "pharmacia.db";
pub const DEFAULT_SETTINGS_FILENAME: &str = "pharmacia.conf";
pub const DEFAULT_LOGS_SUBDIR: &str = "logs";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
    Android,
}

impl Platform {
    pub const fn current() -> Self {
        #[cfg(target_os = "android")]
        {
            Self::Android
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(not(any(target_os = "android", target_os = "windows")))]
        {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
}

impl AppDirs {
    pub fn from_single_dir(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            data_dir: dir.clone(),
            config_dir: dir,
        }
    }

    pub fn default_db_path(&self) -> PathBuf {
        self.data_dir.join(DEFAULT_DB_FILENAME)
    }

    pub fn default_settings_path(&self) -> PathBuf {
        self.config_dir.join(DEFAULT_SETTINGS_FILENAME)
    }

    pub fn default_logs_dir(&self) -> PathBuf {
        self.data_dir.join(DEFAULT_LOGS_SUBDIR)
    }

    pub fn system() -> Self {
        let cmdline = if Platform::current() == Platform::Android {
            std::fs::read("/proc/self/cmdline").ok()
        } else {
            None
        };
        Self::resolve(
            Platform::current(),
            |key| std::env::var_os(key).map(PathBuf::from),
            cmdline.as_deref(),
        )
    }

    pub fn resolve<F>(
        platform: Platform,
        get_env: F,
        android_cmdline: Option<&[u8]>,
    ) -> Self
    where
        F: Fn(&str) -> Option<PathBuf>,
    {
        let non_empty = |key: &str| get_env(key).filter(|p| !p.as_os_str().is_empty());

        if let Some(override_dir) = non_empty("PHARMACIA_DATA_DIR") {
            return Self::from_single_dir(override_dir);
        }

        match platform {
            Platform::Linux => {
                let data_dir = non_empty("XDG_DATA_HOME")
                    .map(|p| p.join(APP_DIR_NAME))
                    .or_else(|| {
                        non_empty("HOME").map(|h| h.join(".local/share").join(APP_DIR_NAME))
                    })
                    .unwrap_or_else(|| PathBuf::from("."));

                let config_dir = non_empty("XDG_CONFIG_HOME")
                    .map(|p| p.join(APP_DIR_NAME))
                    .or_else(|| non_empty("HOME").map(|h| h.join(".config").join(APP_DIR_NAME)))
                    .unwrap_or_else(|| PathBuf::from("."));

                Self {
                    data_dir,
                    config_dir,
                }
            }
            Platform::Windows => {
                let local_app_data = non_empty("LOCALAPPDATA")
                    .or_else(|| non_empty("USERPROFILE").map(|u| u.join("AppData").join("Local")));
                let roaming_app_data = non_empty("APPDATA")
                    .or_else(|| non_empty("USERPROFILE").map(|u| u.join("AppData").join("Roaming")));

                let data_dir = local_app_data
                    .clone()
                    .or_else(|| roaming_app_data.clone())
                    .map(|p| p.join(APP_DIR_NAME))
                    .unwrap_or_else(|| PathBuf::from("."));
                let config_dir = roaming_app_data
                    .or(local_app_data)
                    .map(|p| p.join(APP_DIR_NAME))
                    .unwrap_or_else(|| PathBuf::from("."));

                Self {
                    data_dir,
                    config_dir,
                }
            }
            Platform::Android => {
                if let Some(pkg) = android_cmdline.and_then(parse_android_package_id) {
                    let android_data =
                        non_empty("ANDROID_DATA").unwrap_or_else(|| PathBuf::from("/data"));
                    return Self::from_single_dir(android_data.join("data").join(pkg).join("files"));
                }

                if let Some(tmp) = non_empty("TMPDIR") {
                    return Self::from_single_dir(tmp.join(APP_DIR_NAME));
                }

                Self::from_single_dir(".")
            }
        }
    }
}

fn parse_android_package_id(cmdline: &[u8]) -> Option<&str> {
    let raw = cmdline.split(|&b| b == 0).next()?;
    let text = std::str::from_utf8(raw).ok()?.trim();
    let pkg = text.split(':').next()?.trim();
    if pkg.is_empty() || !pkg.contains('.') || pkg.starts_with('.') || pkg.ends_with('.') {
        return None;
    }
    let valid = pkg
        .split('.')
        .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    valid.then_some(pkg)
}

pub fn lock_path_for_db(db_path: &Path) -> PathBuf {
    let mut os: OsString = db_path.as_os_str().to_os_string();
    os.push(".lock");
    PathBuf::from(os)
}

pub fn default_logs_dir_for_db(db_path: &Path) -> PathBuf {
    if let Some(dir) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        dir.join(DEFAULT_LOGS_SUBDIR)
    } else {
        PathBuf::from(DEFAULT_LOGS_SUBDIR)
    }
}

pub fn resolve_logs_dir(
    cli_log_dir: Option<PathBuf>,
    env_log_dir: Option<PathBuf>,
    in_memory: bool,
    explicit_db: Option<&Path>,
    default_dirs: &AppDirs,
) -> Option<PathBuf> {
    if let Some(dir) = cli_log_dir.or(env_log_dir) {
        return Some(dir);
    }
    if in_memory {
        None
    } else if let Some(custom_db) = explicit_db {
        Some(default_logs_dir_for_db(custom_db))
    } else {
        Some(default_dirs.default_logs_dir())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env_from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<PathBuf> + 'a {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        move |k| map.get(k).map(PathBuf::from)
    }

    #[test]
    fn linux_prefers_xdg_and_falls_back_to_home_then_dot() {
        let xdg = AppDirs::resolve(
            Platform::Linux,
            env_from(&[
                ("XDG_DATA_HOME", "/xdg/data"),
                ("XDG_CONFIG_HOME", "/xdg/cfg"),
                ("HOME", "/home/alice"),
            ]),
            None,
        );
        assert_eq!(xdg.data_dir, PathBuf::from("/xdg/data").join(APP_DIR_NAME));
        assert_eq!(xdg.config_dir, PathBuf::from("/xdg/cfg").join(APP_DIR_NAME));

        let home_fallback = AppDirs::resolve(
            Platform::Linux,
            env_from(&[
                ("XDG_DATA_HOME", ""),
                ("XDG_CONFIG_HOME", ""),
                ("HOME", "/home/alice"),
            ]),
            None,
        );
        assert_eq!(
            home_fallback.data_dir,
            PathBuf::from("/home/alice/.local/share").join(APP_DIR_NAME)
        );
        assert_eq!(
            home_fallback.config_dir,
            PathBuf::from("/home/alice/.config").join(APP_DIR_NAME)
        );

        let dot_fallback = AppDirs::resolve(Platform::Linux, env_from(&[]), None);
        assert_eq!(dot_fallback.data_dir, PathBuf::from("."));
        assert_eq!(dot_fallback.config_dir, PathBuf::from("."));
    }

    #[test]
    fn windows_prefers_localappdata_and_appdata_and_falls_back_to_userprofile() {
        let std_win = AppDirs::resolve(
            Platform::Windows,
            env_from(&[
                ("LOCALAPPDATA", r"C:\Users\Alice\AppData\Local"),
                ("APPDATA", r"C:\Users\Alice\AppData\Roaming"),
                ("USERPROFILE", r"C:\Users\Alice"),
            ]),
            None,
        );
        assert_eq!(
            std_win.data_dir,
            PathBuf::from(r"C:\Users\Alice\AppData\Local").join(APP_DIR_NAME)
        );
        assert_eq!(
            std_win.config_dir,
            PathBuf::from(r"C:\Users\Alice\AppData\Roaming").join(APP_DIR_NAME)
        );

        let profile_fallback = AppDirs::resolve(
            Platform::Windows,
            env_from(&[("USERPROFILE", r"C:\Users\Alice")]),
            None,
        );
        assert_eq!(
            profile_fallback.data_dir,
            PathBuf::from(r"C:\Users\Alice")
                .join("AppData")
                .join("Local")
                .join(APP_DIR_NAME)
        );
        assert_eq!(
            profile_fallback.config_dir,
            PathBuf::from(r"C:\Users\Alice")
                .join("AppData")
                .join("Roaming")
                .join(APP_DIR_NAME)
        );
    }

    #[test]
    fn android_resolves_from_single_dir_proc_cmdline_tmpdir_and_rejects_traversal() {
        let single = AppDirs::from_single_dir("/data/user/0/com.pharmacia.pantukan/files");
        assert_eq!(
            single.data_dir,
            PathBuf::from("/data/user/0/com.pharmacia.pantukan/files")
        );
        assert_eq!(single.config_dir, single.data_dir);
        assert_eq!(
            single.default_db_path(),
            PathBuf::from("/data/user/0/com.pharmacia.pantukan/files/pharmacia.db")
        );
        assert_eq!(
            single.default_settings_path(),
            PathBuf::from("/data/user/0/com.pharmacia.pantukan/files/pharmacia.conf")
        );

        let pkg = AppDirs::resolve(
            Platform::Android,
            env_from(&[]),
            Some(b"com.pharmacia.pantukan\0extra"),
        );
        assert_eq!(
            pkg,
            AppDirs::from_single_dir("/data/data/com.pharmacia.pantukan/files")
        );

        let pkg_service = AppDirs::resolve(
            Platform::Android,
            env_from(&[("ANDROID_DATA", "/custom_data")]),
            Some(b"com.pharmacia.pantukan:service\0"),
        );
        assert_eq!(
            pkg_service,
            AppDirs::from_single_dir("/custom_data/data/com.pharmacia.pantukan/files")
        );

        for bad in [
            b"../bad\0".as_slice(),
            b"/usr/bin/app\0".as_slice(),
            b"nodots\0".as_slice(),
            b"".as_slice(),
        ] {
            let tmp_fallback = AppDirs::resolve(
                Platform::Android,
                env_from(&[("TMPDIR", "/data/local/tmp")]),
                Some(bad),
            );
            assert_eq!(
                tmp_fallback,
                AppDirs::from_single_dir(PathBuf::from("/data/local/tmp").join(APP_DIR_NAME))
            );
        }

        let dot_fallback = AppDirs::resolve(Platform::Android, env_from(&[]), Some(b"../bad\0"));
        assert_eq!(dot_fallback, AppDirs::from_single_dir("."));
    }

    #[test]
    fn pharmacia_data_dir_overrides_all_platforms_and_lock_path_appends_suffix() {
        for platform in [Platform::Linux, Platform::Windows, Platform::Android] {
            let dirs = AppDirs::resolve(
                platform,
                env_from(&[
                    ("PHARMACIA_DATA_DIR", "/srv/shop"),
                    ("XDG_DATA_HOME", "/ignored"),
                    ("LOCALAPPDATA", "/ignored"),
                ]),
                Some(b"com.pharmacia.pantukan\0"),
            );
            assert_eq!(dirs, AppDirs::from_single_dir("/srv/shop"));
        }

        assert_eq!(
            lock_path_for_db(Path::new("/var/lib/pharmacia.db")),
            PathBuf::from("/var/lib/pharmacia.db.lock")
        );
        assert_eq!(
            lock_path_for_db(Path::new("pharmacia.db")),
            PathBuf::from("pharmacia.db.lock")
        );
    }

    #[test]
    fn default_logs_dir_and_resolve_logs_dir_cover_platforms_and_precedence() {
        let linux_dirs = AppDirs::resolve(
            Platform::Linux,
            env_from(&[("XDG_DATA_HOME", "/xdg/data"), ("XDG_CONFIG_HOME", "/xdg/cfg")]),
            None,
        );
        assert_eq!(
            linux_dirs.default_logs_dir(),
            PathBuf::from("/xdg/data/pharmacia-pantukan/logs")
        );

        let win_dirs = AppDirs::resolve(
            Platform::Windows,
            env_from(&[("LOCALAPPDATA", r"C:\Users\Alice\AppData\Local")]),
            None,
        );
        assert_eq!(
            win_dirs.default_logs_dir(),
            PathBuf::from(r"C:\Users\Alice\AppData\Local")
                .join(APP_DIR_NAME)
                .join(DEFAULT_LOGS_SUBDIR)
        );

        let android_dirs = AppDirs::resolve(
            Platform::Android,
            env_from(&[]),
            Some(b"com.pharmacia.pantukan\0"),
        );
        assert_eq!(
            android_dirs.default_logs_dir(),
            PathBuf::from("/data/data/com.pharmacia.pantukan/files/logs")
        );

        assert_eq!(
            default_logs_dir_for_db(Path::new("/srv/usb/pharmacia.db")),
            PathBuf::from("/srv/usb/logs")
        );
        assert_eq!(
            default_logs_dir_for_db(Path::new("data/shop.db")),
            PathBuf::from("data/logs")
        );
        assert_eq!(
            default_logs_dir_for_db(Path::new("pharmacia.db")),
            PathBuf::from("logs")
        );

        // Precedence: cli_log_dir > env_log_dir > in_memory > explicit_db > default_dirs
        assert_eq!(
            resolve_logs_dir(
                Some(PathBuf::from("/cli/logs")),
                Some(PathBuf::from("/env/logs")),
                true,
                Some(Path::new("/db/pharmacia.db")),
                &linux_dirs,
            ),
            Some(PathBuf::from("/cli/logs"))
        );
        assert_eq!(
            resolve_logs_dir(
                None,
                Some(PathBuf::from("/env/logs")),
                true,
                Some(Path::new("/db/pharmacia.db")),
                &linux_dirs,
            ),
            Some(PathBuf::from("/env/logs"))
        );
        assert_eq!(
            resolve_logs_dir(
                None,
                None,
                true,
                Some(Path::new("/db/pharmacia.db")),
                &linux_dirs,
            ),
            None
        );
        assert_eq!(
            resolve_logs_dir(
                None,
                None,
                false,
                Some(Path::new("/srv/usb/pharmacia.db")),
                &linux_dirs,
            ),
            Some(PathBuf::from("/srv/usb/logs"))
        );
        assert_eq!(
            resolve_logs_dir(None, None, false, None, &linux_dirs),
            Some(PathBuf::from("/xdg/data/pharmacia-pantukan/logs"))
        );
    }
}
