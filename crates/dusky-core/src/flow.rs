use crate::claim::{self, EntryPoint};
use crate::error::{OrchestratorError, Result};
use crate::model::{StageKind, TaskCode};
use crate::prompts::PromptBuilder;
use crate::queue::TaskQueue;
use crate::status_log::StatusLog;
use crate::traits::{Clock, GitProvider, OutputSink};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub trait StageRunner {
    fn execute_stage(
        &self,
        stage: StageKind,
        label: &str,
        prompt: &str,
        work_dir: &Path,
    ) -> Result<()>;

    /// Execute a stage while collecting a phase-local transcript. Runners that
    /// cannot supply output keep the default, leaving the transcript unavailable.
    fn execute_stage_with_transcript(
        &self,
        stage: StageKind,
        label: &str,
        prompt: &str,
        work_dir: &Path,
        _transcript: &mut crate::transcript::PhaseTranscript,
    ) -> Result<()> {
        self.execute_stage(stage, label, prompt, work_dir)
    }
}

pub struct NoopStageRunner;

impl StageRunner for NoopStageRunner {
    fn execute_stage(
        &self,
        _stage: StageKind,
        _label: &str,
        _prompt: &str,
        _work_dir: &Path,
    ) -> Result<()> {
        Ok(())
    }
}

/// Parameters for running a task flow with optional execution context.
#[derive(Debug, Clone)]
pub struct FlowRunParams<'a> {
    pub repo_root: &'a Path,
    pub active_dir: &'a Path,
    pub task_code: &'a str,
    pub db_path: Option<&'a Path>,
    pub run_id: Option<&'a str>,
    pub observation_mode: crate::model::ObservationMode,
    pub auto_decompose: bool,
    pub task_scope: crate::model::TaskScope,
}

pub use crate::triage::{parse_triage_verdict, TaskKind, TriageVerdict};

/// Decision explaining whether a task should trigger the decomposition planning flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecompositionDecision {
    pub should_decompose: bool,
    pub reasons: Vec<String>,
}

pub use crate::task_writer::MaterializedDecomposition;

/// Decision explaining whether the conditional `research` stage should execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchDecision {
    pub should_run: bool,
    pub reasons: Vec<String>,
}

/// Tunables for interactive clarification polling (production reads env; tests inject explicitly).
#[derive(Debug, Clone, Copy)]
pub struct UserInputPollConfig {
    pub max_cycles: u32,
    pub cycle_sleep_sec: u64,
    pub poll_interval_sec: u64,
}

impl UserInputPollConfig {
    pub fn from_env() -> Self {
        Self {
            max_cycles: std::env::var("USER_INPUT_MAX_CYCLES")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(10),
            cycle_sleep_sec: std::env::var("USER_INPUT_CYCLE_SLEEP_SEC")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(180),
            poll_interval_sec: std::env::var("USER_INPUT_POLL_SEC")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(5)
                .max(1),
        }
    }

    pub fn fast_test_timeout() -> Self {
        Self {
            max_cycles: 1,
            cycle_sleep_sec: 0,
            poll_interval_sec: 1,
        }
    }
}

pub struct FlowEngine;

impl FlowEngine {
    pub const STAGES: [StageKind; 8] = [
        StageKind::Requirement,
        StageKind::Research,
        StageKind::Design,
        StageKind::Implement,
        StageKind::Verify,
        StageKind::Review,
        StageKind::Observation,
        StageKind::Commit,
    ];

    /// Deterministically decides whether a task should enter the decomposition planning flow.
    ///
    /// - Child tasks (`has_parent_code == true`) never decompose recursively.
    /// - `TaskScope::Single` always bypasses decomposition.
    /// - `TaskScope::Epic` always triggers decomposition.
    /// - `TaskScope::Auto` triggers when `auto_decompose == true` and the specification exhibits
    ///   high-effort / multi-workstream signals (explicit `Effort: L`/`XL`, `Scope: epic`, or
    ///   multi-phase/multi-module scope).
    pub fn evaluate_decomposition_trigger(
        spec_content: &str,
        task_scope: crate::model::TaskScope,
        auto_decompose: bool,
        has_parent_code: bool,
    ) -> DecompositionDecision {
        if has_parent_code {
            return DecompositionDecision {
                should_decompose: false,
                reasons: vec!["child task (depth = 1); recursive decomposition disabled".into()],
            };
        }
        match task_scope {
            crate::model::TaskScope::Single => DecompositionDecision {
                should_decompose: false,
                reasons: vec!["task scope explicitly set to single".into()],
            },
            crate::model::TaskScope::Epic => DecompositionDecision {
                should_decompose: true,
                reasons: vec!["task scope explicitly set to epic".into()],
            },
            crate::model::TaskScope::Auto => {
                if !auto_decompose {
                    return DecompositionDecision {
                        should_decompose: false,
                        reasons: vec!["auto_decompose setting is disabled".into()],
                    };
                }
                let lower = spec_content.to_ascii_lowercase();
                // Strip Markdown emphasis/code/table punctuation so `**Effort:** XL` or `| Effort | L |` matches cleanly.
                let normalized: String = lower
                    .chars()
                    .map(|c| match c {
                        '*' | '_' | '`' | '|' | ':' => ' ',
                        _ => c,
                    })
                    .collect();
                let words: Vec<&str> = normalized.split_whitespace().collect();
                let mut reasons = Vec::new();
                let declares_large_effort = words.windows(2).any(|w| {
                    (w[0] == "effort" && matches!(w[1], "l" | "xl" | "large" | "extra-large"))
                        || (w[0] == "scope" && w[1] == "epic")
                });
                if declares_large_effort {
                    reasons.push("specification declares large/epic effort".into());
                }
                for phrase in [
                    "decompose into",
                    "break into smaller tasks",
                    "multi-phase initiative",
                    "end-to-end refactor",
                    "umbrella initiative",
                ] {
                    if lower.contains(phrase) {
                        reasons.push(format!(
                            "specification signals big-ticket initiative ('{phrase}')"
                        ));
                        break;
                    }
                }
                let phase_headings = lower
                    .lines()
                    .filter(|line| {
                        let t = line.trim();
                        t.starts_with("## phase ")
                            || t.starts_with("### phase ")
                            || t.starts_with("## workstream ")
                            || t.starts_with("### workstream ")
                    })
                    .count();
                if phase_headings >= 3 && spec_content.len() >= 800 {
                    reasons.push(format!(
                        "specification defines {phase_headings} distinct phases/workstreams"
                    ));
                }
                DecompositionDecision {
                    should_decompose: !reasons.is_empty(),
                    reasons,
                }
            }
        }
    }

    /// Parses a [`TriageVerdict`] from raw LLM stdout/transcript text (bare JSON, fenced JSON block,
    /// or JSON object embedded in output).
    pub fn parse_triage_verdict(raw: &str) -> Option<TriageVerdict> {
        crate::triage::parse_triage_verdict(raw)
    }

    /// Atomically materialise a validated [`crate::model::DecompositionPlan`] into chained sibling
    /// tasks in `index.json`, `agent-work/log/`, and optional SQLite storage.
    pub fn materialize_decomposition_plan(
        active_dir: &Path,
        parent_code: &str,
        plan: &crate::model::DecompositionPlan,
        db_store: Option<&crate::db::SqliteStore>,
        now_iso: &str,
    ) -> Result<MaterializedDecomposition> {
        crate::task_writer::TaskWriter::materialize_decomposition_plan(
            active_dir,
            parent_code,
            plan,
            db_store,
            now_iso,
        )
    }

    /// Deterministically decides whether the conditional `research` stage should run
    /// between `requirement` and `design`.
    ///
    /// Runs when explicitly queued/marked or when the specification mentions external
    /// URLs, third-party APIs/protocols, unfamiliar/foreign terms, or freshness-sensitive
    /// topics. Routine self-contained tasks skip cleanly with zero provider calls.
    pub fn evaluate_research_need(spec_content: &str, status_log: &StatusLog) -> ResearchDecision {
        let current = status_log.get_stage_status(StageKind::Research);
        if current == "complete" || current == "skipped" {
            return ResearchDecision {
                should_run: false,
                reasons: Vec::new(),
            };
        }

        let lower = spec_content.to_ascii_lowercase();
        const OPT_OUT_MARKERS: [&str; 4] = [
            "research: false",
            "research: skip",
            "skip-research",
            "[no-research]",
        ];
        if OPT_OUT_MARKERS.iter().any(|m| lower.contains(m)) {
            return ResearchDecision {
                should_run: false,
                reasons: Vec::new(),
            };
        }

        let mut reasons = Vec::new();
        if status_log.get_stage_record(StageKind::Research).is_some() {
            reasons.push("explicitly recorded in status.log".to_string());
        }

        const OPT_IN_MARKERS: [&str; 5] = [
            "research: true",
            "research: required",
            "[research]",
            "## research needed",
            "## research required",
        ];
        if OPT_IN_MARKERS.iter().any(|m| lower.contains(m)) {
            reasons.push("explicit research marker in requirement-spec.md".to_string());
        }

        const FRESHNESS_SIGNALS: [&str; 13] = [
            "latest version",
            "current api",
            "up-to-date",
            "outdated",
            "release notes",
            "deprecation",
            "deprecated api",
            "breaking change",
            "migration guide",
            "changelog",
            "check latest",
            "cve-",
            "rfc ",
        ];
        if let Some(signal) = FRESHNESS_SIGNALS.iter().find(|s| lower.contains(*s)) {
            reasons.push(format!("freshness-sensitive topic ({signal})"));
        }

        let has_external_url = lower.split_whitespace().any(|token| {
            let trimmed = token.trim_matches(|c: char| {
                matches!(
                    c,
                    '(' | ')' | '[' | ']' | '"' | '\'' | '`' | '<' | '>' | ',' | ';'
                )
            });
            (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
                && !trimmed.starts_with("http://localhost")
                && !trimmed.starts_with("https://localhost")
                && !trimmed.starts_with("http://127.0.0.1")
                && !trimmed.starts_with("https://127.0.0.1")
        });
        if has_external_url {
            reasons.push("external documentation or API URL referenced".to_string());
        }

        const EXTERNAL_DOMAIN_SIGNALS: [&str; 11] = [
            "third-party api",
            "external api",
            "unfamiliar",
            "foreign term",
            "playwright mcp",
            "mcp server",
            "oauth",
            "oidc",
            "graphql",
            "grpc",
            "webhook",
        ];
        if let Some(signal) = EXTERNAL_DOMAIN_SIGNALS.iter().find(|s| lower.contains(*s)) {
            reasons.push(format!("external or unfamiliar domain ({signal})"));
        }

        ResearchDecision {
            should_run: !reasons.is_empty(),
            reasons,
        }
    }

    pub fn find_task_dir(active_dir: &Path, code: &str) -> Option<PathBuf> {
        if !active_dir.exists() {
            return None;
        }
        let entries = fs::read_dir(active_dir).ok()?;
        for entry in entries.flatten() {
            let file_type = entry.file_type().ok()?;
            if file_type.is_dir() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with(code)
                    && (name_str.len() == code.len() || name_str[code.len()..].starts_with('-'))
                {
                    return Some(entry.path());
                }
            }
        }
        None
    }

