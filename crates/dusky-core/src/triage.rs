//! Stage 0 effort triage verdict schema and normalization.

use crate::model::StageKind;
use serde::{Deserialize, Deserializer, Serialize};

/// High-level task profile chosen by Stage 0 triage (or explicit user mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Answer,
    Research,
    QuickFix,
    Feature,
    Initiative,
}

impl TaskKind {
    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "answer" => Some(Self::Answer),
            "research" => Some(Self::Research),
            "quick_fix" | "quickfix" => Some(Self::QuickFix),
            "feature" => Some(Self::Feature),
            "initiative" => Some(Self::Initiative),
            _ => None,
        }
    }

    /// Explicit profile from `+ New Task` mode or CLI `mode` field (`None` = auto triage).
    pub fn from_task_mode(raw: Option<&str>) -> Option<Self> {
        let mode = raw?.trim();
        if mode.is_empty() {
            return None;
        }
        match mode.to_ascii_lowercase().as_str() {
            "auto" | "autotriage" | "auto-triage" | "auto_triage" | "pm" => None,
            "answer" | "answer-one-shot" | "one-shot" | "one_shot" => Some(Self::Answer),
            "research" => Some(Self::Research),
            "quick_fix" | "quickfix" | "quick-fix" | "hotfix" => Some(Self::QuickFix),
            "feature" | "full" | "full-flow" | "full_flow" | "sdlc" => Some(Self::Feature),
            "initiative" | "epic" | "decompose" => Some(Self::Initiative),
            other => Self::from_str_loose(other),
        }
    }

    pub fn should_decompose(self) -> bool {
        matches!(self, Self::Initiative)
    }

    pub fn uses_coding_workflow(self) -> bool {
        !matches!(self, Self::Answer | Self::Research)
    }

    pub fn requires_git_commit(self) -> bool {
        self.uses_coding_workflow()
    }
}

/// Structured Stage 0 effort-triage verdict returned by a lightweight LLM call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriageVerdict {
    #[serde(default, deserialize_with = "deserialize_task_kind_opt")]
    pub task_kind: Option<TaskKind>,
    #[serde(default)]
    pub decompose: bool,
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub needs_browser: bool,
    #[serde(default)]
    pub needs_repo: bool,
    #[serde(default)]
    pub needs_clarification: bool,
    #[serde(default)]
    pub clarifying_questions: Vec<String>,
    #[serde(default)]
    pub rationale: String,
}

impl TriageVerdict {
    /// Fail-safe default when triage output cannot be parsed (never downgrade to `answer`).
    pub fn default_feature() -> Self {
        Self {
            task_kind: Some(TaskKind::Feature),
            decompose: false,
            effort: String::new(),
            needs_browser: false,
            needs_repo: true,
            needs_clarification: false,
            clarifying_questions: Vec::new(),
            rationale: "triage parse fallback".into(),
        }
    }

    /// Resolved profile after legacy `decompose` mapping and explicit `task_kind`.
    pub fn effective_task_kind(&self) -> TaskKind {
        if let Some(kind) = self.task_kind {
            return kind;
        }
        if self.decompose {
            TaskKind::Initiative
        } else {
            TaskKind::Feature
        }
    }

    /// Align `task_kind`, `decompose`, and clarification fields after deserialization.
    pub fn normalize(mut self) -> Self {
        let kind = self.effective_task_kind();
        self.task_kind = Some(kind);
        self.decompose = kind.should_decompose();
        self.clarifying_questions.truncate(3);
        if !self.needs_clarification {
            self.clarifying_questions.clear();
        }
        self
    }

    pub fn db_verdict_label(&self) -> &'static str {
        match self.effective_task_kind() {
            TaskKind::Initiative => "DECOMPOSE",
            TaskKind::Answer => "ANSWER",
            TaskKind::Research => "RESEARCH",
            TaskKind::QuickFix => "QUICK_FIX",
            TaskKind::Feature => "SINGLE",
        }
    }
}

fn deserialize_task_kind_opt<'de, D>(deserializer: D) -> Result<Option<TaskKind>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw: Option<String> = Option::deserialize(deserializer)?;
    Ok(raw
        .as_deref()
        .and_then(TaskKind::from_str_loose)
        .or_else(|| raw.as_deref().map(|_| TaskKind::Feature)))
}

/// Parses a [`TriageVerdict`] from raw LLM stdout (bare JSON, fenced block, or embedded object).
pub fn parse_triage_verdict(raw: &str) -> Option<TriageVerdict> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<TriageVerdict>(trimmed) {
        return Some(v.normalize());
    }
    let bytes = trimmed.as_bytes();
    let mut last_valid: Option<TriageVerdict> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let mut depth = 0i32;
            let mut in_str = false;
            let mut escaped = false;
            let mut j = i;
            while j < bytes.len() {
                let b = bytes[j];
                if in_str {
                    if escaped {
                        escaped = false;
                    } else if b == b'\\' {
                        escaped = true;
                    } else if b == b'"' {
                        in_str = false;
                    }
                } else if b == b'"' {
                    in_str = true;
                } else if b == b'{' {
                    depth += 1;
                } else if b == b'}' {
                    depth -= 1;
                    if depth == 0 {
                        if let Ok(v) = serde_json::from_str::<TriageVerdict>(&trimmed[i..=j]) {
                            last_valid = Some(v);
                        }
                        i = j;
                        break;
                    }
                }
                j += 1;
            }
        }
        i += 1;
    }
    last_valid.map(|v| v.normalize())
}

