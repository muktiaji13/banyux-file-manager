#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Stages and builds a Debian (.deb) package for BANYUX File Manager (Ubuntu 24.04+ / BANYUX OS)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
VERSION="${PKG_VERSION:-0.1.0}"
ARCH_DEB="$(uname -m)"
case "${ARCH_DEB}" in
  x86_64) ARCH_DEB="amd64" ;;
  aarch64) ARCH_DEB="arm64" ;;
esac

OUT_DIR="${REPO_ROOT}/dist"
OUT_DEB="${OUT_DIR}/banyux-files_${VERSION}_${ARCH_DEB}.deb"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

mkdir -p "${STAGE_DIR}/DEBIAN" "${OUT_DIR}"
sed \
  -e "s/^Architecture:.*/Architecture: ${ARCH_DEB}/" \
  -e "s/^Version:.*/Version: ${VERSION}/" \
  "${REPO_ROOT}/packaging/debian/control" > "${STAGE_DIR}/DEBIAN/control"
chmod 0644 "${STAGE_DIR}/DEBIAN/control"

"${SCRIPT_DIR}/install.sh" --prefix "${STAGE_DIR}/usr" --skip-cache-refresh
sed -i \
  -e "s|${STAGE_DIR}/usr|/usr|g" \
  "${STAGE_DIR}/usr/share/applications/org.banyux.FileManager.desktop" 2>/dev/null || true
install -Dm644 "${REPO_ROOT}/LICENSE" "${STAGE_DIR}/usr/share/doc/banyux-files/copyright"

if command -v dpkg-deb >/dev/null 2>&1; then
  dpkg-deb --root-owner-group --build "${STAGE_DIR}" "${OUT_DEB}"
else
  WORK_AR="$(mktemp -d)"
  trap 'rm -rf "${STAGE_DIR}" "${WORK_AR}"' EXIT
  printf "2.0\n" > "${WORK_AR}/debian-binary"
  (cd "${STAGE_DIR}/DEBIAN" && tar --owner=0 --group=0 -czf "${WORK_AR}/control.tar.gz" .)
  (cd "${STAGE_DIR}" && tar --owner=0 --group=0 --exclude='./DEBIAN' -czf "${WORK_AR}/data.tar.gz" .)
  rm -f "${OUT_DEB}"
  (cd "${WORK_AR}" && ar rcs "${OUT_DEB}" debian-binary control.tar.gz data.tar.gz)
fi

echo "Built Debian package: ${OUT_DEB} ($(du -h "${OUT_DEB}" | awk '{print $1}'))"
