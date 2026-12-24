use std::fmt;
use std::thread::JoinHandle;
use std::time::Duration;

use thiserror::Error;

use crate::MainWindow;
use crate::paths::Platform;

pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/peaknot/pharmacia-pantukan/releases/latest/download/latest.conf";
pub const ALLOWED_DOWNLOAD_PREFIX: &str =
    "https://github.com/peaknot/pharmacia-pantukan/releases/download/";
pub const MAX_MANIFEST_NOTES: usize = 5;
pub const UPDATE_URL_ENV: &str = "PHARMACIA_UPDATE_URL";
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_MANIFEST_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.split('.');
        let parse_part = |part: &str| -> Option<u32> {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse::<u32>().ok()
        };
        let major = parse_part(parts.next()?)?;
        let minor = parse_part(parts.next()?)?;
        let patch = parse_part(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION must be major.minor.patch")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: Version,
    pub notes: Vec<String>,
    pub download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ManifestError {
    #[error("manifest missing 'version' key")]
    MissingVersion,
    #[error("invalid manifest version '{0}'")]
    InvalidVersion(String),
    #[error("manifest missing '{0}' key")]
    MissingUrl(&'static str),
    #[error("disallowed download URL '{0}'")]
    DisallowedUrl(String),
}

pub fn is_allowed_download_url(url: &str, allowed_prefix: &str) -> bool {
    !allowed_prefix.is_empty()
        && allowed_prefix.starts_with("https://")
        && url.starts_with(allowed_prefix)
        && url.len() > allowed_prefix.len()
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn platform_url_key(platform: Platform) -> &'static str {
    match platform {
        Platform::Linux => "linux_url",
        Platform::Windows => "windows_url",
        Platform::Android => "android_url",
    }
}

pub fn parse_manifest(
    text: &str,
    platform: Platform,
    allowed_prefix: &str,
) -> Result<ReleaseInfo, ManifestError> {
    let url_key = platform_url_key(platform);
    let mut raw_version: Option<&str> = None;
    let mut raw_url: Option<&str> = None;
    let mut notes: Vec<String> = Vec::new();

    for line in text.lines() {
        let active = line.split('#').next().unwrap_or("").trim();
        if active.is_empty() {
            continue;
        }
        let Some((raw_key, raw_val)) = active.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        let val = raw_val.trim();

        match key {
            "version" => raw_version = Some(val),
            "note" => {
                if !val.is_empty() && notes.len() < MAX_MANIFEST_NOTES {
                    notes.push(val.to_owned());
                }
            }
            k if k == url_key => raw_url = Some(val),
            _ => {}
        }
    }

    let version_str = raw_version.ok_or(ManifestError::MissingVersion)?;
    let version = Version::parse(version_str)
        .ok_or_else(|| ManifestError::InvalidVersion(version_str.to_owned()))?;

    let url_str = raw_url.ok_or(ManifestError::MissingUrl(url_key))?;
    if !is_allowed_download_url(url_str, allowed_prefix) {
        return Err(ManifestError::DisallowedUrl(url_str.to_owned()));
    }

    Ok(ReleaseInfo {
        version,
        notes,
        download_url: url_str.to_owned(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    UpToDate(Version),
    Available(ReleaseInfo),
    CheckFailed(String),
}

pub fn evaluate(
    current: Version,
    fetched: Result<String, String>,
    platform: Platform,
    allowed_prefix: &str,
) -> UpdateStatus {
    let body = match fetched {
        Ok(body) => body,
        Err(err) => return UpdateStatus::CheckFailed(err),
    };

    let info = match parse_manifest(&body, platform, allowed_prefix) {
        Ok(info) => info,
        Err(err) => return UpdateStatus::CheckFailed(err.to_string()),
    };

    if info.version <= current {
        UpdateStatus::UpToDate(current)
    } else {
        UpdateStatus::Available(info)
    }
}

fn resolve_manifest_url(env_override: Option<&str>) -> String {
    match env_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => custom.to_owned(),
        None => DEFAULT_MANIFEST_URL.to_owned(),
    }
}

pub fn manifest_url() -> String {
    let env_val = std::env::var(UPDATE_URL_ENV).ok();
    resolve_manifest_url(env_val.as_deref())
}

pub fn fetch_manifest(url: &str) -> Result<String, String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(FETCH_TIMEOUT))
        .https_only(true)
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut response = agent.get(url).call().map_err(|err| err.to_string())?;
    response
        .body_mut()
        .with_config()
        .limit(MAX_MANIFEST_BYTES)
        .read_to_string()
        .map_err(|err| err.to_string())
}

pub fn open_in_browser(url: &str) -> Result<(), String> {
    webbrowser::open(url).map_err(|err| err.to_string())
}

pub fn spawn_check(
    ui: slint::Weak<MainWindow>,
    url: String,
    fetch: fn(&str) -> Result<String, String>,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            tracing::info!(
                target: "pharmacia_ui::update",
                url = url.as_str(),
                "update check started",
            );
            let fetched = fetch(&url);
            let status = evaluate(
                Version::current(),
                fetched,
                Platform::current(),
                ALLOWED_DOWNLOAD_PREFIX,
            );
            match &status {
                UpdateStatus::UpToDate(version) => {
                    let latest = format!("v{version}");
                    tracing::info!(
                        target: "pharmacia_ui::update",
                        result = "up_to_date",
                        latest = latest.as_str(),
                        "update check finished",
                    );
                }
                UpdateStatus::Available(info) => {
                    let latest = format!("v{}", info.version);
                    tracing::info!(
                        target: "pharmacia_ui::update",
                        result = "available",
                        latest = latest.as_str(),
                        "update check finished",
                    );
                }
                UpdateStatus::CheckFailed(err) => {
                    tracing::warn!(
                        target: "pharmacia_ui::update",
                        error = err.as_str(),
                        "update check failed",
                    );
                }
            }
            let _ = ui.upgrade_in_event_loop(move |ui| {
                crate::app::apply_update_status(&ui, &status);
            });
        })
        .expect("spawn update-check thread")
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "https://github.com/o/r/releases/download/";

    const EXAMPLE_MANIFEST: &str = "\
# Pharmacia Pantukan latest release
version = 0.2.0
note = Faster product search
note = Fixed refund rounding on mixed batches
linux_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan-linux
windows_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan-windows.exe
android_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan.apk
";

    #[test]
    fn version_parse_and_order() {
        let v = Version::parse("0.2.0");
        assert_eq!(v, Some(Version::new(0, 2, 0)));
        assert_eq!(v.unwrap().to_string(), "0.2.0");
        assert!(Version::parse("0.10.0") > Version::parse("0.9.9"));
        assert!(Version::parse("1.0.0") > Version::parse("0.99.99"));
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));

        for bad in [
            "0.2",
            "v0.2.0",
            "0.2.0-beta",
            "",
            "1.2.3.4",
            "0.+2.0",
            "0.2.0 ",
        ] {
            assert_eq!(Version::parse(bad), None, "expected None for '{bad}'");
        }
    }

    #[test]
    fn parse_manifest_picks_platform_url_and_notes() {
        let android = parse_manifest(EXAMPLE_MANIFEST, Platform::Android, P).unwrap();
        assert_eq!(
            android,
            ReleaseInfo {
                version: Version::new(0, 2, 0),
                notes: vec![
                    "Faster product search".into(),
                    "Fixed refund rounding on mixed batches".into(),
                ],
                download_url:
                    "https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan.apk".into(),
            }
        );

        let windows = parse_manifest(EXAMPLE_MANIFEST, Platform::Windows, P).unwrap();
        assert_eq!(
            windows.download_url,
            "https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan-windows.exe"
        );

        let linux = parse_manifest(EXAMPLE_MANIFEST, Platform::Linux, P).unwrap();
        assert_eq!(
            linux.download_url,
            "https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan-linux"
        );

        let many_notes = "\
version = 0.2.0
note =
note = 1
note = 2
note = 3
note = 4
note = 5
note = 6
note = 7
android_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan.apk
";
        let parsed = parse_manifest(many_notes, Platform::Android, P).unwrap();
        assert_eq!(parsed.notes, vec!["1", "2", "3", "4", "5"]);
    }

    #[test]
    fn parse_manifest_ignores_unknown_keys_and_comments() {
        let text = "\
# leading comment
garbage
min_version = 0.1.0
sha256 = abc
version = 0.2.0 # trailing comment
note = Faster product search
note = Fixed refund rounding on mixed batches
linux_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan-linux
windows_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan-windows.exe
android_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan.apk
";
        let expected = parse_manifest(EXAMPLE_MANIFEST, Platform::Android, P).unwrap();
        let actual = parse_manifest(text, Platform::Android, P).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn parse_manifest_rejects_disallowed_or_missing_platform_url() {
        let http_url = "\
version = 0.2.0
android_url = http://github.com/o/r/releases/download/v0.2.0/x.apk
";
        assert!(matches!(
            parse_manifest(http_url, Platform::Android, P),
            Err(ManifestError::DisallowedUrl(_))
        ));

        let evil_host = "\
version = 0.2.0
android_url = https://evil.example/x.apk
";
        assert!(matches!(
            parse_manifest(evil_host, Platform::Android, P),
            Err(ManifestError::DisallowedUrl(_))
        ));

        let bare_prefix = "\
version = 0.2.0
android_url = https://github.com/o/r/releases/download/
";
        assert!(matches!(
            parse_manifest(bare_prefix, Platform::Android, P),
            Err(ManifestError::DisallowedUrl(_))
        ));

        let missing_android = "\
version = 0.2.0
linux_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan-linux
";
        assert_eq!(
            parse_manifest(missing_android, Platform::Android, P),
            Err(ManifestError::MissingUrl("android_url"))
        );

        let missing_version = "\
android_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan.apk
";
        assert_eq!(
            parse_manifest(missing_version, Platform::Android, P),
            Err(ManifestError::MissingVersion)
        );

        let invalid_version = "\
version = latest
android_url = https://github.com/o/r/releases/download/v0.2.0/pharmacia-pantukan.apk
";
        assert_eq!(
            parse_manifest(invalid_version, Platform::Android, P),
            Err(ManifestError::InvalidVersion("latest".into()))
        );
    }

    #[test]
    fn evaluate_ignores_same_older_and_malformed_versions() {
        let current = Version::new(0, 2, 0);
        let url = "https://github.com/o/r/releases/download/v0.3.0/pharmacia-pantukan.apk";

        let same = format!("version = 0.2.0\nandroid_url = {url}\n");
        assert_eq!(
            evaluate(current, Ok(same), Platform::Android, P),
            UpdateStatus::UpToDate(current)
        );

        let older = format!("version = 0.1.9\nandroid_url = {url}\n");
        assert_eq!(
            evaluate(current, Ok(older), Platform::Android, P),
            UpdateStatus::UpToDate(current)
        );

        let newer = format!("version = 0.3.0\nandroid_url = {url}\n");
        assert_eq!(
            evaluate(current, Ok(newer), Platform::Android, P),
            UpdateStatus::Available(ReleaseInfo {
                version: Version::new(0, 3, 0),
                notes: vec![],
                download_url: url.into(),
            })
        );

        let malformed = format!("version = 0.3\nandroid_url = {url}\n");
        assert!(matches!(
            evaluate(current, Ok(malformed), Platform::Android, P),
            UpdateStatus::CheckFailed(_)
        ));
    }

    #[test]
    fn evaluate_reports_failure_for_fetch_error_and_html_body() {
        let current = Version::new(0, 2, 0);
        assert_eq!(
            evaluate(current, Err("timed out".into()), Platform::Android, P),
            UpdateStatus::CheckFailed("timed out".into())
        );

        let html = "<html><body>Login</body></html>".to_owned();
        assert!(matches!(
            evaluate(current, Ok(html), Platform::Android, P),
            UpdateStatus::CheckFailed(_)
        ));
    }

    #[test]
    fn resolve_manifest_url_prefers_non_empty_override() {
        assert_eq!(resolve_manifest_url(None), DEFAULT_MANIFEST_URL);
        assert_eq!(resolve_manifest_url(Some("")), DEFAULT_MANIFEST_URL);
        assert_eq!(resolve_manifest_url(Some("   ")), DEFAULT_MANIFEST_URL);
        assert_eq!(
            resolve_manifest_url(Some(" https://example.com/latest.conf ")),
            "https://example.com/latest.conf"
        );
    }

    #[test]
    fn fetch_manifest_rejects_plain_http_without_network() {
        assert!(fetch_manifest("http://127.0.0.1:9/latest.conf").is_err());
    }
}
