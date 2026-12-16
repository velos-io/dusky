# Indexed task state

For tasks registered in `agent-work/log/index.json` (or the configured task index), `stage` records the broad lifecycle and `status` records the current milestone. Write both fields together in uppercase using this mapping:

| stage | status |
| --- | --- |
| `PENDING` | `BACKLOG` |
| `TASK_STARTED` | `REQUIREMENT_IN_PROGRESS`, `REQUIREMENT_DONE`, `DESIGN_IN_PROGRESS`, `DESIGN_DONE`, `DESIGN_REVIEW_IN_PROGRESS`, `DESIGN_REVIEW_DONE` |
| `IN_PROGRESS` | `IMPLEMENT_IN_PROGRESS`, `IMPLEMENT_DONE`, `VERIFY_FAIL`, `VERIFY_DONE`, `QUALITY_GATE_FAIL`, `QUALITY_GATE_PASS`, `HOTFIX_IN_PROGRESS` |
| `REVIEW_DONE` | `REVIEW_DONE`, `OBSERVATION_DONE` |
| `TASK_COMPLETED` | `CLOSED`, `TASK_COMPLETED` |
| `FAILED` | `FAILED` |
| `TIMED_OUT` | `TIMED_OUT` |

Update the matching task by `code` when a milestone starts, completes or fails, and update `last_updated` in the same atomic read-modify-write. Re-read the latest index, preserve other tasks and unrelated fields, and use the repository's locking/update mechanism when available. Never replace the index from a stale snapshot. Always preserve UTF-8 characters verbatim when serialising `index.json` (for example, pass `ensure_ascii=False` in Python `json.dump` so em-dashes and Unicode text are never escaped as `\u2014`).

- Capture a new queued task as `stage: PENDING`, `status: BACKLOG`.
- Requirement, design and design review use their corresponding `_IN_PROGRESS` and `_DONE` statuses.
- Implementation starts with `IMPLEMENT_IN_PROGRESS` and completes with `IMPLEMENT_DONE`.
- Verification records `VERIFY_DONE` or `VERIFY_FAIL`; the quality gate records `QUALITY_GATE_PASS` or `QUALITY_GATE_FAIL`. A failed gate stays in `IN_PROGRESS`; stop or enter `HOTFIX_IN_PROGRESS` according to the workflow. Do not convert a gate rejection into terminal `FAILED`.
- Record `REVIEW_DONE` or `OBSERVATION_DONE` only after that work is complete. Use `CLOSED` or `TASK_COMPLETED` only after all required gates and completion/commit evidence have been satisfied.
- Use `FAILED` for an execution failure and `TIMED_OUT` for an expired execution or input wait. Preserve the reason in the task's evidence or status log; never mark either outcome complete.
- Where no running status is listed (verification, quality gate and commit), retain the latest truthful milestone until the result is known. Do not invent a status or prematurely publish a passing result.

The YAML `status.log` remains phase evidence and keeps its existing `pending`, `in_progress`, `complete` and `failed` values. It does not replace the paired fields in the task index. Legacy broad statuses may be read for compatibility; new workflow updates use the detailed statuses above. Apply this contract only to indexed task entries, not unrelated programme indexes or arbitrary JSON files.
