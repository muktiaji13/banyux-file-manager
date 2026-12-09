#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Cleanly removes BANYUX File Manager (banyux-files) from ~/.local (default) or --prefix.

set -euo pipefail

PREFIX="${HOME}/.local"
PURGE_USER_DATA=0
SKIP_CACHE=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prefix)
      PREFIX="$2"
      shift 2
      ;;
    --purge-user-data)
      PURGE_USER_DATA=1
      shift
      ;;
    --skip-cache-refresh)
      SKIP_CACHE=1
      shift
      ;;
    -h|--help)
      echo "Usage: $0 [--prefix DIR] [--purge-user-data] [--skip-cache-refresh]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

rm -f "${PREFIX}/bin/banyux-files"
rm -f "${PREFIX}/share/applications/org.banyux.FileManager.desktop"
rm -f "${PREFIX}/share/icons/hicolor/scalable/apps/org.banyux.FileManager.svg"

for sz in 16 24 32 48 64 128 256 512; do
  rm -f "${PREFIX}/share/icons/hicolor/${sz}x${sz}/apps/org.banyux.FileManager.png"
done

if [[ "${PURGE_USER_DATA}" -eq 1 ]]; then
  CFG_BASE="${XDG_CONFIG_HOME:-${HOME}/.config}/banyux-files"
  DATA_BASE="${XDG_DATA_HOME:-${HOME}/.local/share}/banyux-files"
  CACHE_BASE="${XDG_CACHE_HOME:-${HOME}/.cache}/banyux-files"
  rm -rf "${CFG_BASE}" "${DATA_BASE}" "${CACHE_BASE}"
  echo "Purged user configuration, SQLite database, and thumbnail cache."
fi

if [[ "${SKIP_CACHE}" -eq 0 ]]; then
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${PREFIX}/share/applications" >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "${PREFIX}/share/icons/hicolor" >/dev/null 2>&1 || true
  fi
fi

echo "Uninstalled BANYUX File Manager from ${PREFIX}"
