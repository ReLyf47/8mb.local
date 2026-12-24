#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
binary_path="$repo_root/target/release/8mblocal"
output_dir="$repo_root/dist"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)
      binary_path="${2:?--binary requires a file path}"
      shift 2
      ;;
    --output-dir)
      output_dir="${2:?--output-dir requires a directory path}"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

full_version="$(tr -d '\r\n ' < "$repo_root/VERSION")"
display_version="$(printf '%s' "$full_version" | cut -d. -f1-3)"

raw_arch="$(uname -m)"
case "$raw_arch" in
  x86_64|amd64) arch="x86_64" ;;
  aarch64|arm64) arch="arm64" ;;
  *) arch="$raw_arch" ;;
esac

if [[ ! -x "$binary_path" ]]; then
  echo "Release binary not found or not executable: $binary_path" >&2
  echo "Build it first with: cargo build --release --locked --bin 8mblocal" >&2
  exit 1
fi

package_name="8mblocal-v${display_version}-linux-${arch}"
stage_root="$(mktemp -d "${TMPDIR:-/tmp}/8mblocal-pkg.XXXXXX")"
trap 'rm -rf "$stage_root"' EXIT

pkg_dir="$stage_root/$package_name"
mkdir -p "$pkg_dir" "$output_dir"

install -m755 "$binary_path" "$pkg_dir/8mblocal"
install -m755 "$repo_root/packaging/linux/install.sh" "$pkg_dir/install.sh"
install -m644 "$repo_root/packaging/linux/8mblocal.desktop" "$pkg_dir/8mblocal.desktop"
install -m644 "$repo_root/assets/icon.svg" "$pkg_dir/8mblocal.svg"
install -m644 "$repo_root/LICENSE" "$pkg_dir/LICENSE"
install -m644 "$repo_root/README.md" "$pkg_dir/README.md"

archive_name="${package_name}.tar.gz"
archive_path="$output_dir/$archive_name"
tar -C "$stage_root" -czf "$archive_path" "$package_name"

(
  cd "$output_dir"
  sha256sum "$archive_name" > "${archive_name}.sha256"
)

echo "Packaged: $archive_path"
echo "Checksum: $(cat "$archive_path.sha256")"
