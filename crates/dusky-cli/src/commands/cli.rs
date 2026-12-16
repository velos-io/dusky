use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const AFTER_HELP: &str = "\
Subcommands:
  doc        Open offline user and operations guide in default browser
  doctor     Check environment, provider binaries, Telegram connectivity, and task queue integrity
  flow       Execute or query SDLC flow
  list       List pending tasks
  listen     Start Telegram requirement receiver daemon
  new        Create and scaffold a new task in active index
  next-code  Print next available task code (e.g. T63)
  notify     Send formatted Telegram notification
  serve      Start Dusky web server and Agentic Dev UI
  watch      Run continuous watch loop

Providers (--provider):
  gemini   Gemini CLI (agy --model <model> --dangerously-skip-permissions -p); aliases: antigravity, agy [default]
  local    Qwen Code CLI (qwen -p --yolo); alias: qwen
  claude   claude -p
  cursor   cursor-agent (sandbox disabled)
  openai   OpenAI Codex CLI (codex exec -s workspace-write); alias: codex

Provider Settings & Profiles:
  --claude-settings <PATH>   Pass settings JSON file to Claude (--settings <path>)
  --agy-settings <PATH>      Pass settings JSON file to agy (--settings <path>)
  --codex-profile <NAME>     Pass profile name to Codex (codex exec --profile <name>)
  --session-mode <MODE>      Control flow stage session reuse: build [default] | plan-build | isolated | single
  --observation-mode <MODE>  Post-review observation stage: off [default] | write-only | create-tasks
  --mcp-all-phases           Load configured MCP servers on every flow stage (default: smart per-stage MCP)
  --auto-decompose           Enable effort-based decomposition of big-ticket tasks [default: on]
  --no-auto-decompose        Disable automatic effort-based task decomposition
  --scope <SCOPE>            Task decomposition scope: auto [default] | single | epic

Smart Per-Stage MCP (default; override with --mcp-all-phases / AGENT_MCP_ALL_PHASES=true):
  requirement, review, git-commit  No MCP servers (instant boot)
  design, implement                Non-Playwright MCP servers only
  research, verify                 Non-Playwright MCP servers + Playwright on demand for UI tasks

Verified Tree Fast-Path:
  On verify PASS, dusky records a workspace tree fingerprint in status.log. If the tree is unchanged
  at review/git-commit, git-commit skips redundant build/lint/test re-runs; any change forces fresh checks.

Flow Session Modes (--session-mode / AGENT_SESSION_MODE):
  build       Reuse one provider-issued session across requirement -> research -> design -> implement;
              keep verify, review, and git-commit fresh for adversarial independence [default]
  plan-build  Two-session split: Session 1 (requirement/research/design), Session 2 (implement);
              verify, review, and git-commit remain fresh and isolated
  isolated    Start a fresh stateless session for every stage (maximum isolation, higher re-read overhead)
  single      Reuse one provider-issued session across every stage of the flow run

Examples:
  dusky doc
  dusky --provider claude --session-mode build --flow T290
  dusky --provider claude --session-mode plan-build --flow T290
  dusky --provider claude --claude-settings ./settings/claude.json -p \"Inspect the project\"
  dusky --provider agy --agy-settings ./settings/agy.json -p \"Inspect the project\"
  dusky --provider codex --codex-profile work -p \"Inspect the project\"

Optional model overrides in .agent.env:
  AGENT_MODEL_GEMINI, AGENT_MODEL_LOCAL, AGENT_MODEL_CLAUDE, AGENT_MODEL_CURSOR, AGENT_MODEL_OPENAI
Settings & Profiles in .agent.env:
  CLAUDE_SETTINGS, AGY_SETTINGS, CODEX_PROFILE, AGENT_SESSION_MODE
Other properties:
  AGENT_PROVIDER_TIMEOUT_SEC, QWEN_BIN, GEMINI_BIN, CODEX_BIN, CODEX_SANDBOX, AGENT_MODEL_* — see config/agent.env.example

