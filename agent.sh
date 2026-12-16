#!/usr/bin/env bash
# agent.sh — Autonomous agent orchestrator entrypoint (Rust engine)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DUSKY_BIN="${SCRIPT_DIR}/target/release/dusky"

if [[ -x "${DUSKY_BIN}" ]]; then
  exec "${DUSKY_BIN}" "$@"
fi

# Fall back to cargo run if release binary is not yet compiled
exec cargo run --release -q -p dusky-cli --bin dusky -- "$@"