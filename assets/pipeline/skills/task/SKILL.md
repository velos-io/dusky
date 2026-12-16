---
name: task
description: >-
  Capture the what and why of a task, do discovery first. Produces
  requirement-spec.md and status.log. Entry point for the feature pipeline.
---

# Task Capture (/task)

Capture the what and why of a feature or change. Do discovery first — understand the problem space, identify stakeholders, and document the intent. Entry point for the feature pipeline.

## Usage

```text
/task {topic-slug}
/task "description of the change"
```

## Implementation Steps

### STEP 1: Identify Topic

Derive or accept a topic slug. Register in `agent-work/log/index.json` — read existing entries, find highest `T{N}` code, assign `T{N+1}`, add entry with `{ code, slug, description, stage: "PENDING", status: "BACKLOG", created, last_updated }`. Create working directory at `agent-work/log/{code}-{slug}/`. Resume from existing state if directory exists.

### STEP 2: Discovery

Understand the problem space: business goal, user story, affected codebase, constraints, stakeholders.

### STEP 3: Write requirement-spec.md

Create `agent-work/log/{code}-{slug}/requirement-spec.md` with What, Why, Discovery (current state, affected components, constraints), draft acceptance criteria, and open questions.

### STEP 4: Write status.log

Create `agent-work/log/{code}-{slug}/status.log` as YAML with `task.status: complete` and all subsequent stages pending.

## Output

| Artifact | Content |
|---|---|
| `requirement-spec.md` | Task description with discovery findings |
| `status.log` | YAML state file with `task` marked complete |

## Hands To

`/requirement`

## Verification Checklist

- [ ] `requirement-spec.md` exists with What, Why, Discovery
- [ ] `status.log` exists with `task.status: complete`

## Indexed task state

For an indexed task, read [the stage/status contract](../flow/references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
