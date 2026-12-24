#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "$0")" && pwd)"
prefix="${HOME}/.local"
uninstall=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prefix)
      prefix="${2:?--prefix requires a directory path}"
      shift 2
      ;;
    --uninstall)
      uninstall=1
      shift
      ;;
    -h|--help)
      echo "Usage: $0 [--prefix DIR] [--uninstall]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

bin_dir="$prefix/bin"
apps_dir="$prefix/share/applications"
icons_dir="$prefix/share/icons/hicolor/scalable/apps"

if [[ "$uninstall" == "1" ]]; then
  rm -f "$bin_dir/8mblocal" "$apps_dir/8mblocal.desktop" "$icons_dir/8mblocal.svg"
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$apps_dir" >/dev/null 2>&1 || true
  fi
  echo "Uninstalled 8mb.local from $prefix"
  exit 0
fi

if [[ ! -f "$script_dir/8mblocal" ]]; then
  echo "Missing 8mblocal binary next to install.sh" >&2
  exit 1
fi

install -Dm755 "$script_dir/8mblocal" "$bin_dir/8mblocal"
install -Dm644 "$script_dir/8mblocal.svg" "$icons_dir/8mblocal.svg"
mkdir -p "$apps_dir"
sed "s|^Exec=8mblocal|Exec=${bin_dir}/8mblocal|" "$script_dir/8mblocal.desktop" > "$apps_dir/8mblocal.desktop"
chmod 644 "$apps_dir/8mblocal.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$apps_dir" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$prefix/share/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "Installed 8mb.local to $bin_dir/8mblocal"
if [[ ":$PATH:" != *":$bin_dir:"* ]]; then
  echo "Note: add $bin_dir to PATH to run '8mblocal' from any shell."
fi