MCP:
  When .mcp.json exists at project root, providers load it:
  - claude: --mcp-config <path>
  - local/qwen: merges mcpServers into .qwen/settings.json
  - gemini/antigravity: merges mcpServers into .gemini/settings.json
  - cursor: runs from project root cwd + --approve-mcps + --trust
  - openai/codex: uses ~/.codex/config.toml (codex mcp) rather than --mcp-config";

pub const VERSION_WITH_BUILD_DATE: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (build date: ",
    env!("DUSKY_BUILD_DATE"),
    ")"
);

#[derive(Parser, Debug)]
#[command(
    name = "dusky",
    author,
    version = VERSION_WITH_BUILD_DATE,
    about = "Autonomous agent orchestrator in Rust",
    after_help = AFTER_HELP
)]
pub(crate) struct Cli {
    /// Explicit repository root path
    #[arg(long, global = true)]
    pub repo_root: Option<PathBuf>,

    /// Task folder (alias for --dir)
    #[arg(long, global = true)]
    pub active_dir: Option<PathBuf>,

    /// Task folder (default: agent-work/log)
    #[arg(long, global = true, value_name = "PATH")]
    pub dir: Option<PathBuf>,

    /// Run full SDLC feature pipeline: requirement -> design -> implement -> verify -> review
    #[arg(
        long,
        value_name = "CODE",
        num_args = 0..=1,
        default_missing_value = "all"
    )]
    pub flow: Option<String>,

    /// Explicit database path for telemetry and run recording
    #[arg(long, global = true, value_name = "PATH")]
    pub db: Option<PathBuf>,

    /// Explicit execution run ID passed from orchestrator
    #[arg(long, value_name = "ID")]
    pub run_id: Option<String>,

    /// Process specific task by code (e.g. T1, T6)
    #[arg(short = 't', long = "task", value_name = "CODE")]
    pub task: Option<String>,

    /// Process specific markdown task file
    #[arg(long, value_name = "PATH")]
    pub file: Option<PathBuf>,

    /// Primary agent backend: gemini, local (qwen), claude, cursor, openai (codex)
    #[arg(long, value_name = "NAME")]
    pub provider: Option<String>,

    /// Failover backend on primary failure (e.g. local, claude, cursor, openai)
    #[arg(long, value_name = "NAME")]
    pub fallback: Option<String>,

    /// Path to settings JSON file passed as --settings to active agentic CLI
    #[arg(long, value_name = "PATH")]
    pub settings: Option<PathBuf>,

    /// Path to Claude settings JSON file
    #[arg(long, value_name = "PATH")]
    pub claude_settings: Option<PathBuf>,

    /// Path to agy settings JSON file
    #[arg(long, value_name = "PATH")]
    pub agy_settings: Option<PathBuf>,

    /// Configuration profile name for Codex
    #[arg(long, value_name = "NAME")]
    pub codex_profile: Option<String>,

    /// Additional CLI arguments passed to the active agentic provider (quoted tokens supported)
    #[arg(long, value_name = "ARGS", allow_hyphen_values = true)]
    pub provider_args: Option<String>,

    /// Flow session reuse mode: build (default), plan-build, isolated, single
    #[arg(long, value_name = "MODE")]
    pub session_mode: Option<String>,

    /// Post-review observation stage mode: off (default), write-only, create-tasks
    #[arg(long, value_name = "MODE")]
    pub observation_mode: Option<String>,

    /// Load configured MCP servers on every flow stage instead of the smart per-stage policy
    #[arg(long)]
    pub mcp_all_phases: bool,

    /// Enable effort-based auto-decomposition of big-ticket tasks (default: on)
    #[arg(long, conflicts_with = "no_auto_decompose")]
    pub auto_decompose: bool,

    /// Disable automatic effort-based decomposition of big-ticket tasks
    #[arg(long, conflicts_with = "auto_decompose")]
    pub no_auto_decompose: bool,

    /// Task decomposition scope: auto (default), single, epic
    #[arg(long, value_name = "SCOPE")]
    pub scope: Option<String>,

    /// Provider execution deadline in seconds (0 to disable)
    #[arg(
        long,
        visible_alias = "timeout",
        value_name = "SECS",
        allow_hyphen_values = true
    )]
    pub provider_timeout: Option<String>,

    /// Model selection strategy: best, flash (cheapest), safe (default: best)
    #[arg(long, value_name = "NAME")]
    pub strategy: Option<String>,

    /// Run adversarial review, rebuttal, and arbiter passes on task
    #[arg(long, visible_alias = "pipeline")]
    pub review: bool,

    /// Start Telegram requirement receiver daemon
    #[arg(long)]
    pub listen: bool,

    /// Repeat cycles: drain inbox, optional default-task, then sleep
    #[arg(long)]
    pub watch: bool,

    /// Pause in seconds between watch cycles (default: 300)
    #[arg(
        long,
        global = true,
        visible_alias = "watch-pause",
        value_name = "SECS",
        allow_hyphen_values = true
    )]
    pub watch_interval: Option<String>,

    /// After inbox drain, run requirements/default-task.md (no state)
    #[arg(long)]
    pub default_task: bool,

    /// Skip processing the task folder (useful if only running default-task)
    #[arg(long)]
    pub skip_inbox: bool,

    /// Adhoc request (skips inbox); @file, path, inline, or - for stdin
    #[arg(
        short = 'p',
        long = "prompt",
        value_name = "TEXT",
        allow_hyphen_values = true
    )]
    pub prompt: Option<String>,

    /// Run diagnostic environment, provider, Telegram, and task queue checks
    #[arg(long)]
    pub doctor: bool,

    /// Output diagnostics as JSON
    #[arg(long)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Ad-hoc prompt when no subcommand or flag is specified
    #[arg(trailing_var_arg = true)]
    pub prompt_args: Vec<String>,
}

