# Project state — 22 November 2026

Dusky is a working, repository-local coding-agent orchestrator with a web operations layer. It supplies a useful foundation for the Agentic Engineering Harness, but it is not yet the template-driven project platform or distributed fleet described in the project goal. The current delivery position is **local execution and lifecycle hardening, with substantial product capabilities still at the design stage**.

The two documents should be read at different levels: [project-goal.md](project-goal.md) describes the destination; [cluster-support.md](cluster-support.md) explores one future subsystem and sets a more cautious first-release boundary. Neither document, by itself, establishes that its proposed capabilities have been implemented.

This assessment uses the current working tree, [task index](../agent-work/log/index.json), task-folder evidence and recent Git history. The workspace declares version `0.2.27`; HEAD is `faf0b31`. There are existing uncommitted changes, including web-inspector work, and `project-goal.md` is currently untracked. Source observations below therefore distinguish working-tree functionality from recorded task completion. No fresh runtime qualification or release verification was performed for this documentation review.

## What the task evidence actually says

The index contains **180 distinct tasks**, numbered T1–T181 with T108 absent. This is the final-review snapshot, including T181; its latest recorded update is `2026-11-21T14:15:13Z`.

| Recorded state | Count | Evidence and interpretation |
| --- | ---: | --- |
| `stage: TASK_COMPLETED` | 80 | T1–T80. Of these, 79 retain the legacy `status: COMPLETED`; T80 uses `status: TASK_COMPLETED`. |
| `stage: TASK_STARTED`, `status: TASK_STARTED` | 100 | T81–T107 and T109–T181. Every corresponding folder contains only `requirement-spec.md` and `status.log`. |
| Archived | 79 | All 79 are recorded completed tasks. Archiving is a board/retention attribute, not a separate delivery milestone. |
| Cluster implementation task | None in this index | T108 was deliberately removed and its proposal retained in `cluster-support.md`. |

All 100 open task logs mark task capture complete, while **requirement, design, implement, verify, review and git-commit remain pending**. Their `TASK_STARTED` labels must not be read as evidence that 100 implementations are running. They are captured, unclosed requirements; the registry contains no detailed milestone progression for those entries.

Conversely, an open task does not mean the whole associated feature is absent. Many open tasks repair a failure boundary in functionality that already exists. Existing web history is real; complete provenance, filtering and recovery guarantees proposed by later tasks are not thereby delivered.

T80 provides a stronger completion example: its [status log](../agent-work/log/T80-reap-web-runners-before-reclaiming-execution-slots/status.log) records the full lifecycle, passing verification/review and commit `dd72408`; its [verification report](../agent-work/log/T80-reap-web-runners-before-reclaiming-execution-slots/verify-results.md) supplies recorded test evidence. That commit also appears in Git history. This is materially different from a captured specification alone.

The 80 completed entries are not a percentage-complete measure for the project goal. Much of that goal has no executable backlog here, while many registered tasks address local defects and operational refinements.

## What is implemented, partial or still proposed

