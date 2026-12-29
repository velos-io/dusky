# Dusky

**Dusky** is a local-first Rust orchestrator for coding agents. It turns prompts and backlogs into a resumable, gate-verified delivery pipeline across multiple repositories, Git worktrees, and AI providers—complete with an embedded Kanban web UI, live Execution Inspector, and FinOps token/cost telemetry.

## Highlights

- **Resumable SDLC pipeline & Stage 0 triage:** Routes work automatically into `answer`, `research`, `quick_fix`, `feature`, or `initiative` (auto-decomposed dependency DAGs), pausing with an **`ATTN`** prompt when a request is genuinely ambiguous.
- **Multi-provider orchestration:** Run tasks with `claude`, `gemini`, `codex` / `openai`, `cursor`, or `local` (`qwen`) with configurable fallback chains, smart session reuse, and selective MCP loading.
- **Parallelism with Git worktrees:** Execute tasks concurrently across distinct repositories and `.worktrees/` checkouts up to a global slot cap, while strictly serialising tasks that target the same checkout—with optional post-commit `rebase` and fast-forward `merge` into `main`.
- **Embedded web UI (`dusky serve`):** Single-binary Kanban board (`To Do`, `In Progress`, `Completed`) with a collapsible bottom **Attention** tray, live SSE Execution Inspector, FinOps cost modal, multi-repository management, and scheduled recurring task templates (`scheduled.json`).
- **Standing Operator Decisions (WWSD):** Distil recurring clarifications into reusable, task-agnostic rules persisted in repository or global `~/.dusky/WWSD.md`.
- **Local-first & zero cloud telemetry:** Orchestration state lives under `~/.dusky/` (outside your Git working tree) and `dusky serve` binds strictly to `127.0.0.1` by default.

## Quickstart

### 1. Install

```sh
# macOS (Homebrew — multi-arch bottles from v0.3.1; see also build from source below)
brew install velos-io/tap/dusky
```

Or build from source on macOS or Linux (Rust 1.75+):

```sh
git clone https://github.com/velos-io/dusky.git
cd dusky
make build
./target/release/dusky --help
```

> **Canonical repository:** `velos-io/dusky` is the canonical open-source repository for Dusky (earlier `*-archive` repositories are unmaintained).

### 2. Launch the web UI or run from CLI

```sh
# Start the local Kanban board & Execution Inspector on http://127.0.0.1:8787
dusky serve

# Open the bundled offline user & operations guide
dusky doc

# List queued tasks or run a task end-to-end from the terminal
dusky list
dusky --flow T1 --provider claude
```

For full provider configuration, MCP setup, Telegram notifications, and troubleshooting, run `dusky doc` or open [docs/user-guide.html](docs/user-guide.html).

## Supported Providers

| Provider flag | CLI / Backend | Notes |
| --- | --- | --- |
| `--provider claude` | Claude Code (`claude`) | Supports `--add-dir` multi-repo scoping and session reuse |
| `--provider gemini` | Gemini CLI (`gemini`) | Supports smart MCP filtering and quota-aware model selection |
| `--provider codex` / `openai` | OpenAI Codex CLI (`codex`) | Full non-interactive execution and fallback support |
| `--provider cursor` | Cursor Agent CLI (`agent`) | Supported in single-task and pipeline modes |
| `--provider local` / `qwen` | Local OpenAI-compatible / Qwen | Ideal for offline or zero-cost routine tasks |

Configure defaults and fallback chains in `.agent.env` (see [config/agent.env.example](config/agent.env.example)).

## Architecture

```text
crates/
  dusky-core/   Pure Rust domain library: flow engine, Stage 0 triage, TaskWriter,
                SQLite store, Git worktree manager, FinOps, WWSD, embedded HTTP/SSE server
  dusky-cli/    CLI binary (`dusky`): Clap commands, daemon lifecycle, timeout-enforced runner
docs/           Offline user guide (docs/user-guide.html)
config/         Reference environment configuration (config/agent.env.example)
tests/          Shell smoke and packaging regression suites
```

- **State layout:** Non-Git orchestration state (task indexes, artefacts, logs, and SQLite wall DB) defaults to `~/.dusky/{project}/{worktree}/agent-work/log`, keeping your Git repositories clean.
- **Task state model:** Each task records a broad `stage` and a detailed `status` (e.g. `IN_PROGRESS` / `VERIFY_DONE`). Initiative-scope tasks decompose into dependency-chained sibling tasks (`blocked_by`) culminating in an integration verification gate; see [assets/pipeline/skills/flow/references/task-state.md](assets/pipeline/skills/flow/references/task-state.md).

## Development & Verification

Use Rust 1.75 or later with `rustfmt` and `clippy`. Provider CLIs are only required for live execution; the test suite runs completely offline.

| Target | Behaviour |
| --- | --- |
| `make build` | Build the optimised release binary at `target/release/dusky`. |
| `make test` | Run Rust unit/integration tests and shell smoke tests. |
| `make lint` | Run `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --all-features -- -D warnings`. |
| `make clean` | Remove Cargo build artefacts. |

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-targets --all-features
```

## Documentation & Community

- **User Guide:** [docs/user-guide.html](docs/user-guide.html) (or `dusky doc`)
- **Contributing:** [CONTRIBUTING.md](CONTRIBUTING.md), [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md), and [AGENTS.md](AGENTS.md)
- **Security Policy:** [SECURITY.md](SECURITY.md)
- **Changelog:** [CHANGELOG.md](CHANGELOG.md)
- **License & Attributions:** [LICENSE](LICENSE) (Apache-2.0) and [NOTICE](NOTICE)
