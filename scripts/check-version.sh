#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
version_file="$repo_root/VERSION"
if [[ ! -f "$version_file" ]]; then
  echo "VERSION is missing: $version_file" >&2
  exit 1
fi

full_version="$(tr -d '\r\n ' < "$version_file")"
if ! [[ "$full_version" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
  echo "VERSION is not a full four-part numeric version: '$full_version'" >&2
  exit 1
fi

p1="${BASH_REMATCH[1]}"
p2="${BASH_REMATCH[2]}"
p3="${BASH_REMATCH[3]}"
p4="${BASH_REMATCH[4]}"
for comp in "$p1" "$p2" "$p3" "$p4"; do
  if (( comp > 65535 )); then
    echo "VERSION component '$comp' is outside 0..65535" >&2
    exit 1
  fi
done

display_version="${p1}.${p2}.${p3}"
failures=()

cargo_toml="$repo_root/Cargo.toml"
if [[ ! -f "$cargo_toml" ]]; then
  failures+=("Root Cargo.toml is missing")
elif ! grep -Eq "^version[[:space:]]*=[[:space:]]*\"${display_version}\"[[:space:]]*$" "$cargo_toml"; then
  failures+=("Root Cargo.toml workspace version does not match $display_version")
fi

for member in "crates/core/Cargo.toml" "crates/app/Cargo.toml"; do
  mp="$repo_root/$member"
  if [[ ! -f "$mp" ]]; then
    failures+=("Missing $member")
  elif ! grep -Eq '^version\.workspace[[:space:]]*=[[:space:]]*true[[:space:]]*$' "$mp"; then
    failures+=("$member must inherit version.workspace = true")
  fi
done

android_gradle="$repo_root/android/app/build.gradle.kts"
if [[ -f "$android_gradle" ]]; then
  expected_code=$(( p1 * 1000000 + p2 * 10000 + p3 * 100 + p4 ))
  if ! grep -Eq "^[[:space:]]*versionCode[[:space:]]*=[[:space:]]*${expected_code}[[:space:]]*$" "$android_gradle"; then
    failures+=("Android versionCode does not match VERSION: expected $expected_code")
  fi
  if ! grep -Eq "^[[:space:]]*versionName[[:space:]]*=[[:space:]]*\"${display_version}\"[[:space:]]*$" "$android_gradle"; then
    failures+=("Android versionName does not match VERSION: expected $display_version")
  fi
fi

android_engine="$repo_root/android/app/src/main/java/com/jms1717/eightmblocal/compression/CompressionEngine.kt"
if [[ -f "$android_engine" ]]; then
  if ! grep -Fq ".put(\"version\", \"${display_version}\")" "$android_engine"; then
    failures+=("Android CompressionEngine.kt diagnostic version does not match $display_version")
  fi
fi

if [[ -d "$repo_root/.github/workflows" ]]; then
  while IFS= read -r -d '' wf; do
    if grep -Eq '^[[:space:]]*APP_VERSION[[:space:]]*=[[:space:]]*[0-9]+(\.[0-9]+){0,3}[[:space:]]*$' "$wf"; then
      failures+=("Workflow contains hardcoded APP_VERSION: $wf")
    fi
    if grep -Eq 'BUILD_VERSION[[:space:]]*:[[:space:]]*[0-9]+' "$wf"; then
      failures+=("Workflow contains hardcoded BUILD_VERSION: $wf")
    fi
  done < <(find "$repo_root/.github/workflows" -type f \( -name '*.yml' -o -name '*.yaml' \) -print0)
fi

if (( ${#failures[@]} > 0 )); then
  echo "VERSION_CHECK_FAILED" >&2
  for f in "${failures[@]}"; do
    echo " - $f" >&2
  done
  exit 1
fi

echo "VERSION_CHECK_PASSED=$full_version"
echo "VERSION_DISPLAY=$display_version"
