#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "usage: $0 <path-to-apk>" >&2
  exit 2
fi

apk="$1"
if [[ ! -f "$apk" ]]; then
  echo "APK NOT FOUND: $apk" >&2
  exit 1
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cert_file="$repo_root/release/android-signing-cert.sha256"
workspace_toml="$repo_root/Cargo.toml"

if [[ ! -f "$cert_file" ]]; then
  echo "MISSING FINGERPRINT FILE: $cert_file" >&2
  exit 1
fi

find_build_tool() {
  local tool="$1"
  if command -v "$tool" >/dev/null 2>&1; then
    command -v "$tool"
    return 0
  fi
  local sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
  if [[ -d "$sdk/build-tools" ]]; then
    local best=""
    while IFS= read -r dir; do
      if [[ -x "$dir/$tool" ]]; then
        best="$dir/$tool"
      fi
    done < <(printf '%s\n' "$sdk"/build-tools/* | sort -V)
    if [[ -n "$best" ]]; then
      printf '%s\n' "$best"
      return 0
    fi
  fi
  echo "REQUIRED ANDROID BUILD TOOL NOT FOUND: $tool" >&2
  exit 1
}

apksigner_bin="$(find_build_tool apksigner)"
aapt_bin="$(find_build_tool aapt)"

expected_fp="$(tr -d ':\r\n ' < "$cert_file" | tr 'A-F' 'a-f')"
if [[ ! "$expected_fp" =~ ^[0-9a-f]{64}$ ]]; then
  echo "INVALID EXPECTED FINGERPRINT IN $cert_file" >&2
  exit 1
fi

cert_out="$("$apksigner_bin" verify --print-certs "$apk")"

# Handle both older ("Signer #1 certificate SHA-256 digest:") and build-tools 37+
# ("V3.0 Signer: certificate SHA-256 digest:") apksigner output formats.
mapfile -t signer_fps < <(awk '/certificate SHA-256 digest:/ {print tolower($NF)}' <<<"$cert_out")
if [[ "${#signer_fps[@]}" -gt 1 ]]; then
  echo "MORE THAN ONE SIGNER" >&2
  exit 1
fi

actual_fp="${signer_fps[0]:-}"
if [[ "$actual_fp" != "$expected_fp" ]]; then
  echo "WRONG SIGNING KEY: expected $expected_fp, got ${actual_fp:-<none>}" >&2
  exit 1
fi

pkg_version="$(awk '
  /^\[workspace\.package\]/ { in_sec = 1; next }
  /^\[/ { in_sec = 0 }
  in_sec && /^[[:space:]]*version[[:space:]]*=/ {
    sub(/^[^"]*"/, "")
    sub(/".*$/, "")
    print
    exit
  }
' "$workspace_toml")"

if [[ ! "$pkg_version" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
  echo "INVALID WORKSPACE VERSION: ${pkg_version:-<empty>}" >&2
  exit 1
fi

major="${BASH_REMATCH[1]}"
minor="${BASH_REMATCH[2]}"
patch="${BASH_REMATCH[3]}"
if (( major > 255 || minor > 255 || patch > 255 )); then
  echo "VERSION COMPONENT EXCEEDS 255: $pkg_version" >&2
  exit 1
fi

expected_version_code=$(( (1 << 24) | (major << 16) | (minor << 8) | patch ))

badging="$("$aapt_bin" dump badging "$apk")"
package_line="$(grep '^package: ' <<<"$badging" || true)"

actual_pkg="$(sed -n "s/^package: name='\([^']*\)'.*/\1/p" <<<"$package_line")"
actual_version_code="$(sed -n "s/.* versionCode='\([^']*\)'.*/\1/p" <<<"$package_line")"
actual_version_name="$(sed -n "s/.* versionName='\([^']*\)'.*/\1/p" <<<"$package_line")"

if [[ "$actual_pkg" != "com.pharmacia.pantukan" ]]; then
  echo "WRONG PACKAGE NAME: expected com.pharmacia.pantukan, got ${actual_pkg:-<none>}" >&2
  exit 1
fi

if [[ "$actual_version_code" != "$expected_version_code" ]]; then
  echo "WRONG VERSION CODE: expected $expected_version_code (for v$pkg_version), got ${actual_version_code:-<none>}" >&2
  exit 1
fi

if [[ "$actual_version_name" != "$pkg_version" ]]; then
  echo "WRONG VERSION NAME: expected $pkg_version, got ${actual_version_name:-<none>}" >&2
  exit 1
fi

if ! grep -q "^uses-permission: name='android.permission.INTERNET'" <<<"$badging"; then
  echo "MISSING PERMISSION: android.permission.INTERNET" >&2
  exit 1
fi

echo "OK: $apk signed by release key, versionCode $actual_version_code"
