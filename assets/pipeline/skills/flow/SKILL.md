---
name: flow
description: >-
  The control plane. Reads status.log and drives the task forward from wherever
  it stopped. --auto runs the remaining lifecycle unattended. --pm mode connects
  programme pipeline to feature pipeline.
---

# Flow Control Plane (/flow)

The conductor. Reads `status.log`, determines position, drives forward. Not a pipeline stage.

## Usage

```text
/flow {topic-slug}            # Show status, suggest next
/flow {topic-slug} --auto     # Run remaining stages unattended
/flow --pm {unit-path}        # Drive programme unit through feature pipeline
```

## Modes

### Default

Report current position, suggest next command.

### Auto (--auto)

Execute remaining stages in order: task → requirement → design-doc → implement → verify → code-review → hotfix → git-commit. Stop on failure.

### Programme Manager (--pm)

Drive a work unit from /requirement through git-commit. Task stage is pre-seeded by /execute.

## Implementation Steps

### STEP 1: Read Status

Parse status.log YAML. Find last completed stage. Determine next pending stage.

### STEP 2: Determine Next Stage

Follow feature pipeline order. Skip hotfix if code-review verdict is pass.

### STEP 3: Invoke Next Command

Map stage name to command. Invoke, wait, confirm status.log updated. Loop if --auto.

### STEP 4: Handle Failures

Update status.log with failure reason. Report resume instructions.

### STEP 5: Handle Completion

Report done. In --pm mode, signal back to /execute.

## Output

No unique artifacts. Orchestrates existing commands via status.log.

## Verification Checklist

- [ ] Reads status.log correctly
- [ ] Invokes right command per stage
- [ ] --auto loops through remaining stages
- [ ] --pm handles programme units

## Indexed task state

For an indexed task, read [the stage/status contract](references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
