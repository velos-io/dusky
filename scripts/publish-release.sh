#!/usr/bin/env bash
# publish-release.sh — Automatically creates/updates GitHub Release and syncs tap formula using gh.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
# shellcheck source=resolve-release-repo.sh
source "${SCRIPT_DIR}/resolve-release-repo.sh"

VERSION="${VERSION:-$(grep -m1 '^version' "${REPO_ROOT}/Cargo.toml" | tr -d ' "' | cut -d'=' -f2)}"
RELEASE_REPO="$(resolve_release_repo)"
export RELEASE_REPO
TAP_REPO="${TAP_REPO:-velos-io/homebrew-tap}"
DIST_DIR="${REPO_ROOT}/dist"
FORMULA_PATH="${REPO_ROOT}/Formula/dusky.rb"
CHECKSUMS_PATH="${DIST_DIR}/checksums.txt"

# Allow skipping push via flag
if [[ "${NO_PUSH:-0}" == "1" || "${NO_PUSH:-false}" == "true" || "${GH_PUSH:-1}" == "0" || "${GH_PUSH:-true}" == "false" ]]; then
  echo ">>> Remote push disabled (NO_PUSH=1); skipping GitHub release upload. <<<"
  exit 0
fi

# Load potential tokens from .agent.env if not already set in environment
if [[ -f "${REPO_ROOT}/.agent.env" ]]; then
  if [[ -z "${VELOS_GITHUB_TOKEN:-}" ]]; then
    token_from_env=$(grep -E '^[[:space:]]*VELOS_GITHUB_TOKEN=' "${REPO_ROOT}/.agent.env" | cut -d'=' -f2- | tr -d ' "' || true)
    if [[ -n "${token_from_env}" ]]; then
      export VELOS_GITHUB_TOKEN="${token_from_env}"
    fi
  fi
fi

ci_mode=false
if [[ "${CI:-}" == "true" || "${CI:-}" == "1" ]]; then
  ci_mode=true
fi

tap_sync_only=false
if [[ "${TAP_SYNC_ONLY:-0}" == "1" || "${TAP_SYNC_ONLY:-false}" == "true" ]]; then
  tap_sync_only=true
fi

fail_closed=false
if [[ "${ci_mode}" == "true" || "${tap_sync_only}" == "true" ]]; then
  fail_closed=true
fi

if ! command -v gh &>/dev/null; then
  if [[ "${fail_closed}" == "true" ]]; then
    echo "Error: 'gh' CLI tool is required for release/tap synchronisation." >&2
    exit 1
  fi
  echo "Notice: 'gh' CLI tool is not installed. Skipping remote GitHub release push."
  echo "Assets remain available locally in ${DIST_DIR}/"
  exit 0
fi

auth_repo="${RELEASE_REPO}"
if [[ "${tap_sync_only}" == "true" ]]; then
  auth_repo="${TAP_REPO}"
fi

redact_tokens() {
  local text="$1"
  local var val
  for var in VELOS_GITHUB_TOKEN GITHUB_TOKEN GITHUB_WRITE_TOKEN GH_TOKEN; do
    val="${!var:-}"
    if [[ -n "${val}" ]]; then
      text="${text//"${val}"/[REDACTED]}"
    fi
  done
  printf '%s\n' "${text}"
}

last_probe_error=""
probe_repo_rest() {
  local token="$1"
  local repo="$2"
  local out=""
  if [[ -n "${token}" ]]; then
    if out=$(GH_TOKEN="${token}" gh api "repos/${repo}" 2>&1); then
      return 0
    fi
  else
    if out=$(gh api "repos/${repo}" 2>&1); then
      return 0
    fi
  fi
  last_probe_error="$(redact_tokens "${out}")"
  return 1
}

