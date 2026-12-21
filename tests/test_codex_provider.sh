#!/usr/bin/env bash
# Rust CLI coverage for OpenAI/Codex provider (legacy Bash orchestration removed).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

echo "Running tests for OpenAI/Codex provider (dusky CLI)..."

PASS=0
FAIL=0

assert_eq() {
  local expected="$1" actual="$2" msg="$3"
  if [[ "${expected}" == "${actual}" ]]; then
    echo "  ✓ ${msg}"
    PASS=$((PASS + 1))
  else
    echo "  ✗ ${msg} (expected '${expected}', got '${actual}')"
    FAIL=$((FAIL + 1))
  fi
}

assert_contains() {
  local haystack="$1" needle="$2" msg="$3"
  if [[ "${haystack}" == *"${needle}"* ]]; then
    echo "  ✓ ${msg}"
    PASS=$((PASS + 1))
  else
    echo "  ✗ ${msg} (missing '${needle}')"
    FAIL=$((FAIL + 1))
  fi
}

TMP_ROOT="$(mktemp -d)"
trap 'rm -rf "${TMP_ROOT}"' EXIT

BIN_DIR="${TMP_ROOT}/bin with spaces"
mkdir -p "${BIN_DIR}"
ARGV_DUMP="${TMP_ROOT}/argv.txt"
FAKE_CODEX="${BIN_DIR}/my-codex"

cat > "${FAKE_CODEX}" <<EOF
#!/usr/bin/env bash
: > "${ARGV_DUMP}"
for a in "\$@"; do
  printf '%s\n' "\${a}" >> "${ARGV_DUMP}"
done
printf 'codex-stub-ok\n'
EOF
chmod +x "${FAKE_CODEX}"

RUST_BIN="${REPO_ROOT}/target/release/dusky"
if [[ ! -x "${RUST_BIN}" ]]; then
  cargo build --release -p dusky-cli >/dev/null 2>&1
fi

FIXTURE_REPO="${TMP_ROOT}/fixture-repo"
mkdir -p "${FIXTURE_REPO}/agent-work/log"
cat > "${FIXTURE_REPO}/.mcp.json" <<'EOF'
{"mcpServers": {}}
EOF

RUST_OUT=$(
  CODEX_BIN="${FAKE_CODEX}" AGENT_MODEL_OPENAI="gpt-5-codex" \
  "${RUST_BIN}" --repo-root "${FIXTURE_REPO}" --dir agent-work/log --provider codex \
    -p "Run differential check" 2>&1
)
assert_eq "0" "$?" "Rust CLI executes --provider codex -p adhoc request"
assert_contains "${RUST_OUT}" "provider: openai" "Rust CLI normalizes codex to provider: openai"
assert_contains "${RUST_OUT}" "codex (gpt-5-codex)" "Rust CLI logs codex with model override"
assert_contains "${RUST_OUT}" "openai/codex uses ~/.codex/config.toml" "Rust CLI emits explicit MCP diagnostic for openai"

if [[ ! -f "${FIXTURE_REPO}/agent-work/log/_adhoc.md" && -f "${FIXTURE_REPO}/agent-work/log/.done/_adhoc/request.md" ]]; then
  echo "  ✓ Rust CLI cleaned _adhoc.md and archived request.md"
  PASS=$((PASS + 1))
else
  echo "  ✗ Rust CLI failed adhoc cleanup/archive contract"
  FAIL=$((FAIL + 1))
fi

set +e
ERR_OUT=$("${RUST_BIN}" --repo-root "${FIXTURE_REPO}" --watch -p "bad combo" 2>&1)
ERR_CODE=$?
set -e
assert_eq "1" "${ERR_CODE}" "Rust CLI exits 1 on --watch with -p"
assert_contains "${ERR_OUT}" "cannot use --watch with -p/--prompt" "Rust CLI emits matching conflict diagnostic"

echo ""
echo "Summary: ${PASS} passed, ${FAIL} failed."
[[ "${FAIL}" -eq 0 ]]