    /// Normalises a task code so `21`, `t21`, and `T21` resolve to the same task directory.
    pub fn normalize_code(code: &str) -> String {
        let code = code.trim();
        if !code.is_empty() && code.chars().all(|c| c.is_ascii_digit()) {
            return format!("T{}", code);
        }
        let mut chars = code.chars();
        match chars.next() {
            Some('t') | Some('T')
                if chars.clone().next().is_some() && chars.all(|c| c.is_ascii_digit()) =>
            {
                format!("T{}", &code[1..])
            }
            _ => code.to_string(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_global_finops(
        repo_root: &Path,
        run_id: &str,
        task_code: &str,
        phase: &str,
        status: &str,
        duration_ms: Option<i64>,
        started_at: &str,
        completed_at: Option<&str>,
        stage_usage: Option<&crate::provider::TokenUsage>,
        sink: &dyn OutputSink,
    ) {
        let Some(usage) = stage_usage else {
            return;
        };
        if usage.total_tokens() == 0 && usage.resolved_cost_usd().is_none() {
            return;
        }
        match crate::finops::GlobalFinOpsStore::open_default() {
            Ok(Some(global_store)) => {
                if let Err(err) = global_store.record_usage(
                    repo_root,
                    run_id,
                    task_code,
                    phase,
                    status,
                    duration_ms,
                    started_at,
                    completed_at,
                    usage,
                ) {
                    sink.write_err(&format!(
                        "warning: global FinOps sync for {task_code}/{phase} skipped: {err}"
                    ));
                }
            }
            Ok(None) => {}
            Err(err) => {
                sink.write_err(&format!(
                    "warning: failed to open global FinOps store for {task_code}/{phase}: {err}"
                ));
            }
        }
    }

    fn record_task_status(
        index_path: &Path,
        code: &TaskCode,
        status: crate::model::TaskStatus,
        now: &str,
        paused: bool,
    ) {
        if !index_path.is_file() {
            return;
        }
        let _ = TaskQueue::update_index(index_path, |tasks| {
            if let Some(task) = tasks.iter_mut().find(|task| task.code == *code) {
                task.status = status;
                task.last_updated = now.to_string();
                task.paused = paused;
                if paused {
                    task.pid = None;
                }
            }
            Ok(())
        });
    }

    pub fn run_task_flow(
        sink: &dyn OutputSink,
        clock: &dyn Clock,
        git: &dyn GitProvider,
        repo_root: &Path,
        active_dir: &Path,
        task_code_str: &str,
    ) -> Result<()> {
        Self::run_task_flow_with_runner(
            sink,
            clock,
            git,
            &NoopStageRunner,
            repo_root,
            active_dir,
            task_code_str,
        )
    }

    pub fn run_task_flow_with_runner(
        sink: &dyn OutputSink,
        clock: &dyn Clock,
        git: &dyn GitProvider,
        runner: &dyn StageRunner,
        repo_root: &Path,
        active_dir: &Path,
        task_code_str: &str,
    ) -> Result<()> {
        Self::run_task_flow_with_runner_and_context(
            sink,
            clock,
            git,
            runner,
            FlowRunParams {
                repo_root,
                active_dir,
                task_code: task_code_str,
                db_path: None,
                run_id: None,
                observation_mode: crate::model::ObservationMode::Off,
                auto_decompose: false,
                task_scope: crate::model::TaskScope::Auto,
            },
        )
    }

    pub fn run_task_flow_with_runner_and_context(
        sink: &dyn OutputSink,
        clock: &dyn Clock,
        git: &dyn GitProvider,
        runner: &dyn StageRunner,
        params: FlowRunParams<'_>,
    ) -> Result<()> {
        let repo_root = params.repo_root;
        let active_dir = params.active_dir;
        let explicit_db_path = params.db_path;
        let explicit_run_id = params.run_id;
        let normalized = Self::normalize_code(params.task_code);
        let task_code_str = normalized.as_str();
        let task_dir = Self::find_task_dir(active_dir, task_code_str).ok_or_else(|| {
            OrchestratorError::TaskNotFound(task_code_str.to_string(), active_dir.to_path_buf())
        })?;

        let base_name = task_dir
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| task_code_str.to_string());

        // Ownership is taken before status.log is read, so stages completed by a previous
        // owner are never replayed. The guard is held until the completion publish returns.
        let claim = claim::acquire(&task_dir, EntryPoint::Flow, clock)?.into_result(&base_name)?;
        if let Some(old) = claim.recovered_from() {
            sink.write_line(&format!(
                "task {} recovered stale claim of pid {} on {} (since {})",
                base_name, old.pid, old.hostname, old.started_at
            ));
        }

        sink.write_line(&format!(
            ">>> Starting Full SDLC Flow for {} <<<",
            base_name
        ));

        let status_log_path = task_dir.join("status.log");
        let req_file = task_dir.join("requirement-spec.md");
        let mut status_log = StatusLog::load_from_file(&status_log_path)?;

        let index_path = active_dir.join("index.json");
        let task_code = TaskCode::new(task_code_str)?;
        let db_opt = if let Some(path) = explicit_db_path {
            Some(crate::db::SqliteStore::open(path).map_err(|source| {
                OrchestratorError::RunDatabaseOpen {
                    path: path.to_path_buf(),
                    source: Box::new(source),
                }
            })?)
        } else {
            let c1 = active_dir.join("dusky.db");
            let c2 = active_dir.parent().unwrap_or(active_dir).join("dusky.db");
            let db_path = if c1.exists() { c1 } else { c2 };
            crate::db::SqliteStore::open(&db_path).ok()
        };
        let run_start_instant = std::time::Instant::now();
        let run_start_ts = clock.now_iso8601();
        let run_id = match explicit_run_id {
            Some(rid) if !rid.trim().is_empty() => rid.trim().to_string(),
            _ => {
                static RUN_ID_SEQ: std::sync::atomic::AtomicU64 =
                    std::sync::atomic::AtomicU64::new(0);
                let seq = RUN_ID_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                format!(
                    "run-{}-{}-{}",
                    task_code_str,
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis(),
                    seq
                )
            }
        };
        // A successful insert establishes ownership before phase or task state can change.
        if let Some(ref db) = db_opt {
            db.record_run_start(crate::db::NewRunParams {
                run_id: &run_id,
                task_code: task_code_str,
                slug: &base_name,
                provider: "flow",
                model: None,
                started_at: &run_start_ts,
            })
            .map_err(|source| OrchestratorError::RunRegistration {
                run_id: run_id.clone(),
                task_code: task_code_str.to_string(),
                source: Box::new(source),
            })?;
        }
        if index_path.exists() {
            let _ = TaskQueue::update_index(&index_path, |tasks| {
                for t in tasks.iter_mut() {
                    if t.code == task_code {
                        if t.status.lifecycle() != crate::model::TaskStatus::Completed
                            && t.status.lifecycle() != crate::model::TaskStatus::ReviewDone
                        {
                            t.status = crate::model::TaskStatus::TaskStarted;
                        }
                        t.paused = false;
                        t.last_updated = run_start_ts.clone();
                        break;
                    }
                }
                Ok(())
            });
        }

        let all_decomp_meta = db_opt
            .as_ref()
            .and_then(|s| s.query_task_decomposition_meta().ok())
            .unwrap_or_default();
        let already_has_children = all_decomp_meta.values().any(|m| {
            m.parent_code
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(task_code_str))
        });
        let already_decomposed = already_has_children
            || (status_log.get_stage_status(StageKind::Task) == "complete"
                && task_dir.join("epic-plan.json").exists());
        if already_decomposed {
            sink.write_line(&format!(
                "Task {} is already decomposed into sibling tasks (skipping single-task flow)",
                base_name
            ));
            if let Some(ref store) = db_opt {
                let _ = store.record_run_complete(&run_id, "completed", &clock.now_iso8601(), 0);
            }
            claim.release()?;
            return Ok(());
        }

        let decomp_meta = all_decomp_meta.get(task_code_str).cloned();
        let has_parent_code = decomp_meta
            .as_ref()
            .and_then(|m| m.parent_code.as_deref())
            .is_some_and(|p| !p.trim().is_empty());
        let effective_scope = decomp_meta
            .as_ref()
            .and_then(|m| m.scope.as_deref())
            .and_then(|s| crate::model::TaskScope::from_str_strict(s).ok())
            .unwrap_or(params.task_scope);

        if status_log.get_stage_status(StageKind::Requirement) == "pending" {
            let spec_content = fs::read_to_string(&req_file).unwrap_or_default();
            let mut decomp_decision = Self::evaluate_decomposition_trigger(
                &spec_content,
                effective_scope,
                params.auto_decompose,
                has_parent_code,
            );
            let triage_cache_path = task_dir.join("triage.json");
            let explicit_kind = Self::explicit_task_kind_from_index(&index_path, &task_code);
            if let Some(kind) = explicit_kind {
                if !triage_cache_path.is_file() {
                    let verdict = crate::triage::synthetic_verdict_for_kind(kind);
                    if let Ok(json_str) = serde_json::to_string_pretty(&verdict) {
                        let _ = fs::write(&triage_cache_path, json_str);
                    }
                    if kind.should_decompose() && params.auto_decompose {
                        decomp_decision = DecompositionDecision {
                            should_decompose: true,
                            reasons: vec!["explicit initiative task mode".into()],
                        };
                    }
                    sink.write_line(&format!(
                        "✓ [{}] Stage 0 triage skipped (explicit profile)",
                        base_name
                    ));
                }
            } else if !decomp_decision.should_decompose
                && params.auto_decompose
                && !has_parent_code
                && effective_scope == crate::model::TaskScope::Auto
                && !triage_cache_path.is_file()
            {
                let triage_prompt = PromptBuilder::build_triage_prompt(&spec_content);
                let mut triage_transcript = crate::transcript::PhaseTranscript::new();
                let triage_label = format!("{base_name}/triage");
                let triage_start = clock.now_iso8601();
                let triage_timer = std::time::Instant::now();
                let triage_res = runner.execute_stage_with_transcript(
                    StageKind::Task,
                    &triage_label,
                    &triage_prompt,
                    &task_dir,
                    &mut triage_transcript,
                );
                let triage_elapsed_ms = triage_timer.elapsed().as_millis() as i64;
                if let Err(ref err) = triage_res {
                    sink.write_line(&format!(
                        "ℹ️ [{}] Stage 0 triage skipped ({}); continuing to requirement",
                        base_name, err
                    ));
                } else {
                    let parsed = triage_transcript
                        .render()
                        .as_deref()
                        .and_then(Self::parse_triage_verdict)
                        .or_else(|| {
                            fs::read_to_string(&triage_cache_path)
                                .ok()
                                .as_deref()
                                .and_then(Self::parse_triage_verdict)
                        });
                    if let Some(verdict) = parsed {
                        if let Ok(json_str) = serde_json::to_string_pretty(&verdict) {
                            let _ = fs::write(&triage_cache_path, json_str);
                        }
                        if let Some(ref store) = db_opt {
                            let rendered = triage_transcript.render();
                            let _ = store.record_phase_log(crate::db::NewPhaseLogParams {
                                run_id: &run_id,
                                task_code: task_code_str,
                                phase: "triage",
                                status: "complete",
                                verdict: Some(verdict.db_verdict_label()),
                                log_output: rendered.as_deref(),
                                started_at: &triage_start,
                                completed_at: Some(&clock.now_iso8601()),
                                duration_ms: Some(triage_elapsed_ms),
                            });
                        }
                        if verdict.decompose {
                            let reason = format!(
                                "triage classified effort={} ({})",
                                if verdict.effort.trim().is_empty() {
                                    "L/XL"
                                } else {
                                    verdict.effort.trim()
                                },
                                verdict.rationale.trim()
                            );
                            decomp_decision = DecompositionDecision {
                                should_decompose: true,
                                reasons: vec![reason],
                            };
                        } else {
                            sink.write_line(&format!(
                                "✓ [{}] Stage 0 triage: single task (effort={})",
                                base_name,
                                if verdict.effort.trim().is_empty() {
                                    "S/M"
                                } else {
                                    verdict.effort.trim()
                                }
                            ));
                        }
                    }
                }
            }
            if decomp_decision.should_decompose && !params.auto_decompose {
                sink.write_line(&format!(
                    "ℹ️ [{}] Initiative triage overridden: auto_decompose disabled — continuing as feature profile",
                    base_name
                ));
                decomp_decision = DecompositionDecision {
                    should_decompose: false,
                    reasons: vec![],
                };
                if triage_cache_path.is_file() {
                    if let Ok(raw) = fs::read_to_string(&triage_cache_path) {
                        let mut verdict =
                            crate::triage::parse_triage_verdict(&raw).unwrap_or_else(|| {
                                crate::triage::synthetic_verdict_for_kind(TaskKind::Feature)
                            });
                        verdict.task_kind = Some(TaskKind::Feature);
                        let verdict = verdict.normalize();
                        if let Ok(json_str) = serde_json::to_string_pretty(&verdict) {
                            let _ = fs::write(&triage_cache_path, json_str);
                        }
                    }
                }
            }
            if decomp_decision.should_decompose {
                sink.write_line(&format!(
                    "🧩 [{}] Decomposing big-ticket task ({})",
                    base_name,
                    decomp_decision.reasons.join("; ")
                ));
                let decomp_prompt = PromptBuilder::build_decomposition_prompt(
                    &req_file,
                    &task_dir,
                    &base_name,
                    &decomp_decision.reasons,
                );
                let mut transcript = crate::transcript::PhaseTranscript::new();
                let stage_start = clock.now_iso8601();
                let timer = std::time::Instant::now();
                let decomp_label = format!("{base_name}/decompose");
                let stage_res = runner.execute_stage_with_transcript(
                    StageKind::Task,
                    &decomp_label,
                    &decomp_prompt,
                    repo_root,
                    &mut transcript,
                );
                let elapsed_ms = timer.elapsed().as_millis() as i64;
                if let Err(err) = stage_res {
                    if let Some(ref store) = db_opt {
                        let rendered = transcript.render();
                        let _ = store.record_phase_log(crate::db::NewPhaseLogParams {
                            run_id: &run_id,
                            task_code: task_code_str,
                            phase: "decompose",
                            status: "failed",
                            verdict: Some("FAIL"),
                            log_output: rendered.as_deref(),
                            started_at: &stage_start,
                            completed_at: Some(&clock.now_iso8601()),
                            duration_ms: Some(elapsed_ms),
                        });
                        let _ = store.record_run_complete(
                            &run_id,
                            "failed",
                            &clock.now_iso8601(),
                            elapsed_ms,
                        );
                    }
                    return Err(err);
                }

                let plan_path = task_dir.join("epic-plan.json");
                let decomp_result = (|| -> Result<MaterializedDecomposition> {
                    let raw_plan = fs::read_to_string(&plan_path).map_err(|e| {
                        OrchestratorError::StageFailed(format!(
                            "Decomposition stage did not produce {}: {e}",
                            plan_path.display()
                        ))
                    })?;
                    let plan: crate::model::DecompositionPlan = serde_json::from_str(&raw_plan)
                        .map_err(|e| {
                            OrchestratorError::StageFailed(format!(
                                "Invalid JSON in {}: {e}",
                                plan_path.display()
                            ))
                        })?;
                    Self::materialize_decomposition_plan(
                        active_dir,
                        task_code_str,
                        &plan,
                        db_opt.as_ref(),
                        &clock.now_iso8601(),
                    )
                })();
                let materialized = match decomp_result {
                    Ok(m) => m,
                    Err(err) => {
                        if plan_path.exists() {
                            let _ = fs::remove_file(&plan_path);
                        }
                        if index_path.exists() {
                            let fail_ts = clock.now_iso8601();
                            let _ = TaskQueue::update_index(&index_path, |tasks| {
                                if let Some(t) = tasks.iter_mut().find(|t| t.code == task_code) {
                                    t.status = crate::model::TaskStatus::Failed;
                                    t.paused = true;
                                    t.last_updated = fail_ts.clone();
                                }
                                Ok(())
                            });
                        }
                        if let Some(ref store) = db_opt {
                            let rendered = transcript.render();
                            let _ = store.record_phase_log(crate::db::NewPhaseLogParams {
                                run_id: &run_id,
                                task_code: task_code_str,
                                phase: "decompose",
                                status: "failed",
                                verdict: Some("FAIL"),
                                log_output: rendered.as_deref(),
                                started_at: &stage_start,
                                completed_at: Some(&clock.now_iso8601()),
                                duration_ms: Some(elapsed_ms),
                            });
                            let _ = store.record_run_complete(
                                &run_id,
                                "failed",
                                &clock.now_iso8601(),
                                elapsed_ms,
                            );
                        }
                        return Err(err);
                    }
                };
                let decomp_done_ts = clock.now_iso8601();
                status_log.set_stage_status(
                    StageKind::Task,
                    "complete",
                    Some("pass"),
                    None,
                    Some(&decomp_done_ts),
                );
                let _ = status_log.save_to_file(&status_log_path);
                if let Some(ref store) = db_opt {
                    let rendered = transcript.render();
                    let _ = store.record_phase_log(crate::db::NewPhaseLogParams {
                        run_id: &run_id,
                        task_code: task_code_str,
                        phase: "decompose",
                        status: "complete",
                        verdict: Some("PASS"),
                        log_output: rendered.as_deref(),
                        started_at: &stage_start,
                        completed_at: Some(&clock.now_iso8601()),
                        duration_ms: Some(elapsed_ms),
                    });
                    let _ = store.record_run_complete(
                        &run_id,
                        "completed",
                        &clock.now_iso8601(),
                        elapsed_ms,
                    );
                }
                sink.write_line(&format!(
                    "✓ [{}] Decomposed into {} sibling task(s): {} (roots queued: {})",
                    base_name,
                    materialized.child_codes.len(),
                    materialized.child_codes.join(", "),
                    materialized.root_codes.join(", ")
                ));
                claim.release()?;
                return Ok(());
            }
        }

        let triage_cache_path = task_dir.join("triage.json");
        if let Err(err) = Self::run_triage_clarification_gate(
            sink,
            clock,
            runner,
            &req_file,
            &task_dir,
            active_dir,
            &index_path,
            &triage_cache_path,
            &base_name,
            task_code_str,
            &run_id,
            db_opt.as_ref(),
        ) {
            if matches!(
                err,
                OrchestratorError::TaskInputDeferred { .. } | OrchestratorError::Timeout { .. }
            ) {
                Self::record_task_status(
                    &index_path,
                    &task_code,
                    crate::model::TaskStatus::TimedOut,
                    &clock.now_iso8601(),
                    true,
                );
            }
            return Err(err);
        }

        let resolved_kind =
            Self::resolved_task_kind_from_artifacts(&triage_cache_path, &index_path, &task_code);
        if resolved_kind == TaskKind::Answer {
            Self::run_answer_profile_flow(
                sink,
                clock,
                runner,
                &req_file,
                &task_dir,
                &index_path,
                &task_code,
                &base_name,
                task_code_str,
                &run_id,
                db_opt.as_ref(),
            )?;
            return Self::finalize_non_coding_profile(
                sink,
                clock,
                claim,
                &index_path,
                &task_code,
                &task_dir,
                &mut status_log,
                &status_log_path,
                &run_id,
                db_opt.as_ref(),
                run_start_instant,
                &base_name,
            );
        }

        let flow_stages =
            crate::triage::pipeline_stages(resolved_kind, params.observation_mode.is_enabled());
        Self::mark_unscheduled_stages_skipped(&mut status_log, &flow_stages, clock)?;
        let _ = status_log.save_to_file(&status_log_path);

        for &stage in &flow_stages {
            let current_status = status_log.get_stage_status(stage);
            if stage == StageKind::Research && current_status != "complete" {
                if resolved_kind == TaskKind::Research {
                    sink.write_line(&format!(
                        "🔎 [{}] Running research profile stage",
                        base_name
                    ));
                } else {
                    let spec_content = fs::read_to_string(&req_file).unwrap_or_default();
                    let decision = Self::evaluate_research_need(&spec_content, &status_log);
                    if !decision.should_run {
                        sink.write_line(&format!(
                            "Stage research not needed for {} (skipping)",
                            base_name
                        ));
                        continue;
                    }
                    sink.write_line(&format!(
                        "🔎 [{}] Triggering conditional research stage ({})",
                        base_name,
                        decision.reasons.join("; ")
                    ));
                }
            }
            if stage == StageKind::Observation {
                if !params.observation_mode.is_enabled() {
                    continue;
                }
                if current_status == "skipped" {
                    sink.write_line(&format!(
                        "Stage observation already skipped for {} (skipping)",
                        base_name
                    ));
                    continue;
                }
            }
            if current_status == "complete" {
                match Self::can_skip_stage(stage, &status_log) {
                    Ok(true) => {
                        sink.write_line(&format!(
                            "Stage {} already complete for {} (skipping)",
                            stage.as_str(),
                            base_name
                        ));
                        if index_path.exists() {
                            let skipped_status = stage.task_status(false);
                            let _ = TaskQueue::update_index(&index_path, |tasks| {
                                for t in tasks.iter_mut() {
                                    if t.code == task_code
                                        && t.status.lifecycle()
                                            != crate::model::TaskStatus::Completed
                                    {
                                        t.status = skipped_status;
                                        break;
                                    }
                                }
                                Ok(())
                            });
                        }
                        continue;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        sink.write_err(&format!("Cannot skip stage {}: {}", stage.as_str(), e));
                        Self::record_task_status(
                            &index_path,
                            &task_code,
                            stage.failure_status(),
                            &clock.now_iso8601(),
                            true,
                        );
                        return Err(e);
                    }
                }
            } else if current_status == "failed" {
                sink.write_line(&format!(
                    "Stage {} previously failed for {} — retrying stage",
                    stage.as_str(),
                    base_name
                ));
            }

            let review_snapshot = if stage == StageKind::Review {
                Some(ReviewCandidateSnapshot::capture(&task_dir))
            } else {
                None
            };

            let before_commit_head = if stage == StageKind::Commit {
                Some(git.current_short_head(repo_root)?)
            } else {
                None
            };

            sink.write_line(&format!(
                "=== [{}] SDLC Stage: {} ===",
                base_name,
                stage.as_str()
            ));

            let stage_start_instant = std::time::Instant::now();
            let stage_start_ts = clock.now_iso8601();

            Self::record_task_status(
                &index_path,
                &task_code,
                stage.task_status(true),
                &stage_start_ts,
                false,
            );

            let mut prompt = if resolved_kind == TaskKind::Research && stage == StageKind::Research
            {
                PromptBuilder::build_research_profile_prompt(&req_file, &task_dir, &base_name)
            } else {
                PromptBuilder::build_flow_stage_prompt(stage, &req_file, &task_dir, &base_name)
            };
            let task_target_repos: Vec<String> = if index_path.is_file() {
                TaskQueue::load_index(&index_path)
                    .ok()
                    .and_then(|tasks| {
                        tasks
                            .into_iter()
                            .find(|t| t.code == task_code)
                            .map(|t| t.target_repos)
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            PromptBuilder::append_repository_scope(&mut prompt, repo_root, &task_target_repos);
            if stage == StageKind::Observation {
                PromptBuilder::append_observation_mode_instructions(
                    &mut prompt,
                    params.observation_mode,
                    &index_path,
                );
            }
            if matches!(stage, StageKind::Review | StageKind::Commit) {
                if let Some(verified_hash) = status_log.get_verified_tree_hash() {
                    let current_fp = git
                        .workspace_tree_fingerprint(repo_root, &[active_dir])
                        .ok()
                        .flatten();
                    let matches = current_fp.as_deref() == Some(verified_hash);
                    if matches {
                        sink.write_line(&format!(
                            "[{}] workspace tree matches verified snapshot ({}) — skipping redundant checks",
                            base_name,
                            &verified_hash[..verified_hash.len().min(20)]
                        ));
                    } else {
                        sink.write_line(&format!(
                            "[{}] workspace tree changed since verify PASS ({}) — requiring fresh verification checks",
                            base_name,
                            &verified_hash[..verified_hash.len().min(20)]
                        ));
                    }
                    PromptBuilder::append_verified_tree_context(
                        &mut prompt,
                        stage,
                        verified_hash,
                        current_fp.as_deref(),
                        matches,
                    );
                }
            }
            if let Some(wwsd_guidance) = crate::wwsd::load_default_wwsd_guidance() {
                PromptBuilder::apply_wwsd_guidance(&mut prompt, &wwsd_guidance);
            }
            let commentary_records = PromptBuilder::load_active_commentary(
                task_code_str,
                stage,
                &task_dir,
                db_opt.as_ref(),
            );
            if !commentary_records.is_empty() {
                sink.write_line(&format!(
                    "ℹ️ [{}] Injecting {} user comment(s) into stage prompt as highest priority instruction",
                    task_code_str,
                    commentary_records.len()
                ));
                PromptBuilder::apply_user_commentary(&mut prompt, &commentary_records);
            }
            let label = format!("{}/{}", base_name, stage.as_str());
            let mut transcript = crate::transcript::PhaseTranscript::new();
            let execution = runner.execute_stage_with_transcript(
                stage,
                &label,
                &prompt,
                &task_dir,
                &mut transcript,
            );
            let transcript_text = transcript.render();
            let stage_usage = (!transcript.token_usage().is_empty()
                || transcript.token_usage().model.is_some())
            .then_some(transcript.token_usage());
            if let Err(e) = execution {
                if let Some(ref db) = db_opt {
                    if let Err(sync_err) = db.sync_task_artifacts(task_code_str, &task_dir) {
                        sink.write_err(&format!(
                            "warning: artifact sync for {task_code_str} skipped: {sync_err}"
                        ));
                    }
                }
                let fail_ts = clock.now_iso8601();
                let dur_ms = stage_start_instant.elapsed().as_millis() as i64;
                if let Some(ref db) = db_opt {
                    let _ = db.record_phase_log_with_usage(
                        crate::db::NewPhaseLogParams {
                            run_id: &run_id,
                            task_code: task_code_str,
                            phase: stage.as_str(),
                            status: "failed",
                            verdict: Some("fail"),
                            log_output: transcript_text.as_deref(),
                            started_at: &stage_start_ts,
                            completed_at: Some(&fail_ts),
                            duration_ms: Some(dur_ms),
                        },
                        stage_usage,
                    );
                    let total_dur = run_start_instant.elapsed().as_millis() as i64;
                    let _ = db.record_run_complete(&run_id, "failed", &fail_ts, total_dur);
                }
                Self::record_global_finops(
                    repo_root,
                    &run_id,
                    task_code_str,
                    stage.as_str(),
                    "failed",
                    Some(dur_ms),
                    &stage_start_ts,
                    Some(&fail_ts),
                    stage_usage,
                    sink,
                );
                Self::record_task_status(
                    &index_path,
                    &task_code,
                    if matches!(
                        e,
                        OrchestratorError::Timeout { .. }
                            | OrchestratorError::TaskInputDeferred { .. }
                    ) {
                        crate::model::TaskStatus::TimedOut
                    } else {
                        crate::model::TaskStatus::Failed
                    },
                    &clock.now_iso8601(),
                    true,
                );
                return Err(e);
            }

            if task_dir.join(".waiting-answer").is_file() {
                if let Err(err) = Self::handle_user_input_clarification(
                    sink,
                    clock,
                    runner,
                    &req_file,
                    &task_dir,
                    active_dir,
                    stage,
                    &label,
                    &base_name,
                    task_code_str,
                    UserInputPollConfig::from_env(),
                ) {
                    if let Some(ref db) = db_opt {
                        if let Err(sync_err) = db.sync_task_artifacts(task_code_str, &task_dir) {
                            sink.write_err(&format!(
                                "warning: artifact sync for {task_code_str} skipped: {sync_err}"
                            ));
                        }
                    }
                    Self::record_task_status(
                        &index_path,
                        &task_code,
                        if matches!(
                            err,
                            OrchestratorError::TaskInputDeferred { .. }
                                | OrchestratorError::Timeout { .. }
                        ) {
                            crate::model::TaskStatus::TimedOut
                        } else {
                            crate::model::TaskStatus::Failed
                        },
                        &clock.now_iso8601(),
                        true,
                    );
                    return Err(err);
                }
            }

            let stage_ts = clock.now_iso8601();
            let stage_duration_ms = stage_start_instant.elapsed().as_millis() as i64;
            if stage == StageKind::Review {
                let snapshot = review_snapshot.expect("review snapshot captured");
                let verdict = match Self::resolve_current_review_verdict(&task_dir, &snapshot) {
                    Ok(v) => v,
                    Err(e) => {
                        status_log.set_stage_status(
                            stage,
                            "failed",
                            Some("missing"),
                            None,
                            Some(&stage_ts),
                        );
                        let _ = status_log.save_to_file(&status_log_path);
                        if let Some(ref db) = db_opt {
                            if let Err(sync_err) = db.sync_task_artifacts(task_code_str, &task_dir)
                            {
                                sink.write_err(&format!(
                                    "warning: artifact sync for {task_code_str} skipped: {sync_err}"
                                ));
                            }
                            let _ = db.record_phase_log_with_usage(
                                crate::db::NewPhaseLogParams {
                                    run_id: &run_id,
                                    task_code: task_code_str,
                                    phase: stage.as_str(),
                                    status: "failed",
                                    verdict: Some("missing"),
                                    log_output: transcript_text.as_deref(),
                                    started_at: &stage_start_ts,
                                    completed_at: Some(&stage_ts),
                                    duration_ms: Some(stage_duration_ms),
                                },
                                stage_usage,
                            );
                            let total_dur = run_start_instant.elapsed().as_millis() as i64;
                            let _ = db.record_run_complete(&run_id, "failed", &stage_ts, total_dur);
                        }
                        Self::record_global_finops(
                            repo_root,
                            &run_id,
                            task_code_str,
                            stage.as_str(),
                            "failed",
                            Some(stage_duration_ms),
                            &stage_start_ts,
                            Some(&stage_ts),
                            stage_usage,
                            sink,
                        );
                        Self::record_task_status(
                            &index_path,
                            &task_code,
                            stage.failure_status(),
                            &clock.now_iso8601(),
                            true,
                        );
                        return Err(e);
                    }
                };
                if verdict != "pass" {
                    status_log.set_stage_status(
                        stage,
                        "failed",
                        Some(&verdict),
                        None,
                        Some(&stage_ts),
                    );
                    let _ = status_log.save_to_file(&status_log_path);
                    if let Some(ref db) = db_opt {
                        if let Err(sync_err) = db.sync_task_artifacts(task_code_str, &task_dir) {
                            sink.write_err(&format!(
                                "warning: artifact sync for {task_code_str} skipped: {sync_err}"
                            ));
                        }
                        let _ = db.record_phase_log_with_usage(
                            crate::db::NewPhaseLogParams {
                                run_id: &run_id,
                                task_code: task_code_str,
                                phase: stage.as_str(),
                                status: "failed",
                                verdict: Some(&verdict),
                                log_output: transcript_text.as_deref(),
                                started_at: &stage_start_ts,
                                completed_at: Some(&stage_ts),
                                duration_ms: Some(stage_duration_ms),
                            },
                            stage_usage,
                        );
                        let total_dur = run_start_instant.elapsed().as_millis() as i64;
                        let _ = db.record_run_complete(&run_id, "failed", &stage_ts, total_dur);
                    }
                    Self::record_global_finops(
                        repo_root,
                        &run_id,
                        task_code_str,
                        stage.as_str(),
                        "failed",
                        Some(stage_duration_ms),
                        &stage_start_ts,
                        Some(&stage_ts),
                        stage_usage,
                        sink,
                    );
                    Self::record_task_status(
                        &index_path,
                        &task_code,
                        stage.failure_status(),
                        &clock.now_iso8601(),
                        true,
                    );
                    return Err(OrchestratorError::GateRejected {
                        stage: stage.as_str().to_string(),
                        verdict,
                    });
                }
                status_log.set_stage_status(stage, "complete", Some("pass"), None, Some(&stage_ts));
            } else if stage == StageKind::Verify {
                let verdict = Self::extract_verdict_from_dir(&task_dir, stage)
                    .unwrap_or_else(|| "pass".to_string());
                let has_gate_override = if let Some(ref db) = db_opt {
                    db.query_gate_overrides(task_code_str)
                        .map(|overrides| {
                            overrides.iter().any(|o| {
                                o.phase.eq_ignore_ascii_case("verify")
                                    && Self::is_pass_verdict(&o.verdict)
                            })
                        })
                        .unwrap_or(false)
                } else {
                    false
                };

                if !Self::is_pass_verdict(&verdict) && !has_gate_override {
                    status_log.set_verified_tree_hash(None);
                    status_log.set_stage_status(
                        stage,
                        "failed",
                        Some(&verdict),
                        None,
                        Some(&stage_ts),
                    );
                    let _ = status_log.save_to_file(&status_log_path);
                    if let Some(ref db) = db_opt {
                        if let Err(sync_err) = db.sync_task_artifacts(task_code_str, &task_dir) {
                            sink.write_err(&format!(
                                "warning: artifact sync for {task_code_str} skipped: {sync_err}"
                            ));
                        }
                        let _ = db.record_phase_log_with_usage(
                            crate::db::NewPhaseLogParams {
                                run_id: &run_id,
                                task_code: task_code_str,
                                phase: stage.as_str(),
                                status: "failed",
                                verdict: Some(&verdict),
                                log_output: transcript_text.as_deref(),
                                started_at: &stage_start_ts,
                                completed_at: Some(&stage_ts),
                                duration_ms: Some(stage_duration_ms),
                            },
                            stage_usage,
                        );
                        let total_dur = run_start_instant.elapsed().as_millis() as i64;
                        let _ = db.record_run_complete(&run_id, "failed", &stage_ts, total_dur);
                    }
                    Self::record_global_finops(
                        repo_root,
                        &run_id,
                        task_code_str,
                        stage.as_str(),
                        "failed",
                        Some(stage_duration_ms),
                        &stage_start_ts,
                        Some(&stage_ts),
                        stage_usage,
                        sink,
                    );
                    Self::record_task_status(
                        &index_path,
                        &task_code,
                        stage.failure_status(),
                        &clock.now_iso8601(),
                        true,
                    );
                    return Err(OrchestratorError::GateRejected {
                        stage: stage.as_str().to_string(),
                        verdict,
                    });
                }
                status_log.set_stage_status(stage, "complete", Some("pass"), None, Some(&stage_ts));
                if let Ok(Some(fp)) = git.workspace_tree_fingerprint(repo_root, &[active_dir]) {
                    status_log.set_verified_tree_hash(Some(&fp));
                    sink.write_line(&format!(
                        "[{}] recorded verified workspace tree fingerprint: {}",
                        base_name,
                        &fp[..fp.len().min(20)]
                    ));
                }
            } else if stage == StageKind::Commit {
                if let Ok(on_disk_log) = StatusLog::load_from_file(&status_log_path) {
                    let disk_verdict = on_disk_log.get_stage_verdict(stage);
                    let disk_commit = on_disk_log.get_stage_commit();
                    if disk_verdict.is_some() || disk_commit.is_some() {
                        status_log.set_stage_status(
                            stage,
                            on_disk_log.get_stage_status(stage),
                            disk_verdict,
                            disk_commit,
                            None,
                        );
                    }
                }
                let recorded_verdict = status_log.get_stage_verdict(stage).unwrap_or("");
                let recorded_commit = status_log.get_stage_commit().unwrap_or("");

                if recorded_verdict == "no_change"
                    || recorded_verdict == "none"
                    || recorded_commit == "none"
                {
                    status_log.set_stage_status(
                        stage,
                        "complete",
                        Some("no_change"),
                        Some("none"),
                        Some(&stage_ts),
                    );
                } else {
                    let after_head = git.current_short_head(repo_root)?;
                    let before_head = before_commit_head.expect("before_commit_head captured");

                    let mut record_missing_commit = |reason: String| -> OrchestratorError {
                        status_log.set_stage_status(
                            stage,
                            "failed",
                            Some("missing_evidence"),
                            None,
                            Some(&stage_ts),
                        );
                        let _ = status_log.save_to_file(&status_log_path);
                        if let Some(ref db) = db_opt {
                            if let Err(sync_err) = db.sync_task_artifacts(task_code_str, &task_dir)
                            {
                                sink.write_err(&format!(
                                    "warning: artifact sync for {task_code_str} skipped: {sync_err}"
                                ));
                            }
                            let _ = db.record_phase_log_with_usage(
                                crate::db::NewPhaseLogParams {
                                    run_id: &run_id,
                                    task_code: task_code_str,
                                    phase: stage.as_str(),
                                    status: "failed",
                                    verdict: Some("missing_evidence"),
                                    log_output: transcript_text.as_deref(),
                                    started_at: &stage_start_ts,
                                    completed_at: Some(&stage_ts),
                                    duration_ms: Some(stage_duration_ms),
                                },
                                stage_usage,
                            );
                            let total_dur = run_start_instant.elapsed().as_millis() as i64;
                            let _ = db.record_run_complete(&run_id, "failed", &stage_ts, total_dur);
                        }
                        Self::record_global_finops(
                            repo_root,
                            &run_id,
                            task_code_str,
                            stage.as_str(),
                            "failed",
                            Some(stage_duration_ms),
                            &stage_start_ts,
                            Some(&stage_ts),
                            stage_usage,
                            sink,
                        );
                        Self::record_task_status(
                            &index_path,
                            &task_code,
                            stage.failure_status(),
                            &clock.now_iso8601(),
                            true,
                        );
                        OrchestratorError::MissingCommitEvidence {
                            task_code: task_code_str.to_string(),
                            reason,
                        }
                    };

                    match (before_head, after_head) {
                        (Some(before), Some(after)) => {
                            if after != before {
                                if !git.commit_exists(repo_root, &after) {
                                    return Err(record_missing_commit(format!(
                                        "commit {} not found in git repository",
                                        after
                                    )));
                                }
                                status_log.set_stage_status(
                                    stage,
                                    "complete",
                                    Some("pass"),
                                    Some(&after),
                                    Some(&stage_ts),
                                );
                            } else if matches!(
                                git.has_working_tree_changes(repo_root, &[active_dir]),
                                Ok(Some(false))
                            ) {
                                sink.write_line(&format!(
                                    "ℹ️ [{}] No uncommitted changes in repository; recording git-commit as no_change.",
                                    base_name
                                ));
                                status_log.set_stage_status(
                                    stage,
                                    "complete",
                                    Some("no_change"),
                                    Some("none"),
                                    Some(&stage_ts),
                                );
                            } else {
                                return Err(record_missing_commit(
                                    "zero-exit agent without commit evidence: repository HEAD did not advance"
                                        .to_string(),
                                ));
                            }
                        }
                        (None, Some(after)) => {
                            if !git.commit_exists(repo_root, &after) {
                                return Err(record_missing_commit(format!(
                                    "commit {} not found in git repository",
                                    after
                                )));
                            }
                            status_log.set_stage_status(
                                stage,
                                "complete",
                                Some("pass"),
                                Some(&after),
                                Some(&stage_ts),
                            );
                        }
                        (None, None) => {
                            status_log.set_stage_status(
                                stage,
                                "complete",
                                Some("pass"),
                                Some("none"),
                                Some(&stage_ts),
                            );
                        }
                        (Some(_), None) => {
                            return Err(record_missing_commit(
                                "repository HEAD became unavailable after stage execution"
                                    .to_string(),
                            ));
                        }
                    }
                }
            } else {
                status_log.set_stage_status(stage, "complete", None, None, Some(&stage_ts));
            }

            status_log.save_to_file(&status_log_path)?;

            if let Some(ref db) = db_opt {
                if let Err(e) = db.sync_task_artifacts(task_code_str, &task_dir) {
                    sink.write_err(&format!(
                        "warning: artifact sync for {task_code_str} skipped: {e}"
                    ));
                }
                let _ = db.record_phase_log_with_usage(
                    crate::db::NewPhaseLogParams {
                        run_id: &run_id,
                        task_code: task_code_str,
                        phase: stage.as_str(),
                        status: "complete",
                        verdict: status_log.get_stage_verdict(stage).or(Some("pass")),
                        log_output: transcript_text.as_deref(),
                        started_at: &stage_start_ts,
                        completed_at: Some(&stage_ts),
                        duration_ms: Some(stage_duration_ms),
                    },
                    stage_usage,
                );
                for entry in &commentary_records {
                    if entry.target_phase.eq_ignore_ascii_case(stage.as_str()) {
                        let _ = db.mark_commentary_consumed(entry.id);
                    }
                }
            }
            Self::record_global_finops(
                repo_root,
                &run_id,
                task_code_str,
                stage.as_str(),
                "complete",
                Some(stage_duration_ms),
                &stage_start_ts,
                Some(&stage_ts),
                stage_usage,
                sink,
            );

            if index_path.exists() {
                let next_status = stage.task_status(false);
                let commit_opt = if stage == StageKind::Commit {
                    status_log
                        .get_stage_commit()
                        .filter(|c| !c.is_empty() && *c != "none")
                        .map(str::to_string)
                } else {
                    None
                };
                let _ = TaskQueue::update_index(&index_path, |tasks| {
                    for t in tasks.iter_mut() {
                        if t.code == task_code {
                            t.status = next_status;
                            t.last_updated = stage_ts.clone();
                            if let Some(ref c) = commit_opt {
                                t.commit = Some(c.clone());
                            }
                            if stage == StageKind::Commit {
                                t.paused = false;
                                t.pid = None;
                                t.user_input = None;
                            }
                            break;
                        }
                    }
                    Ok(())
                });
            }

            sink.write_line(&format!(
                "✓ Stage {} complete: {} ({:.1}s)",
                stage.as_str(),
                base_name,
                stage_duration_ms as f64 / 1000.0
            ));

            if stage == StageKind::Requirement && params.auto_decompose && !has_parent_code {
                let elaborated_spec = fs::read_to_string(&req_file).unwrap_or_default();
                let post_req_decision = Self::evaluate_decomposition_trigger(
                    &elaborated_spec,
                    effective_scope,
                    params.auto_decompose,
                    has_parent_code,
                );
                if post_req_decision.should_decompose {
                    sink.write_line(&format!(
                        "🧩 [{}] Elaborated spec warrants breakdown ({}) — decomposing into sibling tasks",
                        base_name,
                        post_req_decision.reasons.join("; ")
                    ));
                    let decomp_prompt = PromptBuilder::build_decomposition_prompt(
                        &req_file,
                        &task_dir,
                        &base_name,
                        &post_req_decision.reasons,
                    );
                    let mut decomp_transcript = crate::transcript::PhaseTranscript::new();
                    let decomp_start = clock.now_iso8601();
                    let decomp_timer = std::time::Instant::now();
                    let decomp_label = format!("{base_name}/decompose");
                    let decomp_stage_res = runner.execute_stage_with_transcript(
                        StageKind::Task,
                        &decomp_label,
                        &decomp_prompt,
                        repo_root,
                        &mut decomp_transcript,
                    );
                    let decomp_elapsed_ms = decomp_timer.elapsed().as_millis() as i64;
                    if let Err(err) = decomp_stage_res {
                        if let Some(ref store) = db_opt {
                            let rendered = decomp_transcript.render();
                            let _ = store.record_phase_log(crate::db::NewPhaseLogParams {
                                run_id: &run_id,
                                task_code: task_code_str,
                                phase: "decompose",
                                status: "failed",
                                verdict: Some("FAIL"),
                                log_output: rendered.as_deref(),
                                started_at: &decomp_start,
                                completed_at: Some(&clock.now_iso8601()),
                                duration_ms: Some(decomp_elapsed_ms),
                            });
                            let _ = store.record_run_complete(
                                &run_id,
                                "failed",
                                &clock.now_iso8601(),
                                run_start_instant.elapsed().as_millis() as i64,
                            );
                        }
                        return Err(err);
                    }
                    let plan_path = task_dir.join("epic-plan.json");
                    let raw_plan = fs::read_to_string(&plan_path).map_err(|e| {
                        OrchestratorError::StageFailed(format!(
                            "Decomposition stage did not produce {}: {e}",
                            plan_path.display()
                        ))
                    })?;
                    let plan: crate::model::DecompositionPlan = serde_json::from_str(&raw_plan)
                        .map_err(|e| {
                            OrchestratorError::StageFailed(format!(
                                "Invalid JSON in {}: {e}",
                                plan_path.display()
                            ))
                        })?;
                    let materialized = Self::materialize_decomposition_plan(
                        active_dir,
                        task_code_str,
                        &plan,
                        db_opt.as_ref(),
                        &clock.now_iso8601(),
                    )?;
                    let decomp_done_ts = clock.now_iso8601();
                    if let Some(ref store) = db_opt {
                        let rendered = decomp_transcript.render();
                        let _ = store.record_phase_log(crate::db::NewPhaseLogParams {
                            run_id: &run_id,
                            task_code: task_code_str,
                            phase: "decompose",
                            status: "complete",
                            verdict: Some("PASS"),
                            log_output: rendered.as_deref(),
                            started_at: &decomp_start,
                            completed_at: Some(&decomp_done_ts),
                            duration_ms: Some(decomp_elapsed_ms),
                        });
                        let _ = store.record_run_complete(
                            &run_id,
                            "completed",
                            &decomp_done_ts,
                            run_start_instant.elapsed().as_millis() as i64,
                        );
                    }
                    sink.write_line(&format!(
                        "✓ [{}] Decomposed after requirement elaboration into {} sibling task(s): {} (roots queued: {})",
                        base_name,
                        materialized.child_codes.len(),
                        materialized.child_codes.join(", "),
                        materialized.root_codes.join(", ")
                    ));
                    claim.release()?;
                    return Ok(());
                }
            }

            if index_path.exists() && stage != StageKind::Commit {
                let is_paused = TaskQueue::load_index(&index_path)
                    .map(|tasks| {
                        tasks
                            .iter()
                            .find(|t| t.code == task_code)
                            .map(|t| t.paused)
                            .unwrap_or(false)
                    })
                    .unwrap_or(false);
                if is_paused {
                    sink.write_line(&format!(
                        "⏸ Task {} paused gracefully at phase boundary after {}",
                        base_name,
                        stage.as_str()
                    ));
                    let ts = clock.now_iso8601();
                    if let Some(ref db) = db_opt {
                        let total_dur = run_start_instant.elapsed().as_millis() as i64;
                        let _ = db.record_run_complete(&run_id, "paused", &ts, total_dur);
                    }
                    let _ = TaskQueue::update_index(&index_path, |tasks| {
                        for t in tasks.iter_mut() {
                            if t.code == task_code {
                                t.pid = None;
                                break;
                            }
                        }
                        Ok(())
                    });
                    return Ok(());
                }
            }
        }

        let ts = clock.now_iso8601();
        if let Some(ref db) = db_opt {
            let total_dur = run_start_instant.elapsed().as_millis() as i64;
            let _ = db.record_run_complete(&run_id, "completed", &ts, total_dur);
            let _ = db.mark_all_commentary_consumed(task_code_str);
        }

        if index_path.exists() {
            let commit_hash = status_log
                .get_stage_commit()
                .filter(|c| !c.is_empty() && *c != "none")
                .map(str::to_string);
            TaskQueue::complete_task(&index_path, &task_code, commit_hash, &ts, Some(&task_dir))?;
        }

        if let Err(e) = claim.release() {
            sink.write_err(&format!("warning: {}", e));
        }
        let total_elapsed_secs = run_start_instant.elapsed().as_secs_f64();
        sink.write_line(&format!(
            "Task {} completed successfully ({:.1}s)",
            base_name, total_elapsed_secs
        ));
        Ok(())
    }

    fn explicit_task_kind_from_index(index_path: &Path, task_code: &TaskCode) -> Option<TaskKind> {
        if !index_path.is_file() {
            return None;
        }
        TaskQueue::load_index(index_path).ok().and_then(|tasks| {
            tasks
                .into_iter()
                .find(|t| t.code == *task_code)
                .and_then(|t| TaskKind::from_task_mode(t.mode.as_deref()))
        })
    }

    fn resolved_task_kind_from_artifacts(
        triage_path: &Path,
        index_path: &Path,
        task_code: &TaskCode,
    ) -> TaskKind {
        if let Ok(raw) = fs::read_to_string(triage_path) {
            if let Some(verdict) = crate::triage::parse_triage_verdict(&raw) {
                return verdict.effective_task_kind();
            }
        }
        Self::explicit_task_kind_from_index(index_path, task_code).unwrap_or(TaskKind::Feature)
    }

    fn mark_unscheduled_stages_skipped(
        status_log: &mut StatusLog,
        flow_stages: &[StageKind],
        clock: &dyn Clock,
    ) -> Result<()> {
        let ts = clock.now_iso8601();
        for &stage in &Self::STAGES {
            if !flow_stages.contains(&stage) && status_log.get_stage_status(stage) == "pending" {
                status_log.set_stage_status(stage, "skipped", None, None, Some(&ts));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn run_answer_profile_flow(
        sink: &dyn OutputSink,
        clock: &dyn Clock,
        runner: &dyn StageRunner,
        req_file: &Path,
        task_dir: &Path,
        index_path: &Path,
        task_code: &TaskCode,
        base_name: &str,
        task_code_str: &str,
        run_id: &str,
        db_opt: Option<&crate::db::SqliteStore>,
    ) -> Result<()> {
        sink.write_line(&format!(
            "💬 [{}] Running answer profile (no git workflow)",
            base_name
        ));
        let prompt = PromptBuilder::build_answer_profile_prompt(req_file, task_dir, base_name);
        let label = format!("{base_name}/answer");
        let started = clock.now_iso8601();
        let timer = std::time::Instant::now();
        let mut transcript = crate::transcript::PhaseTranscript::new();
        runner.execute_stage_with_transcript(
            StageKind::Task,
            &label,
            &prompt,
            task_dir,
            &mut transcript,
        )?;
        let elapsed_ms = timer.elapsed().as_millis() as i64;
        if let Some(store) = db_opt {
            let rendered = transcript.render();
            let _ = store.record_phase_log(crate::db::NewPhaseLogParams {
                run_id,
                task_code: task_code_str,
                phase: "answer",
                status: "complete",
                verdict: Some("PASS"),
                log_output: rendered.as_deref(),
                started_at: &started,
                completed_at: Some(&clock.now_iso8601()),
                duration_ms: Some(elapsed_ms),
            });
        }
        if index_path.is_file() {
            let ts = clock.now_iso8601();
            let _ = TaskQueue::update_index(index_path, |tasks| {
                for t in tasks.iter_mut() {
                    if t.code == *task_code {
                        t.status = crate::model::TaskStatus::TaskCompleted;
                        t.last_updated = ts.clone();
                        break;
                    }
                }
                Ok(())
            });
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_non_coding_profile(
        sink: &dyn OutputSink,
        clock: &dyn Clock,
        claim: crate::claim::TaskClaim,
        index_path: &Path,
        task_code: &TaskCode,
        task_dir: &Path,
        status_log: &mut StatusLog,
        status_log_path: &Path,
        run_id: &str,
        db_opt: Option<&crate::db::SqliteStore>,
        run_start_instant: std::time::Instant,
        base_name: &str,
    ) -> Result<()> {
        let ts = clock.now_iso8601();
        Self::mark_unscheduled_stages_skipped(status_log, &[], clock)?;
        let _ = status_log.save_to_file(status_log_path);
        if let Some(store) = db_opt {
            let total_dur = run_start_instant.elapsed().as_millis() as i64;
            let _ = store.record_run_complete(run_id, "completed", &ts, total_dur);
            let _ = store.sync_task_artifacts(task_code.as_str(), task_dir);
        }
        if index_path.is_file() {
            TaskQueue::complete_task(index_path, task_code, None, &ts, Some(task_dir))?;
        }
        claim.release()?;
        sink.write_line(&format!(
            "Task {} completed successfully ({:.1}s)",
            base_name,
            run_start_instant.elapsed().as_secs_f64()
        ));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn poll_for_task_directory_answer(
        sink: &dyn OutputSink,
        _clock: &dyn Clock,
        task_dir: &Path,
        index_path: &Path,
        task_code: &TaskCode,
        task_code_str: &str,
        question: &str,
        poll: UserInputPollConfig,
    ) -> Result<String> {
        sink.write_line(&format!(
            "❓ [{}] User input required: {}",
            task_code_str, question
        ));
        if index_path.is_file() {
            let _ = TaskQueue::update_user_input_status(index_path, task_code, Some("REQUIRED"));
        }
        Self::poll_task_directory_answer_with_config(
            sink,
            task_dir,
            index_path,
            task_code,
            task_code_str,
            question,
            poll,
        )
    }

    fn poll_task_directory_answer_with_config(
        sink: &dyn OutputSink,
        task_dir: &Path,
        index_path: &Path,
        task_code: &TaskCode,
        task_code_str: &str,
        question: &str,
        poll: UserInputPollConfig,
    ) -> Result<String> {
        let answer_file = task_dir.join(".answer");
        let max_cycles = poll.max_cycles;
        let cycle_sleep_sec = poll.cycle_sleep_sec;
        let poll_interval_sec = poll.poll_interval_sec;

        let mut cycle = 0;
        let mut answer_text: Option<String> = None;
        if answer_file.is_file() {
            let text = fs::read_to_string(&answer_file).unwrap_or_default();
            if !text.trim().is_empty() {
                answer_text = Some(text.trim().to_string());
            }
        }
        while answer_text.is_none() && cycle < max_cycles {
            cycle += 1;
            sink.write_line(&format!(
                "⏳ [{}] Waiting for user input (cycle {}/{})...",
                task_code_str, cycle, max_cycles
            ));
            let mut elapsed = 0;
            while elapsed < cycle_sleep_sec {
                if answer_file.is_file() {
                    let text = fs::read_to_string(&answer_file).unwrap_or_default();
                    if !text.trim().is_empty() {
                        answer_text = Some(text.trim().to_string());
                        break;
                    }
                }
                std::thread::sleep(Duration::from_secs(poll_interval_sec));
                elapsed += poll_interval_sec;
            }
        }
        if let Some(ans) = answer_text {
            sink.write_line(&format!("✅ [{}] User answer received!", task_code_str));
            Ok(ans)
        } else {
            if index_path.is_file() {
                let _ =
                    TaskQueue::update_user_input_status(index_path, task_code, Some("TIMED_OUT"));
            }
            Err(OrchestratorError::TaskInputDeferred {
                task_code: task_code_str.to_string(),
                question: question.to_string(),
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_triage_clarification_gate(
        sink: &dyn OutputSink,
        clock: &dyn Clock,
        runner: &dyn StageRunner,
        req_file: &Path,
        task_dir: &Path,
        _active_dir: &Path,
        index_path: &Path,
        triage_cache_path: &Path,
        base_name: &str,
        task_code_str: &str,
        run_id: &str,
        db_opt: Option<&crate::db::SqliteStore>,
    ) -> Result<()> {
        let marker = task_dir.join(".triage-clarification-used");
        let raw = fs::read_to_string(triage_cache_path).unwrap_or_default();
        let verdict = match crate::triage::parse_triage_verdict(&raw) {
            Some(v) => v,
            None => return Ok(()),
        };
        if !verdict.needs_clarification || verdict.clarifying_questions.is_empty() {
            return Ok(());
        }
        if marker.is_file() {
            return Ok(());
        }

        let questions = verdict
            .clarifying_questions
            .iter()
            .enumerate()
            .map(|(i, q)| format!("{}. {}", i + 1, q.trim()))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(task_dir.join(".waiting-answer"), &questions).map_err(|e| {
            OrchestratorError::Io {
                context: "writing triage clarifying questions".into(),
                source: e,
            }
        })?;

        let task_code = TaskCode::new(task_code_str)?;
        let answer = Self::poll_for_task_directory_answer(
            sink,
            clock,
            task_dir,
            index_path,
            &task_code,
            task_code_str,
            &questions,
            UserInputPollConfig::from_env(),
        )?;
        let now = clock.now_iso8601();
        let entry = format!(
            "\n\n### Stage 0 Triage Clarification ({})\n**Questions:**\n{}\n\n**User Answer:**\n{}\n",
            now, questions, answer
        );
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(req_file)
            .map_err(|e| OrchestratorError::Io {
                context: format!("appending triage Q&A to {}", req_file.display()),
                source: e,
            })?;
        file.write_all(entry.as_bytes())
            .map_err(|e| OrchestratorError::Io {
                context: format!("writing triage Q&A to {}", req_file.display()),
                source: e,
            })?;
        let _ = fs::remove_file(task_dir.join(".waiting-answer"));
        let _ = fs::remove_file(task_dir.join(".answer"));
        if index_path.is_file() {
            let _ = TaskQueue::update_user_input_status(index_path, &task_code, None);
        }

        let _ = fs::write(&marker, clock.now_iso8601());
        let _ = fs::remove_file(triage_cache_path);

        let spec_content = fs::read_to_string(req_file).unwrap_or_default();
        let triage_prompt = PromptBuilder::build_triage_prompt(&spec_content);
        let mut triage_transcript = crate::transcript::PhaseTranscript::new();
        let triage_label = format!("{base_name}/triage");
        let triage_start = clock.now_iso8601();
        let triage_timer = std::time::Instant::now();
        runner.execute_stage_with_transcript(
            StageKind::Task,
            &triage_label,
            &triage_prompt,
            task_dir,
            &mut triage_transcript,
        )?;
        let triage_elapsed_ms = triage_timer.elapsed().as_millis() as i64;
        let parsed = triage_transcript
            .render()
            .as_deref()
            .and_then(Self::parse_triage_verdict)
            .unwrap_or_else(crate::triage::TriageVerdict::default_feature);
        if let Ok(json_str) = serde_json::to_string_pretty(&parsed) {
            let _ = fs::write(triage_cache_path, json_str);
        }
        if let Some(store) = db_opt {
            let rendered = triage_transcript.render();
            let _ = store.record_phase_log(crate::db::NewPhaseLogParams {
                run_id,
                task_code: task_code_str,
                phase: "triage",
                status: "complete",
                verdict: Some(parsed.db_verdict_label()),
                log_output: rendered.as_deref(),
                started_at: &triage_start,
                completed_at: Some(&clock.now_iso8601()),
                duration_ms: Some(triage_elapsed_ms),
            });
        }
        sink.write_line(&format!(
            "✓ [{}] Stage 0 triage re-run after clarification",
            base_name
        ));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_user_input_clarification(
        sink: &dyn OutputSink,
        clock: &dyn Clock,
        runner: &dyn StageRunner,
        req_file: &Path,
        task_dir: &Path,
        active_dir: &Path,
        stage: StageKind,
        label: &str,
        base_name: &str,
        task_code_str: &str,
        poll: UserInputPollConfig,
    ) -> Result<()> {
        let waiting_file = task_dir.join(".waiting-answer");
        let answer_file = task_dir.join(".answer");
        let index_path = active_dir.join("index.json");
        let task_code = TaskCode::new(task_code_str)?;

        let question_raw = fs::read_to_string(&waiting_file).unwrap_or_default();
        let question = if question_raw.trim().is_empty() {
            "Clarification required from user".to_string()
        } else {
            question_raw.trim().to_string()
        };

        sink.write_line(&format!(
            "❓ [{}] User input required: {}",
            task_code_str, question
        ));

        // Mark userInput as REQUIRED in index.json if index exists
        if index_path.is_file() {
            let _ = TaskQueue::update_user_input_status(&index_path, &task_code, Some("REQUIRED"));
        }

        let ans = match Self::poll_task_directory_answer_with_config(
            sink,
            task_dir,
            &index_path,
            &task_code,
            task_code_str,
            &question,
            poll,
        ) {
            Ok(a) => a,
            Err(OrchestratorError::TaskInputDeferred {
                task_code,
                question: deferred_q,
            }) => {
                sink.write_line(&format!(
                    "⚠️ [{}] Timed out waiting for user input. Deferring task.",
                    task_code_str
                ));
                return Err(OrchestratorError::TaskInputDeferred {
                    task_code,
                    question: deferred_q,
                });
            }
            Err(e) => return Err(e),
        };

        {
            // Record Q&A in requirement-spec.md
            let now = clock.now_iso8601();
            let entry = format!(
                "\n\n### In-Flight Clarification ({})\n**Question:**\n{}\n\n**User Answer:**\n{}\n",
                now, question, ans
            );
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(req_file)
                .map_err(|e| OrchestratorError::Io {
                    context: format!("appending Q&A to {}", req_file.display()),
                    source: e,
                })?;
            file.write_all(entry.as_bytes())
                .map_err(|e| OrchestratorError::Io {
                    context: format!("writing Q&A to {}", req_file.display()),
                    source: e,
                })?;

            // Clean up sentinels
            let _ = fs::remove_file(&waiting_file);
            let _ = fs::remove_file(&answer_file);
            let _ = fs::remove_file(task_dir.join(".waiting-question-id"));

            // Clear userInput in index.json
            if index_path.is_file() {
                let _ = TaskQueue::update_user_input_status(&index_path, &task_code, None);
            }

            // Re-run stage with answer incorporated
            let mut prompt =
                PromptBuilder::build_flow_stage_prompt(stage, req_file, task_dir, base_name);
            if let Some(wwsd_guidance) = crate::wwsd::load_default_wwsd_guidance() {
                PromptBuilder::apply_wwsd_guidance(&mut prompt, &wwsd_guidance);
            }
            let commentary_records =
                PromptBuilder::load_active_commentary(task_code_str, stage, task_dir, None);
            if !commentary_records.is_empty() {
                PromptBuilder::apply_user_commentary(&mut prompt, &commentary_records);
            }
            runner.execute_stage(stage, label, &prompt, task_dir)?;
            Ok(())
        }
    }

    /// Checks whether a raw verdict string indicates approval/passing.
    pub fn is_pass_verdict(verdict: &str) -> bool {
        let v = StatusLog::sanitize_verdict(verdict);
        matches!(
            v.as_str(),
            "pass"
                | "passed"
                | "ok"
                | "success"
                | "verified"
                | "pass_with_warnings"
                | "pass_with_notes"
                | "true"
        )
    }

    /// Determines whether an already completed stage can be safely skipped,
    /// enforcing gate verdict requirements (T2) and commit evidence validation (T13).
    pub fn can_skip_stage(stage: StageKind, status_log: &StatusLog) -> Result<bool> {
        let status = status_log.get_stage_status(stage);
        if status != "complete" {
            return Ok(false);
        }

        match stage {
            StageKind::Verify | StageKind::Review => {
                let verdict = status_log.get_stage_verdict(stage).unwrap_or("");
                if !Self::is_pass_verdict(verdict) {
                    return Err(OrchestratorError::GateRejected {
                        stage: stage.as_str().to_string(),
                        verdict: verdict.to_string(),
                    });
                }
            }
            StageKind::Commit => {
                let commit = status_log.get_stage_commit().unwrap_or("");
                let verdict = status_log.get_stage_verdict(stage).unwrap_or("");
                if commit.is_empty() && verdict != "no_change" {
                    return Err(OrchestratorError::MissingCommitEvidence {
                        task_code: "unknown".to_string(),
                        reason: "git-commit marked complete but lacks commit evidence".to_string(),
                    });
                }
            }
            _ => {}
        }

        Ok(true)
    }

    /// Extracts gate verdict from candidate markdown report files,
    /// accepting Markdown emphasis and code spans around labels and values.
    pub fn extract_gate_verdict(content: &str) -> Option<String> {
        let mut last_verdict = None;
        let target_len = "verdict".len();

        for line in content.lines() {
            if line.len() < target_len {
                continue;
            }

            for (byte_idx, _) in line.char_indices() {
                if byte_idx + target_len <= line.len()
                    && line.is_char_boundary(byte_idx + target_len)
                    && line[byte_idx..byte_idx + target_len].eq_ignore_ascii_case("verdict")
                {
                    let prefix = line[..byte_idx].trim_end_matches('_');
                    let preceding_ok = prefix
                        .chars()
                        .next_back()
                        .map(|c| !c.is_alphanumeric() && c != '_')
                        .unwrap_or(true);
                    if !preceding_ok {
                        continue;
                    }

                    let rest = &line[byte_idx + target_len..];
                    let trimmed = rest.trim_start_matches(|c: char| {
                        c.is_whitespace() || matches!(c, '*' | '_' | '`')
                    });
                    if trimmed.starts_with(':')
                        || trimmed.starts_with('=')
                        || trimmed.starts_with('-')
                    {
                        let val = trimmed[1..].trim_start_matches(|c: char| {
                            c.is_whitespace() || matches!(c, '*' | '_' | '`' | '"' | '\'')
                        });
                        let token = val.split_whitespace().next().unwrap_or("");
                        let clean = StatusLog::sanitize_verdict(token);
                        if !clean.is_empty() {
                            last_verdict = Some(clean);
                            break;
                        }
                    }
                }
            }
        }
        last_verdict
    }

    /// Scans a directory for verification / review reports and extracts the latest verdict.
    pub fn extract_verdict_from_dir(task_dir: &Path, stage: StageKind) -> Option<String> {
        match stage {
            StageKind::Verify => {
                for candidate in [
                    "verify-results.md",
                    "verify-report.md",
                    "verification.md",
                    "verify.md",
                    "validation-results.md",
                    "validation.md",
                ] {
                    let p = task_dir.join(candidate);
                    if p.exists() {
                        if let Ok(c) = fs::read_to_string(&p) {
                            if let Some(v) = Self::extract_gate_verdict(&c) {
                                return Some(v);
                            }
                        }
                    }
                }
            }
            StageKind::Review => {
                for candidate in ["review-report.md", "review-results.md"] {
                    let p = task_dir.join(candidate);
                    if p.exists() {
                        if let Ok(c) = fs::read_to_string(&p) {
                            if let Some(v) = Self::extract_gate_verdict(&c) {
                                return Some(v);
                            }
                        }
                    }
                }
                if let Ok(entries) = fs::read_dir(task_dir) {
                    let mut review_files = Vec::new();
                    for entry in entries.flatten() {
                        let name = entry.file_name();
                        let name_str = name.to_string_lossy();
                        if name_str.starts_with("review-")
                            && name_str.ends_with(".md")
                            && name_str != "review-feedback.md"
                        {
                            review_files.push(entry.path());
                        }
                    }
                    review_files.sort();
                    for p in review_files {
                        if let Ok(c) = fs::read_to_string(&p) {
                            if let Some(v) = Self::extract_gate_verdict(&c) {
                                return Some(v);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        None
    }

    /// Discovers all candidate review report paths in a task directory.
    pub fn find_review_candidate_paths(task_dir: &Path) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for candidate in ["review-report.md", "review-results.md"] {
            let p = task_dir.join(candidate);
            if p.is_file() {
                paths.push(p);
            }
        }
        if let Ok(entries) = fs::read_dir(task_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with("review-")
                    && name_str.ends_with(".md")
                    && name_str != "review-feedback.md"
                    && name_str != "review-report.md"
                    && name_str != "review-results.md"
                    && p.is_file()
                {
                    paths.push(p);
                }
            }
        }
        paths.sort();
        paths
    }

    /// Resolves the gate verdict for the current review invocation, isolating current evidence
    /// from historical reports and applying deterministic conflict resolution.
    pub fn resolve_current_review_verdict(
        task_dir: &Path,
        pre_snapshot: &ReviewCandidateSnapshot,
    ) -> Result<String> {
        let current_paths = Self::find_review_candidate_paths(task_dir);
        let mut current_verdicts: Vec<(PathBuf, String)> = Vec::new();

        for path in current_paths {
            let Ok(current_hash) = file_content_hash(&path) else {
                continue;
            };
            let is_current = match pre_snapshot.files.get(&path) {
                Some(old_hash) => old_hash != &current_hash,
                None => true,
            };
            if is_current {
                if let Ok(content) = fs::read_to_string(&path) {
                    if let Some(v) = Self::extract_gate_verdict(&content) {
                        current_verdicts.push((path, v));
                    }
                }
            }
        }

        if current_verdicts.is_empty() {
            if !pre_snapshot.files.is_empty() {
                // Historical reports existed before this invocation, but no current report was generated or modified.
                return Err(OrchestratorError::GateRejected {
                    stage: StageKind::Review.as_str().to_string(),
                    verdict: "missing".to_string(),
                });
            }
            // No report files exist at all (retaining compatibility with mock / test runners)
            return Ok("pass".to_string());
        }

        // Deterministic conflict resolution: rejection evidence always overrides approval.
        if let Some((_, failing_verdict)) = current_verdicts.iter().find(|(_, v)| v != "pass") {
            return Ok(failing_verdict.clone());
        }

        Ok("pass".to_string())
    }
}

pub(crate) fn file_content_hash(path: &Path) -> std::io::Result<String> {
    let bytes = fs::read(path)?;
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in &bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Ok(format!("{:016x}", hash))
}

/// Baseline inventory of review candidate report files captured prior to stage execution.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewCandidateSnapshot {
    pub files: HashMap<PathBuf, String>,
}

impl ReviewCandidateSnapshot {
    pub fn capture(task_dir: &Path) -> Self {
        let mut files = HashMap::new();
        for path in FlowEngine::find_review_candidate_paths(task_dir) {
            if let Ok(hash) = file_content_hash(&path) {
                files.insert(path, hash);
            }
        }
        Self { files }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TaskEntry, TaskStatus};
    use crate::traits::{BufferSink, FixedClock, MockGitProvider};

    #[test]
    fn test_extract_gate_verdict() {
        let content = r#"
# Verification Report
Some details...
verdict: pass
"#;
        assert_eq!(
            FlowEngine::extract_gate_verdict(content),
            Some("pass".to_string())
        );

        let fail_content = r#"
verdict: fail
"#;
        assert_eq!(
            FlowEngine::extract_gate_verdict(fail_content),
            Some("fail".to_string())
        );
    }

    #[test]
    fn test_extract_gate_verdict_markdown_formatting() {
        for report in [
            "**Final verdict: PASS**",
            "Final verdict: **PASS**",
            "**Verdict:** **PASS**",
            "__Verdict__: __PASS__",
            "`Verdict`: `PASS`",
            "Verdict: \"**PASS**\"",
            "Verdict: **PASS** — all checks passed",
        ] {
            assert_eq!(
                FlowEngine::extract_gate_verdict(report).as_deref(),
                Some("pass"),
                "{report}"
            );
        }
        for (report, expected) in [
            ("**Final verdict: FAIL**", "fail"),
            ("Verdict: **pass_with_warnings**", "pass_with_warnings"),
            ("Verdict: **pass-fail**", "pass-fail"),
            ("Verdict: **PASS**\nVerdict: **FAIL**", "fail"),
        ] {
            assert_eq!(
                FlowEngine::extract_gate_verdict(report).as_deref(),
                Some(expected),
                "{report}"
            );
        }
    }

    #[test]
    fn test_extract_gate_verdict_unicode_boundary_safety() {
        // Expanding Unicode character U+0130 ('İ' expands under lowercase)
        assert_eq!(
            FlowEngine::extract_gate_verdict("İnceleme verdict: fail"),
            Some("fail".to_string())
        );

        // Multibyte characters surrounding keyword must not panic
        assert_eq!(FlowEngine::extract_gate_verdict("İ verdicté: fail"), None);

        // Case insensitivity across ASCII variations
        assert_eq!(
            FlowEngine::extract_gate_verdict("VERDICT: PASS"),
            Some("pass".to_string())
        );
        assert_eq!(
            FlowEngine::extract_gate_verdict("Verdict = 'pass'"),
            Some("pass".to_string())
        );
        assert_eq!(
            FlowEngine::extract_gate_verdict("verdict - \"fail\""),
            Some("fail".to_string())
        );

        // Embedded word boundaries
        assert_eq!(FlowEngine::extract_gate_verdict("averdict: fail"), None);
        assert_eq!(FlowEngine::extract_gate_verdict("subverdict: pass"), None);

        // Multi-line report with override
        let multi = "verdict: fail\nverdict: pass";
        assert_eq!(
            FlowEngine::extract_gate_verdict(multi),
            Some("pass".to_string())
        );
    }

    #[test]
    fn test_gate_verdict_rejection_in_can_skip_stage() {
        let mut log = StatusLog::default();
        log.set_stage_status(StageKind::Verify, "complete", Some("fail"), None, None);

        let result = FlowEngine::can_skip_stage(StageKind::Verify, &log);
        assert!(result.is_err());
    }

    #[test]
    fn test_commit_evidence_rejection_in_can_skip_stage() {
        let mut log = StatusLog::default();
        log.set_stage_status(StageKind::Commit, "complete", None, None, None);

        let result = FlowEngine::can_skip_stage(StageKind::Commit, &log);
        assert!(result.is_err());
    }

    #[test]
    fn test_run_task_flow_in_memory_with_mocks() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path().join("agent-work/log");
        let task_dir = active_dir.join("T88-sample-task");
        fs::create_dir_all(&task_dir).unwrap();

        let task_entry = TaskEntry {
            code: TaskCode::new("T88").unwrap(),
            slug: "sample-task".to_string(),
            title: "Sample".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-07T00:00:00Z".to_string(),
            last_updated: "2026-11-07T00:00:00Z".to_string(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        };
        let index_path = active_dir.join("index.json");
        TaskQueue::save_index(&index_path, &[task_entry]).unwrap();

        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-11-07T08:15:00Z");
        let git = MockGitProvider::with_head("initial");

        struct CommitRunner {
            git: MockGitProvider,
            index_path: std::path::PathBuf,
            observed_before_stage: std::sync::Mutex<Vec<(StageKind, TaskStatus)>>,
        }
        impl StageRunner for CommitRunner {
            fn execute_stage(&self, stage: StageKind, _: &str, _: &str, _: &Path) -> Result<()> {
                let entries = TaskQueue::load_index(&self.index_path).unwrap();
                self.observed_before_stage
                    .lock()
                    .unwrap()
                    .push((stage, entries[0].status));
                if stage == StageKind::Commit {
                    self.git.set_head("deadbeef");
                }
                Ok(())
            }
        }

        let runner = CommitRunner {
            git: git.clone(),
            index_path: index_path.clone(),
            observed_before_stage: std::sync::Mutex::new(Vec::new()),
        };

        FlowEngine::run_task_flow_with_runner(
            &sink,
            &clock,
            &git,
            &runner,
            tmp.path(),
            &active_dir,
            "T88",
        )
        .unwrap();

        let observed = runner.observed_before_stage.lock().unwrap().clone();
        assert_eq!(
            observed,
            vec![
                (StageKind::Requirement, TaskStatus::RequirementInProgress),
                (StageKind::Design, TaskStatus::DesignInProgress),
                (StageKind::Implement, TaskStatus::ImplementInProgress),
                (StageKind::Verify, TaskStatus::ImplementDone),
                (StageKind::Review, TaskStatus::VerifyDone),
                (StageKind::Commit, TaskStatus::ReviewDone),
            ]
        );

        let updated = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(updated[0].status, TaskStatus::TaskCompleted);
        assert_eq!(updated[0].commit.as_deref(), Some("deadbeef"));
        assert_eq!(updated[0].last_updated, "2026-11-07T08:15:00Z");

        let db =
            crate::db::SqliteStore::open(active_dir.parent().unwrap().join("dusky.db")).unwrap();
        let logs = db.query_latest_phase_logs("T88").unwrap();
        assert_eq!(logs.len(), 6);
        let phases: Vec<&str> = logs.iter().map(|l| l.phase.as_str()).collect();
        assert!(phases.contains(&"requirement"));
        assert!(phases.contains(&"review"));
        assert!(phases.contains(&"git-commit"));
    }

    struct CountingRunner {
        count: std::sync::atomic::AtomicUsize,
        git: Option<MockGitProvider>,
    }

    impl CountingRunner {
        fn new() -> Self {
            Self {
                count: std::sync::atomic::AtomicUsize::new(0),
                git: None,
            }
        }

        fn with_git(git: MockGitProvider) -> Self {
            Self {
                count: std::sync::atomic::AtomicUsize::new(0),
                git: Some(git),
            }
        }
    }

    impl StageRunner for CountingRunner {
        fn execute_stage(
            &self,
            stage: StageKind,
            _label: &str,
            _prompt: &str,
            work_dir: &Path,
        ) -> Result<()> {
            assert!(work_dir.join(claim::CLAIM_FILE_NAME).is_file());
            self.count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if stage == StageKind::Commit {
                if let Some(ref g) = self.git {
                    g.set_head("abc1234_new");
                }
            }
            Ok(())
        }
    }

    fn flow_fixture() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("T7-claim-probe");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("requirement-spec.md"), "# T7").unwrap();
        (tmp, dir)
    }

    #[test]
    fn test_normalize_code_uppercases_task_prefix_only() {
        assert_eq!(FlowEngine::normalize_code("21"), "T21");
        assert_eq!(FlowEngine::normalize_code("t21"), "T21");
        assert_eq!(FlowEngine::normalize_code(" T21 "), "T21");
        assert_eq!(FlowEngine::normalize_code("t21-slug"), "t21-slug");
        assert_eq!(FlowEngine::normalize_code("tx"), "tx");
        assert_eq!(FlowEngine::normalize_code("t"), "t");
    }

    #[test]
    fn test_flow_returns_busy_without_running_stages_when_claimed() {
        let (tmp, dir) = flow_fixture();
        let held = claim::acquire(&dir, EntryPoint::Task, &FixedClock::new("t0"))
            .unwrap()
            .into_result("T7")
            .unwrap();
        let sink = BufferSink::new();
        let runner = CountingRunner::new();
        let err = FlowEngine::run_task_flow_with_runner(
            &sink,
            &FixedClock::new("t1"),
            &MockGitProvider::with_head("abc1234"),
            &runner,
            tmp.path(),
            tmp.path(),
            "t7",
        )
        .unwrap_err();
        assert!(matches!(err, OrchestratorError::TaskBusy { .. }));
        assert_eq!(runner.count.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(!dir.join("status.log").exists());
        drop(held);
    }

    #[test]
    fn test_flow_releases_claim_after_success_and_failure() {
        let (tmp, dir) = flow_fixture();
        let sink = BufferSink::new();
        let git = MockGitProvider::with_head("abc1234");
        let runner = CountingRunner::with_git(git.clone());
        FlowEngine::run_task_flow_with_runner(
            &sink,
            &FixedClock::new("t1"),
            &git,
            &runner,
            tmp.path(),
            tmp.path(),
            "T7",
        )
        .unwrap();
        assert!(!dir.join(claim::CLAIM_FILE_NAME).exists());

        struct Failing;
        impl StageRunner for Failing {
            fn execute_stage(&self, _: StageKind, _: &str, _: &str, _: &Path) -> Result<()> {
                Err(OrchestratorError::StageFailed("boom".into()))
            }
        }
        fs::remove_file(dir.join("status.log")).unwrap();
        assert!(FlowEngine::run_task_flow_with_runner(
            &sink,
            &FixedClock::new("t2"),
            &MockGitProvider::with_head("abc1234"),
            &Failing,
            tmp.path(),
            tmp.path(),
            "T7",
        )
        .is_err());
        assert!(!dir.join(claim::CLAIM_FILE_NAME).exists());
    }

    #[test]
    fn test_flow_does_not_replay_stages_completed_while_waiting() {
        let (tmp, dir) = flow_fixture();
        let mut log = StatusLog::default();
        for stage in [StageKind::Requirement, StageKind::Design] {
            log.set_stage_status(stage, "complete", None, None, Some("t0"));
        }
        log.save_to_file(&dir.join("status.log")).unwrap();
        let sink = BufferSink::new();
        let git = MockGitProvider::with_head("abc1234");
        let runner = CountingRunner::with_git(git.clone());
        FlowEngine::run_task_flow_with_runner(
            &sink,
            &FixedClock::new("t1"),
            &git,
            &runner,
            tmp.path(),
            tmp.path(),
            "T7",
        )
        .unwrap();
        assert_eq!(runner.count.load(std::sync::atomic::Ordering::SeqCst), 4);
    }

    #[test]
    fn test_resolve_current_review_verdict_current_fail_beats_historical_pass() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        // 1. Historical review-report.md with PASS
        let hist = dir.join("review-report.md");
        fs::write(&hist, "# Review\nverdict: pass\n").unwrap();
        let snapshot = ReviewCandidateSnapshot::capture(dir);

        // 2. Current invocation produces review-results.md with FAIL
        let current = dir.join("review-results.md");
        fs::write(&current, "# Review Results\nverdict: fail\n").unwrap();

        let verdict = FlowEngine::resolve_current_review_verdict(dir, &snapshot).unwrap();
        assert_eq!(verdict, "fail");
    }

    #[test]
    fn test_resolve_current_review_verdict_current_hash_fail_beats_historical_hash_pass() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        // 1. Historical review-111111.md with PASS
        let hist = dir.join("review-111111.md");
        fs::write(&hist, "# Review\nverdict: pass\n").unwrap();
        let snapshot = ReviewCandidateSnapshot::capture(dir);

        // 2. Current invocation produces review-999999.md with FAIL
        let current = dir.join("review-999999.md");
        fs::write(&current, "# Review\nverdict: fail\n").unwrap();

        let verdict = FlowEngine::resolve_current_review_verdict(dir, &snapshot).unwrap();
        assert_eq!(verdict, "fail");
    }

    #[test]
    fn test_resolve_current_review_verdict_historical_alone_returns_missing_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        // 1. Historical review-report.md with PASS
        let hist = dir.join("review-report.md");
        fs::write(&hist, "# Review\nverdict: pass\n").unwrap();
        let snapshot = ReviewCandidateSnapshot::capture(dir);

        // 2. Current invocation runs but produces no new files and modifies nothing
        let err = FlowEngine::resolve_current_review_verdict(dir, &snapshot).unwrap_err();
        match err {
            OrchestratorError::GateRejected { stage, verdict } => {
                assert_eq!(stage, "review");
                assert_eq!(verdict, "missing");
            }
            other => panic!("expected GateRejected missing, got {:?}", other),
        }
    }

    #[test]
    fn test_resolve_current_review_verdict_current_pass_succeeds() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        // 1. Historical review-report.md with FAIL
        let hist = dir.join("review-report.md");
        fs::write(&hist, "# Review\nverdict: fail\n").unwrap();
        let snapshot = ReviewCandidateSnapshot::capture(dir);

        // 2. Current invocation rewrites review-report.md with PASS
        fs::write(&hist, "# Review\nverdict: pass\nAll issues resolved\n").unwrap();

        let verdict = FlowEngine::resolve_current_review_verdict(dir, &snapshot).unwrap();
        assert_eq!(verdict, "pass");
    }

    #[test]
    fn test_resolve_current_review_verdict_conflicting_current_reports_prefers_fail() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let snapshot = ReviewCandidateSnapshot::capture(dir);

        // Current invocation writes both a PASS report and a FAIL report
        fs::write(dir.join("review-report.md"), "verdict: pass\n").unwrap();
        fs::write(dir.join("review-results.md"), "verdict: fail\n").unwrap();

        let verdict = FlowEngine::resolve_current_review_verdict(dir, &snapshot).unwrap();
        assert_eq!(verdict, "fail");
    }

    #[test]
    fn test_run_task_flow_historical_pass_does_not_mask_current_fail() {
        let (tmp, dir) = flow_fixture();
        let sink = BufferSink::new();

        // Pre-create historical review-report.md with pass
        fs::write(
            dir.join("review-report.md"),
            "# Historical\nverdict: pass\n",
        )
        .unwrap();

        // Stage runner writes review-results.md with fail during review stage
        struct ReviewFailingRunner;
        impl StageRunner for ReviewFailingRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                _: &str,
                _: &str,
                work_dir: &Path,
            ) -> Result<()> {
                if stage == StageKind::Review {
                    fs::write(
                        work_dir.join("review-results.md"),
                        "# Current\nverdict: fail\n",
                    )
                    .unwrap();
                }
                Ok(())
            }
        }

        let err = FlowEngine::run_task_flow_with_runner(
            &sink,
            &FixedClock::new("t1"),
            &MockGitProvider::with_head("abc1234"),
            &ReviewFailingRunner,
            tmp.path(),
            tmp.path(),
            "T7",
        )
        .unwrap_err();

        match err {
            OrchestratorError::GateRejected { stage, verdict } => {
                assert_eq!(stage, "review");
                assert_eq!(verdict, "fail");
            }
            other => panic!("expected GateRejected fail, got {:?}", other),
        }
        assert!(!dir.join(claim::CLAIM_FILE_NAME).exists());
    }

    #[test]
    fn test_run_task_flow_historical_pass_with_no_current_decision_fails() {
        let (tmp, dir) = flow_fixture();
        let sink = BufferSink::new();

        // Pre-create historical review-report.md with pass
        fs::write(
            dir.join("review-report.md"),
            "# Historical\nverdict: pass\n",
        )
        .unwrap();

        // CountingRunner creates no files during review stage
        let runner = CountingRunner::new();

        let err = FlowEngine::run_task_flow_with_runner(
            &sink,
            &FixedClock::new("t1"),
            &MockGitProvider::with_head("abc1234"),
            &runner,
            tmp.path(),
            tmp.path(),
            "T7",
        )
        .unwrap_err();

        match err {
            OrchestratorError::GateRejected { stage, verdict } => {
                assert_eq!(stage, "review");
                assert_eq!(verdict, "missing");
            }
            other => panic!("expected GateRejected missing, got {:?}", other),
        }
        assert!(!dir.join(claim::CLAIM_FILE_NAME).exists());
    }

    #[test]
    fn test_flow_commit_fails_when_runner_creates_no_commit_and_no_verdict() {
        let (tmp, dir) = flow_fixture();
        let sink = BufferSink::new();
        let git = MockGitProvider::with_head("abc1234");
        // Runner creates no commit on commit stage
        let runner = CountingRunner::new();

        let err = FlowEngine::run_task_flow_with_runner(
            &sink,
            &FixedClock::new("t1"),
            &git,
            &runner,
            tmp.path(),
            tmp.path(),
            "T7",
        )
        .unwrap_err();

        match err {
            OrchestratorError::MissingCommitEvidence { reason, .. } => {
                assert!(reason.contains("HEAD did not advance"));
            }
            other => panic!("expected MissingCommitEvidence, got {:?}", other),
        }

        let status_log = StatusLog::load_from_file(&dir.join("status.log")).unwrap();
        assert_eq!(status_log.get_stage_status(StageKind::Commit), "failed");
        assert_eq!(
            status_log.get_stage_verdict(StageKind::Commit),
            Some("missing_evidence")
        );
    }

    #[test]
    fn test_flow_commit_succeeds_when_runner_advances_head() {
        let (tmp, dir) = flow_fixture();
        let sink = BufferSink::new();
        let git = MockGitProvider::with_head("abc1234");

        struct AdvancingCommitRunner(MockGitProvider);
        impl StageRunner for AdvancingCommitRunner {
            fn execute_stage(&self, stage: StageKind, _: &str, _: &str, _: &Path) -> Result<()> {
                if stage == StageKind::Commit {
                    self.0.set_head("fedcba9");
                }
                Ok(())
            }
        }

        FlowEngine::run_task_flow_with_runner(
            &sink,
            &FixedClock::new("t1"),
            &git,
            &AdvancingCommitRunner(git.clone()),
            tmp.path(),
            tmp.path(),
            "T7",
        )
        .unwrap();

        let status_log = StatusLog::load_from_file(&dir.join("status.log")).unwrap();
        assert_eq!(status_log.get_stage_status(StageKind::Commit), "complete");
        assert_eq!(
            status_log.get_stage_verdict(StageKind::Commit),
            Some("pass")
        );
        assert_eq!(status_log.get_stage_commit(), Some("fedcba9"));
    }

    #[test]
    fn test_flow_commit_succeeds_with_explicit_no_change_verdict() {
        let (tmp, dir) = flow_fixture();
        let sink = BufferSink::new();
        let git = MockGitProvider::with_head("abc1234");

        struct NoChangeCommitRunner;
        impl StageRunner for NoChangeCommitRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                _: &str,
                _: &str,
                work_dir: &Path,
            ) -> Result<()> {
                if stage == StageKind::Commit {
                    let mut log =
                        StatusLog::load_from_file(&work_dir.join("status.log")).unwrap_or_default();
                    log.set_stage_status(
                        StageKind::Commit,
                        "complete",
                        Some("no_change"),
                        Some("none"),
                        None,
                    );
                    let _ = log.save_to_file(&work_dir.join("status.log"));
                }
                Ok(())
            }
        }

        FlowEngine::run_task_flow_with_runner(
            &sink,
            &FixedClock::new("t1"),
            &git,
            &NoChangeCommitRunner,
            tmp.path(),
            tmp.path(),
            "T7",
        )
        .unwrap();

        let status_log = StatusLog::load_from_file(&dir.join("status.log")).unwrap();
        assert_eq!(status_log.get_stage_status(StageKind::Commit), "complete");
        assert_eq!(
            status_log.get_stage_verdict(StageKind::Commit),
            Some("no_change")
        );
        assert_eq!(status_log.get_stage_commit(), Some("none"));
    }

    #[test]
    fn test_flow_in_flight_user_input_answer_resumes_stage() {
        let tmp = tempfile::tempdir().unwrap();
        let task_dir = tmp.path().join("T902-test");
        fs::create_dir_all(&task_dir).unwrap();
        fs::write(task_dir.join("requirement-spec.md"), "# Spec\n").unwrap();
        fs::write(task_dir.join(".waiting-answer"), "Which database?").unwrap();
        fs::write(task_dir.join(".answer"), "PostgreSQL").unwrap();

        let index_file = tmp.path().join("index.json");
        let task_code = TaskCode::new("T902").unwrap();
        let tasks = vec![TaskEntry {
            code: task_code.clone(),
            slug: "test".to_string(),
            title: "Test Task".to_string(),
            status: crate::model::TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        }];
        TaskQueue::save_index(&index_file, &tasks).unwrap();

        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-11-08T09:00:00Z");
        let runner = NoopStageRunner;

        FlowEngine::handle_user_input_clarification(
            &sink,
            &clock,
            &runner,
            &task_dir.join("requirement-spec.md"),
            &task_dir,
            tmp.path(),
            StageKind::Requirement,
            "T902/requirement",
            "T902-test",
            "T902",
            UserInputPollConfig::from_env(),
        )
        .unwrap();

        // Sentinels should be removed
        assert!(!task_dir.join(".waiting-answer").exists());
        assert!(!task_dir.join(".answer").exists());

        // Clarification appended to spec
        let spec_content =
            fs::read_to_string(task_dir.join("requirement-spec.md")).unwrap_or_default();
        assert!(spec_content.contains("### In-Flight Clarification"));
        assert!(spec_content.contains("Which database?"));
        assert!(spec_content.contains("PostgreSQL"));

        // Index userInput cleared
        let loaded = TaskQueue::load_index(&index_file).unwrap();
        assert_eq!(loaded[0].user_input, None);
    }

    #[test]
    fn test_flow_in_flight_user_input_timeout_defers_task() {
        let tmp = tempfile::tempdir().unwrap();
        let task_dir = tmp.path().join("T901-test");
        fs::create_dir_all(&task_dir).unwrap();
        fs::write(task_dir.join("requirement-spec.md"), "# Spec\n").unwrap();
        fs::write(task_dir.join(".waiting-answer"), "Choose approach A or B").unwrap();

        let index_file = tmp.path().join("index.json");
        let task_code = TaskCode::new("T901").unwrap();
        let tasks = vec![TaskEntry {
            code: task_code.clone(),
            slug: "test".to_string(),
            title: "Test Task".to_string(),
            status: crate::model::TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        }];
        TaskQueue::save_index(&index_file, &tasks).unwrap();

        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-11-08T09:00:00Z");
        let runner = NoopStageRunner;

        let res = FlowEngine::handle_user_input_clarification(
            &sink,
            &clock,
            &runner,
            &task_dir.join("requirement-spec.md"),
            &task_dir,
            tmp.path(),
            StageKind::Requirement,
            "T901/requirement",
            "T901-test",
            "T901",
            UserInputPollConfig::fast_test_timeout(),
        );

        let err = res.unwrap_err();
        assert!(matches!(
            err,
            OrchestratorError::TaskInputDeferred { ref task_code, .. } if task_code == "T901"
        ));

        // Index userInput updated to TIMED_OUT
        let loaded = TaskQueue::load_index(&index_file).unwrap();
        assert_eq!(loaded[0].user_input.as_deref(), Some("TIMED_OUT"));
    }

    #[test]
    fn test_task_commentary_injected_at_next_phase_and_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path().join("agent-work/log");
        let task_dir = active_dir.join("T89-comment-flow");
        fs::create_dir_all(&task_dir).unwrap();

        let task_entry = TaskEntry {
            code: TaskCode::new("T89").unwrap(),
            slug: "comment-flow".to_string(),
            title: "Comment Flow".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-12T00:00:00Z".to_string(),
            last_updated: "2026-11-12T00:00:00Z".to_string(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        };
        let index_path = active_dir.join("index.json");
        TaskQueue::save_index(&index_path, &[task_entry]).unwrap();

        // 1. Initialize SQLite database and record operator commentary
        let db_path = active_dir.join("dusky.db");
        let db = crate::db::SqliteStore::open(&db_path).unwrap();
        db.record_commentary(crate::db::NewCommentaryParams {
            task_code: "T89",
            target_phase: "any",
            commentary: "Strictly use mock runner and Australian English.",
            author: "operator",
            created_at: "2026-11-12T01:00:00Z",
        })
        .unwrap();

        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-11-12T08:15:00Z");
        let git = MockGitProvider::with_head("initial");

        struct PromptCapturingRunner {
            prompts: std::sync::Mutex<Vec<(StageKind, String)>>,
            git: MockGitProvider,
        }
        impl StageRunner for PromptCapturingRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                _: &str,
                prompt: &str,
                _: &Path,
            ) -> Result<()> {
                self.prompts
                    .lock()
                    .unwrap()
                    .push((stage, prompt.to_string()));
                if stage == StageKind::Commit {
                    self.git.set_head("fedcba98");
                }
                Ok(())
            }
        }

        let capturing_runner = PromptCapturingRunner {
            prompts: std::sync::Mutex::new(Vec::new()),
            git: git.clone(),
        };

        // Run flow across phases
        FlowEngine::run_task_flow_with_runner(
            &sink,
            &clock,
            &git,
            &capturing_runner,
            tmp.path(),
            &active_dir,
            "T89",
        )
        .expect("run flow");

        let recorded_prompts = capturing_runner.prompts.lock().unwrap().clone();
        assert!(!recorded_prompts.is_empty());

        // Verify that every phase prompt received the critical user instruction banner at the top
        for (stage, prompt) in &recorded_prompts {
            assert!(
                prompt.starts_with("================================================================================"),
                "Stage {} prompt should start with critical user instruction banner",
                stage.as_str()
            );
            assert!(
                prompt.contains("CRITICAL USER INSTRUCTION (HIGHEST PRIORITY)"),
                "Stage {} prompt should have highest priority header",
                stage.as_str()
            );
            assert!(
                prompt.contains("Strictly use mock runner and Australian English."),
                "Stage {} prompt should contain user comment",
                stage.as_str()
            );
        }

        // 2. Test filesystem commentary.md fallback
        let task_dir_2 = active_dir.join("T90-disk-comment");
        fs::create_dir_all(&task_dir_2).unwrap();
        let task_entry_2 = TaskEntry {
            code: TaskCode::new("T90").unwrap(),
            slug: "disk-comment".to_string(),
            title: "Disk Comment".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-12T00:00:00Z".to_string(),
            last_updated: "2026-11-12T00:00:00Z".to_string(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        };
        TaskQueue::save_index(&index_path, &[task_entry_2]).unwrap();

        fs::write(
            task_dir_2.join("commentary.md"),
            "### [2026-11-12T02:00:00Z] Target: any (by operator)\nAdhere to zero-warning clippy check.\n",
        )
        .unwrap();

        let git_2 = MockGitProvider::with_head("initial2");
        let capturing_runner_2 = PromptCapturingRunner {
            prompts: std::sync::Mutex::new(Vec::new()),
            git: git_2.clone(),
        };

        FlowEngine::run_task_flow_with_runner(
            &sink,
            &clock,
            &git_2,
            &capturing_runner_2,
            tmp.path(),
            &active_dir,
            "T90",
        )
        .expect("run flow with commentary.md fallback");

        let recorded_prompts_2 = capturing_runner_2.prompts.lock().unwrap().clone();
        assert!(!recorded_prompts_2.is_empty());
        for (stage, prompt) in &recorded_prompts_2 {
            assert!(
                prompt.contains("Adhere to zero-warning clippy check."),
                "Stage {} prompt should contain disk comment",
                stage.as_str()
            );
        }
    }

    #[test]
    fn test_task_commentary_phase_targeting_and_task_isolation() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path().join("agent-work/log");
        let task_dir = active_dir.join("T91-isolation-flow");
        fs::create_dir_all(&task_dir).unwrap();

        let task_entry = TaskEntry {
            code: TaskCode::new("T91").unwrap(),
            slug: "isolation-flow".to_string(),
            title: "Isolation Flow".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-12T00:00:00Z".to_string(),
            last_updated: "2026-11-12T00:00:00Z".to_string(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        };
        let index_path = active_dir.join("index.json");
        TaskQueue::save_index(&index_path, &[task_entry]).unwrap();

        let db_path = active_dir.join("dusky.db");
        let db = crate::db::SqliteStore::open(&db_path).unwrap();

        // Commentary for T91 targeting implement only
        let _id_t91 = db
            .record_commentary(crate::db::NewCommentaryParams {
                task_code: "T91",
                target_phase: "implement",
                commentary: "Only implement must see this instruction.",
                author: "architect",
                created_at: "2026-11-12T01:00:00Z",
            })
            .unwrap();

        // Commentary for unrelated task T999
        db.record_commentary(crate::db::NewCommentaryParams {
            task_code: "T999",
            target_phase: "implement",
            commentary: "Foreign task directive.",
            author: "foreign",
            created_at: "2026-11-12T01:00:00Z",
        })
        .unwrap();

        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-11-12T08:15:00Z");
        let git = MockGitProvider::with_head("initial");

        struct CapturingRunner {
            prompts: std::sync::Mutex<Vec<(StageKind, String)>>,
            git: MockGitProvider,
        }
        impl StageRunner for CapturingRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                _: &str,
                prompt: &str,
                _: &Path,
            ) -> Result<()> {
                self.prompts
                    .lock()
                    .unwrap()
                    .push((stage, prompt.to_string()));
                if stage == StageKind::Commit {
                    self.git.set_head("12345678");
                }
                Ok(())
            }
        }

        let capturing_runner = CapturingRunner {
            prompts: std::sync::Mutex::new(Vec::new()),
            git: git.clone(),
        };

        FlowEngine::run_task_flow_with_runner(
            &sink,
            &clock,
            &git,
            &capturing_runner,
            tmp.path(),
            &active_dir,
            "T91",
        )
        .expect("run flow");

        let recorded = capturing_runner.prompts.lock().unwrap().clone();
        for (stage, prompt) in &recorded {
            // Task isolation: foreign task directive must never appear
            assert!(!prompt.contains("Foreign task directive."));

            if stage == &StageKind::Implement {
                assert!(prompt.contains("Only implement must see this instruction."));
            } else {
                // Phase targeting: other stages must not receive implement guidance
                assert!(!prompt.contains("Only implement must see this instruction."));
            }
        }

        // Consumption: verify that the implement commentary was marked consumed
        let unconsumed = db.query_unconsumed_commentary("T91", "implement").unwrap();
        assert!(unconsumed.is_empty());
    }

    #[test]
    fn test_flow_registration_failure_leaves_prior_run_and_task_state_intact() {
        let (tmp, first_task) = flow_fixture();
        let active_dir = tmp.path();
        let second_task = active_dir.join("T8-second-task");
        fs::create_dir(&second_task).unwrap();
        let index_path = active_dir.join("index.json");
        fs::write(
            &index_path,
            r#"[{"code":"T7","slug":"claim-probe","status":"BACKLOG"},{"code":"T8","slug":"second-task","status":"BACKLOG"}]"#,
        )
        .unwrap();
        let index_before = fs::read(&index_path).unwrap();
        let checkpoint = first_task.join("status.log");
        let initial_checkpoint = "requirement:\n  status: complete\n";
        fs::write(&checkpoint, initial_checkpoint).unwrap();

        let db_path = active_dir.join("run-fixture.db");
        let db = crate::db::SqliteStore::open(&db_path).unwrap();
        let existing_run = "prior-run";
        let started = "2026-11-07T08:00:00Z";
        let completed = "2026-11-07T08:00:01Z";
        db.record_run_start(crate::db::NewRunParams {
            run_id: existing_run,
            task_code: "T7",
            slug: "claim-probe",
            provider: "fixture",
            model: None,
            started_at: started,
        })
        .unwrap();
        db.record_phase_log(crate::db::NewPhaseLogParams {
            run_id: existing_run,
            task_code: "T7",
            phase: "review",
            status: "complete",
            verdict: Some("pass"),
            log_output: Some("original transcript"),
            started_at: started,
            completed_at: Some(completed),
            duration_ms: Some(1000),
        })
        .unwrap();
        db.record_run_complete(existing_run, "completed", completed, 1000)
            .unwrap();
        let prior_runs = db.query_task_runs("T7").unwrap();
        let prior_phases = db.query_phase_logs(existing_run).unwrap();
        rusqlite::Connection::open(&db_path)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_fixture_run BEFORE INSERT ON task_runs
                 WHEN NEW.run_id = 'trigger-rejected'
                 BEGIN SELECT RAISE(ABORT, 'fixture registration blocked'); END;",
            )
            .unwrap();

        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-11-07T08:15:00Z");
        let git = MockGitProvider::with_head("initial");
        let runner = CountingRunner::new();
        for (code, run, diagnostic) in [
            ("T7", existing_run, "UNIQUE constraint failed"),
            ("T8", existing_run, "UNIQUE constraint failed"),
            ("T8", "trigger-rejected", "fixture registration blocked"),
        ] {
            let error = FlowEngine::run_task_flow_with_runner_and_context(
                &sink,
                &clock,
                &git,
                &runner,
                FlowRunParams {
                    repo_root: active_dir,
                    active_dir,
                    task_code: code,
                    db_path: Some(&db_path),
                    run_id: Some(run),
                    observation_mode: crate::model::ObservationMode::Off,
                    auto_decompose: false,
                    task_scope: crate::model::TaskScope::Auto,
                },
            )
            .unwrap_err();
            match error {
                OrchestratorError::RunRegistration {
                    run_id,
                    task_code,
                    source,
                } => {
                    assert_eq!(run_id, run);
                    assert_eq!(task_code, code);
                    assert!(source.to_string().contains(diagnostic));
                }
                other => panic!("unexpected error: {other}"),
            }
            assert_eq!(db.query_task_runs("T7").unwrap(), prior_runs);
            assert_eq!(db.query_phase_logs(existing_run).unwrap(), prior_phases);
            assert!(db.query_task_runs("T8").unwrap().is_empty());
            assert!(db.query_phase_logs("trigger-rejected").unwrap().is_empty());
            assert_eq!(fs::read(&index_path).unwrap(), index_before);
            assert_eq!(fs::read_to_string(&checkpoint).unwrap(), initial_checkpoint);
            assert!(!second_task.join("status.log").exists());
            for task in [&first_task, &second_task] {
                assert!(!task.join(claim::CLAIM_FILE_NAME).exists());
            }
        }
        assert_eq!(runner.count.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn test_flow_requires_explicit_database_but_allows_failed_discovery() {
        let (tmp, task_dir) = flow_fixture();
        let active_dir = tmp.path();
        let inaccessible_db = active_dir.join("dusky.db");
        fs::create_dir(&inaccessible_db).unwrap();
        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-11-07T08:15:00Z");
        let git = MockGitProvider::with_head("initial");
        let runner = CountingRunner::with_git(git.clone());
        let mut params = FlowRunParams {
            repo_root: active_dir,
            active_dir,
            task_code: "T7",
            db_path: Some(&inaccessible_db),
            run_id: Some("run-offline"),
            observation_mode: crate::model::ObservationMode::Off,
            auto_decompose: false,
            task_scope: crate::model::TaskScope::Auto,
        };

        let error = FlowEngine::run_task_flow_with_runner_and_context(
            &sink,
            &clock,
            &git,
            &runner,
            params.clone(),
        )
        .unwrap_err();
        assert!(
            matches!(error, OrchestratorError::RunDatabaseOpen { path, .. } if path == inaccessible_db)
        );
        assert_eq!(runner.count.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(!task_dir.join(claim::CLAIM_FILE_NAME).exists());

        params.db_path = None;
        FlowEngine::run_task_flow_with_runner_and_context(&sink, &clock, &git, &runner, params)
            .unwrap();
        assert_eq!(runner.count.load(std::sync::atomic::Ordering::SeqCst), 6);
        assert!(!task_dir.join(claim::CLAIM_FILE_NAME).exists());
    }

    #[test]
    fn test_flow_persists_phase_local_transcripts() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path().join("agent-work/log");
        let task_dir = active_dir.join("T92-transcript-task");
        fs::create_dir_all(&task_dir).unwrap();
        let db_path = tmp.path().join("transcripts.db");

        struct MarkerRunner;
        impl StageRunner for MarkerRunner {
            fn execute_stage(&self, _: StageKind, _: &str, _: &str, _: &Path) -> Result<()> {
                Ok(())
            }
            fn execute_stage_with_transcript(
                &self,
                stage: StageKind,
                _: &str,
                _: &str,
                _: &Path,
                transcript: &mut crate::transcript::PhaseTranscript,
            ) -> Result<()> {
                match stage {
                    StageKind::Requirement => {
                        transcript.record_attempt("primary", b"REQ-OUT", b"", 0);
                        Ok(())
                    }
                    _ => {
                        transcript.record_attempt("primary", b"DES-OUT", b"DES-ERR", 1);
                        Err(OrchestratorError::StageFailed("design failed".into()))
                    }
                }
            }
        }

        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-11-07T08:15:00Z");
        let git = MockGitProvider::with_head("initial");
        let result = FlowEngine::run_task_flow_with_runner_and_context(
            &sink,
            &clock,
            &git,
            &MarkerRunner,
            FlowRunParams {
                repo_root: tmp.path(),
                active_dir: &active_dir,
                task_code: "T92",
                db_path: Some(&db_path),
                run_id: Some("run-T92-fixed"),
                observation_mode: crate::model::ObservationMode::Off,
                auto_decompose: false,
                task_scope: crate::model::TaskScope::Auto,
            },
        );
        assert!(result.is_err());

        let db = crate::db::SqliteStore::open(&db_path).unwrap();
        let runs = db.query_task_runs("T92").unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run_id, "run-T92-fixed");
        assert_eq!(runs[0].status, "failed");
        assert!(runs[0].completed_at.is_some());
        let logs = db.query_phase_logs("run-T92-fixed").unwrap();
        let req = logs.iter().find(|l| l.phase == "requirement").unwrap();
        let design = logs.iter().find(|l| l.phase == "design").unwrap();
        let req_out = req.log_output.as_deref().unwrap();
        let design_out = design.log_output.as_deref().unwrap();
        assert!(req_out.contains("REQ-OUT"));
        assert!(!req_out.contains("DES-"));
        assert!(design_out.contains("--- stdout ---\nDES-OUT"));
        assert!(design_out.contains("--- stderr ---\nDES-ERR"));
        assert!(!design_out.contains("REQ-OUT"));
    }

    #[test]
    fn test_t288_conditional_research_skips_routine_and_runs_when_triggered() {
        use std::sync::Mutex;

        struct RecordingRunner {
            stages: Mutex<Vec<StageKind>>,
            task_dir: PathBuf,
            git: MockGitProvider,
        }
        impl StageRunner for RecordingRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                _label: &str,
                _prompt: &str,
                work_dir: &Path,
            ) -> Result<()> {
                self.stages.lock().unwrap().push(stage);
                if stage == StageKind::Research {
                    fs::write(
                        work_dir.join("research.md"),
                        "# Research Findings\n- Confidence: HIGH\n",
                    )
                    .unwrap();
                } else if stage == StageKind::Verify {
                    fs::write(work_dir.join("verify-results.md"), "verdict: pass\n").unwrap();
                } else if stage == StageKind::Review {
                    fs::write(work_dir.join("review-report.md"), "verdict: pass\n").unwrap();
                } else if stage == StageKind::Commit {
                    self.git.set_head("abc1234");
                    let mut log =
                        StatusLog::load_from_file(&self.task_dir.join("status.log")).unwrap();
                    log.set_stage_status(
                        StageKind::Commit,
                        "complete",
                        None,
                        Some("abc1234"),
                        Some("2026-12-16T12:00:00Z"),
                    );
                    log.save_to_file(&self.task_dir.join("status.log")).unwrap();
                }
                Ok(())
            }
        }

        // Case 1: Routine self-contained task skips research with zero extra provider calls
        let tmp_routine = tempfile::tempdir().unwrap();
        let active_routine = tmp_routine.path().join("agent-work/log");
        let task_routine = active_routine.join("T288-routine-cleanup");
        fs::create_dir_all(&task_routine).unwrap();
        fs::write(
            task_routine.join("requirement-spec.md"),
            "# T288 Routine\nRefactor internal formatting helper in dusky-core.\n",
        )
        .unwrap();
        fs::write(
            task_routine.join("status.log"),
            "task:\n  status: complete\nrequirement:\n  status: pending\n",
        )
        .unwrap();

        let git = MockGitProvider::with_head("before");
        let runner_routine = RecordingRunner {
            stages: Mutex::new(Vec::new()),
            task_dir: task_routine.clone(),
            git: git.clone(),
        };
        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-12-16T12:00:00Z");
        FlowEngine::run_task_flow_with_runner(
            &sink,
            &clock,
            &git,
            &runner_routine,
            tmp_routine.path(),
            &active_routine,
            "T288",
        )
        .expect("routine flow succeeds");

        let executed_routine = runner_routine.stages.lock().unwrap().clone();
        assert_eq!(
            executed_routine,
            vec![
                StageKind::Requirement,
                StageKind::Design,
                StageKind::Implement,
                StageKind::Verify,
                StageKind::Review,
                StageKind::Commit,
            ],
            "routine task must skip research without invoking runner"
        );
        let routine_log = StatusLog::load_from_file(&task_routine.join("status.log")).unwrap();
        assert!(
            routine_log.get_stage_record(StageKind::Research).is_none(),
            "skipped routine task should not inject a research block into status.log"
        );

        // Case 2: Freshness/external API task triggers research between requirement and design
        let tmp_ext = tempfile::tempdir().unwrap();
        let active_ext = tmp_ext.path().join("agent-work/log");
        let task_ext = active_ext.join("T289-external-oauth-integration");
        fs::create_dir_all(&task_ext).unwrap();
        fs::write(
            task_ext.join("requirement-spec.md"),
            "# T289 OAuth\nIntegrate external OAuth provider using the latest version docs at https://example.com/oauth.\n",
        )
        .unwrap();
        fs::write(
            task_ext.join("status.log"),
            "task:\n  status: complete\nrequirement:\n  status: pending\n",
        )
        .unwrap();

        let git_ext = MockGitProvider::with_head("before");
        let runner_ext = RecordingRunner {
            stages: Mutex::new(Vec::new()),
            task_dir: task_ext.clone(),
            git: git_ext.clone(),
        };
        let sink_ext = BufferSink::new();
        FlowEngine::run_task_flow_with_runner(
            &sink_ext,
            &clock,
            &git_ext,
            &runner_ext,
            tmp_ext.path(),
            &active_ext,
            "T289",
        )
        .expect("external research flow succeeds");

        let executed_ext = runner_ext.stages.lock().unwrap().clone();
        assert_eq!(
            executed_ext,
            vec![
                StageKind::Requirement,
                StageKind::Research,
                StageKind::Design,
                StageKind::Implement,
                StageKind::Verify,
                StageKind::Review,
                StageKind::Commit,
            ],
            "external/freshness-sensitive task must run research between requirement and design"
        );
        assert!(task_ext.join("research.md").is_file());
        let ext_log = StatusLog::load_from_file(&task_ext.join("status.log")).unwrap();
        assert_eq!(ext_log.get_stage_status(StageKind::Research), "complete");

        // Case 3: Explicit opt-out suppresses research even when external signals appear
        let opt_out = FlowEngine::evaluate_research_need(
            "research: false\nCheck https://example.com/docs for latest version.",
            &StatusLog::default(),
        );
        assert!(!opt_out.should_run);
    }

    #[test]
    fn test_wave1_verify_gate_rejection_syncs_artifacts_to_sqlite() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path().join("agent-work/log");
        let task_dir = active_dir.join("T1-verify-sync");
        fs::create_dir_all(&task_dir).unwrap();
        fs::write(
            task_dir.join("requirement-spec.md"),
            "# T1: Verify Artifact Sync\n\nSimple local refactor.\n",
        )
        .unwrap();
        fs::write(
            task_dir.join("status.log"),
            "task:\n  status: complete\nrequirement:\n  status: complete\ndesign:\n  status: complete\nimplement:\n  status: complete\nverify:\n  status: pending\nreview:\n  status: pending\ngit-commit:\n  status: pending\n",
        )
        .unwrap();
        let index_path = active_dir.join("index.json");
        fs::write(
            &index_path,
            r#"[{"code":"T1","slug":"verify-sync","status":"IMPLEMENT_DONE","stage":"IN_PROGRESS","priority":"HIGH","created":"2026-12-16T00:00:00Z","last_updated":"2026-12-16T00:00:00Z"}]"#,
        )
        .unwrap();
        let db_path = active_dir.join("dusky.db");
        let db = crate::db::SqliteStore::open(&db_path).unwrap();
        db.import_tasks(&crate::queue::TaskQueue::load_index(&index_path).unwrap())
            .unwrap();

        struct FailingVerifyRunner {
            task_dir: PathBuf,
        }
        impl StageRunner for FailingVerifyRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                _label: &str,
                _prompt: &str,
                _work_dir: &Path,
            ) -> Result<()> {
                if stage == StageKind::Verify {
                    fs::write(
                        self.task_dir.join("verify-results.md"),
                        "# Verify Results\n\nVERDICT: FAIL\n\nSmoke check failed.\n",
                    )
                    .unwrap();
                }
                Ok(())
            }
        }

        let clock = FixedClock::new("2026-12-17T00:00:00Z");
        let git = MockGitProvider::with_head("abc1234");
        let runner = FailingVerifyRunner {
            task_dir: task_dir.clone(),
        };
        let sink = BufferSink::new();

        let err = FlowEngine::run_task_flow_with_runner(
            &sink,
            &clock,
            &git,
            &runner,
            tmp.path(),
            &active_dir,
            "T1",
        )
        .expect_err("verify gate FAIL must return GateRejected");
        assert!(matches!(err, OrchestratorError::GateRejected { .. }));

        let artifacts = db.query_task_artifacts("T1").unwrap();
        let verify_art = artifacts
            .iter()
            .find(|a| a.path == "verify-results.md")
            .expect("verify-results.md must be synced to SQLite even on gate rejection");
        assert!(verify_art.content.contains("VERDICT: FAIL"));
        let status_art = artifacts
            .iter()
            .find(|a| a.path == "status.log")
            .expect("failed status.log must be synced to SQLite");
        let parsed_status = StatusLog::parse(&status_art.content);
        assert_eq!(parsed_status.get_stage_status(StageKind::Verify), "failed");
    }

