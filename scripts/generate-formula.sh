#!/usr/bin/env bash
# generate-formula.sh — Assembles Formula/dusky.rb with per-variation SHA-256 hashes.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
# shellcheck source=resolve-release-repo.sh
source "${SCRIPT_DIR}/resolve-release-repo.sh"

VERSION="${VERSION:-$(grep -m1 '^version' "${REPO_ROOT}/Cargo.toml" | tr -d ' "' | cut -d'=' -f2)}"
RELEASE_REPO="$(resolve_release_repo)"
HOMEPAGE="${HOMEPAGE:-$(resolve_release_homepage)}"
export RELEASE_REPO
DIST_DIR="${REPO_ROOT}/dist"
FORMULA_DIR="${REPO_ROOT}/Formula"
mkdir -p "${FORMULA_DIR}"

find_target_sha() {
  local target="$1"
  local fallback="$2"
  local tarball="${DIST_DIR}/dusky-v${VERSION}-${target}.tar.gz"

  # 1. Directly compute from tarball if present
  if [[ -f "${tarball}" ]]; then
    shasum -a 256 "${tarball}" | awk '{print $1}'
    return
  fi

  # 2. Check individual target checksum file
  if [[ -f "${DIST_DIR}/checksums-${target}.txt" ]]; then
    local matched_target
    matched_target=$(awk -v archive="dusky-v${VERSION}-${target}.tar.gz" '$2 == archive {print $1; exit}' "${DIST_DIR}/checksums-${target}.txt")
    if [[ -n "${matched_target}" ]]; then
      echo "${matched_target}"
      return
    fi
  fi

  # 3. Check combined checksums manifest
  if [[ -f "${DIST_DIR}/checksums.txt" ]]; then
    local matched
    matched=$(grep -E "dusky-v${VERSION}-${target}\.tar\.gz" "${DIST_DIR}/checksums.txt" | head -n1 | awk '{print $1}' || true)
    if [[ -n "${matched}" ]]; then
      echo "${matched}"
      return
    fi
  fi

  echo "${fallback}"
}

# Never reuse one architecture's checksum for a missing archive.
SHA_MACOS_ARM="${SHA_MACOS_ARM:-$(find_target_sha "aarch64-apple-darwin" "")}"
SHA_MACOS_INTEL="${SHA_MACOS_INTEL:-$(find_target_sha "x86_64-apple-darwin" "")}"
SHA_LINUX_X86="${SHA_LINUX_X86:-$(find_target_sha "x86_64-unknown-linux-gnu" "")}"
SHA_LINUX_ARM="${SHA_LINUX_ARM:-$(find_target_sha "aarch64-unknown-linux-gnu" "")}"

FORMULA_PATH="${FORMULA_DIR}/dusky.rb"

archive_stanza() {
  local target="$1" digest="$2"
  if [[ -n "${digest}" ]]; then
    printf '      url "https://github.com/%s/releases/download/v#{version}/dusky-v#{version}-%s.tar.gz"\n' "${RELEASE_REPO}" "${target}"
    printf '      sha256 "%s"\n' "${digest}"
  else
    printf '      odie "No Dusky binary is published for %s in this release"\n' "${target}"
  fi
}

cat > "${FORMULA_PATH}" <<EOF
# typed: false
# frozen_string_literal: true

class Dusky < Formula
  desc "Autonomous agent orchestrator in Rust"
  homepage "${HOMEPAGE}"
  version "${VERSION}"
  license "Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
$(archive_stanza "aarch64-apple-darwin" "${SHA_MACOS_ARM}")
    else
$(archive_stanza "x86_64-apple-darwin" "${SHA_MACOS_INTEL}")
    end
  end

  on_linux do
    if Hardware::CPU.arm? && Hardware::CPU.is_64_bit?
$(archive_stanza "aarch64-unknown-linux-gnu" "${SHA_LINUX_ARM}")
    else
$(archive_stanza "x86_64-unknown-linux-gnu" "${SHA_LINUX_X86}")
    end
  end

  def install
    bin.install "dusky"
  end

  test do
    assert_match "dusky", shell_output("#{bin}/dusky --version")
  end
end
EOF

echo "Generated Homebrew formula: ${FORMULA_PATH}"
