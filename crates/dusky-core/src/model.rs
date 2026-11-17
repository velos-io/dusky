use crate::error::{OrchestratorError, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct TaskCode(String);

impl<'de> Deserialize<'de> for TaskCode {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        TaskCode::new(raw).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<String> for TaskCode {
    type Error = OrchestratorError;

    fn try_from(s: String) -> Result<Self> {
        Self::new(s)
    }
}

impl TryFrom<&str> for TaskCode {
    type Error = OrchestratorError;

    fn try_from(s: &str) -> Result<Self> {
        Self::new(s)
    }
}

impl TaskCode {
    pub fn new(code: impl Into<String>) -> Result<Self> {
        let code = code.into().trim().to_string();
        if code.is_empty() || code.contains('/') || code.contains('\\') || code.contains("..") {
            return Err(OrchestratorError::InvalidTaskCode(code));
        }
        Ok(Self(code))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Extracts numeric task identifier (e.g. "T42" -> Some(42)).
    pub fn number(&self) -> Option<u32> {
        let s = self.as_str();
        if let Some(rest) = s.strip_prefix('T').or_else(|| s.strip_prefix('t')) {
            rest.parse::<u32>().ok()
        } else {
            None
        }
    }
}

impl fmt::Display for TaskCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TaskStatus {
    #[serde(rename = "TASK_CREATED")]
    TaskCreated,
    #[serde(rename = "TASK_STARTED")]
    TaskStarted,
    #[serde(rename = "PENDING")]
    Pending,
    #[serde(rename = "REVIEW_DONE")]
    ReviewDone,
    #[serde(rename = "COMPLETED")]
    Completed,
    #[serde(rename = "TIMED_OUT")]
    TimedOut,
    #[serde(rename = "FAILED")]
    Failed,
    Backlog,
    RequirementInProgress,
    RequirementDone,
    DesignInProgress,
    DesignDone,
    DesignReviewInProgress,
    DesignReviewDone,
    InProgress,
    ImplementInProgress,
    ImplementDone,
    VerifyFail,
    VerifyDone,
    QualityGateFail,
    QualityGatePass,
    HotfixInProgress,
    ObservationDone,
    Closed,
    TaskCompleted,
    #[serde(rename = "REBASE_CONFLICT")]
    RebaseConflict,
}

impl TaskStatus {
    pub fn is_ready_for_execution(&self) -> bool {
        matches!(self.lifecycle(), Self::Pending | Self::TaskStarted)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TaskCreated => "TASK_CREATED",
            Self::TaskStarted => "TASK_STARTED",
            Self::Pending => "PENDING",
            Self::ReviewDone => "REVIEW_DONE",
            Self::Completed => "COMPLETED",
            Self::TimedOut => "TIMED_OUT",
            Self::Failed => "FAILED",
            Self::Backlog => "BACKLOG",
            Self::RequirementInProgress => "REQUIREMENT_IN_PROGRESS",
            Self::RequirementDone => "REQUIREMENT_DONE",
            Self::DesignInProgress => "DESIGN_IN_PROGRESS",
            Self::DesignDone => "DESIGN_DONE",
            Self::DesignReviewInProgress => "DESIGN_REVIEW_IN_PROGRESS",
            Self::DesignReviewDone => "DESIGN_REVIEW_DONE",
            Self::InProgress => "IN_PROGRESS",
            Self::ImplementInProgress => "IMPLEMENT_IN_PROGRESS",
            Self::ImplementDone => "IMPLEMENT_DONE",
            Self::VerifyFail => "VERIFY_FAIL",
            Self::VerifyDone => "VERIFY_DONE",
            Self::QualityGateFail => "QUALITY_GATE_FAIL",
            Self::QualityGatePass => "QUALITY_GATE_PASS",
            Self::HotfixInProgress => "HOTFIX_IN_PROGRESS",
            Self::ObservationDone => "OBSERVATION_DONE",
            Self::Closed => "CLOSED",
            Self::TaskCompleted => "TASK_COMPLETED",
            Self::RebaseConflict => "REBASE_CONFLICT",
        }
    }

    pub fn from_str_relaxed(s: &str) -> Option<Self> {
        match s.trim().to_uppercase().as_str() {
            "TASK_CREATED" | "CREATED" => Some(Self::TaskCreated),
            "TASK_STARTED" | "RUNNING" => Some(Self::TaskStarted),
            "PENDING" => Some(Self::Pending),
            "REVIEW_DONE" | "REVIEW" | "IN_REVIEW" => Some(Self::ReviewDone),
            "COMPLETED" | "DONE" => Some(Self::Completed),
            "TIMED_OUT" => Some(Self::TimedOut),
            "FAILED" => Some(Self::Failed),
            "BACKLOG" => Some(Self::Backlog),
            "REQUIREMENT_IN_PROGRESS" => Some(Self::RequirementInProgress),
            "REQUIREMENT_DONE" => Some(Self::RequirementDone),
            "DESIGN_IN_PROGRESS" => Some(Self::DesignInProgress),
            "DESIGN_DONE" => Some(Self::DesignDone),
            "DESIGN_REVIEW_IN_PROGRESS" => Some(Self::DesignReviewInProgress),
            "DESIGN_REVIEW_DONE" => Some(Self::DesignReviewDone),
            "IN_PROGRESS" => Some(Self::InProgress),
            "IMPLEMENT_IN_PROGRESS" => Some(Self::ImplementInProgress),
            "IMPLEMENT_DONE" => Some(Self::ImplementDone),
            "VERIFY_FAIL" => Some(Self::VerifyFail),
            "VERIFY_DONE" => Some(Self::VerifyDone),
            "QUALITY_GATE_FAIL" => Some(Self::QualityGateFail),
            "QUALITY_GATE_PASS" => Some(Self::QualityGatePass),
            "HOTFIX_IN_PROGRESS" => Some(Self::HotfixInProgress),
            "OBSERVATION_DONE" => Some(Self::ObservationDone),
            "CLOSED" => Some(Self::Closed),
            "TASK_COMPLETED" => Some(Self::TaskCompleted),
            "REBASE_CONFLICT" => Some(Self::RebaseConflict),
            _ => None,
        }
    }

    pub fn is_detailed(self) -> bool {
        !matches!(
            self,
            Self::TaskCreated
                | Self::Pending
                | Self::TaskStarted
                | Self::InProgress
                | Self::Completed
                | Self::Failed
                | Self::TimedOut
        )
    }

    /// Broad lifecycle used by scheduling and dependency checks.
    pub fn lifecycle(self) -> Self {
        match self.stage() {
            TaskStage::Pending if self == Self::TaskCreated => Self::TaskCreated,
            TaskStage::Pending => Self::Pending,
            TaskStage::TaskStarted | TaskStage::InProgress => Self::TaskStarted,
            TaskStage::ReviewDone => Self::ReviewDone,
            TaskStage::TaskCompleted => Self::Completed,
            TaskStage::Failed => Self::Failed,
            TaskStage::TimedOut => Self::TimedOut,
        }
    }

    pub fn stage(self) -> TaskStage {
        match self {
            Self::TaskCreated | Self::Pending | Self::Backlog => TaskStage::Pending,
            Self::TaskStarted
            | Self::RequirementInProgress
            | Self::RequirementDone
            | Self::DesignInProgress
            | Self::DesignDone
            | Self::DesignReviewInProgress
            | Self::DesignReviewDone => TaskStage::TaskStarted,
            Self::InProgress
            | Self::ImplementInProgress
            | Self::ImplementDone
            | Self::VerifyFail
            | Self::VerifyDone
            | Self::QualityGateFail
            | Self::QualityGatePass
            | Self::HotfixInProgress => TaskStage::InProgress,
            Self::ReviewDone | Self::ObservationDone => TaskStage::ReviewDone,
            Self::Completed | Self::Closed | Self::TaskCompleted => TaskStage::TaskCompleted,
            Self::Failed | Self::RebaseConflict => TaskStage::Failed,
            Self::TimedOut => TaskStage::TimedOut,
        }
    }
}

impl<'de> Deserialize<'de> for TaskStatus {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::from_str_relaxed(&value)
            .ok_or_else(|| serde::de::Error::custom(format!("Unknown task status: {value}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TaskStage {
    Pending,
    TaskStarted,
    InProgress,
    ReviewDone,
    TaskCompleted,
    Failed,
    TimedOut,
}

impl TaskStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::TaskStarted => "TASK_STARTED",
            Self::InProgress => "IN_PROGRESS",
            Self::ReviewDone => "REVIEW_DONE",
            Self::TaskCompleted => "TASK_COMPLETED",
            Self::Failed => "FAILED",
            Self::TimedOut => "TIMED_OUT",
        }
    }
}

pub fn default_task_priority() -> String {
    "HIGH".to_string()
}

pub fn deserialize_task_priority<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<String>::deserialize(deserializer)?;
    match opt {
        Some(val) => {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                Ok(default_task_priority())
            } else {
                Ok(trimmed.to_string())
            }
        }
        None => Ok(default_task_priority()),
    }
}

