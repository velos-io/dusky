# Repository Guidelines

## Project Structure & Module Organisation

This repository implements an agent orchestration engine in Rust with a thin shell wrapper (`agent.sh`).

- `crates/dusky-core/src/`: domain models, configuration, task queues, flow gates, provider argument builders, prompt builders, MCP arguments and status logs.
- `crates/dusky-cli/src/`: command parsing, timeout-enforced process execution and terminal output.
- `agent.sh`: execs `target/release/dusky` (or `cargo run` fallback).
- `config/agent.env.example`: reference for repository `.agent.env` (Telegram hooks use native `HOOK_PRE=telegram`).
- `tests/`: shell smoke tests for packaging, Dusky home paths, and Codex CLI; Rust tests under `crates/`.
- `agent-work/log/`: task specifications, designs, verification evidence and `index.json`. Task folders follow `T<number>-<slug>`.
- `docs/user-guide.html`: self-contained offline user and operations guide covering build targets, CLI flags, providers (`gemini`, `local`/`qwen`, `claude`, `cursor`, `openai`/`codex`), MCP setup and workflows.

## Build, Test, and Development Commands

Run commands from the repository root. The workspace declares Rust 2021 and a minimum Rust version of 1.75.

- `make build`: build the release Rust binary at `target/release/dusky`.
- `make test`: run all Rust unit/integration tests and remaining Bash smoke tests.
- `make lint`: run `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --all-features -- -D warnings`.
- `cargo build --workspace`: build both Rust crates in debug mode.
- `cargo test --workspace`: run Rust unit and integration tests.
- `./target/release/dusky --help` or `cargo run -p dusky-cli --bin dusky -- --help`: inspect the Rust CLI (supports all `agent.sh` flags including `--provider openai` / `--provider codex`, `--fallback`, `--flow`, `-t/--task`, `--review`, `-p/--prompt`).
- `cargo run -p dusky-cli -- list`: list pending tasks.
- `bash tests/test_codex_provider.sh` and `bash tests/test_dusky_home_paths.sh`: run focused shell smoke tests.
- `for test in tests/test_*.sh; do bash "$test" || break; done`: run shell tests, stopping at the first failure.
- `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets`: check Rust formatting and lint findings.

## Coding Style & Naming Conventions

Use rustfmt formatting, four-space Rust indentation, `snake_case` functions and modules, and `PascalCase` types. Keep domain logic in the core crate and process or terminal concerns in the CLI. Shell scripts under `scripts/` and `tests/` use two-space indentation, quote expansions, and `set -euo pipefail`.

## Testing Guidelines

Use Rust’s built-in test framework and `tempfile` for isolated filesystem fixtures. Name Rust tests `test_<behaviour>` and shell tests `test_<behaviour>.sh`. Cover failure paths, flow gates, argument boundaries and persisted state when changing orchestration behaviour. No numerical coverage threshold is configured.

## Commit & Pull Request Guidelines

History uses prefixes such as `fix(flow):`, `feat(orchestrator):` and `docs(T14):`. Write imperative summaries under 72 characters. Preserve Git hooks and omit attribution trailers. PR descriptions should explain the behaviour changed, reference relevant tasks and report verification commands and results.

## Security & Configuration

Use `config/agent.env.example` as the reference for local `.agent.env` configuration. Never commit tokens or credentials. Dusky loads `.agent.env` as trusted shell-style key/value configuration at the repository root.