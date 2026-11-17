use crate::error::{OrchestratorError, Result};
use crate::model::StageKind;
use std::fs;
use std::io::Read;
use std::path::Path;

pub struct PromptBuilder;

impl PromptBuilder {
    pub const TASK_STATE_CONTRACT: &'static str =
        include_str!("../../../assets/pipeline/skills/flow/references/task-state.md");

    pub fn resolve_prompt_spec(spec: &str, stdin_reader: &mut dyn Read) -> Result<String> {
        if spec == "-" {
            let mut buf = String::new();
            stdin_reader
                .read_to_string(&mut buf)
                .map_err(|e| OrchestratorError::Io {
                    context: "reading prompt from stdin".to_string(),
                    source: e,
                })?;
            return Ok(buf);
        }
        if let Some(path_str) = spec.strip_prefix('@') {
            return fs::read_to_string(path_str).map_err(|e| OrchestratorError::Io {
                context: format!("reading prompt file @{}", path_str),
                source: e,
            });
        }
        let candidate = Path::new(spec);
        if candidate.is_file() {
            return fs::read_to_string(candidate).map_err(|e| OrchestratorError::Io {
                context: format!("reading prompt file {}", candidate.display()),
                source: e,
            });
        }
        Ok(spec.to_string())
    }

    pub fn adhoc_notify_subject(request: &str) -> String {
        let one_line: String = request.split_whitespace().collect::<Vec<_>>().join(" ");
        if one_line.chars().count() > 200 {
            let truncated: String = one_line.chars().take(199).collect();
            format!("{}…", truncated)
        } else {
            one_line
        }
    }

    pub fn build_adhoc_prompt(request: &str, work_dir: &Path) -> String {
        let wd = work_dir.display();
        format!(
            "Read AGENTS.md first — it is the single source of truth for all conventions in this repo.\n\
Read e2e-tests/README.md for how to run Playwright tests (make e2e-test, make verify).\n\n\
Adhoc request (no inbox task file — supplied via agent.sh -p):\n\
---\n\
{request}\n\
---\n\n\
Contract:\n\
1. Fulfill the request above. Stay scoped to what was asked.\n\
2. If the work touches user-facing behavior, run the relevant e2e spec(s) or make e2e-test.\n\
3. Write {wd}/validation-steps.md with commands run and expected outcomes.\n\
4. Append a summary of what was done to {wd}/agent.log."
        )
    }

    pub fn build_task_prompt(file: &Path, work_dir: &Path) -> String {
        let f = file.display();
        let wd = work_dir.display();
        let prompt = format!(
            "Read AGENTS.md first — it is the single source of truth for all conventions in this repo.\n\
Read e2e-tests/README.md for how to run Playwright tests (@regression, make test-single).\n\
Read {f} to understand the required outcome.\n\
Check {wd}/agent.log for any progress already recorded.\n\
Check {wd}/review-feedback.md for reviewer observations from previous attempts — address every point raised.\n\n\
Contract:\n\
1. Implement the feature described in {f}. Focus only on this feature.\n\
2. Identify specific e2e-test file(s) and test name(s) covering this feature.\n\
   Run only those tests (not the full suite). If none exist, add a targeted test and run it.\n\
3. Write {wd}/validation-steps.md with:\n\
   a) Exact e2e-test file(s)/name(s) and expected pass result.\n\
   b) Runtime validation steps (commands, URLs, UI interactions, expected outcomes).\n\
4. Append a summary of what was done to {wd}/agent.log."
        );
        format!("{prompt}\n\n{}", Self::TASK_STATE_CONTRACT)
    }

    pub fn build_review_prompt(file: &Path, work_dir: &Path, verified_path: &Path) -> String {
        let f = file.display();
        let wd = work_dir.display();
        let vp = verified_path.display();
        let prompt = format!(
            "Read AGENTS.md first — it defines all quality requirements for this repo.\n\
Validate that the feature described in {f} has been correctly implemented.\n\n\
Contract:\n\
1. Read {f} for the required outcome.\n\
2. Read {wd}/validation-steps.md for test names and runtime steps.\n\
3. Run ./gradlew build -x test (or the project equivalent). Stop if build fails.\n\
4. Run only the e2e-tests named in {wd}/validation-steps.md.\n\
5. Execute runtime validation steps. Record actual vs expected for each step.\n\n\
Decision:\n\
- All pass → create empty sentinel: touch {vp}\n\
- Any failure → write {wd}/review-feedback.md with build, test, and runtime results. Do NOT create {vp}.\n\n\
Do not approve from code review alone. Approval requires passing build, named tests, and runtime evidence."
        );
        format!("{prompt}\n\n{}", Self::TASK_STATE_CONTRACT)
    }

    pub fn build_rebuttal_prompt(file: &Path, work_dir: &Path) -> String {
        let f = file.display();
        let wd = work_dir.display();
        let prompt = format!(
            "Read AGENTS.md, {f}, {wd}/review-feedback.md, and {wd}/agent.log.\n\
You are the implementer responding to reviewer feedback.\n\n\
Contract:\n\
1. Address every point in review-feedback.md with code or test changes.\n\
2. If the reviewer is wrong, explain why in {wd}/agent-rebuttal.md and make only justified changes.\n\
3. Update {wd}/validation-steps.md if validation steps changed.\n\
4. Append actions taken to {wd}/agent.log."
        );
        format!("{prompt}\n\n{}", Self::TASK_STATE_CONTRACT)
    }