fn deserialize_bool_or_false<'de, D>(deserializer: D) -> std::result::Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<bool>::deserialize(deserializer)?.unwrap_or(false))
}

fn deserialize_string_vec_or_empty<'de, D>(
    deserializer: D,
) -> std::result::Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<Vec<String>>::deserialize(deserializer)?.unwrap_or_default())
}

fn deserialize_string_or_empty<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

fn deserialize_optional_trimmed_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<String>::deserialize(deserializer)?;
    Ok(opt.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }))
}

#[derive(Deserialize)]
struct RawTaskEntry {
    code: TaskCode,
    slug: String,
    #[serde(default)]
    title: Option<String>,
    status: TaskStatus,
    #[serde(
        default = "default_task_priority",
        deserialize_with = "deserialize_task_priority"
    )]
    priority: String,
    #[serde(default, deserialize_with = "deserialize_string_or_empty")]
    created: String,
    #[serde(default, deserialize_with = "deserialize_string_or_empty")]
    last_updated: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default, rename = "userInput")]
    user_input: Option<String>,
    #[serde(default, deserialize_with = "deserialize_bool_or_false")]
    paused: bool,
    #[serde(default)]
    pid: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_string_vec_or_empty")]
    blocked_by: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    mode: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    cli_override: Option<String>,
    #[serde(default, deserialize_with = "deserialize_bool_or_false")]
    archived: bool,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    started_at: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    archived_at: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    deleted_at: Option<String>,
    #[serde(default, deserialize_with = "deserialize_string_vec_or_empty")]
    target_repos: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    worktree_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    worktree_path: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    worktree_key: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    branch: Option<String>,
    #[serde(default)]
    rebase_on_complete: Option<bool>,
    #[serde(default)]
    merge_on_complete: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_optional_trimmed_string")]
    merged_at: Option<String>,
}

