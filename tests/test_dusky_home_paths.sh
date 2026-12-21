#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
DUSKY_BIN="${REPO_ROOT}/target/release/dusky"
if [[ ! -x "${DUSKY_BIN}" ]]; then
  DUSKY_BIN="${REPO_ROOT}/target/debug/dusky"
fi

pass_count=0
fail_count=0

assert_contains() {
  local haystack="$1" needle="$2" desc="$3"
  if [[ "${haystack}" == *"${needle}"* ]]; then
    printf '  \033[0;32m✓ %s\033[0m\n' "${desc}"
    pass_count=$((pass_count + 1))
  else
    printf '  \033[0;31m✗ %s (missing "%s")\033[0m\n' "${desc}" "${needle}"
    fail_count=$((fail_count + 1))
  fi
}

printf '\nRunning Dusky home path default tests...\n\n'

tmp_home=$(mktemp -d)
trap 'rm -rf "${tmp_home}"' EXIT

export DUSKY_HOME="${tmp_home}"
export HOME="${tmp_home}"

legacy_repo="${tmp_home}/legacy-repo"
legacy_log="${legacy_repo}/agent-work/log"
mkdir -p "${legacy_log}/T1-harness"
printf '[{"code":"T1","slug":"harness","status":"PENDING"}]' >"${legacy_log}/index.json"
legacy_list_out=$("${DUSKY_BIN}" --repo-root "${legacy_repo}" list 2>&1) || true
external_legacy="${tmp_home}/legacy-repo/main/agent-work/log"
if [[ -f "${external_legacy}/index.json" && -d "${external_legacy}/T1-harness" ]]; then
  printf '  \033[0;32m✓ migrates index and task folders from in-repo agent-work/log on first list\033[0m\n'
  pass_count=$((pass_count + 1))
else
  printf '  \033[0;31m✗ migration did not copy in-repo queue (index + tasks)\033[0m\n'
  fail_count=$((fail_count + 1))
fi
assert_contains "${legacy_list_out}" "Migrated in-repo agent-work/log" \
  "list reports migration to Dusky home"

migrate_repo="${tmp_home}/migrate-repo"
migrate_expected="${tmp_home}/migrate-repo/main/agent-work/log"
mkdir -p "${migrate_repo}/agent-work/log"
printf 'pending-fixture' >"${migrate_repo}/agent-work/log/README.txt"
printf '9' >"${migrate_repo}/agent-work/dusky-serve.pid"
"${DUSKY_BIN}" --repo-root "${migrate_repo}" list >/dev/null 2>&1
if [[ -f "${migrate_expected}/README.txt" ]]; then
  printf '  \033[0;32m✓ migrates in-repo agent-work/log into DUSKY_HOME on first run\033[0m\n'
  pass_count=$((pass_count + 1))
else
  printf '  \033[0;31m✗ migration did not copy local agent-work/log to external queue\033[0m\n'
  fail_count=$((fail_count + 1))
fi
if [[ -f "${migrate_expected%/log}/dusky-serve.pid" ]]; then
  printf '  \033[0;32m✓ migrates agent-work/dusky* sidecar files into external layout\033[0m\n'
  pass_count=$((pass_count + 1))
else
  printf '  \033[0;31m✗ dusky* sidecar files were not migrated\033[0m\n'
  fail_count=$((fail_count + 1))
fi

# Use a stable project folder name (mktemp basenames contain dots, which sanitize to dashes).
tmp_repo="${tmp_home}/sample-project"
expected_log="${tmp_home}/sample-project/main/agent-work/log"

mkdir -p "${tmp_repo}"
touch "${tmp_repo}/.gitkeep"

if "${DUSKY_BIN}" --repo-root "${tmp_repo}" list >/dev/null 2>&1; then
  printf '  \033[0;32m✓ dusky list succeeds with external queue layout\033[0m\n'
  pass_count=$((pass_count + 1))
else
  printf '  \033[0;31m✗ dusky list failed\033[0m\n'
  fail_count=$((fail_count + 1))
fi
[[ -d "${expected_log}" ]] || {
  printf '  \033[0;31m✗ external active_dir created at %s\033[0m\n' "${expected_log}"
  fail_count=$((fail_count + 1))
}
if [[ -d "${expected_log}" ]]; then
  printf '  \033[0;32m✓ default active_dir exists under DUSKY_HOME\033[0m\n'
  pass_count=$((pass_count + 1))
fi

wall_db="${tmp_home}/dusky.db"
port="$(python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
)"
"${DUSKY_BIN}" --repo-root "${tmp_repo}" serve --oneshot --bind 127.0.0.1 --port "${port}" >/dev/null 2>&1 &
srv_pid=$!
sleep 0.5
kill "${srv_pid}" 2>/dev/null || true
wait "${srv_pid}" 2>/dev/null || true
if [[ -f "${wall_db}" ]]; then
  printf '  \033[0;32m✓ serve opens wall database at DUSKY_HOME/dusky.db\033[0m\n'
  pass_count=$((pass_count + 1))
else
  printf '  \033[0;31m✗ wall database missing at %s\033[0m\n' "${wall_db}"
  fail_count=$((fail_count + 1))
fi

printf '\nSummary: %s passed, %s failed.\n' "${pass_count}" "${fail_count}"
[[ "${fail_count}" -eq 0 ]]