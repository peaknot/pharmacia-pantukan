use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use slint::ComponentHandle;

use crate::{
    AlreadyRunningWindow, Layout, LayoutChoice as SlintLayoutChoice, MainWindow,
    NotificationTimeout as SlintNotificationTimeout, SettingsActions, SettingsState,
    TextSize as SlintTextSize, Theme, ThemePreference as SlintThemePreference, UpdateState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutChoice {
    #[default]
    Auto,
    Compact,
    Medium,
    Wide,
}

impl LayoutChoice {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Compact => "compact",
            Self::Medium => "medium",
            Self::Wide => "wide",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "compact" => Some(Self::Compact),
            "medium" => Some(Self::Medium),
            "wide" => Some(Self::Wide),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextSize {
    #[default]
    Normal,
    Large,
    Larger,
}

impl TextSize {
    fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Large => "large",
            Self::Larger => "larger",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "large" => Some(Self::Large),
            "larger" => Some(Self::Larger),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationTimeout {
    Sec3,
    #[default]
    Sec5,
    Sec8,
    Off,
}

impl NotificationTimeout {
    pub const fn duration(self) -> Option<Duration> {
        match self {
            Self::Sec3 => Some(Duration::from_secs(3)),
            Self::Sec5 => Some(Duration::from_secs(5)),
            Self::Sec8 => Some(Duration::from_secs(8)),
            Self::Off => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Sec3 => "3s",
            Self::Sec5 => "5s",
            Self::Sec8 => "8s",
            Self::Off => "off",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "3s" => Some(Self::Sec3),
            "5s" => Some(Self::Sec5),
            "8s" => Some(Self::Sec8),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub layout: LayoutChoice,
    pub text_size: TextSize,
    pub notification_timeout: NotificationTimeout,
    pub update_check: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::default(),
            layout: LayoutChoice::default(),
            text_size: TextSize::default(),
            notification_timeout: NotificationTimeout::default(),
            update_check: true,
        }
    }
}

fn parse_on_off(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("could not read settings file {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not write settings file {}: {source}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl Settings {
    /// Parses `key = value` settings text, returning parsed values plus one warning per ignored line.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut settings = Self::default();
        let mut warnings = Vec::new();

        for (idx, line) in text.lines().enumerate() {
            let line_no = idx + 1;
            let active = line.split('#').next().unwrap_or("").trim();
            if active.is_empty() {
                continue;
            }

            let Some((raw_key, raw_val)) = active.split_once('=') else {
                warnings.push(format!("line {line_no}: expected 'key = value'"));
                continue;
            };

            let key = raw_key.trim();
            let val = raw_val.trim();

            match key {
                "theme" => match ThemeChoice::parse(val) {
                    Some(parsed) => settings.theme = parsed,
                    None => {
                        warnings.push(format!(
                            "line {line_no}: invalid theme '{val}', using default"
                        ));
                        settings.theme = ThemeChoice::default();
                    }
                },
                "layout" => match LayoutChoice::parse(val) {
                    Some(parsed) => settings.layout = parsed,
                    None => {
                        warnings.push(format!(
                            "line {line_no}: invalid layout '{val}', using default"
                        ));
                        settings.layout = LayoutChoice::default();
                    }
                },
                "text_size" => match TextSize::parse(val) {
                    Some(parsed) => settings.text_size = parsed,
                    None => {
                        warnings.push(format!(
                            "line {line_no}: invalid text_size '{val}', using default"
                        ));
                        settings.text_size = TextSize::default();
                    }
                },
                "notification_timeout" => match NotificationTimeout::parse(val) {
                    Some(parsed) => settings.notification_timeout = parsed,
                    None => {
                        warnings.push(format!(
                            "line {line_no}: invalid notification_timeout '{val}', using default"
                        ));
                        settings.notification_timeout = NotificationTimeout::default();
                    }
                },
                "update_check" => match parse_on_off(val) {
                    Some(parsed) => settings.update_check = parsed,
                    None => {
                        warnings.push(format!(
                            "line {line_no}: invalid update_check '{val}', using default"
                        ));
                        settings.update_check = true;
                    }
                },
                _ => warnings.push(format!("line {line_no}: unknown setting '{key}'")),
            }
        }

        (settings, warnings)
    }

    pub fn to_file_string(&self) -> String {
        let update_check = if self.update_check { "on" } else { "off" };
        format!(
            "# Pharmacia Pantukan settings\ntheme = {}\nlayout = {}\ntext_size = {}\nnotification_timeout = {}\nupdate_check = {}\n",
            self.theme.as_str(),
            self.layout.as_str(),
            self.text_size.as_str(),
            self.notification_timeout.as_str(),
            update_check,
        )
    }
}

pub fn default_settings_path(db_path: Option<&Path>) -> PathBuf {
    match db_path
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
    {
        Some(dir) => dir.join("pharmacia.conf"),
        None => PathBuf::from("pharmacia.conf"),
    }
}

pub fn load(path: &Path) -> Result<(Settings, Vec<String>), SettingsError> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Settings::parse(&contents)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok((Settings::default(), Vec::new()))
        }
        Err(source) => Err(SettingsError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

pub fn save(path: &Path, settings: &Settings) -> Result<(), SettingsError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|source| SettingsError::Write {
            path: path.to_path_buf(),
            source,
        })?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pharmacia.conf");
    let tmp_name = format!(".{file_name}.tmp.{}", std::process::id());
    let tmp_path = match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => dir.join(tmp_name),
        None => PathBuf::from(tmp_name),
    };

    let write_res = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(settings.to_file_string().as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(source) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(SettingsError::Write {
            path: path.to_path_buf(),
            source,
        });
    }

    if let Err(source) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(SettingsError::Write {
            path: path.to_path_buf(),
            source,
        });
    }

    Ok(())
}

