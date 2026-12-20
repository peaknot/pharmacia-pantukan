const WORKSPACE_CARGO_TOML: &str = include_str!("../../../Cargo.toml");
const UI_CARGO_TOML: &str = include_str!("../Cargo.toml");

fn parse_strict_u8_semver(version: &str) -> Option<(u8, u8, u8)> {
    let mut parts = version.split('.');
    let parse_part = |part: &str| -> Option<u8> {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse::<u8>().ok()
    };
    let major = parse_part(parts.next()?)?;
    let minor = parse_part(parts.next()?)?;
    let patch = parse_part(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

const fn cargo_apk2_version_code(major: u8, minor: u8, patch: u8) -> u32 {
    (1_u32 << 24) | ((major as u32) << 16) | ((minor as u32) << 8) | (patch as u32)
}

fn strip_comment(line: &str) -> &str {
    line.split('#').next().unwrap_or("").trim()
}

fn workspace_package_version(toml: &str) -> Option<&str> {
    let mut in_workspace_package = false;
    for raw_line in toml.lines() {
        let line = strip_comment(raw_line);
        if line.starts_with('[') {
            in_workspace_package = line == "[workspace.package]";
            continue;
        }
        if in_workspace_package
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "version"
        {
            return value.trim().strip_prefix('"')?.strip_suffix('"');
        }
    }
    None
}

fn has_android_internet_permission(toml: &str) -> bool {
    let mut in_uses_permission = false;
    for raw_line in toml.lines() {
        let line = strip_comment(raw_line);
        if line.starts_with('[') {
            in_uses_permission = line == "[[package.metadata.android.uses_permission]]";
            continue;
        }
        if in_uses_permission
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "name"
            && value.trim() == "\"android.permission.INTERNET\""
        {
            return true;
        }
    }
    false
}

#[test]
fn android_version_code_matches_package_version_and_forbids_toml_override() {
    let pkg_version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        workspace_package_version(WORKSPACE_CARGO_TOML),
        Some(pkg_version),
        "pharmacia-ui version must match [workspace.package] version"
    );

    let (major, minor, patch) = parse_strict_u8_semver(pkg_version).unwrap_or_else(|| {
        panic!(
            "version '{pkg_version}' must be strict major.minor.patch with each field in 0..=255 for cargo-apk2"
        )
    });

    let code = cargo_apk2_version_code(major, minor, patch);
    assert!(code > (1_u32 << 24) || (major == 0 && minor == 0 && patch == 0));
    assert_eq!(cargo_apk2_version_code(0, 1, 0), 16_777_472);
    assert!(cargo_apk2_version_code(0, 2, 0) > cargo_apk2_version_code(0, 1, 9));
    assert!(cargo_apk2_version_code(0, 2, 1) > cargo_apk2_version_code(0, 2, 0));
    assert!(cargo_apk2_version_code(1, 0, 0) > cargo_apk2_version_code(0, 99, 99));

    for raw_line in UI_CARGO_TOML.lines() {
        let line = strip_comment(raw_line);
        if let Some((key, _)) = line.split_once('=') {
            let key = key.trim();
            assert!(
                key != "version_code" && key != "version_name",
                "crates/ui/Cargo.toml must not set {key}; cargo-apk2 1.6.0 panics if set in TOML"
            );
        }
    }
}

#[test]
fn android_manifest_requests_internet_permission() {
    assert!(
        UI_CARGO_TOML
            .lines()
            .map(strip_comment)
            .any(|line| line == "package = \"com.pharmacia.pantukan\""),
        "Android package name must remain com.pharmacia.pantukan"
    );
    assert!(
        has_android_internet_permission(UI_CARGO_TOML),
        "crates/ui/Cargo.toml must declare [[package.metadata.android.uses_permission]] with android.permission.INTERNET"
    );
}
