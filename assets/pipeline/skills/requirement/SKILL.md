---
name: requirement
description: >-
  Three rounds of QA — functional, system impact, non-functional. Appends
  elaborated spec to requirement-spec.md. Second stage of the feature pipeline.
---

# Requirement Elaboration (/requirement)

Elaborate the draft from `/task` through three structured QA rounds. Each round tightens the specification from a different angle.

## Usage

```text
/requirement {topic-slug}
/requirement
```

## Prerequisites

- `requirement-spec.md` exists (created by `/task`)
- `status.log` shows `task.status: complete`

## Implementation Steps

### STEP 1: Load Draft

Read requirement-spec.md and status.log.

### STEP 2: Round 1 — Functional QA

Challenge each acceptance criterion for testability, completeness, and ambiguity. Check happy path, error path, and edge cases.

### STEP 3: Round 2 — System Impact QA

Check data model changes, API surface, dependencies, integration, and backward compatibility.

### STEP 4: Round 3 — Non-Functional QA

Check performance, security, observability, reliability, and scalability.

### STEP 5: Update requirement-spec.md

Append elaborated sections: Functional, System Impact, Non-Functional.

### STEP 6: Update status.log

```yaml
requirement:
  status: complete
  completed: {ISO-8601 timestamp}
  rounds: 3
```

## Output

| Artifact | Content |
|---|---|
| `requirement-spec.md` | Elaborated spec with three QA rounds appended |

## Hands To

`/design-doc`

## Verification Checklist

- [ ] Three QA rounds completed
- [ ] Every AC is testable
- [ ] `status.log` updated with `requirement.status: complete`

## Indexed task state

For an indexed task, read [the stage/status contract](../flow/references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
