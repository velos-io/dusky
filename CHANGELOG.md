# Changelog

All notable changes to Dusky are documented in this file.

## Unreleased

### Added
- Root Apache-2.0 `LICENSE`, `NOTICE`, `SECURITY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, and GitHub Actions CI workflow (`.github/workflows/ci.yml` on macOS + Linux).
- GitHub issue and pull request templates.

### Changed
- Untracked machine-specific `agent-work` symlink and hardened `.gitignore` against local `.agent.env` / `.env*` secrets and scratch artefacts.
- Removed remaining legacy `orca.db` and `orca-serve.pid` references.
- Expanded `README.md` with quickstart, feature overview, provider table, and architecture summary.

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
