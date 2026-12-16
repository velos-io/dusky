---
name: verify
description: >-
  Runtime smoke test — app must run, acceptance criteria must pass, no regressions.
  Produces verify-results.md. Fifth stage of the feature pipeline.
---

# Verification (/verify)

Runtime smoke test. Build, start the app, validate acceptance criteria, check for regressions.

## Usage

```text
/verify {topic-slug}
/verify
```

## Prerequisites

- `status.log` shows `implement.status: complete`

## Implementation Steps

### STEP 1: Build Check

Run `make clean && make build && make lint`. Fix failures (max 3 attempts).

### STEP 2: Start App

Start the application stack. Wait for health checks.

### STEP 3: Realistic AC Validation

Read acceptance criteria from requirement-spec.md. Verify each realistically against the task's actual scope via automated test, API call, UI check, or data query. Separate genuine task defects from unrelated environment or sandbox constraints (such as offline isolation or documented pre-existing unrelated harness failures), and document any environment limitations transparently.

### STEP 4: Regression Check

Run unit tests and relevant E2E regression tests. Flag new task-caused failures as regressions. Only emit `verdict: fail` when substantiated with concrete task-scoped reproduction evidence (exact command, failing assertion, and root cause).

### STEP 5: Write verify-results.md

Create verification report with build/lint/startup/AC traceability, documented environment constraints, regression results, and final verdict.

### STEP 6: Update status.log

```yaml
verify:
  status: complete
  completed: {ISO-8601 timestamp}
  verdict: pass
```

## Output

| Artifact | Content |
|---|---|
| `verify-results.md` | Full verification report |

## Hands To

`/code-review`

## Verification Checklist

- [ ] Build and lint pass
- [ ] App starts
- [ ] AC validated
- [ ] No regressions
- [ ] `status.log` updated

## Indexed task state

For an indexed task, read [the stage/status contract](../flow/references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
