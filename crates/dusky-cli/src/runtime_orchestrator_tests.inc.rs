#[cfg(test)]
mod orchestrator_tests {
    use super::{
        AgyCacheLookup, AgyModelRunCache, OrchestratorRuntime, Outcome, DEFAULT_AGY_MODEL_CACHE_TTL,
    };
    use crate::runner;
    use dusky_core::claim::EntryPoint;
    use dusky_core::config::AgentConfig;
    use dusky_core::error::OrchestratorError;
    use dusky_core::model::{TaskCode, TaskEntry, TaskStatus};
    use dusky_core::provider::{PickStrategy, ProviderInvocation, ProviderKind};
    use dusky_core::queue::TaskQueue;
    use dusky_core::traits::{BufferSink, FixedClock};
    use std::collections::{HashMap, HashSet};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

struct Fx {
    _tmp: tempfile::TempDir,
    active: PathBuf,
    spec: PathBuf,
    dir: PathBuf,
    marker: PathBuf,
}

fn fixture(index_status: TaskStatus) -> Fx {
    let tmp = tempfile::tempdir().unwrap();
    let active = tmp.path().join("log");
    let dir = active.join("T5-snapshot");
    fs::create_dir_all(&dir).unwrap();
    let spec = dir.join("requirement-spec.md");
    fs::write(&spec, "# T5").unwrap();
    let entry = TaskEntry {
        code: TaskCode::new("T5").unwrap(),
        slug: "snapshot".into(),
        title: "t".into(),
        status: index_status,
        priority: "HIGH".into(),
        created: "c".into(),
        last_updated: "u".into(),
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
    TaskQueue::save_index(&active.join("index.json"), &[entry]).unwrap();
    let marker = tmp.path().join("provider-ran");
    Fx {
        _tmp: tmp,
        active,
        spec,
        dir,
        marker,
    }
}

fn with_runtime<R>(
    fx: &Fx,
    qwen: &Path,
    f: impl FnOnce(&OrchestratorRuntime, &BufferSink) -> R,
) -> R {
    let sink = BufferSink::new();
    let clock = FixedClock::new("2026-11-07T00:00:00Z");
    let mut config = AgentConfig::default_for_root(fx.active.parent().unwrap().to_path_buf());
    config.active_dir = fx.active.clone();
    config.bugs_dir = fx.active.join("bugs");
    config.qwen_bin = qwen.display().to_string();
    let rt = OrchestratorRuntime {
        sink: &sink,
        clock: &clock,
        config,
        primary_provider: ProviderKind::Local,
        fallback_provider: None,
        mcp_file: None,
        transcript: Default::default(),
        runtime_initialized: std::sync::atomic::AtomicBool::new(false),
        flow_sessions: std::sync::Mutex::new(HashMap::new()),
        agy_model_cache: std::sync::Mutex::new(AgyModelRunCache::from_env()),
    };
    f(&rt, &sink)
}

#[cfg(unix)]
fn marker_stub(fx: &Fx) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let stub = fx.marker.with_file_name("stub.sh");
    fs::write(
        &stub,
        format!("#!/bin/sh\ntouch '{}'\n", fx.marker.display()),
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    stub
}

#[test]
fn test_inbox_revalidation_skips_task_completed_in_index_after_snapshot() {
    let fx = fixture(TaskStatus::Completed);
    let stub = marker_stub(&fx);
    fs::write(fx.dir.join("response.txt"), "owner output").unwrap();
    let outcome = with_runtime(&fx, &stub, |rt, sink| {
        let out = rt
            .process_file("single", &fx.spec, false, false, None, EntryPoint::Inbox)
            .unwrap();
        assert!(sink
            .lines()
            .iter()
            .any(|l| l.contains("already complete: T5-snapshot")));
        out
    });
    assert_eq!(outcome, Outcome::SkippedComplete);
    assert!(!fx.marker.exists());
    assert_eq!(
        fs::read_to_string(fx.dir.join("response.txt")).unwrap(),
        "owner output"
    );
    assert!(!fx.dir.join("status.state").exists());
    assert!(!fx.dir.join(".execution.lock").exists());
}

#[cfg(unix)]
#[test]
fn test_inbox_revalidation_reconciles_task_marked_done_when_index_pending() {
    let fx = fixture(TaskStatus::Pending);
    let stub = marker_stub(&fx);
    fs::write(fx.dir.join("status.state"), "STATUS=\"done\"\n").unwrap();
    let outcome = with_runtime(&fx, &stub, |rt, sink| {
        let out = rt
            .process_file("single", &fx.spec, false, false, None, EntryPoint::Inbox)
            .unwrap();
        assert!(sink
            .lines()
            .iter()
            .any(|l| l.contains("reconciling completion for T5-snapshot")));
        out
    });
    assert_eq!(outcome, Outcome::Ran);
    assert!(!fx.marker.exists());
    let updated = TaskQueue::load_index(&fx.active.join("index.json")).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
    assert!(fs::read_to_string(fx.dir.join("status.state"))
        .unwrap()
        .contains("INDEX_SYNC=\"done\""));
}

#[cfg(unix)]
#[test]
fn test_explicit_task_reruns_completed_task_and_releases_claim() {
    let fx = fixture(TaskStatus::Completed);
    let stub = marker_stub(&fx);
    let outcome = with_runtime(&fx, &stub, |rt, _| {
        rt.process_file("single", &fx.spec, false, false, None, EntryPoint::Task)
            .unwrap()
    });
    assert_eq!(outcome, Outcome::Ran);
    assert!(fx.marker.exists());
    assert!(!fx.dir.join(".execution.lock").exists());
}

#[test]
fn test_claim_released_when_provider_missing() {
    let fx = fixture(TaskStatus::Pending);
    let missing = fx.marker.with_file_name("no-such-qwen");
    let res = with_runtime(&fx, &missing, |rt, _| {
        rt.process_file("single", &fx.spec, false, false, None, EntryPoint::Task)
    });
    assert!(res.is_err());
    assert!(!fx.dir.join(".execution.lock").exists());
}

#[test]
fn test_runtime_single_cycle_missing_directory() {
    let fx = fixture(TaskStatus::Pending);
    let stub = fx.marker.with_file_name("no-such-qwen");
    let non_existent = fx.active.join("non-existent-dir");
    let res = with_runtime(&fx, &stub, |rt, sink| {
        let out = rt.run_single_cycle("single", false, false, &non_existent);
        assert!(sink
            .err_lines()
            .iter()
            .any(|e| e.contains("task directory missing:")));
        out
    });
    assert!(matches!(res, Err(OrchestratorError::StageFailed(_))));
}

#[test]
fn test_runtime_single_cycle_missing_default_task() {
    let fx = fixture(TaskStatus::Pending);
    let stub = fx.marker.with_file_name("no-such-qwen");
    let res = with_runtime(&fx, &stub, |rt, sink| {
        let out = rt.run_single_cycle("single", true, true, &fx.active);
        assert!(sink
            .err_lines()
            .iter()
            .any(|e| e.contains("default task missing:")));
        out
    });
    assert!(matches!(res, Err(OrchestratorError::StageFailed(_))));
}

#[test]
fn test_runtime_single_cycle_empty_inbox_success() {
    let fx = fixture(TaskStatus::Pending);
    let stub = fx.marker.with_file_name("no-such-qwen");
    let empty_dir = fx.active.parent().unwrap().join("empty-inbox");
    fs::create_dir_all(&empty_dir).unwrap();
    let res = with_runtime(&fx, &stub, |rt, _| {
        rt.run_single_cycle("single", false, false, &empty_dir)
    });
    assert!(res.is_ok());
}

#[test]
fn test_runtime_single_cycle_inbox_failure() {
    let fx = fixture(TaskStatus::Pending);
    let missing = fx.marker.with_file_name("no-such-qwen");
    let res = with_runtime(&fx, &missing, |rt, sink| {
        let out = rt.run_single_cycle("single", false, false, &fx.active);
        assert!(sink
            .err_lines()
            .iter()
            .any(|e| e.contains("local CLI not found")));
        assert!(sink
            .lines()
            .iter()
            .any(|l| l.contains("folder ") && l.contains("failed=1")));
        out
    });
    assert!(matches!(res, Err(OrchestratorError::StageFailed(_))));
}

#[cfg(unix)]
#[test]
fn test_runtime_single_cycle_cumulative_error_preservation() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture(TaskStatus::Pending);
    let req_dir = fx.active.parent().unwrap().join("requirements");
    fs::create_dir_all(&req_dir).unwrap();
    let default_task_file = req_dir.join("default-task.md");
    fs::write(&default_task_file, "# Default Task").unwrap();

    let stub = fx.marker.with_file_name("conditional_stub.sh");
    let script = r#"#!/bin/sh
if echo "$*" | grep -q "default-task"; then
exit 0
else
exit 1
fi
"#;
    fs::write(&stub, script).unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();

    let res = with_runtime(&fx, &stub, |rt, sink| {
        let out = rt.run_single_cycle("single", false, true, &fx.active);
        assert!(sink.lines().iter().any(|l| l == "default task"));
        assert!(sink
            .lines()
            .iter()
            .any(|l| l.contains("folder ") && l.contains("failed=1")));
        out
    });
    assert!(matches!(res, Err(OrchestratorError::StageFailed(_))));
    if let Err(OrchestratorError::StageFailed(msg)) = res {
        assert!(msg.contains("failed in inbox drain"));
    }
}

#[cfg(unix)]
#[test]
fn test_runtime_single_cycle_candidate_traversal_invariance() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture(TaskStatus::Pending);
    let t6_dir = fx.active.join("T6-second");
    fs::create_dir_all(&t6_dir).unwrap();
    let t6_spec = t6_dir.join("requirement-spec.md");
    fs::write(&t6_spec, "# T6").unwrap();
    let entries = vec![
        TaskEntry {
            code: TaskCode::new("T5").unwrap(),
            slug: "snapshot".into(),
            title: "t5".into(),
            status: TaskStatus::Pending,
            priority: "HIGH".into(),
            created: "c".into(),
            last_updated: "u".into(),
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
        },
        TaskEntry {
            code: TaskCode::new("T6").unwrap(),
            slug: "second".into(),
            title: "t6".into(),
            status: TaskStatus::Pending,
            priority: "HIGH".into(),
            created: "c".into(),
            last_updated: "u".into(),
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
        },
    ];
    TaskQueue::save_index(&fx.active.join("index.json"), &entries).unwrap();