    pub fn build_arbiter_prompt(
        file: &Path,
        work_dir: &Path,
        verified_path: &Path,
        bug_file: &Path,
    ) -> String {
        let f = file.display();
        let wd = work_dir.display();
        let vp = verified_path.display();
        let bf = bug_file.display();
        let prompt = format!(
            "Read AGENTS.md, {f}, {wd}/agent.log, {wd}/review-feedback.md, and {wd}/agent-rebuttal.md.\n\n\
You are the arbiter after multiple task/reviewer/rebuttal rounds.\n\n\
Decision (pick exactly one):\n\
A) Implementation is sufficient → touch {vp} and write {wd}/arbiter-decision.txt with VERDICT=approved\n\
B) Work must stop → write {wd}/arbiter-decision.txt with VERDICT=deferred and create {bf} summarizing blockers and last feedback\n\
C) One more focused attempt is needed → write {wd}/arbiter-decision.txt with VERDICT=continue and concrete instructions in {wd}/review-feedback.md\n\n\
Do not approve without evidence that build and named e2e tests would pass."
        );
        format!("{prompt}\n\n{}", Self::TASK_STATE_CONTRACT)
    }

    pub fn build_flow_stage_prompt(
        stage: StageKind,
        req_file: &Path,
        task_dir: &Path,
        base: &str,
    ) -> String {
        let rf = req_file.display();
        let td = task_dir.display();
        let slug = base.split_once('-').map(|(_, s)| s).unwrap_or(base);
        let prompt = match stage {
            StageKind::Requirement => format!(
                "Read AGENTS.md first — it defines all standards for this repository.\n\
Task Topic: {base}\n\
Spec File: {rf}\n\n\
You are executing Stage 1: Requirement Elaboration (/requirement).\n\
1. Read {rf} and perform three rigorous QA passes:\n\
   - Functional completeness and edge cases.\n\
   - System impact (services, queues, caches, data consistency).\n\
   - Non-functional requirements (performance, rate limits, failure resilience).\n\
2. Append the elaborated specification and testable acceptance criteria to {rf}.\n\
3. Create {td}/qa-spec.md if needed.\n\
4. Conclude with a clear list of acceptance criteria (AC-1, AC-2, etc.) and an explicit effort classification line (`Effort: S`, `Effort: M`, `Effort: L`, or `Effort: XL`). Mark `Effort: L` or `Effort: XL` when the task spans multiple distinct phases or subsystems that should be decomposed into smaller dependency-chained tasks."
            ),
            StageKind::Research => format!(
                "Read AGENTS.md and {rf}.\n\
Task Topic: {base}\n\n\
You are executing Conditional Stage 1.5: Focused Research (/research).\n\
This task touches unfamiliar/foreign terms, external APIs/tools, or freshness-sensitive assumptions that could be outdated.\n\
1. Identify the specific unknowns, external API contracts, library versions, or terminology raised in {rf}.\n\
2. Gather grounded, verifiable evidence (inspect local dependencies/docs first, and use web/MCP lookups only where required and available).\n\
3. Write concise, structured findings to {td}/research.md covering:\n\
   - Verified facts, version/API signatures, and sources.\n\
   - Confidence level (HIGH / MEDIUM / LOW) and any unresolved gaps.\n\
   - Concrete design constraints and pitfalls for Stage 2 (/design-doc).\n\
4. Keep {td}/research.md tightly scoped to what design and implementation actually need."
            ),
            StageKind::Design => format!(
                "Read AGENTS.md, {rf}, {td}/research.md (if present), and existing architecture in this repo.\n\
Task Topic: {base}\n\n\
You are executing Stage 2: Technical Design (/design-doc).\n\
1. Create {td}/design-{slug}.md covering:\n\
   - System architecture and component interactions.\n\
   - API schemas, request/response models, and database changes.\n\
   - Sequence diagrams and failure modes.\n\
   - How verified findings and constraints from {td}/research.md (when present) are incorporated.\n\
2. Create {td}/design-components/architecture.mermaid containing Mermaid diagrams if helpful.\n\
3. Ensure the design satisfies every acceptance criteria in {rf}."
            ),
            StageKind::Implement => format!(
                "Read AGENTS.md, {rf}, and {td}/design-{slug}.md.\n\
Task Topic: {base}\n\n\
You are executing Stage 3: Implementation (/implement).\n\
1. Implement all required production code in backend, frontend, mcp-service, or scripts.\n\
2. Write automated unit and integration tests covering the new functionality.\n\
3. Break the work into phases and record progress in {td}/phase-1-status.md, etc.\n\
4. Record validation steps and commands run in {td}/validation-steps.md."
            ),
            StageKind::Verify => format!(
                "Read AGENTS.md, {rf}, and {td}/validation-steps.md.\n\
Task Topic: {base}\n\n\
You are executing Stage 4: Verification (/verify).\n\
Perform a realistic, evidence-based verification scoped directly to this task's acceptance criteria:\n\
1. Run build checks relevant to this repository (e.g. cargo check --workspace, make build, ./gradlew build -x test, npm run build).\n\
2. Run strict lint checks:\n\
   - For Rust projects, run cargo clippy --workspace --all-targets --all-features -- -D warnings (0 warnings).\n\
   - For other projects, run configured linters with 0 warnings.\n\
3. Execute automated and runtime tests covering this task's acceptance criteria and affected modules.\n\
4. Evaluate realism before deciding PASS vs FAIL:\n\
   - Check each acceptance criterion in {rf} directly against what was implemented and what can be verified in this environment.\n\
   - Clearly separate genuine task regressions or unmet acceptance criteria from unrelated environment/sandbox constraints (such as offline network isolation, unavailable external credentials, or documented pre-existing unrelated harness failures).\n\
   - Do not fail the verification gate blindly on unrelated pre-existing noise, minor cosmetic differences, or non-breaking warnings; fix small task issues directly or document environment limitations transparently alongside direct verification evidence.\n\
   - Only emit verdict: FAIL when you can substantiate a real defect or unmet acceptance criterion caused by this task with concrete reproduction evidence (exact command, failing assertion, and task-scoped root cause).\n\
5. Write {td}/verify-results.md with the verification test matrix, acceptance-criteria traceability, any documented environment constraints, and final verdict: PASS or FAIL."
            ),
            StageKind::Review => format!(
                "Read AGENTS.md, {rf}, and git diff of changed files.\n\
Task Topic: {base}\n\n\
You are executing Stage 5: Code Review (/code-review).\n\
1. Perform multi-expert review across all changed files (correctness, performance, security, maintainability).\n\
2. Write {td}/review-report.md with findings sorted by severity (CRITICAL, HIGH, MEDIUM, LOW) and explicit verdict: PASS or FAIL."
            ),
            StageKind::Observation => format!(
                "Read AGENTS.md, {rf}, {td}/verify-results.md (if present), {td}/review-report.md (if present), and any design docs or ADRs for this task.\n\
Task Topic: {base}\n\n\
You are executing Stage 5.5: Post-Review Observation (/observation).\n\
1. Synthesise non-blocking observations, deferred edge cases, technical debt, or architectural/ADR follow-ups surfaced during verification, code review, or design.\n\
2. Write concise, structured observations to {td}/observation.md (grouping items by source: Verify, Review, ADR/Design, with severity and rationale).\n\
3. If no noteworthy observations exist, record a brief 'No follow-up observations' note in {td}/observation.md."
            ),
            StageKind::Commit | StageKind::Task => format!(
                "Read AGENTS.md, {rf}, and git status.\n\
Task Topic: {base}\n\n\
You are executing Stage 6: Git Commit (/git-commit).\n\
1. Review git status and git diff. Ensure only intended files for this task are staged.\n\
2. Confirm that all automated tests and lints pass cleanly with zero errors and zero warnings.\n\
3. Stage files and create an atomic, single-line Git commit:\n\
   - Enforce brevity: one imperative sentence under 72 characters, active voice, no filler, no co-authors or trailers.\n\
4. Extract the short commit hash: git rev-parse --short HEAD.\n\
5. Record the commit hash in {td}/status.log under the git-commit stage:\n\
git-commit:\n\
  status: complete\n\
  hash: \"<short-hash>\"\n\
  completed: \"<timestamp>\""
            ),
        };
        let running = stage.task_status(true);
        let completed = stage.task_status(false);
        format!(
            "{prompt}\n\n{}\n\nTask index: {}/index.json; task code: {}.\nCurrent pair: stage={}, status={}. Successful completion pair: stage={}, status={}. Publish a successful pair only after this phase's evidence and gates pass.",
            Self::TASK_STATE_CONTRACT,
            task_dir.parent().unwrap_or(task_dir).display(),
            base.split_once('-').map(|(code, _)| code).unwrap_or(base),
            running.stage().as_str(), running.as_str(),
            completed.stage().as_str(), completed.as_str(),
        )
    }
    /// Prepends explicit working directory and repository folder boundaries at the top of a flow stage prompt.
    pub fn append_repository_scope(
        prompt: &mut String,
        primary_repo: &Path,
        target_repos: &[String],
    ) {
        let mut scoped: Vec<String> = Vec::new();
        let primary_str = primary_repo.to_string_lossy().to_string();
        if target_repos.is_empty() {
            scoped.push(primary_str.clone());
        } else {
            for r in target_repos {
                let trimmed = r.trim();
                if !trimmed.is_empty() && !scoped.iter().any(|s| s == trimmed) {
                    scoped.push(trimmed.to_string());
                }
            }
            if scoped.is_empty() {
                scoped.push(primary_str.clone());
            }
        }
        let mut header = String::from("## Authorised Repository Scope\n");
        header.push_str(&format!("Working Directory: `{primary_str}`\n"));
        header.push_str(
            "STRICT BOUNDARY: Restrict all file reads, design documents, diagrams, edits, test executions, and git commits strictly to the following authorised repository directory(ies). Do NOT read, reference, or reuse design documents, diagrams, or code from any other repository on disk:\n",
        );
        for (idx, repo_path) in scoped.iter().enumerate() {
            if idx == 0 {
                header.push_str(&format!("- `{repo_path}` (primary repository)\n"));
            } else {
                header.push_str(&format!("- `{repo_path}` (additional scoped repository)\n"));
            }
        }
        if scoped.len() > 1 {
            header.push_str(
                "When committing in the git-commit stage, commit changes cleanly in each modified scoped repository and verify all scoped repositories have a clean working tree.\n",
            );
        }
        header.push('\n');
        prompt.insert_str(0, &header);
    }

