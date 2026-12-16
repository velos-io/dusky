---
name: module-review
description: Conduct a language-specific code audit against pure engineering standards (Rust, Java, TypeScript), summarize findings, and offer /task creation.
---

# Module Review (/module-review)

Conduct a rigorous, language-specific code audit of a module or codebase against elite engineering standards. Disregard shell scripts, Dockerfiles, and external assets; evaluate pure language code only.

## Usage

```text
/module-review
/module-review --rust
/module-review --java
/module-review --ts
/module-review [module-path] [--rust|--java|--ts]
```

## Flags & Auto-Detection

| Flag | Language | Reference Rubric |
|---|---|---|
| `--rust` | Rust | `references/ReviewRust.md` |
| `--java` | Java | `references/ReviewJava.md` |
| `--ts`, `--typescript` | TypeScript | `references/ReviewTs.md` |

If no flag is specified, detect the target language by checking module indicator files in the current working directory or specified path:
1. **Rust**: `Cargo.toml` exists or directory contains `*.rs` files.
2. **Java**: `pom.xml`, `build.gradle`, `build.gradle.kts`, or `src/main/java` exists.
3. **TypeScript**: `tsconfig.json`, `package.json` with TS dependencies, or directory contains `*.ts`/`*.tsx` files.
4. If ambiguous or undetected, ask the user to specify `--rust`, `--java`, or `--ts`.

## Implementation Steps

### STEP 1: Load Language Rubric

Read the corresponding rubric file from the skill references using `view_file`:
- Rust: `references/ReviewRust.md`
- Java: `references/ReviewJava.md`
- TypeScript: `references/ReviewTs.md`

### STEP 2: Pure Language Audit

Audit source files against the six rubric vectors:
1. **Architectural Modularity & Boundary Discipline**
2. **API Ergonomics & Type System**
3. **Allocation / Memory Discipline**
4. **Concurrency, Mutability & Safety**
5. **Error Architecture & Observability**
6. **Specific Refactor Challenge** (identify 3 naive patterns; rewrite 1 to elite standard)

Disregard build scripts, Dockerfiles, shell scripts, and external assets unless evaluating language-native configuration directly.

### STEP 3: Produce Scannable Report

Present findings in a concise, structured report:
- Group findings by severity: `CRITICAL`, `HIGH`, `MEDIUM`, `LOW`.
- Use exact clickable file links and line ranges: `[file.ext:L10-L25](file:///path/to/file.ext#L10-L25)`.
- Deliver the **Specific Refactor Challenge** with before/after diff or elite implementation block.

### STEP 4: Offer `/task` Creation

For each actionable finding, formulate an explicit `/task` command:
```text
/task {slug} "{description}"
```
Ask the user which findings they want converted into `/task` entries in `agent-work/log/index.json`.

## Output

- Executive summary table of findings sorted by severity.
- Vector-by-vector breakdown with citations.
- Refactor Challenge code block.
- Ready-to-run `/task` commands.

## Indexed task state

For an indexed task, read [the stage/status contract](../flow/references/task-state.md) before updating the index. Publish `stage`, `status` and `last_updated` together at each milestone; preserve the existing phase-evidence format in `status.log`.