    let stub = fx.marker.with_file_name("traversal_stub.sh");
    let script = r#"#!/bin/sh
if echo "$*" | grep -q "T5"; then
exit 1
else
exit 0
fi
"#;
    fs::write(&stub, script).unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();

    let res = with_runtime(&fx, &stub, |rt, sink| {
        let out = rt.run_single_cycle("single", false, false, &fx.active);
        assert!(sink
            .lines()
            .iter()
            .any(|l| l.contains("folder ") && l.contains("processed=2 failed=1")));
        out
    });
    assert!(matches!(res, Err(OrchestratorError::StageFailed(_))));
}


#[test]
fn test_file_content_hash_deterministic() {
    let tmp = tempfile::tempdir().unwrap();
    let file_a = tmp.path().join("a.md");
    fs::write(&file_a, "content alpha").unwrap();
    let hash_a1 = OrchestratorRuntime::file_content_hash(&file_a).unwrap();
    let hash_a2 = OrchestratorRuntime::file_content_hash(&file_a).unwrap();
    assert_eq!(hash_a1, hash_a2);

    let file_b = tmp.path().join("b.md");
    fs::write(&file_b, "content beta").unwrap();
    let hash_b = OrchestratorRuntime::file_content_hash(&file_b).unwrap();
    assert_ne!(hash_a1, hash_b);
}