    /// Appends mode-specific instructions for the post-review `observation` stage.
    pub fn append_observation_mode_instructions(
        prompt: &mut String,
        mode: crate::model::ObservationMode,
        index_path: &Path,
    ) {
        match mode {
            crate::model::ObservationMode::Off => {}
            crate::model::ObservationMode::WriteOnly => {
                prompt.push_str(
                    "\n\n## Observation Mode: Write Only (`write-only`)\n\
Record your findings strictly in `observation.md`. Do NOT create new tasks or modify `index.json` for follow-up items.",
                );
            }
            crate::model::ObservationMode::CreateTasks => {
                prompt.push_str(&format!(
                    "\n\n## Observation Mode: Create Follow-Up Tasks (`create-tasks`)\n\
After writing `observation.md`, if verification (`verify-results.md`), code review (`review-report.md`), or design/ADR notes surfaced substantive follow-up work (technical debt, deferred edge cases, or architectural follow-ups):\n\
1. Register each actionable follow-up as a new `PENDING` task in `{}` (using the next sequential `T<N>` code and preserving UTF-8 verbatim, e.g. `ensure_ascii=False` in Python).\n\
2. Scaffold its task folder (`<active_dir>/T<N>-<slug>/requirement-spec.md` and `status.log`).\n\
3. List all created task codes in `observation.md`. If no follow-up tasks are warranted, state why in `observation.md` without modifying `index.json`.",
                    index_path.display()
                ));
            }
        }
    }

