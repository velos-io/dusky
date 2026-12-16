---
name: git-commit
description: >-
  Atomic, single-line Git commit after verification and code review pass.
  Enforces concise commit summaries: one imperative sentence, no co-authors, no padding.
---

# Git Commit (/git-commit)

Creates atomic Git commits using concise, descriptive summaries once a task passes verification and code review.

## Usage

```text
/git-commit {topic-slug}
```

## Rules & Standards

1. **Single-line commit message**: Max 72 characters where possible.
2. **Imperative, active voice**: "Add", "Fix", "Refactor" — not "Added", "Fixing", or "Adds".
3. **No co-authors or trailers**: Never add `Co-authored-by:` or AI attribution trailers.
4. **No padding**: State strictly what changed. Do not explain motivation or repeat the diff.
5. **Pre-condition**: All unit and E2E tests must pass (`verify` pass).

## Message Format

```text
<type>(<scope>): <concise action statement>
```

### Examples
- `feat(suburb-queue): queue missing suburb profiles for sequential background ingestion`
- `fix(circuit-breaker): add 10-minute backoff quarantine on HTTP 429 responses`
- `refactor(pipeline): extract sequential property search evaluation queue`

## Execution Steps

1. Stage changed project files (`git add ...`).
2. Verify staged diff (`git diff --staged --stat`).
3. Commit with single-line message: `git commit -m "<message>"`.
4. Update `status.log`:
   ```yaml
   git-commit:
     status: complete
     completed: {ISO-8601 timestamp}
     commit: {short-sha}
   ```

## Indexed task state

For an indexed task, read [the stage/status contract](../flow/references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