#[test]
fn test_is_verified_for_spec_requires_matching_hash() {
    let fx = fixture(TaskStatus::Pending);
    let stub = fx.marker.with_file_name("stub.sh");
    with_runtime(&fx, &stub, |rt, _sink| {
        // No verification marker on disk
        assert!(!rt.is_verified_for_spec(&fx.dir, &fx.spec));

        // Mark raw verification but without .verified_spec_hash
        fs::write(fx.dir.join(".verified"), "").unwrap();
        assert!(rt.is_verified_raw(&fx.dir));
        assert!(!rt.is_verified_for_spec(&fx.dir, &fx.spec));

        // Record matching spec hash
        OrchestratorRuntime::record_verified_spec_hash(&fx.dir, &fx.spec);
        assert!(rt.is_verified_for_spec(&fx.dir, &fx.spec));

        // Modify spec: verification is invalidated
        fs::write(&fx.spec, "# T5 modified requirements").unwrap();
        assert!(!rt.is_verified_for_spec(&fx.dir, &fx.spec));
    });
}

#[test]
fn test_clear_verification_state_removes_arbiter_decision() {
    let fx = fixture(TaskStatus::Pending);
    let stub = fx.marker.with_file_name("stub.sh");
    with_runtime(&fx, &stub, |rt, _sink| {
        let decision_file = fx.dir.join("arbiter-decision.txt");
        fs::write(&decision_file, "VERDICT=approved\n").unwrap();
        assert!(decision_file.is_file());

        rt.clear_verification_state(&fx.dir);
        assert!(!decision_file.exists());
    });
}