    /// One-shot answer profile: knowledge response only (no git commit).
    pub fn build_answer_profile_prompt(req_file: &Path, task_dir: &Path, base: &str) -> String {
        let rf = req_file.display();
        let td = task_dir.display();
        format!(
            "Read the task specification at {rf}.\n\
Task: {base}\n\n\
You are executing the **answer** profile (one-shot knowledge response).\n\
1. Answer the user's question directly and concisely using your reasoning; do not open a git commit or modify application code.\n\
2. Write the full response to {td}/answer.md using clear headings and bullet points where helpful.\n\
3. Do not create or update requirement, design, or verification artefacts beyond answer.md."
        )
    }

    /// Research profile terminal stage (`research-report.md`).
    pub fn build_research_profile_prompt(req_file: &Path, task_dir: &Path, base: &str) -> String {
        let rf = req_file.display();
        let td = task_dir.display();
        format!(
            "Read {rf} and any local context strictly required to scope the investigation.\n\
Task: {base}\n\n\
You are executing the **research** profile.\n\
1. Produce a structured research report with verified facts, sources, confidence (HIGH/MEDIUM/LOW), and open gaps.\n\
2. Write findings to {td}/research-report.md (not research.md).\n\
3. Do not implement code or run git-commit; this task completes when research-report.md is written."
        )
    }

    /// Builds an ultra-lightweight, stateless Stage 0 effort-triage prompt (~300-500 input tokens).
    /// Instructs the model not to inspect files or call tools and to reply with a compact JSON object.
    pub fn build_triage_prompt(spec_excerpt: &str) -> String {
        let trimmed = spec_excerpt.trim();
        let capped: String = if trimmed.chars().count() > 1500 {
            trimmed.chars().take(1500).collect()
        } else {
            trimmed.to_string()
        };
        format!(
            "Classify this task into exactly one profile and whether clarification is required before work starts.\n\
Rules:\n\
- Do NOT read files, explore the codebase, or run any tools/commands.\n\
- Reply ONLY with a single compact JSON object (no prose before or after):\n\
{{\"task_kind\": \"answer\"|\"research\"|\"quick_fix\"|\"feature\"|\"initiative\", \"effort\": \"XS\"|\"S\"|\"M\"|\"L\"|\"XL\", \"needs_browser\": true|false, \"needs_repo\": true|false, \"needs_clarification\": true|false, \"clarifying_questions\": [], \"rationale\": \"<max 20 words>\"}}\n\
- task_kind guide: answer = knowledge-only (no repo); research = investigation/report; quick_fix = small targeted code change; feature = full SDLC-worthy change; initiative = multiple chained deliverables (decompose).\n\
- Set needs_clarification true with 1–3 clarifying_questions only when intent, target, or expected behaviour is genuinely missing (not for details discoverable in-repo).\n\
- Set needs_browser true only when web/browser evidence is required; needs_repo false when the task needs no codebase access.\n\n\
Task:\n{capped}"
        )
    }