| Capability in the project goal | Current position | Evidence / boundary |
| --- | --- | --- |
| Orchestrate existing coding agents rather than build another LLM execution loop | Implemented foundation | Provider argument builders, fallback behaviour, CLI execution and scoped phase prompts exist. See [provider.rs](../crates/dusky-core/src/provider.rs), [runner.rs](../crates/dusky-cli/src/runner.rs) and [prompts.rs](../crates/dusky-core/src/prompts.rs#L146). |
| Resumable task delivery with evidence gates | Implemented narrower workflow | The runtime executes six fixed phases: Requirement → Design → Implement → Verify → Review → Git Commit. Verification/review verdicts and commit evidence are checked. See [FlowEngine::STAGES](../crates/dusky-core/src/flow.rs#L41). |
| Configurable workflow templates with Design Review, Quality Gate and Observation as distinct phases | Not implemented as the goal describes | `StageKind` and the execution order are fixed in Rust. Detailed statuses exist for some proposed milestones, but a status name does not constitute an executable phase or a template loader. See [model.rs](../crates/dusky-core/src/model.rs#L472). |
| Local concurrency and execution ownership | Implemented foundation, still being hardened | Per-task exclusive claims, PID-based slots and owned child reaping exist. T21 and T80 are closed; multiple related correctness requirements remain open. See [claim.rs](../crates/dusky-core/src/claim.rs), [slot.rs](../crates/dusky-core/src/slot.rs) and [reaper.rs](../crates/dusky-core/src/reaper.rs). |
| Board, settings, logs, operator steering and clarification | Implemented baseline with a substantial open backlog | T69–T79 record the initial web capabilities. Current source provides these features, while T81 onward captures many validation, persistence, supervision, history and retention gaps. |
| First-class Projects and enforced discovery before task spawning | Not established in the inspected executable | `TaskEntry` is a local task record. There is no runtime Project entity or project discovery/voting/spawn state machine in the inspected modules. Agent skill conventions are useful procedural guidance, but do not establish runtime enforcement. See [model.rs](../crates/dusky-core/src/model.rs#L387) and [bundled skills](../assets/pipeline/skills/). |
| WWSD rules, proposed ADRs, challenge daemon and decision write-back | No implementation found in this repository | These are central product mechanisms in the goal, but no corresponding runtime subsystem, durable rule store or decision-review daemon was found in the inspected source and bundled assets. |
| Microstack/Datapipe engines and migration Profiles | No integration found in this repository | The goal describes external deterministic engines and transformation contracts. Current task execution invokes coding-agent providers; it does not demonstrate registered domain engines or profile-driven migration verification. This does not assess whether those engines exist elsewhere. |
| Per-call token/cost accounting and task/project FinOps rollups | Not established | Run and phase timings are present; token/cost accounting and financial rollups were not found. Execution-duration analytics are not cost attribution. See the tables in [db.rs](../crates/dusky-core/src/db.rs). |
| One authoritative, replaceable state-store interface | Partial local persistence | SQLite, `index.json`, task evidence files and `status.log` all participate in state handling. `SqliteStore` is concrete; the current traits do not supply the general task/project store interface claimed by the goal. See [db.rs](../crates/dusky-core/src/db.rs), [queue.rs](../crates/dusky-core/src/queue.rs#L231) and [traits.rs](../crates/dusky-core/src/traits.rs). |
| Per-slot isolated workspaces and microVM security boundaries | Not implemented in the inspected execution path | Web workers are ordinary processes launched with the repository as their working directory. A task claim prevents duplicate ownership of that task; it is not a separate checkout, a repository-wide editing lease or a VM sandbox. See [server.rs](../crates/dusky-core/src/server.rs#L4441). |
| Distributed scheduling, node membership, leases, journal replication and recovery | Proposal only | Local T-codes, task claims and slot PIDs are not portable cluster identities or execution grants. No coordinator/data-authority/worker protocol was found. Existing SSE serves local web telemetry, not the proposed durable worker control plane. |

Provider support deserves a qualification: multi-provider execution and model selection are real. The goal's `local → flash → best` policy, pinnable per project template and phase, is a broader contract than the existing provider fallback and `Best`/`Flash`/`Safe` selection strategies. See [PickStrategy](../crates/dusky-core/src/provider.rs#L108).

## Where the documents need to be reconciled

**The goal presents future capabilities in the present tense.** Statements about per-slot microVMs, a shared replicated database, bus leases, project templates and domain engines currently read as descriptions of the running system. They should be labelled target architecture, with the implemented baseline identified separately. `cluster-support.md` already makes that distinction explicitly.

**The workflow contracts are not the same.** The goal has eight delivery phases, whereas the executable has six and ends in Git Commit. Design Review, Quality Gate and Observation need agreed artefacts, transitions and failure rules if they are to become first-class runtime phases. Adding their names to the status vocabulary is useful preparation, not delivery of those phases.

**The cluster proposal is more conservative than the goal's bus-recovery narrative.** The goal describes electing a replacement bus host from the highest observed phase-commit sequence and automatically recovering timed-out work. `cluster-support.md` instead separates transport, placement and authority; proposes one configured data authority first; and requires explicit reconciliation for uncertain workers. Use that stricter boundary for planning. A high local sequence alone does not establish unique authority, and losing contact with a worker does not prove its agent stopped or its external effects ceased.

**Phase durability has not reached the five-part cluster contract.** The goal requires an artefact, local log update, Git commit, remote push and bus-journal entry at every phase boundary. Current resumability relies on local evidence and logs, with commit evidence at the final commit phase. There is no demonstrated atomic/recoverable protocol spanning remote pushes and an authoritative journal. That protocol must also handle a push succeeding before a journal acknowledgement fails.

**The state-store destination is not the current state model.** Before replication, decide which local records are authoritative and how task state, phase evidence, settings and history reconcile. T110 is a concrete example: it remains open, and [update_app_settings](../crates/dusky-core/src/db.rs#L1522) still calls separate per-key writes. Having SQLite does not itself make a multi-field settings save atomic, let alone an all-node configuration change.

**Four slots are an example, not the current hard scaling ceiling.** Local settings permit configurable parallelism, clamped to 1–32 in the inspected updater. The case for a cluster should rest on capacity, capability placement, collaboration or failure-domain requirements rather than merely needing a fifth slot.

**Hashes need a narrower claim.** The goal's `inputHash` is a proposed migration contract. Existing specification hashes help detect changed task inputs and stale verification state; they are not that domain migration contract. Moreover, hash equality can establish identity or detect drift, but is not sufficient evidence of semantic equivalence across changed runtimes or infrastructure. The migration design still needs explicit behavioural contracts and verification evidence.

## What is blocking the next meaningful step

The immediate constraint is not a missing messaging transport. It is the combination of unresolved local execution guarantees and missing product-level abstractions.

Several open requirements sit directly on boundaries that a cluster would depend upon:

| Area | Representative captured work | Why it matters |
| --- | --- | --- |
| Ownership, supervision and lifecycle changes | T82–T88, T98 | A remote scheduler cannot safely build on ambiguous starts, pauses, claims or slot publication. |
| Execution identity and durable evidence | T91–T93, T100–T101 | Accepted results must belong to the correct run and have durable, attributable evidence. |
| Queue eligibility and repository context | T103, T106 | Placement must not block independent eligible work or execute against the wrong checkout. |
| Atomic configuration | T110 | A committed command must not leave a partially applied configuration. |
| Persistence, retention and run-history recovery | T118 onward, including T150, T158–T160 and T165 | Observability must distinguish missing, failed, interrupted and completed outcomes honestly. |

These are prioritisation examples, not a recommendation to finish all 100 tasks before advancing the product. History filters and inspector refinements should not automatically outrank ownership, evidence and state correctness. The growing web-operations backlog is valuable, but completing it alone will not deliver Projects, templates, WWSD, domain engines or FinOps.

## Recommended direction

1. **Reconcile the product baseline and target.** Keep `project-goal.md` as the vision, mark proposed mechanisms clearly, and resolve its workflow, isolation, state and failover differences with `cluster-support.md`. Record the consequential choices rather than treating prose as accepted design.
2. **Qualify the local execution kernel.** Prioritise the open requirements affecting task ownership, process lifetime, run identity, evidence, queue progress and atomic state. Close them with the same kind of implementation, verification and commit evidence recorded for T80. Reconcile task labels from evidence rather than assuming `TASK_STARTED` means implementation progress.
3. **Prove a configurable workflow and a first-class Project locally.** Demonstrate one project going from discovery and approved strategy to dependency-ordered tasks, with explicit phase contracts and protected execution workspaces. This establishes the product model before distributing it. WWSD/ADR, domain-engine and cost contracts should have explicit scope and milestones rather than remaining implied capabilities.
4. **If cross-machine execution is the next validated need, use the bounded first release in `cluster-support.md`.** Prove two workers, one fixed data authority, portable project/task/attempt identities, pinned source, isolated workspaces, idempotent commands and reconnect reconciliation. Keep automatic leader failover and transparent running-task reassignment outside that first claim.

My position is that the foundation is substantial and worth preserving, but the next transition must be deliberate: from a locally useful agent runner with operational controls to a governed workflow platform. Clustering is an extension of that platform, not evidence that its missing workflow and decision contracts already exist. The repository is ready to prioritise and design that transition; the current evidence does not yet support describing the full harness or a high-availability fleet as delivered.

This assessment does not create implementation tasks, change task states or select a consensus library. It preserves the cluster document's explicit requirement to settle scope and authority boundaries before turning its work packages into a backlog.
