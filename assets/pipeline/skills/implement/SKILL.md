---
name: implement
description: >-
  Phase-based, dependency-aware implementation. Routes each task to the right
  specialist agent. Fourth stage of the feature pipeline.
---

# Implementation (/implement)

Phase-based, dependency-aware implementation. Routes each task to the correct specialist agent.

## Usage

```text
/implement {topic-slug}
/implement {topic-slug} --phase 1
/implement {topic-slug} --all
/implement {topic-slug} --dry-run
```

## Prerequisites

- `design-{slug}.md` exists with phases
- `status.log` shows `design-doc.status: complete`

## Implementation Steps

### STEP 1: Load Design

Read design doc, status.log, and requirement-spec.md.

### STEP 2: Select Phase

Resume from next incomplete phase, or select specific phase via `--phase N`.

### STEP 3: Route to Specialist Agent

Route by component type: backend-dev, frontend-dev, cli-dev, e2e-tester, api-tester.

### STEP 4: Verify Per Task

Run tests after each task. Attempt fix (max 3) or mark blocked.

### STEP 5: Per-Phase Status

Write `phase-{N}-status.md` with task/agent/status/commit table.

### STEP 6: Update status.log

```yaml
implement:
  status: complete
  completed: {ISO-8601 timestamp}
```

## Output

| Artifact | Content |
|---|---|
| Per-phase status files | Task completion records |
| Code changes | Implementation commits |

## Hands To

`/verify`

## Verification Checklist

- [ ] All tasks attempted and routed correctly
- [ ] Tests pass per task
- [ ] `status.log` updated

## Indexed task state

For an indexed task, read [the stage/status contract](../flow/references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
