#!/usr/bin/env bash
# package-release.sh — Packages standalone dusky binary tarball and generates Homebrew formula.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

cd "${REPO_ROOT}"

# Extract version from Cargo.toml
VERSION=$(grep -m1 '^version' Cargo.toml | tr -d ' "' | cut -d'=' -f2)
if [[ -z "${VERSION}" ]]; then
  echo "Error: Could not extract version from Cargo.toml" >&2
  exit 1
fi

# Detect or accept target triple
TARGET="${TARGET:-$(rustc -vV | sed -n 's|host: ||p')}"
if [[ -z "${TARGET}" ]]; then
  TARGET="aarch64-apple-darwin"
fi

DUSKY_BIN="${DUSKY_BIN:-${REPO_ROOT}/target/release/dusky}"

echo ">>> Packaging dusky v${VERSION} for target ${TARGET} <<<"

if [[ ! -f "${DUSKY_BIN}" ]]; then
  echo "Building release binary..."
  cargo build --release -p dusky-cli
fi

DIST_DIR="${REPO_ROOT}/dist"
STAGING_DIR="${DIST_DIR}/staging"
FORMULA_DIR="${REPO_ROOT}/Formula"

rm -rf "${STAGING_DIR}"
mkdir -p "${STAGING_DIR}" "${DIST_DIR}" "${FORMULA_DIR}"

# Copy binary only
cp "${DUSKY_BIN}" "${STAGING_DIR}/dusky"
chmod +x "${STAGING_DIR}/dusky"

# Strip binary symbols if strip is available to minimize payload
if command -v strip &>/dev/null; then
  strip "${STAGING_DIR}/dusky" 2>/dev/null || true
fi

TARBALL_NAME="dusky-v${VERSION}-${TARGET}.tar.gz"
TARBALL_PATH="${DIST_DIR}/${TARBALL_NAME}"

# Create standalone tarball containing solely 'dusky'
COPYFILE_DISABLE=1 tar -czf "${TARBALL_PATH}" -C "${STAGING_DIR}" dusky
echo "Created release archive: ${TARBALL_PATH}"

# Compute SHA-256
SHA256=$(shasum -a 256 "${TARBALL_PATH}" | awk '{print $1}')
echo "${SHA256}  ${TARBALL_NAME}" > "${DIST_DIR}/checksums-${TARGET}.txt"

# Append or update entry in combined checksums.txt
if [[ -f "${DIST_DIR}/checksums.txt" ]]; then
  grep -v " ${TARBALL_NAME}$" "${DIST_DIR}/checksums.txt" > "${DIST_DIR}/checksums.tmp" || true
  mv "${DIST_DIR}/checksums.tmp" "${DIST_DIR}/checksums.txt"
fi
echo "${SHA256}  ${TARBALL_NAME}" >> "${DIST_DIR}/checksums.txt"
sort -u -o "${DIST_DIR}/checksums.txt" "${DIST_DIR}/checksums.txt"

echo "SHA-256 (${TARGET}): ${SHA256}"

# Generate Homebrew Formula
SHA256="${SHA256}" "${REPO_ROOT}/scripts/generate-formula.sh"

echo ">>> Standalone binary release packaging complete <<<"