#[test]
fn test_clear_verification_state_removes_deferred_spec_hash() {
    let fx = fixture(TaskStatus::Pending);
    let stub = fx.marker.with_file_name("stub.sh");
    with_runtime(&fx, &stub, |rt, _sink| {
        let deferred_hash = fx.dir.join(".deferred_spec_hash");
        fs::write(&deferred_hash, "dummyhash123").unwrap();
        assert!(deferred_hash.is_file());

        rt.clear_verification_state(&fx.dir);
        assert!(!deferred_hash.exists());
    });
}

#[test]
fn test_is_deferred_for_spec_requires_matching_hash() {
    let fx = fixture(TaskStatus::Pending);
    let stub = fx.marker.with_file_name("stub.sh");
    with_runtime(&fx, &stub, |rt, _sink| {
        // Not skipped yet
        assert!(!rt.is_deferred_for_spec(&fx.dir, &fx.spec));

        // Set state to skipped with arbiter deferred
        rt.set_state_file(&fx.dir, "T5", "skipped", "arbiter deferred");
        // No hash recorded yet
        assert!(!rt.is_deferred_for_spec(&fx.dir, &fx.spec));

        // Record matching hash
        OrchestratorRuntime::record_deferred_spec_hash(&fx.dir, &fx.spec);
        assert!(rt.is_deferred_for_spec(&fx.dir, &fx.spec));

        // Modify spec: deferral is invalidated
        fs::write(&fx.spec, "# T5 modified requirements for deferral test").unwrap();
        assert!(!rt.is_deferred_for_spec(&fx.dir, &fx.spec));
    });
}

#[cfg(unix)]
#[test]
fn test_t278_execute_invocation_marks_truncated_streams_in_transcript_and_diagnostics() {
    use std::os::unix::fs::PermissionsExt;

    let fx = fixture(TaskStatus::Pending);
    let stub = fx.marker.with_file_name("noisy_provider_stub.sh");
    let total = runner::DEFAULT_MAX_CAPTURE_BYTES + 2048;
    let script = format!(
        "#!/bin/sh\nhead -c {total} /dev/zero | tr '\\0' 'O'\nhead -c {total} /dev/zero | tr '\\0' 'E' >&2\nexit 0\n"
    );
    fs::write(&stub, script).unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();

    let rendered = with_runtime(&fx, &stub, |rt, sink| {
        *rt.transcript.lock().unwrap() = Some(dusky_core::PhaseTranscript::new());
        let inv = ProviderInvocation {
            provider: ProviderKind::Local,
            program: stub.clone(),
            args: Vec::new(),
            display_label: "noisy-stub".to_string(),
        };
        let (ok, _combined) = rt.execute_invocation(&inv, "T278", &fx.dir).unwrap();
        assert!(ok);

        let errs = sink.err_lines();
        assert!(
            errs.iter()
                .any(|e| e.contains("stdout capture truncated (2048 bytes discarded)")),
            "expected stdout truncation diagnostic in sink errs, got: {:?}",
            errs
        );
        assert!(
            errs.iter()
                .any(|e| e.contains("stderr capture truncated (2048 bytes discarded)")),
            "expected stderr truncation diagnostic in sink errs, got: {:?}",
            errs
        );

        let response_log = fs::read_to_string(fx.dir.join("response.txt")).unwrap();
        assert!(response_log.contains("[stdout capture truncated: 2048 bytes discarded]"));
        assert!(response_log.contains("[stderr capture truncated: 2048 bytes discarded]"));

        let guard = rt.transcript.lock().unwrap();
        let transcript = guard.as_ref().unwrap();
        assert!(transcript.is_truncated());
        transcript.render().unwrap()
    });

    assert!(rendered.contains("--- stdout (capture truncated: 2048 bytes discarded) ---"));
    assert!(rendered.contains("--- stderr (capture truncated: 2048 bytes discarded) ---"));
    assert!(rendered.ends_with("[output truncated]\n"));
    assert!(rendered.len() <= dusky_core::transcript::TRANSCRIPT_LIMIT_BYTES);
}