#[derive(Subcommand, Debug)]
pub(crate) enum Commands {
    /// Open the offline user and operations guide in the default browser
    Doc,

    /// Run diagnostic environment, provider, Telegram, and task queue checks
    Doctor {
        /// Output diagnostics as JSON
        #[arg(long)]
        json: bool,
    },

    /// Execute or query SDLC flow
    Flow {
        /// Task code, e.g. T14
        code: Option<String>,

        /// Run all pending tasks sequentially
        #[arg(long)]
        all: bool,

        /// Watch loop daemon
        #[arg(long)]
        watch: bool,

        /// Watch loop sleep interval in seconds
        #[arg(
            long,
            visible_alias = "watch-pause",
            value_name = "SECS",
            allow_hyphen_values = true
        )]
        watch_interval: Option<String>,
    },

    /// List pending tasks
    List,

    /// Create and scaffold a new task in active index
    New {
        /// Task slug (e.g. support-daemon-watch-mode)
        slug: String,

        /// Task title
        #[arg(short, long)]
        title: Option<String>,

        /// Task description
        #[arg(short, long)]
        description: Option<String>,

        /// Priority (default: HIGH)
        #[arg(short, long, default_value = "HIGH")]
        priority: String,

        /// Initial task status (pending, created, task_created)
        #[arg(long)]
        status: Option<String>,

        /// Scaffold task in holding review state (TASK_CREATED)
        #[arg(long)]
        created: bool,
    },

    /// Print next available task code (e.g. T63)
    #[command(name = "next-code", visible_alias = "next")]
    NextCode,

    /// Start Telegram requirement receiver daemon
    Listen {
        /// Long poll timeout in seconds (default: 60)
        #[arg(long, default_value = "60")]
        timeout: u64,

        /// Run a single polling cycle and exit
        #[arg(long)]
        once: bool,
    },

    /// Send formatted Telegram notification
    Notify {
        /// Notification status label (started, done, error, warn, info, or message body if single argument)
        label_or_body: String,

        /// Message body when label is specified
        #[arg(trailing_var_arg = true)]
        body: Vec<String>,

        /// Telegram bot token override
        #[arg(long)]
        token: Option<String>,

        /// Telegram chat ID override
        #[arg(long)]
        chat_id: Option<String>,

        /// Project domain label override
        #[arg(long)]
        domain: Option<String>,
    },

    /// Start Dusky web server and Agentic Dev UI (runs in background daemon mode by default)
    Serve {
        /// Run in background daemon mode (default)
        #[arg(short = 'd', long)]
        daemon: bool,

        /// Run in foreground interactive mode
        #[arg(short = 'i', long)]
        interactive: bool,

        /// Port to listen on (default: 9025 or PORT env)
        #[arg(short, long)]
        port: Option<u16>,

        /// Bind host (default: 127.0.0.1 or BIND_HOST env)
        #[arg(short, long)]
        bind: Option<String>,

        /// Serve one request and exit (useful for testing and probes)
        #[arg(long)]
        oneshot: bool,
    },

    /// Stop running Dusky web server / daemon process
    Stop,

    /// Display Dusky version and build date
    Version,

    /// Watch loop daemon
    Watch,
}