impl From<RawTaskEntry> for TaskEntry {
    fn from(raw: RawTaskEntry) -> Self {
        let title = match raw.title {
            Some(t) if !t.trim().is_empty() => t,
            _ => raw.slug.clone(),
        };
        Self {
            code: raw.code,
            slug: raw.slug,
            title,
            status: raw.status,
            priority: raw.priority,
            created: raw.created,
            last_updated: raw.last_updated,
            description: raw.description,
            commit: raw.commit,
            user_input: raw.user_input,
            paused: raw.paused,
            pid: raw.pid,
            blocked_by: raw.blocked_by,
            mode: raw.mode,
            cli_override: raw.cli_override,
            archived: raw.archived,
            started_at: raw.started_at,
            archived_at: raw.archived_at,
            deleted_at: raw.deleted_at,
            target_repos: raw.target_repos,
            worktree_name: raw.worktree_name,
            worktree_path: raw.worktree_path,
            worktree_key: raw.worktree_key,
            branch: raw.branch,
            rebase_on_complete: raw.rebase_on_complete,
            merge_on_complete: raw.merge_on_complete,
            merged_at: raw.merged_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "RawTaskEntry")]
pub struct TaskEntry {
    pub code: TaskCode,
    pub slug: String,
    pub title: String,
    pub status: TaskStatus,
    pub priority: String,
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub last_updated: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "userInput")]
    pub user_input: Option<String>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_override: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_repos: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebase_on_complete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_on_complete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at: Option<String>,
}

// Derive the persisted stage from status so every writer publishes a coherent pair,
// including legacy callers that still assign broad lifecycle statuses.
impl Serialize for TaskEntry {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("code", &self.code)?;
        map.serialize_entry("slug", &self.slug)?;
        map.serialize_entry("title", &self.title)?;
        map.serialize_entry("status", &self.status)?;
        map.serialize_entry("stage", &self.status.stage())?;
        map.serialize_entry("priority", &self.priority)?;
        map.serialize_entry("created", &self.created)?;
        map.serialize_entry("last_updated", &self.last_updated)?;
        map.serialize_entry("paused", &self.paused)?;
        map.serialize_entry("archived", &self.archived)?;
        if let Some(value) = &self.description {
            map.serialize_entry("description", value)?;
        }
        if let Some(value) = &self.commit {
            map.serialize_entry("commit", value)?;
        }
        if let Some(value) = &self.user_input {
            map.serialize_entry("userInput", value)?;
        }
        if let Some(value) = &self.pid {
            map.serialize_entry("pid", value)?;
        }
        if let Some(value) = &self.mode {
            map.serialize_entry("mode", value)?;
        }
        if let Some(value) = &self.cli_override {
            map.serialize_entry("cli_override", value)?;
        }
        if let Some(value) = &self.started_at {
            map.serialize_entry("started_at", value)?;
        }
        if let Some(value) = &self.archived_at {
            map.serialize_entry("archived_at", value)?;
        }
        if let Some(value) = &self.deleted_at {
            map.serialize_entry("deleted_at", value)?;
        }
        if !self.blocked_by.is_empty() {
            map.serialize_entry("blocked_by", &self.blocked_by)?;
        }
        if !self.target_repos.is_empty() {
            map.serialize_entry("target_repos", &self.target_repos)?;
        }
        if let Some(value) = &self.worktree_name {
            map.serialize_entry("worktree_name", value)?;
        }
        if let Some(value) = &self.worktree_path {
            map.serialize_entry("worktree_path", value)?;
        }
        if let Some(value) = &self.worktree_key {
            map.serialize_entry("worktree_key", value)?;
        }
        if let Some(value) = &self.branch {
            map.serialize_entry("branch", value)?;
        }
        if let Some(value) = self.rebase_on_complete {
            map.serialize_entry("rebase_on_complete", &value)?;
        }
        if let Some(value) = self.merge_on_complete {
            map.serialize_entry("merge_on_complete", &value)?;
        }
        if let Some(value) = &self.merged_at {
            map.serialize_entry("merged_at", value)?;
        }
        map.end()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StageKind {
    Task,
    Requirement,
    Research,
    Design,
    Implement,
    Verify,
    Review,
    Observation,
    Commit,
}

/// Controls the post-review `observation` stage in `--flow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObservationMode {
    /// Skip the observation stage (default).
    #[default]
    Off,
    /// Run observation after review and write `observation.md` only (do not create new tasks).
    WriteOnly,
    /// Run observation after review, write `observation.md`, and create follow-up tasks in `index.json`
    /// when verify, review, or ADR observations surface actionable follow-up work.
    CreateTasks,
}