#[test]
fn test_t292_agy_model_run_cache_hit_ttl_expiry_and_rate_limit_eviction() {
    let mut cache = AgyModelRunCache::with_ttl(Duration::from_secs(600));
    let empty = HashSet::new();
    let t0 = std::time::Instant::now();

    assert_eq!(
        cache.lookup(PickStrategy::Best, &empty, t0),
        AgyCacheLookup::Miss
    );

    // Store and hit within TTL
    cache.store(PickStrategy::Best, "claude-opus-4-6".to_string(), t0);
    assert_eq!(
        cache.lookup(PickStrategy::Best, &empty, t0 + Duration::from_secs(120)),
        AgyCacheLookup::Hit("claude-opus-4-6".to_string())
    );

    // Strategy change is a cache miss
    assert_eq!(
        cache.lookup(PickStrategy::Flash, &empty, t0 + Duration::from_secs(120)),
        AgyCacheLookup::Miss
    );

    // TTL expiry evicts and returns Expired
    assert_eq!(
        cache.lookup(PickStrategy::Best, &empty, t0 + Duration::from_secs(601)),
        AgyCacheLookup::Expired("claude-opus-4-6".to_string())
    );
    assert_eq!(
        cache.lookup(PickStrategy::Best, &empty, t0 + Duration::from_secs(602)),
        AgyCacheLookup::Miss
    );

    // Re-populate and test immediate rate-limit invalidation + run-level exclusion
    cache.store(
        PickStrategy::Best,
        "claude-opus-4-6".to_string(),
        t0 + Duration::from_secs(602),
    );
    cache.invalidate_rate_limited("claude-opus-4-6");
    assert_eq!(
        cache.lookup(PickStrategy::Best, &empty, t0 + Duration::from_secs(603)),
        AgyCacheLookup::Miss
    );
    let combined = cache.combined_excluded(&empty);
    assert!(combined.contains("claude-opus-4-6"));

    // Zero TTL disables caching
    let mut disabled = AgyModelRunCache::with_ttl(Duration::ZERO);
    disabled.store(PickStrategy::Best, "gemini-3-flash".to_string(), t0);
    assert_eq!(
        disabled.lookup(PickStrategy::Best, &empty, t0),
        AgyCacheLookup::Miss
    );
}

#[cfg(unix)]
#[test]
fn test_t298_response_log_writes_extracted_text_not_raw_json_envelope() {
    let dir = tempfile::tempdir().unwrap();
    let work_dir = dir.path().join("work");
    fs::create_dir_all(&work_dir).unwrap();

    let stub = dir.path().join("json-stub.sh");
    fs::write(
        &stub,
        "#!/bin/sh\nprintf '{\"type\":\"result\",\"session_id\":\"s-298\",\"usage\":{\"input_tokens\":50,\"output_tokens\":20},\"result\":\"Clean human summary for Telegram.\"}\\n'\n",
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let sink = dusky_core::BufferSink::default();
    let clock = dusky_core::FixedClock::new("2026-12-17T05:35:00Z");
    let rt = OrchestratorRuntime {
        sink: &sink,
        clock: &clock,
        config: AgentConfig::default_for_root(dir.path().to_path_buf()),
        primary_provider: ProviderKind::Claude,
        fallback_provider: None,
        mcp_file: None,
        transcript: std::sync::Mutex::new(Some(dusky_core::PhaseTranscript::new())),
        runtime_initialized: std::sync::atomic::AtomicBool::new(true),
        flow_sessions: std::sync::Mutex::new(HashMap::new()),
        agy_model_cache: std::sync::Mutex::new(AgyModelRunCache::with_ttl(
            DEFAULT_AGY_MODEL_CACHE_TTL,
        )),
    };

    let inv = ProviderInvocation {
        provider: ProviderKind::Claude,
        program: stub,
        args: Vec::new(),
        display_label: "claude-stub".to_string(),
    };
    let (ok, _combined, parsed) = rt
        .execute_invocation_with_session(&inv, "T298/implement", &work_dir, true)
        .unwrap();
    assert!(ok);
    assert_eq!(parsed.session_id.as_deref(), Some("s-298"));
    assert_eq!(parsed.usage.input_tokens, Some(50));

    let response_txt = fs::read_to_string(work_dir.join("response.txt")).unwrap();
    assert!(
        response_txt.contains("Clean human summary for Telegram."),
        "{response_txt}"
    );
    assert!(
        !response_txt.contains("\"session_id\":\"s-298\""),
        "response.txt must not leak raw JSON envelope: {response_txt}"
    );
}

}