candidate_token=""
if [[ "${tap_sync_only}" == "true" && -n "${VELOS_GITHUB_TOKEN:-}" ]]; then
  if probe_repo_rest "${VELOS_GITHUB_TOKEN}" "${auth_repo}"; then
    candidate_token="${VELOS_GITHUB_TOKEN}"
  fi
else
  for token_var in VELOS_GITHUB_TOKEN GITHUB_TOKEN GITHUB_WRITE_TOKEN GH_TOKEN; do
    val="${!token_var:-}"
    if [[ -n "${val}" ]]; then
      if probe_repo_rest "${val}" "${auth_repo}"; then
        candidate_token="${val}"
        break
      fi
    fi
  done
fi

if [[ -n "${candidate_token}" ]]; then
  export GH_TOKEN="${candidate_token}"
  export GITHUB_TOKEN="${candidate_token}"
elif [[ "${tap_sync_only}" == "true" && -n "${VELOS_GITHUB_TOKEN:-}" ]] || ! probe_repo_rest "" "${auth_repo}"; then
  echo "Error: Current 'gh' credentials cannot access ${auth_repo} via GitHub REST API." >&2
  if [[ -n "${last_probe_error}" ]]; then
    echo "REST probe output: ${last_probe_error}" >&2
  fi
  if [[ "${tap_sync_only}" == "true" ]]; then
    echo "Ensure VELOS_GITHUB_TOKEN can write to ${TAP_REPO}." >&2
  else
    echo "Ensure you have access to ${RELEASE_REPO} or set VELOS_GITHUB_TOKEN in your environment or .agent.env." >&2
  fi
  if [[ "${fail_closed}" == "true" ]]; then
    exit 1
  fi
  echo "Assets remain available locally in ${DIST_DIR}/"
  exit 0
fi