    /// Builds the prompt for decomposing a big-ticket task into a validated DAG of sibling tasks.
    pub fn build_decomposition_prompt(
        req_file: &Path,
        task_dir: &Path,
        base: &str,
        reasons: &[String],
    ) -> String {
        let rf = req_file.display();
        let td = task_dir.display();
        let reason_summary = if reasons.is_empty() {
            "big-ticket initiative".to_string()
        } else {
            reasons.join("; ")
        };
        format!(
            "Read AGENTS.md and {rf} first.\n\
Parent Task: {base}\n\
Decomposition Trigger: {reason_summary}\n\n\
You are executing the Decomposition Planning stage for a big-ticket initiative.\n\
Do NOT implement code or modify `index.json` directly — `dusky` will validate and materialise the sibling tasks atomically from your plan.\n\n\
Deliverables:\n\
1. Write `{td}/epic-spec.md` summarising architectural boundaries, risks, and effort rationale.\n\
2. Write `{td}/PLAN.md` describing the ordered sibling work units and their dependency graph.\n\
3. Write `{td}/epic-plan.json` containing valid UTF-8 JSON matching this exact schema:\n\
```json\n\
{{\n\
  \"effort\": \"L\",\n\
  \"rationale\": \"Why this initiative warrants decomposition\",\n\
  \"tasks\": [\n\
    {{\n\
      \"id\": \"c1\",\n\
      \"slug\": \"short-kebab-slug\",\n\
      \"title\": \"Imperative task title\",\n\
      \"priority\": \"HIGH\",\n\
      \"effort\": \"M\",\n\
      \"description\": \"Concise scope summary\",\n\
      \"depends_on\": [],\n\
      \"is_verify_task\": false,\n\
      \"entry_criteria\": [\"Prerequisite condition\"],\n\
      \"exit_criteria\": [\"Verifiable outcome\"]\n\
    }},\n\
    {{\n\
      \"id\": \"c2\",\n\
      \"slug\": \"verify-end-to-end-initiative\",\n\
      \"title\": \"Verify end-to-end integration of the initiative\",\n\
      \"priority\": \"HIGH\",\n\
      \"effort\": \"S\",\n\
      \"description\": \"Validate all sibling changes together end-to-end\",\n\
      \"depends_on\": [\"c1\"],\n\
      \"is_verify_task\": true,\n\
      \"entry_criteria\": [\"All implementation siblings complete\"],\n\
      \"exit_criteria\": [\"Full lint, tests, and integration checks pass\"]\n\
    }}\n\
  ]\n\
}}\n\
```\n\n\
Strict Plan Rules:\n\
- Between 2 and {} child tasks total.\n\
- Unique non-empty `id` and `slug` for every task.\n\
- `depends_on` must reference local `id`s and form a strictly acyclic DAG (independent work may run in parallel).\n\
- Include at least one terminal integration verification task (`\"is_verify_task\": true`) that directly or transitively depends on every non-verify task.",
            crate::model::MAX_DECOMPOSITION_CHILDREN
        )
    }

    /// Appends verified workspace tree fingerprint context for `review` and `git-commit` stages.
    ///
    /// When `matches_verified_tree` is `true`, instructs `git-commit` to skip redundant build/lint/test
    /// re-runs because the workspace tree is byte-identical to the passing `verify` snapshot.
    /// When `false`, warns that repository files changed after `verify` PASS and full checks are required.
    pub fn append_verified_tree_context(
        prompt: &mut String,
        stage: StageKind,
        verified_hash: &str,
        current_hash: Option<&str>,
        matches_verified_tree: bool,
    ) {
        match (stage, matches_verified_tree) {
            (StageKind::Commit, true) => {
                prompt.push_str(&format!(
                    "\n\n## Verified Workspace Tree Evidence\n\
The repository working tree fingerprint matches the passing Stage 4 (verify) snapshot (`{verified_hash}`).\n\
No source, test, or configuration files have changed since verification passed.\n\
Skip redundant build, lint, and test re-runs; proceed directly to reviewing `git status` / `git diff`, staging intended files, and creating the atomic commit."
                ));
            }
            (StageKind::Commit, false) => {
                let current_desc = current_hash.unwrap_or("unavailable");
                prompt.push_str(&format!(
                    "\n\n## Stale Verification Warning\n\
Repository files changed after Stage 4 (verify) passed (verified: `{verified_hash}`, current: `{current_desc}`).\n\
Do NOT skip verification checks: re-run build, lint, and affected tests before staging and committing."
                ));
            }
            (StageKind::Review, true) => {
                prompt.push_str(&format!(
                    "\n\n## Verified Workspace Tree Evidence\n\
The workspace tree fingerprint matches the passing Stage 4 (verify) snapshot (`{verified_hash}`).\n\
Do not re-run build or test suites unless you make code edits during review."
                ));
            }
            (StageKind::Review, false) => {
                let current_desc = current_hash.unwrap_or("unavailable");
                prompt.push_str(&format!(
                    "\n\n## Stale Verification Notice\n\
Repository files changed after Stage 4 (verify) passed (verified: `{verified_hash}`, current: `{current_desc}`)."
                ));
            }
            _ => {}
        }
    }

    pub fn append_steering_commentary(
        prompt: &mut String,
        commentary: &[crate::db::PhaseCommentaryRecord],
    ) {
        if commentary.is_empty() {
            return;
        }
        prompt.push_str("\n\n### Operator Steering Guidance\n");
        prompt
            .push_str("The operator provided the following steering directives for this phase:\n");
        for entry in commentary {
            prompt.push_str(&format!("- [{}] {}\n", entry.author, entry.commentary));
        }
        prompt.push_str(
            "Ensure that your design and implementation strictly adhere to all operator directives above.\n",
        );
    }

