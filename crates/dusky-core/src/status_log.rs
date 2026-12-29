use crate::error::{OrchestratorError, Result};
use crate::model::StageKind;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StageStatus {
    #[default]
    Pending,
    InProgress,
    Complete,
    Failed,
    Skipped,
}

impl StageStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Complete => "complete",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }

    pub fn from_str_relaxed(s: &str) -> Self {
        match s.trim() {
            "in_progress" => Self::InProgress,
            "complete" | "completed" => Self::Complete,
            "failed" | "fail" => Self::Failed,
            "skipped" | "skip" => Self::Skipped,
            _ => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StageRecord {
    pub status: StageStatus,
    pub verdict: Option<String>,
    pub commit: Option<String>,
    pub completed: Option<String>,
    pub extra_fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatusLog {
    stages: BTreeMap<StageKind, StageRecord>,
    unrecognised_stages: BTreeMap<String, BTreeMap<String, String>>,
}

fn without_inline_comment(value: &str) -> &str {
    let leading_trimmed = value.trim_start();
    let mut bytes = value.bytes().enumerate().peekable();
    let mut quote = match leading_trimmed.as_bytes().first() {
        Some(b'"' | b'\'') => {
            let opening = value.len() - leading_trimmed.len();
            bytes.nth(opening).map(|(_, byte)| byte)
        }
        _ => None,
    };

    while let Some((index, byte)) = bytes.next() {
        match quote {
            Some(b'"') if byte == b'\\' => {
                bytes.next();
            }
            Some(b'\'') if byte == b'\'' && matches!(bytes.peek(), Some((_, b'\''))) => {
                bytes.next();
            }
            Some(delimiter) if byte == delimiter => quote = None,
            None if byte == b'#'
                && index > 0
                && matches!(value.as_bytes()[index - 1], b' ' | b'\t') =>
            {
                return &value[..index];
            }
            _ => {}
        }
    }

    value
}

impl StatusLog {
    pub fn sanitize_verdict(raw: &str) -> String {
        const STRIP_CHARS: &[char] = &[
            '*', '_', '`', '~', '"', '\'', '.', ',', ';', ':', '!', '?', '(', ')', '[', ']', '{',
            '}',
        ];
        let cleaned = raw
            .trim()
            .trim_matches(|c: char| c.is_whitespace() || STRIP_CHARS.contains(&c))
            .to_ascii_lowercase();
        match cleaned.as_str() {
            "pass" | "passed" | "ok" | "success" | "verified" | "true" => "pass".to_string(),
            "fail" | "failed" | "rejected" | "error" | "false" => "fail".to_string(),
            _ => cleaned,
        }
    }

    pub fn parse(content: &str) -> Self {
        let mut stages = BTreeMap::new();
        let mut unrecognised_stages = BTreeMap::new();
        let mut current_known: Option<StageKind> = None;
        let mut current_custom: Option<String> = None;

        for line in content.lines() {
            let trimmed = line.trim_end();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }

            let heading = if line.starts_with([' ', '\t']) {
                None
            } else {
                without_inline_comment(trimmed).trim_end().strip_suffix(':')
            };
            if let Some(heading) = heading {
                let stage_name = heading.trim_end_matches(':').trim();
                if let Some(kind) = StageKind::from_str_relaxed(stage_name) {
                    current_known = Some(kind);
                    current_custom = None;
                    stages.entry(kind).or_insert_with(StageRecord::default);
                } else {
                    let custom = stage_name.to_string();
                    current_known = None;
                    current_custom = Some(custom.clone());
                    unrecognised_stages
                        .entry(custom)
                        .or_insert_with(BTreeMap::new);
                }
                continue;
            }

            if let Some((k, v)) = trimmed.split_once(':') {
                let key = k.trim();
                let val = without_inline_comment(v)
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'');

                if let Some(kind) = current_known {
                    let record = stages.entry(kind).or_default();
                    match key {
                        "status" => record.status = StageStatus::from_str_relaxed(val),
                        "verdict" => {
                            let clean = Self::sanitize_verdict(val);
                            if !clean.is_empty() {
                                record.verdict = Some(clean);
                            }
                        }
                        "commit" | "hash" => record.commit = Some(val.to_string()),
                        "completed" => record.completed = Some(val.to_string()),
                        other => {
                            record
                                .extra_fields
                                .insert(other.to_string(), val.to_string());
                        }
                    }
                } else if let Some(ref custom) = current_custom {
                    unrecognised_stages
                        .entry(custom.clone())
                        .or_default()
                        .insert(key.to_string(), val.to_string());
                }
            }
        }

        Self {
            stages,
            unrecognised_stages,
        }
    }

    pub fn load_from_file(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = fs::read_to_string(path).map_err(|e| OrchestratorError::Io {
            context: format!("reading status log from {}", path.display()),
            source: e,
        })?;
        Ok(Self::parse(&content))
    }

    pub fn save_to_file(&self, path: &Path) -> Result<()> {
        let serialized = self.serialize();
        publish_checkpoint(path, |file| file.write_all(serialized.as_bytes())).map_err(|source| {
            OrchestratorError::Io {
                context: format!("writing status log to {}", path.display()),
                source,
            }
        })
    }

    pub fn serialize(&self) -> String {
        let mut out = String::new();

        for (stage, record) in &self.stages {
            out.push_str(stage.as_str());
            out.push_str(":\n");

            for (k, v) in &record.extra_fields {
                if k == "code" || k == "slug" {
                    out.push_str(&format!("  {}: \"{}\"\n", k, v));
                }
            }

            out.push_str(&format!("  status: \"{}\"\n", record.status.as_str()));

            if let Some(ref v) = record.verdict {
                out.push_str(&format!("  verdict: \"{}\"\n", v));
            }
            if let Some(ref c) = record.commit {
                out.push_str(&format!("  commit: \"{}\"\n", c));
            }
            if let Some(ref ts) = record.completed {
                out.push_str(&format!("  completed: \"{}\"\n", ts));
            }

            for (k, v) in &record.extra_fields {
                if k != "code" && k != "slug" {
                    out.push_str(&format!("  {}: \"{}\"\n", k, v));
                }
            }
        }

        for (stage, fields) in &self.unrecognised_stages {
            out.push_str(stage);
            out.push_str(":\n");
            for (k, v) in fields {
                out.push_str(&format!("  {}: \"{}\"\n", k, v));
            }
        }

        out
    }

    pub fn get_stage_record(&self, stage: StageKind) -> Option<&StageRecord> {
        self.stages.get(&stage)
    }

    pub fn get_stage_field(&self, stage: StageKind, field: &str) -> Option<&str> {
        let record = self.stages.get(&stage)?;
        match field {
            "status" => Some(record.status.as_str()),
            "verdict" => record.verdict.as_deref(),
            "commit" | "hash" => record.commit.as_deref(),
            "completed" => record.completed.as_deref(),
            other => record.extra_fields.get(other).map(String::as_str),
        }
    }

    pub fn get_stage_status(&self, stage: StageKind) -> &str {
        self.stages
            .get(&stage)
            .map(|r| r.status.as_str())
            .unwrap_or("pending")
    }

    pub fn get_stage_status_enum(&self, stage: StageKind) -> StageStatus {
        self.stages
            .get(&stage)
            .map(|r| r.status)
            .unwrap_or(StageStatus::Pending)
    }

    pub fn get_stage_verdict(&self, stage: StageKind) -> Option<&str> {
        self.stages.get(&stage).and_then(|r| r.verdict.as_deref())
    }

    pub fn get_stage_commit(&self) -> Option<&str> {
        self.stages
            .get(&StageKind::Commit)
            .and_then(|r| r.commit.as_deref())
    }

    pub fn set_verified_tree_hash(&mut self, fingerprint: Option<&str>) {
        let record = self.stages.entry(StageKind::Verify).or_default();
        match fingerprint.map(str::trim).filter(|s| !s.is_empty()) {
            Some(fp) => {
                record
                    .extra_fields
                    .insert("verified_tree_hash".to_string(), fp.to_string());
            }
            None => {
                record.extra_fields.remove("verified_tree_hash");
            }
        }
    }

    pub fn get_verified_tree_hash(&self) -> Option<&str> {
        let record = self.stages.get(&StageKind::Verify)?;
        if record.status != StageStatus::Complete {
            return None;
        }
        if !record
            .verdict
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case("pass"))
        {
            return None;
        }
        record
            .extra_fields
            .get("verified_tree_hash")
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
    }

    pub fn set_stage_status(
        &mut self,
        stage: StageKind,
        status: &str,
        verdict: Option<&str>,
        commit: Option<&str>,
        timestamp: Option<&str>,
    ) {
        let record = self.stages.entry(stage).or_default();
        record.status = StageStatus::from_str_relaxed(status);
        if let Some(v) = verdict {
            let clean = Self::sanitize_verdict(v);
            if !clean.is_empty() {
                record.verdict = Some(clean);
            }
        }
        if let Some(c) = commit {
            record.commit = Some(c.to_string());
        }
        if let Some(ts) = timestamp {
            record.completed = Some(ts.to_string());
        }
    }

    pub fn set_stage_agent(
        &mut self,
        stage: StageKind,
        provider: Option<&str>,
        model: Option<&str>,
    ) {
        let record = self.stages.entry(stage).or_default();
        if let Some(p) = provider.map(str::trim).filter(|s| !s.is_empty()) {
            record
                .extra_fields
                .insert("agent".to_string(), p.to_string());
        }
        if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
            record
                .extra_fields
                .insert("model".to_string(), m.to_string());
        }
    }

    pub fn get_stage_agent(&self, stage: StageKind) -> Option<&str> {
        self.get_stage_field(stage, "agent")
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn get_stage_model(&self, stage: StageKind) -> Option<&str> {
        self.get_stage_field(stage, "model")
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn append_historical_agent(&mut self, entry: &str) {
        let clean = entry.trim();
        if clean.is_empty() {
            return;
        }
        let task_record = self.stages.entry(StageKind::Task).or_default();
        let mut items: Vec<String> = task_record
            .extra_fields
            .get("agent_history")
            .map(|raw| {
                raw.split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if !items.iter().any(|existing| existing == clean) {
            items.push(clean.to_string());
        }
        task_record
            .extra_fields
            .insert("agent_history".to_string(), items.join("; "));
    }

    pub fn historical_agents(&self) -> Vec<String> {
        self.stages
            .get(&StageKind::Task)
            .and_then(|r| r.extra_fields.get("agent_history"))
            .map(|raw| {
                raw.split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub const SDLC_STAGES: [StageKind; 6] = [
        StageKind::Requirement,
        StageKind::Design,
        StageKind::Implement,
        StageKind::Verify,
        StageKind::Review,
        StageKind::Commit,
    ];

    pub const ALL_STAGES: [StageKind; 8] = [
        StageKind::Requirement,
        StageKind::Research,
        StageKind::Design,
        StageKind::Implement,
        StageKind::Verify,
        StageKind::Review,
        StageKind::Observation,
        StageKind::Commit,
    ];

    pub fn rollback_from_stage(&mut self, target_stage: StageKind) -> Vec<StageKind> {
        let start_idx = Self::ALL_STAGES
            .iter()
            .position(|&s| s == target_stage)
            .unwrap_or(0);

        let mut reset = Vec::new();
        let mut archived_entries = Vec::new();
        for &stage in &Self::ALL_STAGES[start_idx..] {
            if matches!(stage, StageKind::Research | StageKind::Observation)
                && target_stage != stage
                && !self.stages.contains_key(&stage)
            {
                continue;
            }
            let record = self.stages.entry(stage).or_default();
            if let Some(prev_agent) = record
                .extra_fields
                .remove("agent")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                let prev_model = record
                    .extra_fields
                    .remove("model")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let token = match prev_model {
                    Some(m) => format!("{}:{}@{}", stage.as_str(), prev_agent, m),
                    None => format!("{}:{}", stage.as_str(), prev_agent),
                };
                archived_entries.push(token);
            } else {
                record.extra_fields.remove("model");
            }
            record.status = StageStatus::Pending;
            record.verdict = None;
            record.commit = None;
            record.completed = None;
            if stage == StageKind::Verify {
                record.extra_fields.remove("verified_tree_hash");
            }
            reset.push(stage);
        }
        for entry in archived_entries {
            self.append_historical_agent(&entry);
        }
        reset
    }
}

fn publish_checkpoint(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let permissions = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Some(metadata.permissions()),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "checkpoint destination must be a regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    write(staged.as_file_mut())?;
    if let Some(permissions) = permissions {
        staged.as_file().set_permissions(permissions)?;
    }
    staged.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_checkpoint_write_failure_preserves_state_and_allows_retry() {
        const PREVIOUS: &str = "review:\n  status: complete\n  verdict: pass\n";
        let replacement = StatusLog::parse("verify:\n  status: complete\n  verdict: pass\n");
        let serialized = replacement.serialize();

        for existing in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("status.log");
            if existing {
                fs::write(&path, PREVIOUS).unwrap();
            }

            let error = publish_checkpoint(&path, |file| {
                file.write_all(&serialized.as_bytes()[..8])?;
                if existing {
                    assert_eq!(fs::read_to_string(&path).unwrap(), PREVIOUS);
                } else {
                    assert!(!path.exists());
                }
                Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "fixture short write",
                ))
            })
            .unwrap_err();

            assert_eq!(error.kind(), io::ErrorKind::WriteZero);
            assert_eq!(
                directory.path().read_dir().unwrap().count(),
                usize::from(existing)
            );
            if existing {
                assert_eq!(fs::read_to_string(&path).unwrap(), PREVIOUS);
                let retained = StatusLog::load_from_file(&path).unwrap();
                assert_eq!(retained.get_stage_status(StageKind::Review), "complete");
                assert_eq!(retained.get_stage_verdict(StageKind::Review), Some("pass"));
            } else {
                assert!(!path.exists());
            }

            replacement.save_to_file(&path).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), serialized);
            assert_eq!(StatusLog::load_from_file(&path).unwrap(), replacement);
            assert_eq!(directory.path().read_dir().unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_checkpoint_replaces_file_without_changing_open_reader() {
        use std::io::Read;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.log");
        let previous = "review:\n  status: complete\n  verdict: pass\n";
        let replacement = StatusLog::parse("verify:\n  status: complete\n");
        fs::write(&path, previous).unwrap();
        let mut reader = File::open(&path).unwrap();

        replacement.save_to_file(&path).unwrap();

        let mut snapshot = String::new();
        reader.read_to_string(&mut snapshot).unwrap();
        assert_eq!(snapshot, previous);
        assert_eq!(StatusLog::load_from_file(&path).unwrap(), replacement);
    }

    #[test]
    fn test_checkpoint_failed_replacement_cleans_staging_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.log");

        publish_checkpoint(&path, |file| {
            file.write_all(b"verify:\n  status: complete\n")?;
            fs::create_dir(&path)
        })
        .unwrap_err();

        assert!(path.is_dir());
        assert_eq!(directory.path().read_dir().unwrap().count(), 1);
        fs::remove_dir(&path).unwrap();
        StatusLog::default().save_to_file(&path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn test_checkpoint_preserves_permissions_and_rejects_symlinks() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let directory = tempfile::tempdir().unwrap();
        let direct = directory.path().join("checkpoint");
        let link = directory.path().join("status.log");
        let log = StatusLog::parse("verify:\n  status: complete\n");

        fs::write(&direct, "previous").unwrap();
        fs::set_permissions(&direct, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&direct, &link).unwrap();
        match log.save_to_file(&link).unwrap_err() {
            OrchestratorError::Io { context, source } => {
                assert!(context.contains("status.log"));
                assert_eq!(source.kind(), io::ErrorKind::InvalidInput);
            }
            other => panic!("unexpected error: {other}"),
        }
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(&direct).unwrap(), "previous");

        log.save_to_file(&direct).unwrap();
        assert_eq!(StatusLog::load_from_file(&direct).unwrap(), log);
        assert_eq!(
            direct.metadata().unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[test]
    fn test_parse_and_serialize_roundtrip() {
        let sample = r#"task:
  code: "T13"
  slug: "validate-explicit-flow-commit-evidence"
  status: "complete"
requirement:
  status: "complete"
  rounds: "3"
git-commit:
  status: "complete"
  commit: "d0e2e7c"
"#;
        let parsed = StatusLog::parse(sample);
        assert_eq!(parsed.get_stage_status(StageKind::Task), "complete");
        assert_eq!(parsed.get_stage_status(StageKind::Requirement), "complete");
        assert_eq!(parsed.get_stage_status(StageKind::Commit), "complete");
        assert_eq!(parsed.get_stage_commit(), Some("d0e2e7c"));
        assert_eq!(
            parsed.get_stage_field(StageKind::Requirement, "rounds"),
            Some("3")
        );

        let serialized = parsed.serialize();
        assert!(serialized.contains("git-commit:"));
        assert!(serialized.contains("commit: \"d0e2e7c\""));
    }

    #[test]
    fn test_alias_normalization_and_unrecognised_stages() {
        let sample = r#"design-doc:
  status: "complete"
  phases: "4"
code-review:
  status: "complete"
  verdict: "pass"
custom-stage:
  status: "custom"
"#;
        let parsed = StatusLog::parse(sample);
        assert_eq!(
            parsed.get_stage_status_enum(StageKind::Design),
            StageStatus::Complete
        );
        assert_eq!(
            parsed.get_stage_status_enum(StageKind::Review),
            StageStatus::Complete
        );
        assert_eq!(parsed.get_stage_verdict(StageKind::Review), Some("pass"));

        let out = parsed.serialize();
        assert!(out.contains("design:"));
        assert!(out.contains("review:"));
        assert!(out.contains("custom-stage:"));
    }

    #[test]
    fn test_load_checkpoint_with_inline_comments() {
        let directory = tempfile::tempdir().unwrap();
        let plain_path = directory.path().join("plain.log");
        let annotated_path = directory.path().join("annotated.log");
        let plain = r#"code-review:
  status: complete
  verdict: "pass"
  bare_hash: release#candidate
  bare_quote: operator's note
  double_quoted: "released \"now #1"
  single_quoted: 'operator''s note #1'
  empty:
verify:
  status: 'failed'
implement:
  status: "skipped"
"#;
        let annotated = r#"code-review:
  status: complete # reviewed
  verdict: "pass" # accepted
  bare_hash: release#candidate # retained
  bare_quote: operator's note # retained
  double_quoted: "released \"now #1" # retained
  single_quoted: 'operator''s note #1' # retained
  empty: # no value
verify:
  status: 'failed' # verification found an issue
implement:
  status: "skipped"	# skipped implementation
"#;
        fs::write(&plain_path, plain).unwrap();
        fs::write(&annotated_path, annotated).unwrap();

        let checkpoint = StatusLog::load_from_file(&annotated_path).unwrap();
        assert_eq!(checkpoint, StatusLog::load_from_file(&plain_path).unwrap());
        assert_eq!(checkpoint.get_stage_status(StageKind::Review), "complete");
        assert_eq!(checkpoint.get_stage_status(StageKind::Verify), "failed");
        assert_eq!(checkpoint.get_stage_status(StageKind::Implement), "skipped");
        assert_eq!(
            checkpoint.get_stage_verdict(StageKind::Review),
            Some("pass")
        );
        for (field, expected) in [
            ("bare_hash", "release#candidate"),
            ("bare_quote", "operator's note"),
            ("double_quoted", r#"released \"now #1"#),
            ("single_quoted", "operator''s note #1"),
            ("empty", ""),
        ] {
            assert_eq!(
                checkpoint.get_stage_field(StageKind::Review, field),
                Some(expected)
            );
        }
    }

    #[test]
    fn test_checkpoint_preserves_stages_with_annotated_headings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.log");
        let sample = "implement: # first phase: complete
  status: complete
  commit: abc123
code-review:\t# alias with a tab separator
  status: failed
  verdict: fail
custom#stage: # keep the hash in the stage name
  status: custom
  verdict: manual
git-commit:
  status: pending
";
        fs::write(&path, sample).unwrap();

        let checkpoint = StatusLog::load_from_file(&path).unwrap();
        assert_eq!(
            checkpoint.get_stage_status_enum(StageKind::Implement),
            StageStatus::Complete
        );
        assert_eq!(
            checkpoint.get_stage_field(StageKind::Implement, "commit"),
            Some("abc123")
        );
        assert_eq!(
            checkpoint.get_stage_status_enum(StageKind::Review),
            StageStatus::Failed
        );
        assert_eq!(
            checkpoint.get_stage_verdict(StageKind::Review),
            Some("fail")
        );
        let custom = &checkpoint.unrecognised_stages["custom#stage"];
        assert_eq!(custom["status"], "custom");
        assert_eq!(custom["verdict"], "manual");
        assert_eq!(
            checkpoint.get_stage_record(StageKind::Commit),
            Some(&StageRecord::default())
        );

        checkpoint.save_to_file(&path).unwrap();
        assert_eq!(StatusLog::load_from_file(&path).unwrap(), checkpoint);
    }

    #[test]
    fn test_checkpoint_reset_preserves_in_progress_phases() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("status.log");
        let sample = r#"requirement:
  status: in_progress
  verdict: provisional
  rounds: 2
design:
  status: "in_progress"
  started: "2026-12-08T02:00:00Z"
implement:
  status: completed
  completed: "2026-12-08T02:01:00Z"
  commit: abc123
verify:
  status: fail
  verdict: fail
review:
  status: skip
git-commit:
  status: pending
"#;
        fs::write(&path, sample).unwrap();

        let original = StatusLog::load_from_file(&path).unwrap();
        let upstream = [StageKind::Requirement, StageKind::Design];
        for stage in upstream {
            assert_eq!(
                original.get_stage_status_enum(stage),
                StageStatus::InProgress
            );
            assert!(!crate::flow::FlowEngine::can_skip_stage(stage, &original).unwrap());
        }
        assert_eq!(
            original.get_stage_status_enum(StageKind::Implement),
            StageStatus::Complete
        );
        assert_eq!(
            original.get_stage_status_enum(StageKind::Verify),
            StageStatus::Failed
        );
        assert_eq!(
            original.get_stage_status_enum(StageKind::Review),
            StageStatus::Skipped
        );
        assert_eq!(
            original.get_stage_status_enum(StageKind::Commit),
            StageStatus::Pending
        );

        let mut reset = original.clone();
        let reset_stages = reset.rollback_from_stage(StageKind::Implement);
        reset.save_to_file(&path).unwrap();
        let reopened = StatusLog::load_from_file(&path).unwrap();

        for stage in upstream {
            assert_eq!(reopened.get_stage_status(stage), "in_progress");
            assert_eq!(
                reopened.get_stage_record(stage),
                original.get_stage_record(stage)
            );
        }
        assert_eq!(
            reset_stages,
            [
                StageKind::Implement,
                StageKind::Verify,
                StageKind::Review,
                StageKind::Commit,
            ]
        );
        for stage in reset_stages {
            assert_eq!(
                reopened.get_stage_record(stage),
                Some(&StageRecord::default())
            );
        }
    }

    #[test]
    fn test_status_log_rollback_from_stage() {
        let sample = r#"task:
  code: "T76"
  slug: "test-rollback"
  status: "complete"
requirement:
  status: "complete"
design:
  status: "complete"
implement:
  status: "complete"
verify:
  status: "complete"
  verdict: "pass"
review:
  status: "complete"
  verdict: "pass"
git-commit:
  status: "complete"
  commit: "abcdef1"
"#;
        let mut log = StatusLog::parse(sample);
        assert_eq!(log.get_stage_status(StageKind::Requirement), "complete");
        assert_eq!(log.get_stage_status(StageKind::Implement), "complete");
        assert_eq!(log.get_stage_status(StageKind::Verify), "complete");
        assert_eq!(log.get_stage_status(StageKind::Commit), "complete");

        let reset = log.rollback_from_stage(StageKind::Implement);
        assert_eq!(
            reset,
            vec![
                StageKind::Implement,
                StageKind::Verify,
                StageKind::Review,
                StageKind::Commit,
            ]
        );

        assert_eq!(log.get_stage_status(StageKind::Requirement), "complete");
        assert_eq!(log.get_stage_status(StageKind::Design), "complete");

        assert_eq!(log.get_stage_status(StageKind::Implement), "pending");
        assert_eq!(log.get_stage_status(StageKind::Verify), "pending");
        assert_eq!(log.get_stage_status(StageKind::Review), "pending");
        assert_eq!(log.get_stage_status(StageKind::Commit), "pending");

        assert_eq!(log.get_stage_verdict(StageKind::Verify), None);
        assert_eq!(log.get_stage_verdict(StageKind::Review), None);
        assert_eq!(log.get_stage_commit(), None);
    }

    #[test]
    fn test_t288_research_stage_roundtrip_and_rollback_preserves_legacy_logs() {
        let legacy = "requirement:\n  status: complete\ndesign:\n  status: complete\nimplement:\n  status: complete\n";
        let mut legacy_log = StatusLog::parse(legacy);
        let legacy_reset = legacy_log.rollback_from_stage(StageKind::Requirement);
        assert!(!legacy_reset.contains(&StageKind::Research));
        assert!(legacy_log.get_stage_record(StageKind::Research).is_none());

        let with_research = "requirement:\n  status: complete\nresearch:\n  status: complete\n  completed: \"2026-12-16T10:00:00Z\"\ndesign:\n  status: complete\n";
        let mut log = StatusLog::parse(with_research);
        assert_eq!(log.get_stage_status(StageKind::Research), "complete");
        let serialized = log.serialize();
        let req_pos = serialized.find("requirement:").unwrap();
        let res_pos = serialized.find("research:").unwrap();
        let des_pos = serialized.find("design:").unwrap();
        assert!(req_pos < res_pos && res_pos < des_pos);

        let reset = log.rollback_from_stage(StageKind::Research);
        assert_eq!(reset[0], StageKind::Research);
        assert_eq!(reset[1], StageKind::Design);
        assert_eq!(log.get_stage_status(StageKind::Requirement), "complete");
        assert_eq!(log.get_stage_status(StageKind::Research), "pending");
        assert_eq!(log.get_stage_status(StageKind::Design), "pending");
    }

    #[test]
    fn test_t291_verified_tree_hash_roundtrip_and_rollback_clear() {
        let mut log = StatusLog::default();
        log.set_stage_status(
            StageKind::Verify,
            "complete",
            Some("pass"),
            None,
            Some("2026-12-17T01:00:00Z"),
        );
        log.set_verified_tree_hash(Some("sha256:abcdef0123456789"));
        assert_eq!(
            log.get_verified_tree_hash(),
            Some("sha256:abcdef0123456789")
        );

        let serialized = log.serialize();
        let reparsed = StatusLog::parse(&serialized);
        assert_eq!(
            reparsed.get_verified_tree_hash(),
            Some("sha256:abcdef0123456789")
        );

        let mut failed_log = reparsed.clone();
        failed_log.set_stage_status(StageKind::Verify, "failed", Some("fail"), None, None);
        assert_eq!(failed_log.get_verified_tree_hash(), None);

        let mut rolled = reparsed;
        rolled.rollback_from_stage(StageKind::Verify);
        assert_eq!(rolled.get_verified_tree_hash(), None);
        assert_eq!(
            rolled.get_stage_field(StageKind::Verify, "verified_tree_hash"),
            None
        );
    }

    #[test]
    fn test_t294_verdict_sanitisation_strips_markdown_and_punctuation() {
        assert_eq!(StatusLog::sanitize_verdict("**PASS**"), "pass");
        assert_eq!(StatusLog::sanitize_verdict("**PASS**."), "pass");
        assert_eq!(StatusLog::sanitize_verdict("pass**"), "pass");
        assert_eq!(StatusLog::sanitize_verdict("`FAIL`!"), "fail");
        assert_eq!(StatusLog::sanitize_verdict("_passed_,"), "pass");
        assert_eq!(
            StatusLog::sanitize_verdict("pass_with_warnings"),
            "pass_with_warnings"
        );
        assert_eq!(StatusLog::sanitize_verdict("no_change"), "no_change");

        let parsed =
            StatusLog::parse("verify:\n  status: \"complete\"\n  verdict: \"**PASS**.\"\n");
        assert_eq!(parsed.get_stage_verdict(StageKind::Verify), Some("pass"));

        let mut log = StatusLog::default();
        log.set_stage_status(StageKind::Verify, "complete", Some("**PASS**."), None, None);
        let yaml = log.serialize();
        assert!(yaml.contains("verdict: \"pass\""), "{yaml}");
        assert!(!yaml.contains("**"), "{yaml}");
    }

    #[test]
    fn test_status_log_persists_stage_agent_and_preserves_history_on_rollback() {
        let mut log = StatusLog::default();
        log.set_stage_status(StageKind::Task, "complete", None, None, None);
        log.set_stage_status(StageKind::Design, "complete", Some("pass"), None, None);
        log.set_stage_agent(StageKind::Design, Some("claude"), Some("claude-sonnet-4"));
        log.set_stage_status(StageKind::Implement, "complete", Some("pass"), None, None);
        log.set_stage_agent(StageKind::Implement, Some("openai"), Some("gpt-5"));

        let roundtrip = StatusLog::parse(&log.serialize());
        assert_eq!(roundtrip.get_stage_agent(StageKind::Design), Some("claude"));
        assert_eq!(
            roundtrip.get_stage_model(StageKind::Design),
            Some("claude-sonnet-4")
        );
        assert_eq!(
            roundtrip.get_stage_agent(StageKind::Implement),
            Some("openai")
        );

        let mut rolled = roundtrip;
        rolled.rollback_from_stage(StageKind::Implement);
        assert_eq!(rolled.get_stage_agent(StageKind::Implement), None);
        assert_eq!(rolled.get_stage_agent(StageKind::Design), Some("claude"));
        assert_eq!(
            rolled.historical_agents(),
            vec!["implement:openai@gpt-5".to_string()]
        );

        rolled.set_stage_status(StageKind::Implement, "complete", Some("pass"), None, None);
        rolled.set_stage_agent(StageKind::Implement, Some("gemini"), Some("gemini-2.5-pro"));
        let final_log = StatusLog::parse(&rolled.serialize());
        assert_eq!(
            final_log.get_stage_agent(StageKind::Implement),
            Some("gemini")
        );
        assert_eq!(
            final_log.historical_agents(),
            vec!["implement:openai@gpt-5".to_string()]
        );
    }
}