/// Parse triage output or return [`TriageVerdict::default_feature`].
pub fn parse_triage_verdict_or_feature(raw: &str) -> TriageVerdict {
    parse_triage_verdict(raw).unwrap_or_else(TriageVerdict::default_feature)
}

/// Deterministic SDLC stages for a resolved profile (observation only on full feature flows).
pub fn pipeline_stages(kind: TaskKind, observation_enabled: bool) -> Vec<StageKind> {
    match kind {
        TaskKind::Answer => Vec::new(),
        TaskKind::Research => vec![StageKind::Research],
        TaskKind::QuickFix => vec![
            StageKind::Implement,
            StageKind::Verify,
            StageKind::Review,
            StageKind::Commit,
        ],
        TaskKind::Feature => {
            let mut stages = vec![
                StageKind::Requirement,
                StageKind::Research,
                StageKind::Design,
                StageKind::Implement,
                StageKind::Verify,
                StageKind::Review,
            ];
            if observation_enabled {
                stages.push(StageKind::Observation);
            }
            stages.push(StageKind::Commit);
            stages
        }
        TaskKind::Initiative => Vec::new(),
    }
}

pub fn synthetic_verdict_for_kind(kind: TaskKind) -> TriageVerdict {
    TriageVerdict {
        task_kind: Some(kind),
        decompose: kind.should_decompose(),
        effort: String::new(),
        needs_browser: matches!(kind, TaskKind::Research),
        needs_repo: kind.uses_coding_workflow(),
        needs_clarification: false,
        clarifying_questions: Vec::new(),
        rationale: "explicit task mode".into(),
    }
    .normalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_all_task_kinds() {
        for (json, expected) in [
            (
                r#"{"task_kind":"answer","effort":"XS","rationale":"pure Q&A"}"#,
                TaskKind::Answer,
            ),
            (
                r#"{"task_kind":"research","needs_browser":true,"rationale":"web lookup"}"#,
                TaskKind::Research,
            ),
            (
                r#"{"task_kind":"quick_fix","effort":"S","rationale":"one file fix"}"#,
                TaskKind::QuickFix,
            ),
            (r#"{"task_kind":"feature","effort":"M"}"#, TaskKind::Feature),
            (
                r#"{"task_kind":"initiative","effort":"XL","rationale":"multi deliverable"}"#,
                TaskKind::Initiative,
            ),
        ] {
            let v = parse_triage_verdict(json).expect(json);
            assert_eq!(v.effective_task_kind(), expected);
            assert_eq!(v.decompose, expected.should_decompose());
        }
    }

    #[test]
    fn test_legacy_decompose_maps_to_initiative_or_feature() {
        let init =
            parse_triage_verdict(r#"{"decompose":true,"effort":"XL","rationale":"legacy epic"}"#)
                .unwrap();
        assert_eq!(init.effective_task_kind(), TaskKind::Initiative);
        assert!(init.decompose);

        let single =
            parse_triage_verdict(r#"{"decompose":false,"effort":"S","rationale":"legacy single"}"#)
                .unwrap();
        assert_eq!(single.effective_task_kind(), TaskKind::Feature);
        assert!(!single.decompose);
    }

    #[test]
    fn test_clarification_fields_and_cap() {
        let v = parse_triage_verdict(
            r#"{"task_kind":"feature","needs_clarification":true,"clarifying_questions":["a","b","c","d"]}"#,
        )
        .unwrap();
        assert!(v.needs_clarification);
        assert_eq!(v.clarifying_questions, vec!["a", "b", "c"]);
    }

    #[test]
    fn test_unknown_task_kind_in_json_defaults_to_feature() {
        let v = parse_triage_verdict(r#"{"task_kind":"not_a_real_kind","effort":"M"}"#).unwrap();
        assert_eq!(v.effective_task_kind(), TaskKind::Feature);
    }

    #[test]
    fn test_malformed_fallback_to_feature() {
        let v = parse_triage_verdict_or_feature("not json at all");
        assert_eq!(v.effective_task_kind(), TaskKind::Feature);
        assert_eq!(v.rationale, "triage parse fallback");
    }

    #[test]
    fn test_parse_fenced_json() {
        let raw = r#"```json
{"task_kind":"research","needs_browser":false,"rationale":"codebase only"}
```"#;
        let v = parse_triage_verdict(raw).unwrap();
        assert_eq!(v.effective_task_kind(), TaskKind::Research);
    }

    #[test]
    fn test_pipeline_stages_by_profile() {
        let qf = pipeline_stages(TaskKind::QuickFix, false);
        assert_eq!(
            qf,
            vec![
                StageKind::Implement,
                StageKind::Verify,
                StageKind::Review,
                StageKind::Commit,
            ]
        );
        assert!(pipeline_stages(TaskKind::Answer, false).is_empty());
        assert_eq!(
            pipeline_stages(TaskKind::Research, false),
            vec![StageKind::Research]
        );
        let feat = pipeline_stages(TaskKind::Feature, false);
        assert!(!feat.contains(&StageKind::Observation));
        assert!(pipeline_stages(TaskKind::Feature, true).contains(&StageKind::Observation));
    }

    #[test]
    fn test_task_mode_parsing() {
        assert_eq!(TaskKind::from_task_mode(Some("auto")), None);
        assert_eq!(
            TaskKind::from_task_mode(Some("quick-fix")),
            Some(TaskKind::QuickFix)
        );
        assert_eq!(
            TaskKind::from_task_mode(Some("initiative")),
            Some(TaskKind::Initiative)
        );
    }
}
