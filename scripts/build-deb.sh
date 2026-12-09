#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Stages a Debian (.deb) package tree for BANYUX File Manager (Ubuntu 24.04+ / BANYUX OS)
# and builds the .deb archive when dpkg-deb is available on the host.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
VERSION="0.1.0"
ARCH_DEB="$(uname -m)"
case "${ARCH_DEB}" in
  x86_64) ARCH_DEB="amd64" ;;
  aarch64) ARCH_DEB="arm64" ;;
esac

STAGE_DIR="${REPO_ROOT}/target/debian-stage/banyux-files_${VERSION}_${ARCH_DEB}"
rm -rf "${STAGE_DIR}"
mkdir -p "${STAGE_DIR}/DEBIAN"

sed "s/^Architecture:.*/Architecture: ${ARCH_DEB}/" \
  "${REPO_ROOT}/packaging/debian/control" > "${STAGE_DIR}/DEBIAN/control"

"${SCRIPT_DIR}/install.sh" --prefix "${STAGE_DIR}/usr" --skip-cache-refresh
install -Dm644 "${REPO_ROOT}/LICENSE" "${STAGE_DIR}/usr/share/doc/banyux-files/copyright"

if command -v dpkg-deb >/dev/null 2>&1; then
  OUT_DEB="${REPO_ROOT}/target/banyux-files_${VERSION}_${ARCH_DEB}.deb"
  dpkg-deb --root-owner-group --build "${STAGE_DIR}" "${OUT_DEB}"
  echo "Built Debian package: ${OUT_DEB}"
else
  echo "Staged complete Debian package root at: ${STAGE_DIR}"
  echo "Note: 'dpkg-deb' is not installed on this host (Arch Linux). Install 'dpkg' or run on Ubuntu/BANYUX OS to assemble the .deb binary archive."
fi
