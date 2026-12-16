---
name: design-doc
description: >-
  Orchestrate TA, diagram, and dev agents into a full technical design.
  Produces design-{slug}.md, design-components/, and diagrams.
  Third stage of the feature pipeline.
---

# Design Document (/design-doc)

Orchestrate TA, Diagram, and Dev agents to produce a comprehensive technical design from the elaborated requirement.

## Usage

```text
/design-doc {topic-slug}
```

## Prerequisites

- `requirement-spec.md` fully elaborated
- `status.log` shows `requirement.status: complete`

## Implementation Steps

### STEP 1: Load Elaborated Spec

Read requirement-spec.md and status.log.

### STEP 2: Technical Architect Agent

Delegate to `ta` agent for architecture, API design, data model, service layer, phases, and trade-offs.

### STEP 3: Diagram Agent

Delegate to `diagram` agent for system architecture, ER, sequence, and component diagrams. Save to `design-components/`.

### STEP 4: Dev Agent Validation

Delegate to relevant dev agents (backend-dev, frontend-dev, cli-dev) to validate feasibility against existing codebase.

### STEP 5: Assemble Design Document

Create `design-{slug}.md` combining TA output, diagrams, dev validation, and implementation phases.

### STEP 6: Update status.log

```yaml
design-doc:
  status: complete
  completed: {ISO-8601 timestamp}
  phases: {count}
```

## Output

| Artifact | Content |
|---|---|
| `design-{slug}.md` | Full technical design |
| `design-components/` | Diagrams and supporting files |

## Hands To

`/implement`

## Verification Checklist

- [ ] Design doc with all sections
- [ ] Diagrams in `design-components/`
- [ ] Dev agents validated feasibility
- [ ] `status.log` updated

## Indexed task state

For an indexed task, read [the stage/status contract](../flow/references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