if [[ "${tap_sync_only}" == "false" ]]; then
  echo ">>> Publishing Dusky v${VERSION} release to ${RELEASE_REPO} (tap: ${TAP_REPO}) via gh <<<"

  shopt -s nullglob
  tarballs=("${DIST_DIR}"/dusky-v"${VERSION}"-*.tar.gz)
  shopt -u nullglob

  if [[ ${#tarballs[@]} -eq 0 ]]; then
    echo "No archives found in ${DIST_DIR}. Running package-release.sh first..."
    "${REPO_ROOT}/scripts/package-release.sh"
    tarballs=("${DIST_DIR}"/dusky-v"${VERSION}"-*.tar.gz)
  fi

  if [[ ! -f "${FORMULA_PATH}" ]]; then
    "${REPO_ROOT}/scripts/generate-formula.sh"
  fi

  TAG="v${VERSION}"
  if gh release view "${TAG}" --repo "${RELEASE_REPO}" &>/dev/null; then
    echo "Release ${TAG} exists on ${RELEASE_REPO}. Uploading/updating release assets..."
    gh release upload "${TAG}" "${tarballs[@]}" "${CHECKSUMS_PATH}" "${FORMULA_PATH}" --clobber --repo "${RELEASE_REPO}"
  else
    echo "Creating release ${TAG} on ${RELEASE_REPO}..."
    gh release create "${TAG}" "${tarballs[@]}" "${CHECKSUMS_PATH}" "${FORMULA_PATH}" \
      --repo "${RELEASE_REPO}" \
      --title "Dusky v${VERSION}" \
      --notes "Release v${VERSION} of Dusky standalone agent orchestrator binary."
  fi

  echo "✓ Release assets published to: https://github.com/${RELEASE_REPO}/releases/tag/${TAG}"
else
  echo ">>> Synchronising Homebrew tap for Dusky v${VERSION} (${TAP_REPO}) via gh <<<"
  if [[ ! -f "${FORMULA_PATH}" ]]; then
    "${REPO_ROOT}/scripts/generate-formula.sh"
  fi
fi

# 2. Ensure Homebrew tap README lists dusky in available formulas
README_EXISTS=$(gh api "repos/${TAP_REPO}/contents/README.md" --jq .sha 2>/dev/null || true)
if [[ -z "${README_EXISTS}" ]]; then
  echo "Initialising ${TAP_REPO} with tap README..."
  README_CONTENT=$(cat <<EOF
# homebrew-tap

Official Homebrew tap for Velos developer tools.

## Installation

Add this tap and install the \`dusky\` CLI orchestrator:

\`\`\`bash
brew install velos-io/tap/dusky
\`\`\`

Or tap explicitly:

\`\`\`bash
brew tap velos-io/tap
brew install dusky
\`\`\`

## Available Formulas

| Formula | Description |
|---|---|
| \`dusky\` | Autonomous multi-provider agent orchestrator in Rust |
EOF
)
  README_B64=$(printf "%s" "${README_CONTENT}" | base64 | tr -d '\r\n')
  gh api --method PUT "repos/${TAP_REPO}/contents/README.md" \
    -f message="docs: initialise tap README with installation instructions" \
    -f content="${README_B64}" \
    --silent || echo "Notice: README already initialised or branch exists"
else
  CURRENT_README=$(gh api "repos/${TAP_REPO}/contents/README.md" --jq .content | base64 -d 2>/dev/null || true)
  if [[ -n "${CURRENT_README}" ]] && ! grep -q "dusky" <<< "${CURRENT_README}"; then
    UPDATED_README=$(printf "%s\n| \`dusky\` | Autonomous multi-provider agent orchestrator in Rust |\n" "${CURRENT_README}")
    UPDATED_B64=$(printf "%s" "${UPDATED_README}" | base64 | tr -d '\r\n')
    gh api --method PUT "repos/${TAP_REPO}/contents/README.md" \
      -f message="docs(tap): add dusky formula to available formulas" \
      -f content="${UPDATED_B64}" \
      -f sha="${README_EXISTS}" \
      --silent || true
  fi
fi

# 3. Synchronise Formula/dusky.rb into the Homebrew tap repository (TAP_REPO)
echo "Syncing Formula/dusky.rb to ${TAP_REPO} repository for 'brew tap'..."
FORMULA_CONTENT_B64=$(base64 < "${FORMULA_PATH}" | tr -d '\r\n')
EXISTING_SHA=$(gh api "repos/${TAP_REPO}/contents/Formula/dusky.rb" --jq .sha 2>/dev/null || true)

if [[ -n "${EXISTING_SHA}" ]]; then
  gh api --method PUT "repos/${TAP_REPO}/contents/Formula/dusky.rb" \
    -f message="chore(formula): update dusky formula for v${VERSION}" \
    -f content="${FORMULA_CONTENT_B64}" \
    -f sha="${EXISTING_SHA}" \
    --silent
else
  gh api --method PUT "repos/${TAP_REPO}/contents/Formula/dusky.rb" \
    -f message="feat(formula): add dusky formula for v${VERSION}" \
    -f content="${FORMULA_CONTENT_B64}" \
    --silent
fi
echo "✓ Tap formula synchronised to ${TAP_REPO}"

# 4. Commit release version and formula changes to local git history if inside work tree
if [[ "${NO_COMMIT:-0}" != "1" && "${NO_COMMIT:-false}" != "true" ]]; then
  if git rev-parse --is-inside-work-tree &>/dev/null; then
    modified_files=()
    for f in Cargo.toml Cargo.lock Formula/dusky.rb; do
      if ! git diff --quiet "${f}" 2>/dev/null; then
        modified_files+=("${f}")
      fi
    done
    if [[ ${#modified_files[@]} -gt 0 ]]; then
      git add "${modified_files[@]}"
      git commit -m "chore(release): bump version to v${VERSION}"
      echo "✓ Committed release changes: v${VERSION}"
    fi
  fi
fi

echo ">>> Ready for installation: brew install velos-io/tap/dusky <<<"
echo ">>> Or: brew tap velos-io/tap && brew install dusky <<<"