impl ObservationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::WriteOnly => "write-only",
            Self::CreateTasks => "create-tasks",
        }
    }

    pub fn from_str_strict(raw: &str) -> std::result::Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" | "false" => Ok(Self::Off),
            "write-only" | "write_only" | "write" | "only" => Ok(Self::WriteOnly),
            "create-tasks" | "create_tasks" | "create" | "tasks" => Ok(Self::CreateTasks),
            other => Err(format!(
                "invalid observation mode '{other}' (expected: off, write-only, create-tasks)"
            )),
        }
    }

    pub fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

/// Controls whether a task may be automatically decomposed based on effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskScope {
    /// Triage effort automatically when `auto_decompose` is enabled (default).
    #[default]
    Auto,
    /// Force single-task execution without decomposition.
    Single,
    /// Treat explicitly as a big-ticket initiative and decompose immediately.
    Epic,
}

impl TaskScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Single => "single",
            Self::Epic => "epic",
        }
    }

    pub fn from_str_strict(raw: &str) -> std::result::Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "default" => Ok(Self::Auto),
            "single" | "task" | "single-task" | "single_task" => Ok(Self::Single),
            "epic" | "decompose" | "initiative" | "big-ticket" | "big_ticket" => Ok(Self::Epic),
            other => Err(format!(
                "invalid task scope '{other}' (expected: auto, single, epic)"
            )),
        }
    }
}

/// Maximum number of sibling child tasks allowed in a single decomposition plan.
pub const MAX_DECOMPOSITION_CHILDREN: usize = 12;

/// A single sibling work unit inside a [`DecompositionPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedChildTask {
    pub id: String,
    pub slug: String,
    pub title: String,
    #[serde(default = "default_task_priority")]
    pub priority: String,
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub is_verify_task: bool,
    #[serde(default)]
    pub entry_criteria: Vec<String>,
    #[serde(default)]
    pub exit_criteria: Vec<String>,
}

/// Structured output produced by the decomposition planning stage (`epic-plan.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecompositionPlan {
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub rationale: String,
    pub tasks: Vec<PlannedChildTask>,
}

