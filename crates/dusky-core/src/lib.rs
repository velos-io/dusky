pub mod admission_rate_limit;
pub mod bounded_cmd;
pub mod claim;
pub mod config;
pub mod control_plane;
pub mod db;
pub mod diagnostics;
pub mod doctor;
pub mod dusky_home;
pub mod error;
pub mod file_lock;
pub mod finops;
pub mod flow;
pub mod mcp;
pub mod model;
pub mod prompts;
pub mod provider;
pub mod queue;
pub mod reaper;
pub mod server;
pub mod skills;
pub mod slot;
pub mod status_log;
pub mod task_writer;
pub mod telegram;
pub mod traits;
pub mod transcript;
pub mod triage;
pub mod unix_pid;
pub mod worktree;
pub mod worktree_cleanup;
pub mod worktree_merge;
pub mod wwsd;

pub use admission_rate_limit::{AdmissionRateLimiter, ADMISSION_RATE_LIMITED_CODE};
pub use claim::{acquire as acquire_claim, ClaimOutcome, EntryPoint, TaskClaim};
pub use config::AgentConfig;
pub use control_plane::{
    AddCommentary, BoardReconcileInput, BoardReconcileOutput, ClarificationAnswer, CommandEnvelope,
    CommitReceipt, ControlPlaneError, ControlPlaneResult, EnqueueTask, ExecutionIndexPatch,
    GateOverride, LocalControlPlane, PromoteWwsd, RegisterProject, RerunOutcome, RerunStage,
    StageDecision, StartOutcome, StartTask, SubmitTask, TaskControlPlane, TaskDetail, TaskFilter,
    TaskIndexMutation,
};
pub use db::{
    default_queue_database_path, derive_slug_from_title, prepare_default_queue_database,
    prepare_wall_database, validate_git_repo_dir, AppSettings, AutoArchiveReport, BinPurgeReport,
    FinOpsOverview, FinOpsPhaseEntry, FinOpsTaskDetail, FinOpsTaskSummary, GateOverrideRecord,
    InterruptedTaskSnapshot, InvalidLifecycleTimestamp, NewCommentaryParams, NewGateOverrideParams,
    NewPhaseLogParams, NewRunParams, PhaseCommentaryRecord, PhaseLogRecord, PhaseTimingSummary,
    ProviderQuotaPolicy, QueueDatabaseError, QueueDatabaseResolution, QuotaPauseConfig,
    QuotaPauseLatch, RepositoryRecord, SqliteStore, StoreMutationError, TaskAgentHistoryEntry,
    TaskDecompositionMeta, TaskExecutionAnalytics, TaskLifecycleMetrics, TaskRunRecord,
    REPO_PASTEL_PALETTE_LEN,
};
pub use doctor::{
    check_binary_executable, check_local_llm, check_mcp_config, check_task_queue,
    check_telegram_bot, check_workspace, CheckStatus, DoctorItem, DoctorReport,
};
pub use dusky_home::{
    default_active_dir_for_repo, in_repo_queue_log_dir, log_dir_for_named_worktree,
    migrate_local_agent_work_if_needed, project_home_dir_for_repo,
    resolve_default_active_dir_for_repo, resolve_dusky_home_dir, resolve_wall_database_path,
    sanitize_path_component, DEFAULT_WORKTREE, DUSKY_HOME_ENV, WALL_DB_PATH_ENV,
};
pub use error::{OrchestratorError, Result};
pub use finops::{
    canonical_project_identity, resolve_finops_db_path, FinOpsProjectSummary, GlobalFinOpsOverview,
    GlobalFinOpsStore, NewGlobalFinOpsEvent, FINOPS_DB_PATH_ENV,
};
pub use flow::{
    DecompositionDecision, FlowEngine, NoopStageRunner, ResearchDecision, StageRunner, TaskKind,
    TriageVerdict,
};
pub use mcp::{McpConfigResolver, StageMcpConfig, StageMcpMode};
pub use model::{
    validate_decomposition_plan, DecompositionPlan, ObservationMode, PlannedChildTask, StageKind,
    TaskCode, TaskEntry, TaskScope, TaskStage, TaskStatus, MAX_DECOMPOSITION_CHILDREN,
};
pub use prompts::PromptBuilder;
pub use provider::{
    detect_accessible_providers, estimate_cost_usd, extract_provider_session_output,
    is_provider_accessible, parse_provider_cli_args, validate_provider_args_map,
    validate_session_id, PickStrategy, ProviderDescriptor, ProviderInvocation, ProviderKind,
    ProviderSessionOutput, SessionGroup, SessionLaunchRequest, SessionMode, TokenUsage,
};
pub use queue::TaskQueue;
pub use server::{
    ChatAuditEntry, CreateCommentaryRequest, CreateTaskRequest, GateOverrideRequest,
    GateOverrideResponse, HealthResponse, HttpRequest, HttpResponse, HttpServer, HttpStatus,
    PauseTaskRequest, PauseTaskResponse, PromoteWwsdRequest, PromoteWwsdResponse,
    QuotaPauseRequest, QuotaResumeResponse, QuotaStatusResponse, RerunStageRequest,
    RerunStageResponse, ResumeTaskResponse, ServerConfig, SseEvent, StartTaskResponse,
    TaskInputAnswerRequest, TaskInputAnswerResponse, TaskInputStatusResponse, WebExecutionContext,
    WwsdDocumentResponse,
};
pub use skills::{EmbeddedSkill, SkillProvisioner, EMBEDDED_SKILLS, MANIFEST_JSON};
pub use slot::{ExecutionSlotInfo, SlotError, SlotManager};
pub use status_log::{StageRecord, StageStatus, StatusLog};
pub use task_writer::{MaterializedDecomposition, TaskWriter};
pub use telegram::{
    classify_user_intent, derive_slug, extract_task_code, format_telegram_notification,
    heuristic_intake_parse, is_authorized_chat, parse_intake_proposal, parse_telegram_chat_id,
    telegram_icon, IntakeEngine, IntakeProposal, MockTelegramTransport, OffsetStore, TelegramChat,
    TelegramConfig, TelegramGetMeResponse, TelegramIncomingMessage, TelegramMessagePayload,
    TelegramTransport, TelegramUpdate, TelegramUpdatesResponse, TelegramUser, UserIntent,
};
pub use traits::{
    compute_git_workspace_tree_fingerprint, BufferSink, Clock, FixedClock, GitProvider,
    MockGitProvider, OutputSink, SystemClock, TimestampParseError,
};
pub use transcript::PhaseTranscript;
pub use triage::parse_triage_verdict_or_feature;
pub use worktree::{WorktreeListEntry, WorktreeMode, WorktreeTaskDocument};
