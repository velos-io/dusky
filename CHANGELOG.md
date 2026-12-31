# Changelog

All notable changes to Dusky are documented in this file.

## Unreleased

### Added
- **JIT prerequisite queue & permissive enqueue (`T9`, `T369`–`T376`):** Allows queueing tasks regardless of prerequisite state (`queue_only` modal option and `· awaiting deps` badge), enforces `blocked_by` at JIT dequeue while letting ready tasks behind blocked heads dispatch, prioritizes prerequisite hold reasons, and enriches start/board responses with dependency metadata.
- **System-wide quota pause & resume (`T11`):** Adds a durable workspace quota latch (`GET /api/system/quota-status`, `POST /api/system/quota-pause`, `POST /api/system/quota-resume`) that terminates running workers for paused providers without marking tasks failed, snapshots and re-enqueues interrupted work for automatic resume, and supports Phase 1 local hour windows plus Phase 2 FinOps CLI quota probes for Gemini and Cursor.
- **Task agent execution history (`T10`):** Records provider and model invocations per stage in SQLite and `status.log`, surfaced in the Execution Inspector.
- **Unified `TaskControlPlane` (`T7`, `T8`):** Extracts `TaskControlPlane` and `LocalControlPlane` across HTTP server, CLI `serve`, and Telegram intake.

## v0.3.1 (2026-12-29)

### Added
- **Multi-arch GitHub Release binaries** from CI for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, and `aarch64-unknown-linux-gnu`.
- **Homebrew tap sync** for all published bottles when `VELOS_GITHUB_TOKEN` is configured on the release workflow.

### Changed
- **First source-aligned public `main`:** Full OSS tree on `velos-io/dusky` with green CI on macOS and Linux (`v0.3.0` release remains the binaries-first anchor tag).

### Fixed
- CI runner images (`macos-latest` / `macos-15-intel`), Rust 1.101 Clippy findings, and Unix command timeout handling (`bounded_cmd` process groups).

## v0.3.0 (2026-12-28)

### Added
- **Public Apache-2.0 source release on `velos-io/dusky`:** Consolidated source, CI, and binary releases into the canonical `velos-io/dusky` repository (superseding archived `dusky-cli-archive` and `dusky-release-archive`).
- Root Apache-2.0 `LICENSE`, `NOTICE`, `SECURITY.md`, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `CHANGELOG.md`, GitHub issue/PR templates, and GitHub Actions CI (`.github/workflows/ci.yml` on macOS + Linux).
- Single-repo release and verification tooling (`make dist`, `scripts/local-release-verify.sh`, `scripts/resolve-release-repo.sh`, updated `.github/workflows/release.yml`).

### Changed
- **Binaries-first cutover:** The `v0.3.0` GitHub Release and `velos-io/homebrew-tap` formula (`aarch64-apple-darwin` Apple Silicon bottle) were published prior to full source on `main`; Intel macOS and Linux multi-arch CI binaries will follow in `v0.3.1`.
- Untracked machine-specific `agent-work` symlink and hardened `.gitignore` against local `.agent.env` / `.env*` secrets and scratch artefacts.
- Removed remaining legacy `orca.db` and `orca-serve.pid` references and retired stale internal `docs/project-state.md`.
- Expanded `README.md` with quickstart, platform availability notes, feature overview, provider table, and architecture summary.
- Refactored `dusky-core`, embedded server/UI, `dusky-cli`, and test suites for self-documenting clarity and hermetic offline `cargo test` execution.

## v0.2.68 (2026-12-24)

### Added
- **Stage 0 task-profile router (`T354`):** Routes tasks into `answer`, `research`, `quick_fix`, `feature`, or `initiative` with an ambiguity `ATTN` clarification gate and `+ New Task` Mode selector (`Auto` default).
- **Attention bottom drawer (`T356`):** Replaced the permanent Blocked swimlane with a collapsible bottom-right `Attention (N)` drawer, reclaiming full 3-column board width.
- **WWSD principle synthesis (`T357`):** Distils promoted Q&A decisions into task-agnostic reusable rules with an editable preview modal and Repo vs Global scope.
- **Default Add & Retry on blocked commentary (`T355`):** One-click commentary + retry when commenting on a blocked task.
- **Canonical `TaskWriter` (`T358`):** Consolidated task creation paths behind a single writer entrypoint.

### Fixed & Hardened
- Fixed `ReferenceError` in the Scheduled Tasks modal (`T359`).
- Introduced `UnixPid` and unified `FileLockGuard` (`T360`), timeout-enforced `bounded_cmd` for `git`/`ps` (`T361`), typed `StoreMutationError` (`T362`), modularised `server/` with instance-scoped `ExecutionCoordinator` (`T363`), and eliminated ambient `set_var` races in tests (`T364`).

## v0.2.60 – v0.2.67 (2026-12-22 – 2026-12-24)

- Externalised non-Git orchestration state and wall DB to `~/.dusky/{project}/{worktree}/agent-work/log` (`T324`).
- Added Git worktree management (`.worktrees/` + `.gitignore` guard), per-worktree mutual exclusion, post-commit `rebase` + fast-forward `merge`, and archive-style merged-worktree retention cleanup (`T325`–`T329`).
- Hardened loopback-only default bind, TCP peer provenance, and admission rate limiting (`T330`–`T331`).
- Decomposed `server.rs`, `db.rs`, and `dusky-cli/src/main.rs` into focused submodules (`T332`–`T353`).

## v0.2.50 – v0.2.59 (2026-12-18 – 2026-12-22)

- Added multi-repository registry, aggregated board, per-repo SQLite isolation, and multi-select repo scope (`T306`–`T314`).
- Added scheduled recurring task templates with `scheduled.json` sync and DB-wipe bootstrap (`v0.2.58`).
- Unified single-slot admission policy across repo-scoped and unscoped queues and surfaced queue hold reasons (`T316`–`T323`).
