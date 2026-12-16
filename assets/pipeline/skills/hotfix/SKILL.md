---
name: hotfix
description: >-
  Fix CRITICAL/HIGH issues fast, without a full spec/design cycle. Produces
  AC.md and DoD.md. Final stage of the feature pipeline before git-commit.
---

# Hotfix (/hotfix)

Fix CRITICAL and HIGH issues from code review fast. Read the review report, fix each item, re-verify, produce AC.md and DoD.md.

## Usage

```text
/hotfix {topic-slug}
```

## Prerequisites

- `review-{hash}.md` exists with CRITICAL or HIGH findings
- `status.log` shows `code-review.verdict: needs_fixes`

## Implementation Steps

### STEP 1: Load Review Report

Extract CRITICAL and HIGH findings. Build fix queue.

### STEP 2: Fix Each Issue

Apply fixes directly or via specialist agent. Test after each fix. Max 3 attempts per issue, then escalate.

### STEP 3: Re-verify

Full build, lint, unit tests, E2E regression.

### STEP 4: Write AC.md and DoD.md

AC.md: original requirements + review fixes applied + verification results.
DoD.md: checklist of done criteria.

### STEP 5: Update status.log

```yaml
hotfix:
  status: complete
  completed: {ISO-8601 timestamp}
  fixed: {count}
  escalated: {count}
```

## Output

| Artifact | Content |
|---|---|
| `AC.md` | Acceptance criteria with fixes |
| `DoD.md` | Definition of done checklist |

## Hands To

`git-commit`

## Verification Checklist

- [ ] All CRITICAL findings fixed
- [ ] All HIGH fixed or escalated
- [ ] Build and tests pass
- [ ] `AC.md` and `DoD.md` written

## Indexed task state

For an indexed task, read [the stage/status contract](../flow/references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