    /// Prepend the user/operator's comment as the highest-priority instruction at the top of the prompt,
    /// and reinforce it at the bottom.
    pub fn apply_user_commentary(
        prompt: &mut String,
        commentary: &[crate::db::PhaseCommentaryRecord],
    ) {
        if commentary.is_empty() {
            return;
        }

        let mut banner = String::new();
        banner.push_str(
            "================================================================================\n",
        );
        banner.push_str("CRITICAL USER INSTRUCTION (HIGHEST PRIORITY)\n");
        banner.push_str(
            "================================================================================\n",
        );
        banner.push_str(
            "The user/operator has provided the following directive(s) for this task execution.\n",
        );
        banner.push_str("THIS IS THE MOST IMPORTANT INSTRUCTION FOR THIS PHASE.\n");
        banner.push_str(
            "You MUST prioritize and satisfy this directive above all standard defaults:\n\n",
        );
        for entry in commentary {
            let phase_info = if entry.target_phase.eq_ignore_ascii_case("any")
                || entry.target_phase.eq_ignore_ascii_case("all")
                || entry.target_phase.is_empty()
            {
                String::new()
            } else {
                format!(" (target phase: {})", entry.target_phase)
            };
            banner.push_str(&format!(
                "- [{}]{}: {}\n",
                entry.author,
                phase_info,
                entry.commentary.trim()
            ));
        }
        banner.push_str(
            "\nEnsure that every requirement, design decision, implementation detail, and\n",
        );
        banner.push_str("verification step strictly complies with the user instruction above.\n");
        banner.push_str(
            "================================================================================\n\n",
        );

        *prompt = format!("{}{}", banner, prompt);
        Self::append_steering_commentary(prompt, commentary);
    }

    /// Prepend standing "What Would Self Do?" (`~/.dusky/wwsd`) guidance to a stage prompt.
    /// Call before `apply_user_commentary` so task-specific operator commentary retains top priority.
    pub fn apply_wwsd_guidance(prompt: &mut String, guidance: &str) {
        let trimmed = guidance.trim();
        if trimmed.is_empty() {
            return;
        }
        let section = format!(
            "### What Would Self Do? (WWSD — Standing Operator Preferences)\n\
             The operator maintains standing personal defaults in `~/.dusky/wwsd`.\n\
             Apply these preferences automatically unless explicitly overridden by task-specific instructions above:\n\n\
             {trimmed}\n\n\
             ---\n\n"
        );
        *prompt = format!("{section}{prompt}");
    }

    /// Parse markdown commentary content (such as task commentary.md) into PhaseCommentaryRecord items.
    pub fn parse_commentary_file(
        task_code: &str,
        phase: &str,
        content: &str,
    ) -> Vec<crate::db::PhaseCommentaryRecord> {
        let mut records = Vec::new();
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return records;
        }

        if trimmed.contains("### [") {
            let mut current_header: Option<(String, String, String)> = None;
            let mut current_body = String::new();
            let mut id = 1i64;

            for line in trimmed.lines() {
                if let Some(rest) = line.strip_prefix("### [") {
                    if let Some((created_at, target_phase, author)) = current_header.take() {
                        let text = current_body.trim().to_string();
                        if !text.is_empty() {
                            let matches_phase = target_phase.eq_ignore_ascii_case("any")
                                || target_phase.eq_ignore_ascii_case("all")
                                || target_phase.is_empty()
                                || target_phase.eq_ignore_ascii_case(phase);
                            if matches_phase {
                                records.push(crate::db::PhaseCommentaryRecord {
                                    id,
                                    task_code: task_code.to_string(),
                                    target_phase,
                                    commentary: text,
                                    author,
                                    created_at,
                                    consumed: false,
                                });
                                id += 1;
                            }
                        }
                        current_body.clear();
                    }

                    if let Some(close_bracket) = rest.find(']') {
                        let ts = rest[..close_bracket].trim().to_string();
                        let meta = &rest[close_bracket + 1..];
                        let mut target = "any".to_string();
                        let mut author = "operator".to_string();

                        if let Some(t_idx) = meta.find("Target:") {
                            let after_t = &meta[t_idx + 7..];
                            if let Some(by_idx) = after_t.find("(by ") {
                                target = after_t[..by_idx].trim().to_string();
                                let after_by = &after_t[by_idx + 4..];
                                if let Some(end_paren) = after_by.find(')') {
                                    author = after_by[..end_paren].trim().to_string();
                                }
                            } else {
                                target = after_t.trim().to_string();
                            }
                        }
                        current_header = Some((ts, target, author));
                    }
                } else if current_header.is_some() {
                    current_body.push_str(line);
                    current_body.push('\n');
                }
            }

            if let Some((created_at, target_phase, author)) = current_header {
                let text = current_body.trim().to_string();
                if !text.is_empty() {
                    let matches_phase = target_phase.eq_ignore_ascii_case("any")
                        || target_phase.eq_ignore_ascii_case("all")
                        || target_phase.is_empty()
                        || target_phase.eq_ignore_ascii_case(phase);
                    if matches_phase {
                        records.push(crate::db::PhaseCommentaryRecord {
                            id,
                            task_code: task_code.to_string(),
                            target_phase,
                            commentary: text,
                            author,
                            created_at,
                            consumed: false,
                        });
                    }
                }
            }
        }