    #[test]
    fn test_t291_flow_records_verified_tree_hash_and_detects_unchanged_vs_stale_tree() {
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let active_dir = repo.join("agent-work/log");
        let task_dir = active_dir.join("T291-tree-skip");
        fs::create_dir_all(&task_dir).unwrap();
        fs::write(
            task_dir.join("requirement-spec.md"),
            "# T291\nresearch: false\nSimple backend task.\n",
        )
        .unwrap();

        let captured_prompts: Arc<Mutex<Vec<(StageKind, String)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let git = crate::traits::MockGitProvider::with_head("abc1234");
        git.set_tree_fingerprint(Some("sha256:1111111111111111".to_string()));

        struct RecordingRunner {
            prompts: Arc<Mutex<Vec<(StageKind, String)>>>,
            git: crate::traits::MockGitProvider,
            mutate_during_review: bool,
        }
        impl StageRunner for RecordingRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                _label: &str,
                prompt: &str,
                work_dir: &Path,
            ) -> Result<()> {
                self.prompts
                    .lock()
                    .unwrap()
                    .push((stage, prompt.to_string()));
                match stage {
                    StageKind::Verify => {
                        fs::write(work_dir.join("verify-results.md"), "verdict: pass\n").unwrap();
                    }
                    StageKind::Review => {
                        fs::write(work_dir.join("review-report.md"), "verdict: pass\n").unwrap();
                        if self.mutate_during_review {
                            self.git
                                .set_tree_fingerprint(Some("sha256:2222222222222222".to_string()));
                        }
                    }
                    StageKind::Commit => {
                        self.git.set_head("def5678");
                    }
                    _ => {}
                }
                Ok(())
            }
        }

        // Case 1: Unchanged tree between verify PASS and git-commit -> skip redundant checks
        let runner_unchanged = RecordingRunner {
            prompts: captured_prompts.clone(),
            git: git.clone(),
            mutate_during_review: false,
        };
        let sink = crate::traits::BufferSink::default();
        let clock = crate::traits::FixedClock::new("2026-12-17T01:00:00Z");
        FlowEngine::run_task_flow_with_runner_and_context(
            &sink,
            &clock,
            &git,
            &runner_unchanged,
            FlowRunParams {
                repo_root: repo,
                active_dir: &active_dir,
                task_code: "T291",
                db_path: None,
                run_id: None,
                observation_mode: crate::model::ObservationMode::Off,
                auto_decompose: false,
                task_scope: crate::model::TaskScope::Auto,
            },
        )
        .unwrap();

        let status_log = StatusLog::load_from_file(&task_dir.join("status.log")).unwrap();
        assert_eq!(
            status_log.get_verified_tree_hash(),
            Some("sha256:1111111111111111")
        );
        let prompts_guard = captured_prompts.lock().unwrap();
        let commit_prompt = prompts_guard
            .iter()
            .find(|(s, _)| *s == StageKind::Commit)
            .map(|(_, p)| p.as_str())
            .unwrap();
        assert!(commit_prompt.contains("## Verified Workspace Tree Evidence"));
        assert!(commit_prompt.contains("Skip redundant build, lint, and test re-runs"));
        drop(prompts_guard);

        // Case 2: Tree mutated during review -> git-commit receives Stale Verification Warning
        let task_dir2 = active_dir.join("T292-stale-tree");
        fs::create_dir_all(&task_dir2).unwrap();
        fs::write(
            task_dir2.join("requirement-spec.md"),
            "# T292\nresearch: false\nSimple backend task.\n",
        )
        .unwrap();
        let captured2: Arc<Mutex<Vec<(StageKind, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let git2 = crate::traits::MockGitProvider::with_head("aaa1111");
        git2.set_tree_fingerprint(Some("sha256:1111111111111111".to_string()));
        let runner_stale = RecordingRunner {
            prompts: captured2.clone(),
            git: git2.clone(),
            mutate_during_review: true,
        };
        FlowEngine::run_task_flow_with_runner_and_context(
            &sink,
            &clock,
            &git2,
            &runner_stale,
            FlowRunParams {
                repo_root: repo,
                active_dir: &active_dir,
                task_code: "T292",
                db_path: None,
                run_id: None,
                observation_mode: crate::model::ObservationMode::Off,
                auto_decompose: false,
                task_scope: crate::model::TaskScope::Auto,
            },
        )
        .unwrap();

        let prompts2 = captured2.lock().unwrap();
        let commit_prompt2 = prompts2
            .iter()
            .find(|(s, _)| *s == StageKind::Commit)
            .map(|(_, p)| p.as_str())
            .unwrap();
        assert!(commit_prompt2.contains("## Stale Verification Warning"));
        assert!(commit_prompt2.contains("Do NOT skip verification checks"));
    }

    #[test]
    fn test_t294_extract_gate_verdict_strips_markdown_and_trailing_punctuation() {
        assert_eq!(
            FlowEngine::extract_gate_verdict("Final verdict: **PASS**."),
            Some("pass".to_string())
        );
        assert_eq!(
            FlowEngine::extract_gate_verdict("**Verdict:** `PASS`!"),
            Some("pass".to_string())
        );
        assert_eq!(
            FlowEngine::extract_gate_verdict("Verdict: **FAIL**; see issues below."),
            Some("fail".to_string())
        );
        assert!(FlowEngine::is_pass_verdict("pass**"));
        assert!(FlowEngine::is_pass_verdict("**PASS**."));
        assert!(!FlowEngine::is_pass_verdict("**FAIL**."));
    }

    #[test]
    fn test_observation_stage_runs_after_review_and_honours_mode() {
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let active_dir = repo.join("agent-work/log");
        let task_dir = active_dir.join("T300-obs-mode");
        fs::create_dir_all(&task_dir).unwrap();
        fs::write(
            task_dir.join("requirement-spec.md"),
            "# T300\nresearch: false\nSimple task.\n",
        )
        .unwrap();

        let calls: Arc<Mutex<Vec<(StageKind, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let git = crate::traits::MockGitProvider::with_head("aaa1111");

        struct ObsRunner {
            calls: Arc<Mutex<Vec<(StageKind, String)>>>,
            git: crate::traits::MockGitProvider,
        }
        impl StageRunner for ObsRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                _label: &str,
                prompt: &str,
                work_dir: &Path,
            ) -> Result<()> {
                self.calls.lock().unwrap().push((stage, prompt.to_string()));
                match stage {
                    StageKind::Verify => {
                        fs::write(work_dir.join("verify-results.md"), "verdict: pass\n").unwrap();
                    }
                    StageKind::Review => {
                        fs::write(work_dir.join("review-report.md"), "verdict: pass\n").unwrap();
                    }
                    StageKind::Observation => {
                        fs::write(work_dir.join("observation.md"), "# Observations\nNone.\n")
                            .unwrap();
                    }
                    StageKind::Commit => {
                        self.git.set_head("bbb2222");
                    }
                    _ => {}
                }
                Ok(())
            }
        }

        let runner = ObsRunner {
            calls: calls.clone(),
            git: git.clone(),
        };
        let sink = crate::traits::BufferSink::default();
        let clock = crate::traits::FixedClock::new("2026-12-17T06:20:00Z");

        FlowEngine::run_task_flow_with_runner_and_context(
            &sink,
            &clock,
            &git,
            &runner,
            FlowRunParams {
                repo_root: repo,
                active_dir: &active_dir,
                task_code: "T300",
                db_path: None,
                run_id: None,
                observation_mode: crate::model::ObservationMode::CreateTasks,
                auto_decompose: false,
                task_scope: crate::model::TaskScope::Auto,
            },
        )
        .unwrap();

        let recorded = calls.lock().unwrap();
        let stages: Vec<StageKind> = recorded.iter().map(|(s, _)| *s).collect();
        let rev_idx = stages.iter().position(|&s| s == StageKind::Review).unwrap();
        let obs_idx = stages
            .iter()
            .position(|&s| s == StageKind::Observation)
            .unwrap();
        let com_idx = stages.iter().position(|&s| s == StageKind::Commit).unwrap();
        assert!(rev_idx < obs_idx && obs_idx < com_idx, "{stages:?}");
        assert!(recorded[obs_idx]
            .1
            .contains("## Observation Mode: Create Follow-Up Tasks (`create-tasks`)"));
    }

    #[test]
    fn test_t302_decomposition_trigger_materialisation_and_non_recursion() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let active_dir = tmp.path();
        let index_path = active_dir.join("index.json");
        let db_path = active_dir.join("dusky.db");
        let parent_dir = active_dir.join("T10-big-initiative");
        fs::create_dir_all(&parent_dir).unwrap();
        fs::write(
            parent_dir.join("requirement-spec.md"),
            "# T10: Big Initiative\nEffort: XL\nDecompose into cohesive sibling tasks.\n",
        )
        .unwrap();
        fs::write(
            &index_path,
            r#"[{"code":"T10","slug":"big-initiative","title":"Big Initiative","status":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z","paused":true}]"#,
        )
        .unwrap();

        let db = crate::db::SqliteStore::open(&db_path).unwrap();
        db.migrate_tasks_from_index(&index_path).unwrap();

        assert!(
            !FlowEngine::evaluate_decomposition_trigger(
                "Small bug fix",
                crate::model::TaskScope::Auto,
                true,
                false
            )
            .should_decompose
        );
        assert!(
            FlowEngine::evaluate_decomposition_trigger(
                "Effort: XL\nLarge feature",
                crate::model::TaskScope::Auto,
                true,
                false
            )
            .should_decompose
        );
        assert!(
            !FlowEngine::evaluate_decomposition_trigger(
                "Effort: XL\nLarge feature",
                crate::model::TaskScope::Single,
                true,
                false
            )
            .should_decompose
        );
        assert!(
            !FlowEngine::evaluate_decomposition_trigger(
                "Effort: XL\nLarge feature",
                crate::model::TaskScope::Epic,
                true,
                true
            )
            .should_decompose
        );

        struct DecomposeRunner {
            task_dir: PathBuf,
            stages: std::sync::Mutex<Vec<StageKind>>,
        }
        impl StageRunner for DecomposeRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                _prompt: &str,
                _base: &str,
                _repo_root: &Path,
            ) -> Result<()> {
                self.stages.lock().unwrap().push(stage);
                if stage == StageKind::Task {
                    fs::write(
                        self.task_dir.join("epic-plan.json"),
                        r#"{
                            "effort": "XL",
                            "rationale": "Spans schema, engine, and verification",
                            "tasks": [
                                {"id": "c1", "slug": "schema-slice", "title": "Add schema slice", "priority": "HIGH", "depends_on": [], "is_verify_task": false},
                                {"id": "c2", "slug": "engine-slice", "title": "Add engine slice", "priority": "HIGH", "depends_on": ["c1"], "is_verify_task": false},
                                {"id": "c3", "slug": "verify-all", "title": "Verify initiative end-to-end", "priority": "HIGH", "depends_on": ["c2"], "is_verify_task": true}
                            ]
                        }"#,
                    )
                    .unwrap();
                }
                Ok(())
            }
        }

        let runner = DecomposeRunner {
            task_dir: parent_dir.clone(),
            stages: std::sync::Mutex::new(Vec::new()),
        };
        let sink = BufferSink::new();
        let clock = FixedClock::new("2026-12-17T11:00:00Z");
        let git = MockGitProvider::with_head("abc123");

        FlowEngine::run_task_flow_with_runner_and_context(
            &sink,
            &clock,
            &git,
            &runner,
            FlowRunParams {
                repo_root: active_dir,
                active_dir,
                task_code: "T10",
                db_path: Some(&db_path),
                run_id: Some("run-t302-decompose"),
                observation_mode: crate::model::ObservationMode::Off,
                auto_decompose: true,
                task_scope: crate::model::TaskScope::Auto,
            },
        )
        .expect("decomposition flow succeeds");

        assert_eq!(*runner.stages.lock().unwrap(), vec![StageKind::Task]);

        let loaded = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(loaded.len(), 4);
        let parent = loaded.iter().find(|t| t.code.as_str() == "T10").unwrap();
        assert_eq!(parent.blocked_by, vec!["T11", "T12", "T13"]);
        assert!(parent.paused);
        let t11 = loaded.iter().find(|t| t.code.as_str() == "T11").unwrap();
        let t12 = loaded.iter().find(|t| t.code.as_str() == "T12").unwrap();
        let t13 = loaded.iter().find(|t| t.code.as_str() == "T13").unwrap();
        assert!(t11.blocked_by.is_empty());
        assert_eq!(t12.blocked_by, vec!["T11"]);
        assert_eq!(t13.blocked_by, vec!["T12"]);
        assert!(active_dir
            .join("T11-schema-slice/requirement-spec.md")
            .is_file());
        assert!(active_dir
            .join("T13-verify-all/requirement-spec.md")
            .is_file());

        let meta = db.query_task_decomposition_meta().unwrap();
        assert_eq!(meta.get("T10").unwrap().scope.as_deref(), Some("epic"));
        assert_eq!(meta.get("T11").unwrap().parent_code.as_deref(), Some("T10"));
        assert_eq!(meta.get("T11").unwrap().scope.as_deref(), Some("single"));
        assert_eq!(db.queued_tasks().unwrap(), vec!["T11".to_string()]);

        let bad_plan = crate::model::DecompositionPlan {
            effort: "XL".into(),
            rationale: String::new(),
            tasks: vec![
                crate::model::PlannedChildTask {
                    id: "a".into(),
                    slug: "cycle-a".into(),
                    title: "Cycle A".into(),
                    priority: "HIGH".into(),
                    effort: "M".into(),
                    description: String::new(),
                    depends_on: vec!["b".into()],
                    is_verify_task: false,
                    entry_criteria: Vec::new(),
                    exit_criteria: Vec::new(),
                },
                crate::model::PlannedChildTask {
                    id: "b".into(),
                    slug: "cycle-b".into(),
                    title: "Cycle B".into(),
                    priority: "HIGH".into(),
                    effort: "M".into(),
                    description: String::new(),
                    depends_on: vec!["a".into()],
                    is_verify_task: true,
                    entry_criteria: Vec::new(),
                    exit_criteria: Vec::new(),
                },
            ],
        };
        assert!(FlowEngine::materialize_decomposition_plan(
            active_dir,
            "T10",
            &bad_plan,
            Some(&db),
            "2026-12-17T11:05:00Z"
        )
        .is_err());
        assert_eq!(TaskQueue::load_index(&index_path).unwrap().len(), 4);
    }

    #[test]
    fn test_flow_commit_succeeds_with_clean_working_tree_and_no_changes() {
        let dir = tempfile::tempdir().unwrap();
        let active_dir = dir.path();
        let task_dir = active_dir.join("T42-no-change-clean-tree");
        fs::create_dir_all(&task_dir).unwrap();
        fs::write(task_dir.join("requirement-spec.md"), "# T42\n").unwrap();
        let mut init_log = StatusLog::default();
        init_log.set_stage_status(StageKind::Requirement, "complete", Some("pass"), None, None);
        init_log.set_stage_status(StageKind::Design, "complete", Some("pass"), None, None);
        init_log.set_stage_status(StageKind::Implement, "complete", Some("pass"), None, None);
        init_log.set_stage_status(StageKind::Verify, "complete", Some("pass"), None, None);
        init_log.set_stage_status(StageKind::Review, "complete", Some("pass"), None, None);
        init_log.save_to_file(&task_dir.join("status.log")).unwrap();

        let git = MockGitProvider::with_head("abc1234");
        // Working tree is clean (no uncommitted changes) and agent does not create a commit or edit status.log
        git.set_working_tree_dirty(Some(false));
        let clock = FixedClock::new("2026-12-18T00:00:00Z");
        let sink = BufferSink::new();
        let runner = NoopStageRunner;

        let res = FlowEngine::run_task_flow_with_runner_and_context(
            &sink,
            &clock,
            &git,
            &runner,
            FlowRunParams {
                active_dir,
                repo_root: active_dir,
                task_code: "T42",
                db_path: None,
                run_id: None,
                observation_mode: crate::model::ObservationMode::Off,
                auto_decompose: false,
                task_scope: crate::model::TaskScope::Single,
            },
        );
        assert!(
            res.is_ok(),
            "clean working tree commit should succeed: {res:?}"
        );
        let final_log = StatusLog::load_from_file(&task_dir.join("status.log")).unwrap();
        assert_eq!(final_log.get_stage_status(StageKind::Commit), "complete");
        assert_eq!(
            final_log.get_stage_verdict(StageKind::Commit),
            Some("no_change")
        );
        assert_eq!(final_log.get_stage_commit(), Some("none"));
    }

    #[test]
    fn test_flow_decomposes_after_requirement_elaboration_when_effort_large() {
        let dir = tempfile::tempdir().unwrap();
        let active_dir = dir.path();
        let index_path = active_dir.join("index.json");
        let task_dir = active_dir.join("T50-brief-epic");
        fs::create_dir_all(&task_dir).unwrap();
        // Brief initial spec does NOT trigger pre-requirement decomposition
        fs::write(
            task_dir.join("requirement-spec.md"),
            "# T50: Add Multi-Tenant Billing\n\nSupport per-tenant billing.\n",
        )
        .unwrap();
        let task_entry = TaskEntry {
            code: TaskCode::new("T50").unwrap(),
            slug: "brief-epic".into(),
            title: "Add Multi-Tenant Billing".into(),
            status: TaskStatus::TaskCreated,
            priority: "HIGH".into(),
            created: "2026-12-18T00:00:00Z".into(),
            last_updated: "2026-12-18T00:00:00Z".into(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        };
        TaskQueue::save_index(&index_path, &[task_entry]).unwrap();

        let git = MockGitProvider::with_head("abc1234");
        let clock = FixedClock::new("2026-12-18T00:00:00Z");
        let sink = BufferSink::new();
        let stages_run: std::sync::Arc<std::sync::Mutex<Vec<String>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stages_clone = std::sync::Arc::clone(&stages_run);
        let task_dir_clone = task_dir.clone();

        struct PostReqDecompRunner {
            stages: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
            task_dir: PathBuf,
        }
        impl StageRunner for PostReqDecompRunner {
            fn execute_stage(
                &self,
                stage: StageKind,
                label: &str,
                _prompt: &str,
                _working_dir: &Path,
            ) -> Result<()> {
                self.stages.lock().unwrap().push(label.to_string());
                if stage == StageKind::Requirement {
                    fs::write(
                        self.task_dir.join("requirement-spec.md"),
                        "# T50: Add Multi-Tenant Billing\n\nEffort: L\n\n## Acceptance Criteria\n- AC-1: Billing schema + UI\n",
                    )
                    .unwrap();
                } else if label.ends_with("/decompose") {
                    let plan = serde_json::json!({
                        "summary": "Split billing into backend + verify",
                        "rationale": "Effort: L across multiple layers",
                        "tasks": [
                            {
                                "id": "schema",
                                "slug": "billing-schema",
                                "title": "Add billing schema",
                                "priority": "HIGH",
                                "effort": "M",
                                "description": "Schema work",
                                "depends_on": [],
                                "is_verify_task": false
                            },
                            {
                                "id": "verify",
                                "slug": "verify-billing",
                                "title": "Verify billing end-to-end",
                                "priority": "HIGH",
                                "effort": "S",
                                "description": "E2E check",
                                "depends_on": ["schema"],
                                "is_verify_task": true
                            }
                        ]
                    });
                    fs::write(
                        self.task_dir.join("epic-plan.json"),
                        serde_json::to_string_pretty(&plan).unwrap(),
                    )
                    .unwrap();
                }
                Ok(())
            }
        }
        let runner = PostReqDecompRunner {
            stages: stages_clone,
            task_dir: task_dir_clone,
        };

        let isolated_db = active_dir.join("dusky.db");
        let res = FlowEngine::run_task_flow_with_runner_and_context(
            &sink,
            &clock,
            &git,
            &runner,
            FlowRunParams {
                active_dir,
                repo_root: active_dir,
                task_code: "T50",
                db_path: Some(&isolated_db),
                run_id: None,
                observation_mode: crate::model::ObservationMode::Off,
                auto_decompose: true,
                task_scope: crate::model::TaskScope::Auto,
            },
        );
        assert!(
            res.is_ok(),
            "post-requirement decomposition failed: {res:?}"
        );
        let ran = stages_run.lock().unwrap().clone();
        assert_eq!(
            ran,
            vec![
                "T50-brief-epic/triage",
                "T50-brief-epic/requirement",
                "T50-brief-epic/decompose"
            ]
        );
        let tasks = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(tasks.len(), 3, "expected parent + 2 siblings");
        let parent = tasks.iter().find(|t| t.code.as_str() == "T50").unwrap();
        assert_eq!(
            parent.blocked_by,
            vec!["T51".to_string(), "T52".to_string()]
        );
    }

    #[test]
    fn test_markdown_effort_and_stage0_triage_decomposes_fullstack_app() {
        // 1. Markdown-formatted effort declarations match cleanly
        for spec in [
            "**Effort:** XL\nBuild full app",
            "- **Effort**: Large",
            "| Effort | L |",
        ] {
            assert!(
                FlowEngine::evaluate_decomposition_trigger(
                    spec,
                    crate::model::TaskScope::Auto,
                    true,
                    false
                )
                .should_decompose,
                "expected Markdown effort to trigger: {spec}"
            );
        }

        // 2. Stage 0 triage parses JSON from stdout and immediately decomposes a full-stack app before requirement
        let dir = tempfile::tempdir().unwrap();
        let active_dir = dir.path();
        let index_path = active_dir.join("index.json");
        let task_dir = active_dir.join("T60-employee-app");
        fs::create_dir_all(&task_dir).unwrap();
        fs::write(
            task_dir.join("requirement-spec.md"),
            "# T60: Employee Data Management App\n\nBuild an employee data management app with Next.js, Node, and Postgres.\n",
        )
        .unwrap();
        let task_entry = TaskEntry {
            code: TaskCode::new("T60").unwrap(),
            slug: "employee-app".into(),
            title: "Employee Data Management App".into(),
            status: TaskStatus::TaskCreated,
            priority: "HIGH".into(),
            created: "2026-12-18T00:00:00Z".into(),
            last_updated: "2026-12-18T00:00:00Z".into(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        };
        TaskQueue::save_index(&index_path, &[task_entry]).unwrap();

        let git = MockGitProvider::with_head("abc1234");
        let clock = FixedClock::new("2026-12-18T00:00:00Z");
        let sink = BufferSink::new();
        let labels_run: std::sync::Arc<std::sync::Mutex<Vec<String>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));

        struct TriageDecompRunner {
            labels: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
            task_dir: PathBuf,
        }
        impl StageRunner for TriageDecompRunner {
            fn execute_stage(
                &self,
                _stage: StageKind,
                _label: &str,
                _prompt: &str,
                _working_dir: &Path,
            ) -> Result<()> {
                Ok(())
            }
            fn execute_stage_with_transcript(
                &self,
                _stage: StageKind,
                label: &str,
                prompt: &str,
                _working_dir: &Path,
                transcript: &mut crate::transcript::PhaseTranscript,
            ) -> Result<()> {
                self.labels.lock().unwrap().push(label.to_string());
                if label.ends_with("/triage") {
                    assert!(prompt.contains("Do NOT read files"));
                    transcript.record_attempt(
                        "claude",
                        br#"```json
{"decompose": true, "effort": "XL", "rationale": "Full-stack Next.js, Node, and Postgres app"}
```"#,
                        b"",
                        0,
                    );
                } else if label.ends_with("/decompose") {
                    let plan = serde_json::json!({
                        "summary": "Employee management app breakdown",
                        "rationale": "Full-stack app across DB, API, and UI",
                        "tasks": [
                            {
                                "id": "db",
                                "slug": "postgres-schema",
                                "title": "Postgres employee schema",
                                "priority": "HIGH",
                                "effort": "M",
                                "description": "DB migrations",
                                "depends_on": [],
                                "is_verify_task": false
                            },
                            {
                                "id": "api",
                                "slug": "node-employee-api",
                                "title": "Node employee REST API",
                                "priority": "HIGH",
                                "effort": "M",
                                "description": "REST endpoints",
                                "depends_on": ["db"],
                                "is_verify_task": false
                            },
                            {
                                "id": "verify",
                                "slug": "verify-employee-app",
                                "title": "Verify employee app end-to-end",
                                "priority": "HIGH",
                                "effort": "S",
                                "description": "E2E checks",
                                "depends_on": ["api"],
                                "is_verify_task": true
                            }
                        ]
                    });
                    fs::write(
                        self.task_dir.join("epic-plan.json"),
                        serde_json::to_string_pretty(&plan).unwrap(),
                    )
                    .unwrap();
                }
                Ok(())
            }
        }

        let runner = TriageDecompRunner {
            labels: std::sync::Arc::clone(&labels_run),
            task_dir: task_dir.clone(),
        };
        let isolated_db = active_dir.join("dusky.db");
        let res = FlowEngine::run_task_flow_with_runner_and_context(
            &sink,
            &clock,
            &git,
            &runner,
            FlowRunParams {
                active_dir,
                repo_root: active_dir,
                task_code: "T60",
                db_path: Some(&isolated_db),
                run_id: None,
                observation_mode: crate::model::ObservationMode::Off,
                auto_decompose: true,
                task_scope: crate::model::TaskScope::Auto,
            },
        );
        assert!(res.is_ok(), "Stage 0 triage + decompose failed: {res:?}");
        assert_eq!(
            labels_run.lock().unwrap().clone(),
            vec!["T60-employee-app/triage", "T60-employee-app/decompose"]
        );
        assert!(task_dir.join("triage.json").is_file());
        let tasks = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(tasks.len(), 4);
        let parent = tasks.iter().find(|t| t.code.as_str() == "T60").unwrap();
        assert_eq!(
            parent.blocked_by,
            vec!["T61".to_string(), "T62".to_string(), "T63".to_string()]
        );
    }
}