pub(crate) fn validate_cli_flags(cli: &Cli) -> std::result::Result<(), String> {
    let (is_flow_cmd_watch, flow_cmd_watch_interval) = match cli.command {
        Some(Commands::Flow {
            watch,
            ref watch_interval,
            ..
        }) => (watch, watch_interval.as_deref()),
        _ => (false, None),
    };
    let is_watch = cli.watch || is_flow_cmd_watch || matches!(cli.command, Some(Commands::Watch));

    if let Some(ref s) = cli.provider_timeout {
        match s.parse::<u64>() {
            Ok(secs) => {
                if secs > 0
                    && Instant::now()
                        .checked_add(Duration::from_secs(secs))
                        .is_none()
                {
                    return Err(format!(
                        "invalid provider timeout '{}': duration exceeds monotonic clock limit",
                        s
                    ));
                }
            }
            Err(_) => {
                return Err(format!(
                    "invalid provider timeout '{}': must be a positive integer in seconds (or 0 to disable)",
                    s
                ));
            }
        }
    }

    if cli.watch {
        if let Some(ref target) = cli.flow {
            if target != "all" {
                return Err("cannot use --watch with --flow for a specific task".to_string());
            }
        }
    }

    if let Some(Commands::Flow {
        ref code,
        all,
        watch,
        ..
    }) = cli.command
    {
        if (watch || cli.watch) && !all {
            if let Some(ref c) = code {
                if c != "all" {
                    return Err("cannot use --watch with flow for a specific task".to_string());
                }
            }
        }
    }

    let watch_interval_candidate = cli.watch_interval.as_deref().or(flow_cmd_watch_interval);
    if let Some(s) = watch_interval_candidate {
        if !is_watch {
            return Err(
                "cannot use --watch-interval without --watch or watch subcommand".to_string(),
            );
        }
        match s.parse::<u64>() {
            Ok(0) => {
                return Err("invalid watch interval '0': duration must be at least 1 second to prevent busy looping".to_string());
            }
            Ok(secs) => {
                if Instant::now()
                    .checked_add(Duration::from_secs(secs))
                    .is_none()
                {
                    return Err(format!(
                        "invalid watch interval '{}': duration exceeds monotonic clock limit",
                        s
                    ));
                }
            }
            Err(_) => {
                return Err(format!(
                    "invalid watch interval '{}': must be a positive integer in seconds (minimum 1)",
                    s
                ));
            }
        }
    }

    if !cli.prompt_args.is_empty() {
        if cli.command.is_some() {
            return Err("cannot use positional prompt arguments with subcommands".to_string());
        }
        if cli.prompt.is_some() {
            return Err("cannot use positional prompt arguments with -p/--prompt".to_string());
        }
        if cli.file.is_some() || cli.task.is_some() {
            return Err("cannot use positional prompt arguments with --file or --task".to_string());
        }
        if is_watch {
            return Err("cannot use positional prompt arguments with --watch".to_string());
        }
        if cli.default_task {
            return Err("cannot use positional prompt arguments with --default-task".to_string());
        }
        if cli.flow.is_some() {
            return Err("cannot use positional prompt arguments with --flow".to_string());
        }
    }

    if cli.prompt.is_some() {
        if cli.file.is_some() {
            return Err("cannot use --file with -p/--prompt".to_string());
        }
        if is_watch {
            return Err("cannot use --watch with -p/--prompt".to_string());
        }
        if cli.default_task {
            return Err("cannot use --default-task with -p/--prompt".to_string());
        }
    }

    if matches!(cli.command, Some(Commands::Watch)) {
        if cli.file.is_some() || cli.task.is_some() {
            return Err("cannot use --file or --task with watch subcommand".to_string());
        }
        if cli.flow.is_some() {
            return Err("cannot use --flow with watch subcommand".to_string());
        }
    }

    if matches!(cli.command, Some(Commands::Doc)) {
        if cli.file.is_some()
            || cli.task.is_some()
            || cli.prompt.is_some()
            || !cli.prompt_args.is_empty()
        {
            return Err(
                "cannot use --file, --task, or prompt arguments with doc subcommand".to_string(),
            );
        }
        if cli.flow.is_some() || cli.watch || cli.default_task {
            return Err(
                "cannot use --flow, --watch, or --default-task with doc subcommand".to_string(),
            );
        }
    }

    if matches!(cli.command, Some(Commands::NextCode)) {
        if cli.file.is_some()
            || cli.task.is_some()
            || cli.prompt.is_some()
            || !cli.prompt_args.is_empty()
        {
            return Err(
                "cannot use --file, --task, or prompt arguments with next-code subcommand"
                    .to_string(),
            );
        }
        if cli.flow.is_some() || cli.watch || cli.default_task {
            return Err(
                "cannot use --flow, --watch, or --default-task with next-code subcommand"
                    .to_string(),
            );
        }
    }

    if matches!(cli.command, Some(Commands::New { .. })) {
        if cli.file.is_some()
            || cli.task.is_some()
            || cli.prompt.is_some()
            || !cli.prompt_args.is_empty()
        {
            return Err(
                "cannot use --file, --task, or prompt arguments with new subcommand".to_string(),
            );
        }
        if cli.flow.is_some() || cli.watch || cli.default_task {
            return Err(
                "cannot use --flow, --watch, or --default-task with new subcommand".to_string(),
            );
        }
    }

    if let Some(Commands::Serve {
        daemon,
        interactive,
        ..
    }) = cli.command
    {
        if daemon && interactive {
            return Err(
                "cannot use both --daemon (-d) and --interactive (-i) with serve subcommand"
                    .to_string(),
            );
        }
        if cli.file.is_some()
            || cli.task.is_some()
            || cli.prompt.is_some()
            || !cli.prompt_args.is_empty()
        {
            return Err(
                "cannot use --file, --task, or prompt arguments with serve subcommand".to_string(),
            );
        }
        if cli.flow.is_some() || cli.watch || cli.default_task {
            return Err(
                "cannot use --flow, --watch, or --default-task with serve subcommand".to_string(),
            );
        }
    }

    if matches!(cli.command, Some(Commands::Stop)) {
        if cli.file.is_some()
            || cli.task.is_some()
            || cli.prompt.is_some()
            || !cli.prompt_args.is_empty()
        {
            return Err(
                "cannot use --file, --task, or prompt arguments with stop subcommand".to_string(),
            );
        }
        if cli.flow.is_some() || cli.watch || cli.default_task {
            return Err(
                "cannot use --flow, --watch, or --default-task with stop subcommand".to_string(),
            );
        }
    }

    if matches!(cli.command, Some(Commands::Version)) {
        if cli.file.is_some()
            || cli.task.is_some()
            || cli.prompt.is_some()
            || !cli.prompt_args.is_empty()
        {
            return Err(
                "cannot use --file, --task, or prompt arguments with version subcommand"
                    .to_string(),
            );
        }
        if cli.flow.is_some() || cli.watch || cli.default_task {
            return Err(
                "cannot use --flow, --watch, or --default-task with version subcommand".to_string(),
            );
        }
    }

    Ok(())
}

include!("cli_tests.inc.rs");