        if records.is_empty() && !trimmed.is_empty() {
            records.push(crate::db::PhaseCommentaryRecord {
                id: 1,
                task_code: task_code.to_string(),
                target_phase: "any".to_string(),
                commentary: trimmed.to_string(),
                author: "operator".to_string(),
                created_at: String::new(),
                consumed: false,
            });
        }

        records
    }

    /// Load active commentary for a task and phase, consulting SQLite first and falling back to commentary.md.
    pub fn load_active_commentary(
        task_code: &str,
        stage: StageKind,
        task_dir: &Path,
        db: Option<&crate::db::SqliteStore>,
    ) -> Vec<crate::db::PhaseCommentaryRecord> {
        let mut records = Vec::new();
        if let Some(store) = db {
            if let Ok(db_records) = store.query_unconsumed_commentary(task_code, stage.as_str()) {
                records.extend(db_records);
            }
        }

        if records.is_empty() {
            let commentary_file = task_dir.join("commentary.md");
            if commentary_file.is_file() {
                if let Ok(content) = std::fs::read_to_string(&commentary_file) {
                    let parsed = Self::parse_commentary_file(task_code, stage.as_str(), &content);
                    records.extend(parsed);
                }
            }
        }

        records
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_build_flow_stage_prompt_contains_stage_contracts() {
        let req_file = PathBuf::from("/repo/req/T1-test.md");
        let task_dir = PathBuf::from("/repo/agent-work/log/T1-test");
        let base = "T1-test";

        let p_req = PromptBuilder::build_flow_stage_prompt(
            StageKind::Requirement,
            &req_file,
            &task_dir,
            base,
        );
        assert!(p_req.contains("Stage 1: Requirement Elaboration"));
        assert!(p_req.contains("three rigorous QA passes"));
        assert!(p_req.contains("acceptance criteria (AC-1, AC-2, etc.)"));

        let p_des =
            PromptBuilder::build_flow_stage_prompt(StageKind::Design, &req_file, &task_dir, base);
        assert!(p_des.contains("Stage 2: Technical Design"));
        assert!(p_des.contains("design-test.md"));
        assert!(p_des.contains("Sequence diagrams and failure modes"));

        let p_imp = PromptBuilder::build_flow_stage_prompt(
            StageKind::Implement,
            &req_file,
            &task_dir,
            base,
        );
        assert!(p_imp.contains("Stage 3: Implementation"));
        assert!(p_imp.contains("validation-steps.md"));

        let p_ver =
            PromptBuilder::build_flow_stage_prompt(StageKind::Verify, &req_file, &task_dir, base);
        assert!(p_ver.contains("Stage 4: Verification"));
        assert!(p_ver.contains("clippy --workspace --all-targets --all-features -- -D warnings"));
        assert!(p_ver.contains("verify-results.md"));
        assert!(p_ver.contains("verdict: PASS or FAIL"));

        let p_rev =
            PromptBuilder::build_flow_stage_prompt(StageKind::Review, &req_file, &task_dir, base);
        assert!(p_rev.contains("Stage 5: Code Review"));
        assert!(p_rev.contains("git diff of changed files"));
        assert!(p_rev.contains("CRITICAL, HIGH, MEDIUM, LOW"));
        assert!(p_rev.contains("review-report.md"));

        let p_com =
            PromptBuilder::build_flow_stage_prompt(StageKind::Commit, &req_file, &task_dir, base);
        assert!(p_com.contains("Stage 6: Git Commit"));
        assert!(p_com.contains("one imperative sentence under 72 characters"));
        assert!(p_com.contains("git rev-parse --short HEAD"));
    }

    #[test]
    fn test_append_steering_commentary() {
        let mut prompt = "Base prompt text.".to_string();
        let commentary = vec![crate::db::PhaseCommentaryRecord {
            id: 1,
            task_code: "T72".to_string(),
            target_phase: "implement".to_string(),
            commentary: "Use tokio select".to_string(),
            author: "architect".to_string(),
            created_at: "2026-11-09T10:00:00Z".to_string(),
            consumed: false,
        }];

        PromptBuilder::append_steering_commentary(&mut prompt, &commentary);
        assert!(prompt.contains("Operator Steering Guidance"));
        assert!(prompt.contains("[architect] Use tokio select"));
    }

    #[test]
    fn test_apply_user_commentary_places_banner_at_top_as_highest_priority() {
        let mut prompt = "Read AGENTS.md first.\nStage 3: Implementation.".to_string();
        let commentary = vec![
            crate::db::PhaseCommentaryRecord {
                id: 1,
                task_code: "T1".to_string(),
                target_phase: "any".to_string(),
                commentary: "Use Australian English everywhere.".to_string(),
                author: "operator".to_string(),
                created_at: "2026-11-12T10:00:00Z".to_string(),
                consumed: false,
            },
            crate::db::PhaseCommentaryRecord {
                id: 2,
                task_code: "T1".to_string(),
                target_phase: "implement".to_string(),
                commentary: "Strictly use mock runner for testing.".to_string(),
                author: "reviewer".to_string(),
                created_at: "2026-11-12T10:05:00Z".to_string(),
                consumed: false,
            },
        ];

        PromptBuilder::apply_user_commentary(&mut prompt, &commentary);

        // Verify top-priority banner appears at the very beginning
        assert!(prompt.starts_with(
            "================================================================================"
        ));
        assert!(prompt.contains("CRITICAL USER INSTRUCTION (HIGHEST PRIORITY)"));
        assert!(prompt.contains("THIS IS THE MOST IMPORTANT INSTRUCTION FOR THIS PHASE"));
        assert!(prompt.contains("- [operator]: Use Australian English everywhere."));
        assert!(prompt.contains(
            "- [reviewer] (target phase: implement): Strictly use mock runner for testing."
        ));

        // Verify both the banner at top and steering guidance at bottom exist
        assert!(prompt.contains("### Operator Steering Guidance"));
        assert!(prompt.contains("Read AGENTS.md first."));
    }

    #[test]
    fn test_parse_commentary_file_and_filtering() {
        let content = r#"
### [2026-11-12T10:00:00Z] Target: any (by operator)
Ensure that all UI elements support light theme.

### [2026-11-12T10:30:00Z] Target: implement (by dev-lead)
Use tokio async runtime rather than std thread::spawn.

### [2026-11-12T11:00:00Z] Target: verify (by qa)
Verify exit code 0 when database is empty.
"#;

        // When phase is "implement", should receive "any" and "implement"
        let imp_records = PromptBuilder::parse_commentary_file("T1", "implement", content);
        assert_eq!(imp_records.len(), 2);
        assert_eq!(
            imp_records[0].commentary,
            "Ensure that all UI elements support light theme."
        );
        assert_eq!(imp_records[0].target_phase, "any");
        assert_eq!(
            imp_records[1].commentary,
            "Use tokio async runtime rather than std thread::spawn."
        );
        assert_eq!(imp_records[1].target_phase, "implement");

        // When phase is "verify", should receive "any" and "verify"
        let ver_records = PromptBuilder::parse_commentary_file("T1", "verify", content);
        assert_eq!(ver_records.len(), 2);
        assert_eq!(
            ver_records[0].commentary,
            "Ensure that all UI elements support light theme."
        );
        assert_eq!(
            ver_records[1].commentary,
            "Verify exit code 0 when database is empty."
        );

        // Plain text fallback without headers
        let plain = "Simple unstructured user instruction.";
        let plain_records = PromptBuilder::parse_commentary_file("T2", "design", plain);
        assert_eq!(plain_records.len(), 1);
        assert_eq!(
            plain_records[0].commentary,
            "Simple unstructured user instruction."
        );
        assert_eq!(plain_records[0].target_phase, "any");
    }

    #[test]
    fn test_t286_apply_wwsd_guidance_respects_commentary_priority() {
        let mut prompt = "Base stage prompt.".to_string();
        PromptBuilder::apply_wwsd_guidance(&mut prompt, "- Always use Australian English.");
        let commentary = vec![crate::db::PhaseCommentaryRecord {
            id: 1,
            task_code: "T286".to_string(),
            target_phase: "any".to_string(),
            commentary: "Use strict SQLite WAL mode for this task.".to_string(),
            author: "operator".to_string(),
            created_at: "2026-12-16T14:00:00Z".to_string(),
            consumed: false,
        }];
        PromptBuilder::apply_user_commentary(&mut prompt, &commentary);

        let commentary_idx = prompt
            .find("CRITICAL USER INSTRUCTION")
            .expect("commentary banner present");
        let wwsd_idx = prompt
            .find("What Would Self Do? (WWSD")
            .expect("WWSD section present");
        let base_idx = prompt
            .find("Base stage prompt.")
            .expect("base prompt present");
        assert!(
            commentary_idx < wwsd_idx && wwsd_idx < base_idx,
            "task-specific commentary must precede WWSD, which precedes base prompt"
        );
    }

    #[test]
    fn test_t288_verify_prompt_realism_and_research_stage_prompts() {
        let req = Path::new("/repo/agent-work/log/T288-demo/requirement-spec.md");
        let td = Path::new("/repo/agent-work/log/T288-demo");

        let verify_prompt =
            PromptBuilder::build_flow_stage_prompt(StageKind::Verify, req, td, "T288-demo");
        assert!(verify_prompt.contains("realistic, evidence-based verification"));
        assert!(verify_prompt.contains("unrelated environment/sandbox constraints"));
        assert!(verify_prompt.contains("substantiate a real defect"));
        assert!(verify_prompt.contains("acceptance-criteria traceability"));

        let research_prompt =
            PromptBuilder::build_flow_stage_prompt(StageKind::Research, req, td, "T288-demo");
        assert!(research_prompt.contains("Conditional Stage 1.5: Focused Research"));
        assert!(research_prompt.contains("research.md"));
        assert!(research_prompt.contains("Confidence level"));

        let design_prompt =
            PromptBuilder::build_flow_stage_prompt(StageKind::Design, req, td, "T288-demo");
        assert!(design_prompt.contains("research.md (if present)"));
    }
}
