# Contributing to Dusky

Thank you for your interest in contributing to Dusky! By participating in this project, you agree to abide by our [Code of Conduct](CODE_OF_CONDUCT.md).

## Prerequisites

- **Rust 1.75+** with `cargo`, `rustfmt`, and `clippy`
- **Git** and **Bash** (for shell smoke tests)
- Provider CLIs (`claude`, `gemini`, `codex`, `cursor`) are **not** required to run tests — all Rust and shell test suites run offline using isolated temporary fixtures.

## Repository Layout

- `crates/dusky-core/`: Core domain library (flow engine, triage, SQLite store, Git worktrees, FinOps, WWSD, embedded HTTP/SSE server). Keep domain logic here, decoupled from CLI argument parsing.
- `crates/dusky-cli/`: CLI binary (`dusky`), Clap subcommands, daemon management, and timeout-enforced process runner.
- `tests/`: Shell smoke and packaging regression tests (`tests/test_*.sh`).
- `docs/user-guide.html`: Bundled offline user and operations guide.

See [AGENTS.md](AGENTS.md) for detailed coding conventions and architecture guidelines.

## Development Workflow

1. Fork the repository and create a branch from `main`.
2. Make focused, well-tested changes following `rustfmt` (4-space Rust indentation; 2-space Bash indentation with `set -euo pipefail`).
3. Run the full verification suite locally before opening a PR:

```sh
make lint
cargo test --workspace --all-targets --all-features
for test in tests/test_*.sh; do bash "$test" || break; done
```

## Commit & Pull Request Conventions

- Use prefixed, imperative commit summaries under 72 characters (e.g. `fix(flow):`, `feat(ui):`, `refactor(db):`, `docs(readme):`).
- Omit attribution trailers (such as `Co-authored-by:`) unless explicitly required.
- In your PR description, explain *what* behaviour changed and *why*, note any breaking changes, and include the verification commands you ran.

## Licensing

By submitting a contribution, you agree that your work will be licensed under the [Apache License, Version 2.0](LICENSE).
