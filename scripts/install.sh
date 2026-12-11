#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Installs BANYUX File Manager (banyux-files) into ~/.local (default) or a custom --prefix.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

PREFIX="${HOME}/.local"
BIN_SOURCE="${REPO_ROOT}/target/release/banyux-files"
SKIP_CACHE=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prefix)
      PREFIX="$2"
      shift 2
      ;;
    --binary)
      BIN_SOURCE="$2"
      shift 2
      ;;
    --skip-cache-refresh)
      SKIP_CACHE=1
      shift
      ;;
    -h|--help)
      echo "Usage: $0 [--prefix DIR] [--binary PATH] [--skip-cache-refresh]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

if [[ ! -x "${BIN_SOURCE}" ]]; then
  echo "Release binary not found at '${BIN_SOURCE}'. Building release target..."
  (cd "${REPO_ROOT}" && CARGO_BUILD_JOBS=2 cargo build --release -p banyux-files)
fi

install -Dm755 "${BIN_SOURCE}" "${PREFIX}/bin/banyux-files"
install -Dm644 \
  "${REPO_ROOT}/packaging/desktop/org.banyux.FileManager.desktop" \
  "${PREFIX}/share/applications/org.banyux.FileManager.desktop"
if [[ "${PREFIX}" != "/usr" && "${PREFIX}" != */usr ]]; then
  sed -i "s|^Exec=banyux-files|Exec=${PREFIX}/bin/banyux-files|g" \
    "${PREFIX}/share/applications/org.banyux.FileManager.desktop"
  sed -i "s|^TryExec=banyux-files|TryExec=${PREFIX}/bin/banyux-files|g" \
    "${PREFIX}/share/applications/org.banyux.FileManager.desktop"
fi

install -Dm644 \
  "${REPO_ROOT}/resources/icons/hicolor/scalable/apps/org.banyux.FileManager.svg" \
  "${PREFIX}/share/icons/hicolor/scalable/apps/org.banyux.FileManager.svg"

for sz in 16 24 32 48 64 128 256 512; do
  PNG_PATH="${REPO_ROOT}/resources/icons/hicolor/${sz}x${sz}/apps/org.banyux.FileManager.png"
  if [[ -f "${PNG_PATH}" ]]; then
    install -Dm644 "${PNG_PATH}" \
      "${PREFIX}/share/icons/hicolor/${sz}x${sz}/apps/org.banyux.FileManager.png"
  fi
done

if [[ "${SKIP_CACHE}" -eq 0 ]]; then
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${PREFIX}/share/applications" >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "${PREFIX}/share/icons/hicolor" >/dev/null 2>&1 || true
  fi
fi

echo "Installed BANYUX File Manager to ${PREFIX}"
echo "  Executable : ${PREFIX}/bin/banyux-files"
echo "  Desktop ID : ${PREFIX}/share/applications/org.banyux.FileManager.desktop"