/// Validate a [`DecompositionPlan`] as a bounded, strictly acyclic DAG containing at least one
/// terminal integration-verification task that transitively covers every non-verify child.
///
/// Returns the topological execution order of planned task `id`s on success.
pub fn validate_decomposition_plan(
    plan: &DecompositionPlan,
) -> std::result::Result<Vec<String>, String> {
    use std::collections::{HashMap, HashSet, VecDeque};

    if plan.tasks.len() < 2 {
        return Err(
            "decomposition plan must contain at least 2 child tasks (including a verify task)"
                .into(),
        );
    }
    if plan.tasks.len() > MAX_DECOMPOSITION_CHILDREN {
        return Err(format!(
            "decomposition plan exceeds maximum of {MAX_DECOMPOSITION_CHILDREN} child tasks (got {})",
            plan.tasks.len()
        ));
    }

    let mut id_to_idx: HashMap<String, usize> = HashMap::new();
    let mut seen_slugs: HashSet<String> = HashSet::new();

    for (idx, child) in plan.tasks.iter().enumerate() {
        let id = child.id.trim();
        if id.is_empty() {
            return Err(format!("planned child task at index {idx} has an empty id"));
        }
        if id_to_idx.insert(id.to_string(), idx).is_some() {
            return Err(format!("duplicate planned child task id '{id}'"));
        }
        let slug = child.slug.trim();
        if slug.is_empty() {
            return Err(format!("planned child task '{id}' has an empty slug"));
        }
        if slug.len() > 80
            || !slug
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric())
            || !slug
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(format!(
                "planned child task '{id}' has invalid slug '{slug}' (must be 1-80 ASCII alphanumeric, '-', or '_' characters starting with alphanumeric)"
            ));
        }
        if !seen_slugs.insert(slug.to_ascii_lowercase()) {
            return Err(format!("duplicate planned child task slug '{slug}'"));
        }
        if child.title.trim().is_empty() {
            return Err(format!("planned child task '{id}' has an empty title"));
        }
    }

    let n = plan.tasks.len();
    let mut indegree = vec![0usize; n];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut dep_indices: Vec<Vec<usize>> = vec![Vec::new(); n];

    for (idx, child) in plan.tasks.iter().enumerate() {
        let id = child.id.trim();
        let mut seen_deps: HashSet<usize> = HashSet::new();
        for raw_dep in &child.depends_on {
            let dep = raw_dep.trim();
            if dep.is_empty() {
                continue;
            }
            if dep == id {
                return Err(format!("planned child task '{id}' cannot depend on itself"));
            }
            let Some(&dep_idx) = id_to_idx.get(dep) else {
                return Err(format!(
                    "planned child task '{id}' references unknown dependency '{dep}'"
                ));
            };
            if seen_deps.insert(dep_idx) {
                dependents[dep_idx].push(idx);
                dep_indices[idx].push(dep_idx);
                indegree[idx] += 1;
            }
        }
    }

    // Kahn's topological sort for strict acyclicity.
    let mut queue: VecDeque<usize> = VecDeque::new();
    for (idx, &deg) in indegree.iter().enumerate() {
        if deg == 0 {
            queue.push_back(idx);
        }
    }
    let mut topo_order: Vec<String> = Vec::with_capacity(n);
    while let Some(u) = queue.pop_front() {
        topo_order.push(plan.tasks[u].id.trim().to_string());
        for &v in &dependents[u] {
            indegree[v] -= 1;
            if indegree[v] == 0 {
                queue.push_back(v);
            }
        }
    }
    if topo_order.len() != n {
        return Err("decomposition plan contains a dependency cycle".into());
    }

    // Verify there is at least one integration-verify task and that all non-verify tasks
    // are covered (directly or transitively) by a verify task.
    let verify_indices: Vec<usize> = plan
        .tasks
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| c.is_verify_task.then_some(idx))
        .collect();
    if verify_indices.is_empty() {
        return Err(
            "decomposition plan must include at least one integration verify task (is_verify_task: true)"
                .into(),
        );
    }

    // Traverse backwards from all verify tasks across `dep_indices`.
    let mut covered = vec![false; n];
    let mut stack: Vec<usize> = verify_indices;
    while let Some(cur) = stack.pop() {
        if covered[cur] {
            continue;
        }
        covered[cur] = true;
        for &dep in &dep_indices[cur] {
            if !covered[dep] {
                stack.push(dep);
            }
        }
    }
    for (idx, child) in plan.tasks.iter().enumerate() {
        if !child.is_verify_task && !covered[idx] {
            return Err(format!(
                "planned child task '{}' is not covered by any integration verify task",
                child.id.trim()
            ));
        }
    }

    Ok(topo_order)
}

impl StageKind {
    pub fn task_status(self, running: bool) -> TaskStatus {
        match (self, running) {
            (Self::Task, _) => TaskStatus::Backlog,
            (Self::Requirement, true) => TaskStatus::RequirementInProgress,
            (Self::Requirement, false) | (Self::Research, _) => TaskStatus::RequirementDone,
            (Self::Design, true) => TaskStatus::DesignInProgress,
            (Self::Design, false) => TaskStatus::DesignDone,
            (Self::Implement, true) => TaskStatus::ImplementInProgress,
            (Self::Implement, false) => TaskStatus::ImplementDone,
            (Self::Verify, true) => TaskStatus::ImplementDone,
            (Self::Review, true) => TaskStatus::VerifyDone,
            (Self::Verify, false) => TaskStatus::VerifyDone,
            (Self::Review, false) | (Self::Observation, true) | (Self::Commit, true) => {
                TaskStatus::ReviewDone
            }
            (Self::Observation, false) => TaskStatus::ObservationDone,
            (Self::Commit, false) => TaskStatus::TaskCompleted,
        }
    }

