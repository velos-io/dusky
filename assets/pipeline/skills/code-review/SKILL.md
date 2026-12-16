---
name: code-review
description: >-
  Multi-expert review of changed lines. Produces a navigable TODO report as
  review-{hash}.md. Hands to /hotfix if CRITICAL/HIGH issues found.
  Sixth stage of the feature pipeline. Also supports --standalone mode.
---

# Code Review (/code-review)

Multi-expert review of changed lines. Routes files to specialist agents, collects findings, produces a navigable TODO report sorted by severity.

## Usage

```text
/code-review {topic-slug}
/code-review --standalone
```

## Prerequisites (pipeline mode)

- `status.log` shows `verify.status: complete`

## Implementation Steps

### STEP 1: Detect Changed Files

Pipeline: `git diff main --name-only`. Standalone: `git diff --name-only`.

### STEP 2: Load Language Rubrics (`module-review` Integration) & Route to Expert Agents

For all changed source files, enforce the `/module-review` language-specific engineering rubrics before routing to specialist agents:
- **Rust (`*.rs`, `Cargo.toml`)**: Load `module-review/references/ReviewRust.md` (`lang-rust` specialist).
- **Java (`*.java`, `pom.xml`, `build.gradle*`)**: Load `module-review/references/ReviewJava.md` (`backend-dev` specialist).
- **TypeScript (`*.ts`, `*.tsx`, `tsconfig.json`)**: Load `module-review/references/ReviewTs.md` (`frontend-dev` / `backend-dev` specialist).

Audit every changed file against both functional correctness and the six `module-review` vectors:
1. **Architectural Modularity & Boundary Discipline** (visibility hygiene, crate/module boundaries)
2. **API Ergonomics & Type System** (typestate, valid-by-construction types, zero stringly-typed APIs)
3. **Allocation / Memory Discipline** (zero redundant `.clone()`, borrowed slices, pre-allocated collections)
4. **Concurrency, Mutability & Safety** (lock discipline, cancellation, zero unjustified `unsafe`)
5. **Error Architecture & Observability** (typed domain errors via `thiserror`, decoupled output sinks, zero naked `.unwrap()`/`.expect()` in production paths)
6. **Idiomatic Refactor Quality** (eliminate naive patterns and duplicated orchestration boilerplate)

### STEP 3: Collect and Sort Findings

Merge, sort by severity, deduplicate.

### STEP 4: Write review-{hash}.md

Navigable TODO report with checkboxes, sorted CRITICAL → HIGH → MEDIUM → LOW.

### STEP 5: Update status.log

```yaml
code-review:
  status: complete
  completed: {ISO-8601 timestamp}
  verdict: pass
```

## Output

| Artifact | Content |
|---|---|
| `review-{hash}.md` | Navigable TODO report |

## Hands To

- `/hotfix` if CRITICAL/HIGH found
- `git-commit` if PASS

## Verification Checklist

- [ ] Language-specific `module-review` rubric (`ReviewRust.md` / `ReviewJava.md` / `ReviewTs.md`) loaded and applied to all changed source files across all 6 engineering vectors
- [ ] All changed files reviewed
- [ ] Findings sorted by severity
- [ ] `status.log` updated

## Indexed task state

For an indexed task, read [the stage/status contract](../flow/references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