/// Applies loaded settings to the Slint `Theme` and `Layout` globals.
pub fn apply(ui: &MainWindow, settings: &Settings) {
    let pref = match settings.theme {
        ThemeChoice::System => SlintThemePreference::System,
        ThemeChoice::Light => SlintThemePreference::Light,
        ThemeChoice::Dark => SlintThemePreference::Dark,
    };
    ui.global::<Theme>().invoke_set_preference(pref);

    let layout = ui.global::<Layout>();
    layout.set_choice(match settings.layout {
        LayoutChoice::Auto => SlintLayoutChoice::Auto,
        LayoutChoice::Compact => SlintLayoutChoice::Compact,
        LayoutChoice::Medium => SlintLayoutChoice::Medium,
        LayoutChoice::Wide => SlintLayoutChoice::Wide,
    });
    layout.set_text_size(match settings.text_size {
        TextSize::Normal => SlintTextSize::Normal,
        TextSize::Large => SlintTextSize::Large,
        TextSize::Larger => SlintTextSize::Larger,
    });
    ui.global::<SettingsState>()
        .set_notification_timeout(match settings.notification_timeout {
            NotificationTimeout::Sec3 => SlintNotificationTimeout::Sec3,
            NotificationTimeout::Sec5 => SlintNotificationTimeout::Sec5,
            NotificationTimeout::Sec8 => SlintNotificationTimeout::Sec8,
            NotificationTimeout::Off => SlintNotificationTimeout::Off,
        });
    ui.global::<SettingsActions>()
        .invoke_notification_timeout_changed();
    ui.global::<UpdateState>()
        .set_check_enabled(settings.update_check);
}

/// Applies saved theme and text-size preferences to the `AlreadyRunningWindow` dialog.
pub fn apply_to_already_running(dialog: &AlreadyRunningWindow, settings: &Settings) {
    let pref = match settings.theme {
        ThemeChoice::System => SlintThemePreference::System,
        ThemeChoice::Light => SlintThemePreference::Light,
        ThemeChoice::Dark => SlintThemePreference::Dark,
    };
    dialog.global::<Theme>().invoke_set_preference(pref);
    dialog.global::<Layout>().set_text_size(match settings.text_size {
        TextSize::Normal => SlintTextSize::Normal,
        TextSize::Large => SlintTextSize::Large,
        TextSize::Larger => SlintTextSize::Larger,
    });
}

