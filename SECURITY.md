# Security Policy

## Security Posture

Dusky orchestrates local coding agents that read files, edit code, and run tests inside authorised Git repositories. Because it executes local processes, Dusky enforces a conservative local-first security model by default:

- **Loopback-only binding:** `dusky serve` binds strictly to `127.0.0.1` unless explicitly configured otherwise, and verifies TCP peer provenance for local API calls.
- **CSRF & origin enforcement:** Mutating HTTP endpoints validate `Origin` / `Referer` against trusted origins and require explicit browser intent headers (`X-Dusky-Intent: 1`) or a configured API token.
- **Admission rate limiting:** Task-admission APIs are rate-limited per client key to prevent runaway process spawning.
- **Strict repository & worktree scoping:** Tasks record authorised repository paths and isolate per-repository SQLite state so one repository cannot read or overwrite another repository's artefacts.
- **Bounded subprocesses & safe POSIX signalling:** `dusky-core` enforces timeouts and `GIT_TERMINAL_PROMPT=0` on Git/process subprocesses, validates PIDs via `UnixPid` (`2..=i32::MAX`), and coordinates exclusive file locks via `FileLockGuard`.
- **Zero telemetry:** Dusky sends no analytics, crash reports, or usage metrics to any external server. FinOps token/cost data stays strictly in your local `~/.dusky/finops.db`.
- **Credential hygiene:** Keep secrets (such as Telegram bot tokens) in an ignored local `.agent.env` file — never commit credentials to Git.

## Supported Versions

Security fixes are applied to the latest `0.3.x` release on `main`. Earlier `0.2.x` releases are no longer supported.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report suspected vulnerabilities privately via **GitHub Security Advisories** ("Report a vulnerability" under the repository's **Security** tab), including:

1. A clear description of the vulnerability and its potential impact.
2. Minimal reproduction steps or a proof-of-concept.
3. Affected version or commit SHA.

We aim to acknowledge reports within 48 hours and coordinate a fix and disclosure timeline with you.