    pub fn failure_status(self) -> TaskStatus {
        match self {
            Self::Verify => TaskStatus::VerifyFail,
            Self::Review => TaskStatus::QualityGateFail,
            _ => TaskStatus::Failed,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Requirement => "requirement",
            Self::Research => "research",
            Self::Design => "design",
            Self::Implement => "implement",
            Self::Verify => "verify",
            Self::Review => "review",
            Self::Observation => "observation",
            Self::Commit => "git-commit",
        }
    }

    pub fn from_str_relaxed(s: &str) -> Option<Self> {
        match s.trim() {
            "task" => Some(Self::Task),
            "requirement" => Some(Self::Requirement),
            "research" => Some(Self::Research),
            "design" | "design-doc" => Some(Self::Design),
            "implement" => Some(Self::Implement),
            "verify" => Some(Self::Verify),
            "review" | "code-review" => Some(Self::Review),
            "observation" | "observations" | "observe" => Some(Self::Observation),
            "commit" | "git-commit" => Some(Self::Commit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StageEntry {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phases: Option<u32>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_detailed_status_stage_mapping_and_json_round_trip() {
        let cases = [
            ("BACKLOG", TaskStage::Pending),
            ("REQUIREMENT_IN_PROGRESS", TaskStage::TaskStarted),
            ("REQUIREMENT_DONE", TaskStage::TaskStarted),
            ("DESIGN_IN_PROGRESS", TaskStage::TaskStarted),
            ("DESIGN_DONE", TaskStage::TaskStarted),
            ("DESIGN_REVIEW_IN_PROGRESS", TaskStage::TaskStarted),
            ("DESIGN_REVIEW_DONE", TaskStage::TaskStarted),
            ("IMPLEMENT_IN_PROGRESS", TaskStage::InProgress),
            ("IMPLEMENT_DONE", TaskStage::InProgress),
            ("VERIFY_FAIL", TaskStage::InProgress),
            ("VERIFY_DONE", TaskStage::InProgress),
            ("QUALITY_GATE_FAIL", TaskStage::InProgress),
            ("QUALITY_GATE_PASS", TaskStage::InProgress),
            ("HOTFIX_IN_PROGRESS", TaskStage::InProgress),
            ("REVIEW_DONE", TaskStage::ReviewDone),
            ("OBSERVATION_DONE", TaskStage::ReviewDone),
            ("CLOSED", TaskStage::TaskCompleted),
            ("TASK_COMPLETED", TaskStage::TaskCompleted),
            ("FAILED", TaskStage::Failed),
            ("TIMED_OUT", TaskStage::TimedOut),
        ];
        for (status, expected_stage) in cases {
            // Accept mixed case from existing workflow tools and repair a stale stage.
            let input = serde_json::json!({"code":"T1", "slug":"sample", "status":status.to_lowercase(), "stage":"PENDING"});
            let task: TaskEntry = serde_json::from_value(input).unwrap();
            assert_eq!(task.status.stage(), expected_stage, "{status}");
            let json = serde_json::to_value(&task).unwrap();
            assert_eq!(json["status"], status);
            assert_eq!(json["stage"], expected_stage.as_str());
            let round_trip: TaskEntry = serde_json::from_value(json).unwrap();
            assert_eq!(round_trip, task);
        }
    }

    #[test]
    fn test_detailed_status_lifecycle_eligibility() {
        assert!(TaskStatus::Backlog.is_ready_for_execution());
        assert!(TaskStatus::HotfixInProgress.is_ready_for_execution());
        assert_eq!(TaskStatus::Closed.lifecycle(), TaskStatus::Completed);
        assert_eq!(
            TaskStatus::ObservationDone.lifecycle(),
            TaskStatus::ReviewDone
        );
        assert!(!TaskStatus::Failed.is_ready_for_execution());
        assert!(!TaskStatus::TimedOut.is_ready_for_execution());
    }

    use super::*;

    #[test]
    fn test_task_code_deserialization_valid_and_trimmed() {
        let json = r#""  T42  ""#;
        let code: TaskCode = serde_json::from_str(json).unwrap();
        assert_eq!(code.as_str(), "T42");

        let serialized = serde_json::to_string(&code).unwrap();
        assert_eq!(serialized, r#""T42""#);
    }

    #[test]
    fn test_task_code_deserialization_rejects_invalid() {
        let invalid_cases = ["", "   ", "T1/2", "T1\\2", "T1..2", "..", "/"];
        for case in invalid_cases {
            let json = format!(r#""{}""#, case);
            let res: std::result::Result<TaskCode, _> = serde_json::from_str(&json);
            assert!(
                res.is_err(),
                "Expected deserialization failure for {:?}, but succeeded",
                case
            );
        }
    }

    #[test]
    fn test_task_code_try_from() {
        assert_eq!(TaskCode::try_from("  T10  ").unwrap().as_str(), "T10");
        assert_eq!(
            TaskCode::try_from("T10".to_string()).unwrap().as_str(),
            "T10"
        );
        assert!(TaskCode::try_from("").is_err());
        assert!(TaskCode::try_from("foo/bar").is_err());
    }

    #[test]
    fn test_task_code_number_parsing() {
        assert_eq!(TaskCode::new("T1").unwrap().number(), Some(1));
        assert_eq!(TaskCode::new("T62").unwrap().number(), Some(62));
        assert_eq!(TaskCode::new("t100").unwrap().number(), Some(100));
        assert_eq!(TaskCode::new("feature-xyz").unwrap().number(), None);
        assert_eq!(TaskCode::new("Tabc").unwrap().number(), None);
    }

    #[test]
    fn test_task_entry_priority_defaults_to_high_when_unpopulated() {
        // 1. Missing priority field
        let json_missing = r#"{
            "code": "T1",
            "slug": "test-task",
            "title": "Test Task",
            "status": "PENDING",
            "created": "2026-11-09T00:00:00Z",
            "last_updated": "2026-11-09T00:00:00Z"
        }"#;
        let entry: TaskEntry = serde_json::from_str(json_missing).unwrap();
        assert_eq!(entry.priority, "HIGH");

        // 2. Null priority field
        let json_null = r#"{
            "code": "T2",
            "slug": "test-task-2",
            "title": "Test Task 2",
            "status": "PENDING",
            "priority": null,
            "created": "2026-11-09T00:00:00Z",
            "last_updated": "2026-11-09T00:00:00Z"
        }"#;
        let entry_null: TaskEntry = serde_json::from_str(json_null).unwrap();
        assert_eq!(entry_null.priority, "HIGH");

        // 3. Empty or whitespace priority field
        let json_empty = r#"{
            "code": "T3",
            "slug": "test-task-3",
            "title": "Test Task 3",
            "status": "PENDING",
            "priority": "   ",
            "created": "2026-11-09T00:00:00Z",
            "last_updated": "2026-11-09T00:00:00Z"
        }"#;
        let entry_empty: TaskEntry = serde_json::from_str(json_empty).unwrap();
        assert_eq!(entry_empty.priority, "HIGH");

        // 4. Populated priority preserved
        let json_explicit = r#"{
            "code": "T4",
            "slug": "test-task-4",
            "title": "Test Task 4",
            "status": "PENDING",
            "priority": "LOW",
            "created": "2026-11-09T00:00:00Z",
            "last_updated": "2026-11-09T00:00:00Z"
        }"#;
        let entry_explicit: TaskEntry = serde_json::from_str(json_explicit).unwrap();
        assert_eq!(entry_explicit.priority, "LOW");
    }

    #[test]
    fn test_task_entry_blocked_by_mode_paused_and_missing_title() {
        // 1. Missing title defaults to slug; blocked_by: [], paused: true, mode: "pm"
        let json_no_title = r#"{
            "code": "T10",
            "slug": "resilient-index-parsing",
            "status": "PENDING",
            "blocked_by": [],
            "paused": true,
            "mode": "pm"
        }"#;
        let entry: TaskEntry = serde_json::from_str(json_no_title).unwrap();
        assert_eq!(entry.title, "resilient-index-parsing");
        assert!(entry.blocked_by.is_empty());
        assert!(entry.paused);
        assert_eq!(entry.mode.as_deref(), Some("pm"));
        assert_eq!(entry.priority, "HIGH");

        // 2. Null or whitespace title defaults to slug; populated blocked_by and interactive mode
        let json_null_title = r#"{
            "code": "T11",
            "slug": "dependent-task",
            "title": "   ",
            "status": "TASK_STARTED",
            "blocked_by": ["T1", "T10"],
            "paused": null,
            "mode": "interactive"
        }"#;
        let entry2: TaskEntry = serde_json::from_str(json_null_title).unwrap();
        assert_eq!(entry2.title, "dependent-task");
        assert_eq!(entry2.blocked_by, vec!["T1".to_string(), "T10".to_string()]);
        assert!(!entry2.paused);
        assert_eq!(entry2.mode.as_deref(), Some("interactive"));

        // 3. Round-trip serialization preserves non-empty blocked_by and mode, omits empty ones
        let serialized_1 = serde_json::to_string(&entry).unwrap();
        assert!(!serialized_1.contains("blocked_by"));
        assert!(serialized_1.contains(r#""mode":"pm""#));

        let serialized_2 = serde_json::to_string(&entry2).unwrap();
        assert!(serialized_2.contains(r#""blocked_by":["T1","T10"]"#));
        let roundtrip_2: TaskEntry = serde_json::from_str(&serialized_2).unwrap();
        assert_eq!(roundtrip_2, entry2);
    }

    #[test]
    fn test_t288_research_stage_ordering_and_parsing() {
        use super::{StageKind, TaskStage, TaskStatus};

        assert_eq!(
            StageKind::from_str_relaxed("research"),
            Some(StageKind::Research)
        );
        assert_eq!(StageKind::Research.as_str(), "research");
        assert!(StageKind::Requirement < StageKind::Research);
        assert!(StageKind::Research < StageKind::Design);
        assert_eq!(
            StageKind::Research.task_status(true),
            TaskStatus::RequirementDone
        );
        assert_eq!(
            StageKind::Research.task_status(false).stage(),
            TaskStage::TaskStarted
        );
    }

    #[test]
    fn test_t301_task_scope_and_dag_plan_validation() {
        use super::{
            validate_decomposition_plan, DecompositionPlan, PlannedChildTask, TaskScope,
            MAX_DECOMPOSITION_CHILDREN,
        };

        assert_eq!(TaskScope::default(), TaskScope::Auto);
        assert_eq!(TaskScope::from_str_strict("auto").unwrap(), TaskScope::Auto);
        assert_eq!(
            TaskScope::from_str_strict("single-task").unwrap(),
            TaskScope::Single
        );
        assert_eq!(TaskScope::from_str_strict("epic").unwrap(), TaskScope::Epic);
        assert!(TaskScope::from_str_strict("invalid").is_err());

        let child = |id: &str, slug: &str, deps: &[&str], verify: bool| PlannedChildTask {
            id: id.into(),
            slug: slug.into(),
            title: format!("Task {id}"),
            priority: "HIGH".into(),
            effort: "M".into(),
            description: String::new(),
            depends_on: deps.iter().map(|s| s.to_string()).collect(),
            is_verify_task: verify,
            entry_criteria: Vec::new(),
            exit_criteria: Vec::new(),
        };

        // Valid diamond DAG ending in integration verify task.
        let valid = DecompositionPlan {
            effort: "L".into(),
            rationale: "Multi-module change".into(),
            tasks: vec![
                child("c1", "schema-model", &[], false),
                child("c2", "engine-flow", &["c1"], false),
                child("c3", "ui-controls", &["c1"], false),
                child("c4", "verify-e2e", &["c2", "c3"], true),
            ],
        };
        let order = validate_decomposition_plan(&valid).expect("valid diamond DAG");
        assert_eq!(order.first().map(String::as_str), Some("c1"));
        assert_eq!(order.last().map(String::as_str), Some("c4"));

        // Reject cycle.
        let cyclic = DecompositionPlan {
            effort: "L".into(),
            rationale: String::new(),
            tasks: vec![
                child("c1", "one", &["c2"], false),
                child("c2", "two", &["c1"], true),
            ],
        };
        assert!(validate_decomposition_plan(&cyclic)
            .unwrap_err()
            .contains("cycle"));

        // Reject missing verify task.
        let no_verify = DecompositionPlan {
            effort: "L".into(),
            rationale: String::new(),
            tasks: vec![
                child("c1", "one", &[], false),
                child("c2", "two", &["c1"], false),
            ],
        };
        assert!(validate_decomposition_plan(&no_verify)
            .unwrap_err()
            .contains("verify task"));

        // Reject uncovered implementation task.
        let uncovered = DecompositionPlan {
            effort: "L".into(),
            rationale: String::new(),
            tasks: vec![
                child("c1", "one", &[], false),
                child("c2", "orphan", &[], false),
                child("c3", "verify", &["c1"], true),
            ],
        };
        assert!(validate_decomposition_plan(&uncovered)
            .unwrap_err()
            .contains("not covered"));

        // Reject oversized plan.
        let mut too_many = Vec::new();
        for i in 0..=MAX_DECOMPOSITION_CHILDREN {
            too_many.push(child(
                &format!("c{i}"),
                &format!("slug-{i}"),
                &[],
                i == MAX_DECOMPOSITION_CHILDREN,
            ));
        }
        let oversized = DecompositionPlan {
            effort: "XL".into(),
            rationale: String::new(),
            tasks: too_many,
        };
        assert!(validate_decomposition_plan(&oversized)
            .unwrap_err()
            .contains("exceeds maximum"));

        // Reject path-traversal / unsafe slugs.
        let traversal = DecompositionPlan {
            effort: "L".into(),
            rationale: String::new(),
            tasks: vec![
                child("c1", "../../escape", &[], false),
                child("c2", "verify-all", &["c1"], true),
            ],
        };
        assert!(validate_decomposition_plan(&traversal)
            .unwrap_err()
            .contains("invalid slug"));
    }
}
