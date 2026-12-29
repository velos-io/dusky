#!/usr/bin/env bash
# local-release-verify.sh — Build and package a release locally, dry-run, then publish
# binaries and the Homebrew tap without pushing source (git push is never invoked).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
# shellcheck source=resolve-release-repo.sh
source "${SCRIPT_DIR}/resolve-release-repo.sh"

DEFAULT_RELEASE_REPO="${DEFAULT_RELEASE_REPO:-velos-io/dusky}"
TARGET_BUMP_VERSION="${TARGET_BUMP_VERSION:-0.3.0}"

usage() {
  cat <<EOF
Usage: $(basename "$0") <command>

Publish release assets and sync the Homebrew tap without git push.

Commands:
  bump       Set workspace version (default TARGET_BUMP_VERSION=${TARGET_BUMP_VERSION})
  dry-run    Build, package, regenerate Formula; NO_PUSH (no GitHub writes)
  publish    Build, package, upload GitHub Release + homebrew-tap (NO_COMMIT=1)
  all        bump (if BUMP_VERSION set) → dry-run → publish (confirm unless SKIP_CONFIRM=1)

Environment:
  RELEASE_REPO        GitHub owner/repo for binaries (default: ${DEFAULT_RELEASE_REPO})
  TARGET_BUMP_VERSION Default version for bump when BUMP_VERSION unset (default: ${TARGET_BUMP_VERSION})
  BUMP_VERSION        If set, 'all' runs bump to this version first
  NO_COMMIT=1         publish/all never commit release files (always set for publish)
  SKIP_CONFIRM=1      Skip interactive confirm before publish/all publish step
  VELOS_GITHUB_TOKEN  or gh auth — required for publish (loaded from .agent.env when present)

Examples:
  RELEASE_REPO=velos-io/dusky $(basename "$0") dry-run
  BUMP_VERSION=0.3.0 RELEASE_REPO=velos-io/dusky $(basename "$0") all
  $(basename "$0") publish

After publish, verify: brew update && brew upgrade dusky && dusky --version
Source tree is not pushed; only release assets and velos-io/homebrew-tap Formula/dusky.rb update.
EOF
}

export_release_env() {
  export RELEASE_REPO="${RELEASE_REPO:-${DEFAULT_RELEASE_REPO}}"
  export NO_COMMIT=1
}

current_version() {
  grep -m1 '^version' "${REPO_ROOT}/Cargo.toml" | tr -d ' "' | cut -d'=' -f2
}

cmd_bump() {
  local version="${BUMP_VERSION:-${TARGET_BUMP_VERSION}}"
  echo ">>> Bumping workspace version to v${version} (local only, no git push) <<<"
  VERSION="${version}" "${SCRIPT_DIR}/bump-version.sh"
  echo ">>> Cargo.toml version is now $(current_version) <<<"
}

cmd_build_package() {
  export_release_env
  cd "${REPO_ROOT}"
  echo ">>> Building release binary (RELEASE_REPO=${RELEASE_REPO}) <<<"
  cargo build --release -p dusky-cli
  echo ">>> Packaging tarball and generating Formula/dusky.rb <<<"
  "${SCRIPT_DIR}/package-release.sh"
}

print_artifacts_summary() {
  local version tarball formula
  version="$(current_version)"
  tarball="${REPO_ROOT}/dist/dusky-v${version}-$(rustc -vV | sed -n 's|host: ||p').tar.gz"
  formula="${REPO_ROOT}/Formula/dusky.rb"
  echo ""
  echo "=== Local release artifacts (v${version}) ==="
  echo "  Release repository : ${RELEASE_REPO}"
  echo "  Tap repository     : ${TAP_REPO:-velos-io/homebrew-tap}"
  if [[ -f "${tarball}" ]]; then
    echo "  Tarball            : ${tarball}"
    echo "  SHA-256            : $(shasum -a 256 "${tarball}" | awk '{print $1}')"
  else
    echo "  Tarball            : (not found at expected host path; see dist/)"
    ls -1 "${REPO_ROOT}"/dist/dusky-v"${version}"-*.tar.gz 2>/dev/null || true
  fi
  if [[ -f "${formula}" ]]; then
    echo "  Formula            : ${formula}"
    grep -E '^(  homepage|  version)' "${formula}" || true
    grep -E 'github.com/.*/releases/download' "${formula}" | head -n1 || true
  fi
  echo "============================================="
  echo ""
}

cmd_dry_run() {
  export_release_env
  export NO_PUSH=1
  cmd_build_package
  echo ">>> Dry-run: publish-release.sh with NO_PUSH=1 (expect skip message) <<<"
  "${SCRIPT_DIR}/publish-release.sh"
  print_artifacts_summary
  echo "Dry-run complete. No GitHub release or tap changes were made."
}

confirm_publish() {
  if [[ "${SKIP_CONFIRM:-0}" == "1" || "${SKIP_CONFIRM:-false}" == "true" ]]; then
    return 0
  fi
  local version
  version="$(current_version)"
  echo ""
  echo "This will create or update GitHub Release v${version} on ${RELEASE_REPO:-${DEFAULT_RELEASE_REPO}}"
  echo "and sync Formula/dusky.rb to ${TAP_REPO:-velos-io/homebrew-tap}."
  echo "It will NOT run git push."
  printf "Continue? [y/N] "
  local answer
  read -r answer
  case "${answer}" in
    y | Y | yes | YES) return 0 ;;
    *) echo "Aborted."; exit 1 ;;
  esac
}

cmd_publish() {
  export_release_env
  unset NO_PUSH
  export GH_PUSH=1
  confirm_publish
  if ! command -v gh &>/dev/null; then
    echo "Error: gh CLI is required for publish." >&2
    exit 1
  fi
  cmd_build_package
  echo ">>> Publishing release and syncing Homebrew tap <<<"
  "${SCRIPT_DIR}/publish-release.sh"
  print_artifacts_summary
  echo ">>> Publish complete. Verify with: brew update && brew upgrade dusky && dusky --version <<<"
}

cmd_all() {
  if [[ -n "${BUMP_VERSION:-}" ]]; then
    cmd_bump
  fi
  cmd_dry_run
  if [[ "${DRY_RUN_ONLY:-0}" == "1" || "${DRY_RUN_ONLY:-false}" == "true" ]]; then
    echo "DRY_RUN_ONLY=1; skipping publish step."
    exit 0
  fi
  confirm_publish
  unset NO_PUSH
  export RELEASE_REPO="${RELEASE_REPO:-${DEFAULT_RELEASE_REPO}}"
  export NO_COMMIT=1
  export GH_PUSH=1
  echo ">>> Publishing release and syncing Homebrew tap <<<"
  "${SCRIPT_DIR}/publish-release.sh"
  print_artifacts_summary
  echo ">>> All steps complete (no source git push). Verify brew upgrade as above. <<<"
}

main() {
  local command="${1:-}"
  case "${command}" in
    bump) cmd_bump ;;
    dry-run) cmd_dry_run ;;
    publish) cmd_publish ;;
    all) cmd_all ;;
    help | -h | --help | "") usage ;;
    *)
      echo "Unknown command: ${command}" >&2
      usage >&2
      exit 1
      ;;
  esac
}

main "$@"