#!/usr/bin/env bash
# publish-release.sh — Automatically creates/updates GitHub Release and syncs tap formula using gh.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

VERSION="${VERSION:-$(grep -m1 '^version' "${REPO_ROOT}/Cargo.toml" | tr -d ' "' | cut -d'=' -f2)}"
RELEASE_REPO="${RELEASE_REPO:-${GH_REPO:-velos-io/dusky}}"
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

if ! command -v gh &>/dev/null; then
  echo "Notice: 'gh' CLI tool is not installed. Skipping remote GitHub release push."
  echo "Assets remain available locally in ${DIST_DIR}/"
  exit 0
fi

# Resolve working token with write access to target repository
candidate_token=""
for token_var in VELOS_GITHUB_TOKEN GITHUB_TOKEN GITHUB_WRITE_TOKEN GH_TOKEN; do
  val="${!token_var:-}"
  if [[ -n "${val}" ]]; then
    if GH_TOKEN="${val}" gh repo view "${RELEASE_REPO}" &>/dev/null; then
      candidate_token="${val}"
      break
    fi
  fi
done

if [[ -n "${candidate_token}" ]]; then
  export GH_TOKEN="${candidate_token}"
  export GITHUB_TOKEN="${candidate_token}"
elif ! gh repo view "${RELEASE_REPO}" &>/dev/null; then
  echo "Notice: Current 'gh' credentials do not have access to ${RELEASE_REPO}."
  echo "Ensure you have access to ${RELEASE_REPO} or set VELOS_GITHUB_TOKEN in your environment or .agent.env."
  echo "Assets remain available locally in ${DIST_DIR}/"
  exit 0
fi

echo ">>> Publishing Dusky v${VERSION} release to ${RELEASE_REPO} (tap: ${TAP_REPO}) via gh <<<"

# Ensure at least one archive exists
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

# 1. Create or update the GitHub Release on the binary distribution repository (RELEASE_REPO)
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

