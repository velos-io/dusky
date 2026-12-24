#!/usr/bin/env bash
# bump-version.sh — Bumps workspace version in Cargo.toml and synchronises Cargo.lock.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

cd "${REPO_ROOT}"

CURRENT_VERSION=$(grep -m1 '^version' Cargo.toml | tr -d ' "' | cut -d'=' -f2)
if [[ -z "${CURRENT_VERSION}" ]]; then
  echo "Error: Could not extract version from Cargo.toml" >&2
  exit 1
fi

# Allow skipping bump via flag
if [[ "${NO_BUMP:-0}" == "1" || "${NO_BUMP:-false}" == "true" || "${BUMP:-patch}" == "none" ]]; then
  echo "Version bump skipped (current: v${CURRENT_VERSION})"
  exit 0
fi

NEW_VERSION="${VERSION:-${NEW_VERSION:-}}"

if [[ -z "${NEW_VERSION}" ]]; then
  BUMP_TYPE="${BUMP:-patch}"
  
  # Parse major, minor, patch
  IFS='.' read -r major minor patch <<< "${CURRENT_VERSION}"
  # Strip any pre-release suffix from patch for arithmetic
  patch_num="${patch%%-*}"

  case "${BUMP_TYPE}" in
    major)
      new_major=$((major + 1))
      NEW_VERSION="${new_major}.0.0"
      ;;
    minor)
      new_minor=$((minor + 1))
      NEW_VERSION="${major}.${new_minor}.0"
      ;;
    patch)
      new_patch=$((patch_num + 1))
      NEW_VERSION="${major}.${minor}.${new_patch}"
      ;;
    *)
      echo "Error: Unknown BUMP type '${BUMP_TYPE}'. Must be 'patch', 'minor', 'major', or 'none'." >&2
      exit 1
      ;;
  esac
fi

# Validate semver format
if ! [[ "${NEW_VERSION}" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "Error: Target version '${NEW_VERSION}' is not a valid semver string." >&2
  exit 1
fi

if [[ "${CURRENT_VERSION}" == "${NEW_VERSION}" ]]; then
  echo "Version already at v${CURRENT_VERSION}."
  exit 0
fi

echo ">>> Bumping version: v${CURRENT_VERSION} -> v${NEW_VERSION} <<<"

# Update Cargo.toml
awk -v old="version = \"${CURRENT_VERSION}\"" -v new="version = \"${NEW_VERSION}\"" \
  '{ if (!done && $0 ~ "^version = ") { sub(old, new); done=1 } print }' Cargo.toml > Cargo.toml.tmp && mv Cargo.toml.tmp Cargo.toml

# Refresh Cargo.lock to sync workspace package versions
if command -v cargo &>/dev/null; then
  cargo check -p dusky-cli --quiet 2>/dev/null || true
fi

echo "Updated Cargo.toml to version ${NEW_VERSION}"