/// Reads the current user settings from the Slint `Theme` and `Layout` globals.
pub fn read(ui: &MainWindow) -> Settings {
    let theme = match ui.global::<Theme>().get_preference() {
        SlintThemePreference::System => ThemeChoice::System,
        SlintThemePreference::Light => ThemeChoice::Light,
        SlintThemePreference::Dark => ThemeChoice::Dark,
    };
    let layout_global = ui.global::<Layout>();
    let layout = match layout_global.get_choice() {
        SlintLayoutChoice::Auto => LayoutChoice::Auto,
        SlintLayoutChoice::Compact => LayoutChoice::Compact,
        SlintLayoutChoice::Medium => LayoutChoice::Medium,
        SlintLayoutChoice::Wide => LayoutChoice::Wide,
    };
    let text_size = match layout_global.get_text_size() {
        SlintTextSize::Normal => TextSize::Normal,
        SlintTextSize::Large => TextSize::Large,
        SlintTextSize::Larger => TextSize::Larger,
    };
    let notification_timeout = match ui.global::<SettingsState>().get_notification_timeout() {
        SlintNotificationTimeout::Sec3 => NotificationTimeout::Sec3,
        SlintNotificationTimeout::Sec5 => NotificationTimeout::Sec5,
        SlintNotificationTimeout::Sec8 => NotificationTimeout::Sec8,
        SlintNotificationTimeout::Off => NotificationTimeout::Off,
    };
    Settings {
        theme,
        layout,
        text_size,
        notification_timeout,
        update_check: ui.global::<UpdateState>().get_check_enabled(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "pharmacia-settings-test-{}-{}-{n}",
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
    fn parse_empty_returns_defaults_without_warnings() {
        let (parsed, warnings) = Settings::parse("");
        assert_eq!(parsed, Settings::default());
        assert_eq!(parsed.notification_timeout, NotificationTimeout::Sec5);
        assert!(parsed.update_check);
        assert!(warnings.is_empty());
    }

    #[test]
    fn parse_and_serialize_round_trip_every_combination() {
        let themes = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark];
        let layouts = [
            LayoutChoice::Auto,
            LayoutChoice::Compact,
            LayoutChoice::Medium,
            LayoutChoice::Wide,
        ];
        let sizes = [TextSize::Normal, TextSize::Large, TextSize::Larger];
        let timeouts = [
            NotificationTimeout::Sec3,
            NotificationTimeout::Sec5,
            NotificationTimeout::Sec8,
            NotificationTimeout::Off,
        ];

        for theme in themes {
            for layout in layouts {
                for text_size in sizes {
                    for notification_timeout in timeouts {
                        for update_check in [true, false] {
                            let s = Settings {
                                theme,
                                layout,
                                text_size,
                                notification_timeout,
                                update_check,
                            };
                            let encoded = s.to_file_string();
                            let (decoded, warnings) = Settings::parse(&encoded);
                            assert_eq!(decoded, s);
                            assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn parse_notification_timeout_values() {
        let (sec3, warnings) = Settings::parse("notification_timeout = 3s\n");
        assert_eq!(sec3.notification_timeout, NotificationTimeout::Sec3);
        assert!(warnings.is_empty());

        let (sec5, warnings) = Settings::parse("notification_timeout = 5S\n");
        assert_eq!(sec5.notification_timeout, NotificationTimeout::Sec5);
        assert!(warnings.is_empty());

        let (sec8, warnings) = Settings::parse("notification_timeout = 8s\n");
        assert_eq!(sec8.notification_timeout, NotificationTimeout::Sec8);
        assert!(warnings.is_empty());

        let (off, warnings) = Settings::parse("notification_timeout = OFF\n");
        assert_eq!(off.notification_timeout, NotificationTimeout::Off);
        assert!(warnings.is_empty());

        let (invalid, warnings) =
            Settings::parse("notification_timeout = 3s\nnotification_timeout = 10s\n");
        assert_eq!(invalid.notification_timeout, NotificationTimeout::Sec5);
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("invalid notification_timeout '10s'"),
            "unexpected warning: {}",
            warnings[0]
        );
    }

    #[test]
    fn parse_update_check_values() {
        let (off, warnings) = Settings::parse("update_check = off\n");
        assert!(!off.update_check);
        assert!(warnings.is_empty());

        let (on, warnings) = Settings::parse("update_check = ON\n");
        assert!(on.update_check);
        assert!(warnings.is_empty());

        let (invalid, warnings) =
            Settings::parse("update_check = off\nupdate_check = maybe\n");
        assert!(invalid.update_check);
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("invalid update_check 'maybe'"),
            "unexpected warning: {}",
            warnings[0]
        );
    }

    #[test]
    fn old_config_without_update_check_loads_with_default() {
        let old_conf =
            "# Pharmacia Pantukan settings\ntheme = light\nlayout = auto\ntext_size = normal\n";
        let (parsed, warnings) = Settings::parse(old_conf);
        assert_eq!(
            parsed,
            Settings {
                theme: ThemeChoice::Light,
                layout: LayoutChoice::Auto,
                text_size: TextSize::Normal,
                notification_timeout: NotificationTimeout::Sec5,
                update_check: true,
            }
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn parse_ignores_comments_and_whitespace_and_is_case_insensitive() {
        let input = "\n# header comment\n  theme = DARK  # inline comment\n\nlayout=Compact\ntext_size = LaRgEr\n";
        let (parsed, warnings) = Settings::parse(input);
        assert_eq!(
            parsed,
            Settings {
                theme: ThemeChoice::Dark,
                layout: LayoutChoice::Compact,
                text_size: TextSize::Larger,
                notification_timeout: NotificationTimeout::Sec5,
                update_check: true,
            }
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn parse_reports_warnings_for_malformed_unknown_and_invalid_lines() {
        let input = "\
theme = light
not_a_pair
unknown_key = foo
layout = ultrawide
text_size = huge
";
        let (parsed, warnings) = Settings::parse(input);
        assert_eq!(
            parsed,
            Settings {
                theme: ThemeChoice::Light,
                layout: LayoutChoice::Auto,
                text_size: TextSize::Normal,
                notification_timeout: NotificationTimeout::Sec5,
                update_check: true,
            }
        );
        assert_eq!(warnings.len(), 4);
        assert!(warnings[0].contains("line 2"));
        assert!(warnings[1].contains("line 3"));
        assert!(warnings[2].contains("line 4"));
        assert!(warnings[3].contains("line 5"));
    }

    #[test]
    fn load_missing_file_returns_defaults() {
        let dir = TempDirGuard::new("missing");
        let path = dir.path().join("does-not-exist.conf");
        let (loaded, warnings) = load(&path).expect("missing file should return defaults");
        assert_eq!(loaded, Settings::default());
        assert!(warnings.is_empty());
    }

    #[test]
    fn save_then_load_persists_and_leaves_no_temp_files() {
        let dir = TempDirGuard::new("roundtrip");
        let path = dir.path().join("nested").join("pharmacia.conf");
        let expected = Settings {
            theme: ThemeChoice::Dark,
            layout: LayoutChoice::Medium,
            text_size: TextSize::Large,
            notification_timeout: NotificationTimeout::Sec8,
            update_check: false,
        };

        save(&path, &expected).expect("save settings");
        let (loaded, warnings) = load(&path).expect("load saved settings");
        assert_eq!(loaded, expected);
        assert!(warnings.is_empty());

        let entries: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["pharmacia.conf".to_owned()]);
    }

    #[test]
    fn default_settings_path_resolves_db_directory_and_in_memory() {
        assert_eq!(
            default_settings_path(Some(Path::new("/var/data/store.db"))),
            PathBuf::from("/var/data/pharmacia.conf")
        );
        assert_eq!(
            default_settings_path(Some(Path::new("pharmacia.db"))),
            PathBuf::from("pharmacia.conf")
        );
        assert_eq!(default_settings_path(None), PathBuf::from("pharmacia.conf"));
    }
}
