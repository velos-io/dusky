use crate::error::{OrchestratorError, Result};
use crate::model::{TaskCode, TaskStatus};
use crate::queue::{NewTaskParams, TaskQueue};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Status label mapping to appropriate Unicode emoji icon.
pub fn telegram_icon(label: &str) -> &'static str {
    match label.trim().to_lowercase().as_str() {
        "started" | "start" => "🚀",
        "done" | "complete" | "completed" => "✅",
        "error" | "fail" | "failed" => "❌",
        "warn" | "warning" => "⚠️",
        "info" => "ℹ️",
        _ => "📢",
    }
}

/// Formats a Telegram notification message with optional icon, domain header, and length truncation.
pub fn format_telegram_notification(
    label: Option<&str>,
    body: &str,
    domain: Option<&str>,
    max_len: usize,
) -> String {
    let mut message = if let Some(lbl) = label.filter(|l| !l.trim().is_empty()) {
        let icon = telegram_icon(lbl);
        let domain_part = domain
            .map(|d| d.trim())
            .filter(|d| !d.is_empty())
            .map(|d| format!("[{}] ", d))
            .unwrap_or_default();
        let upper_label = lbl.trim().to_uppercase();
        format!("{} <b>{}{}</b>\n{}", icon, domain_part, upper_label, body)
    } else {
        body.to_string()
    };

    if max_len > 20 && message.chars().count() > max_len {
        let truncated: String = message.chars().take(max_len.saturating_sub(15)).collect();
        message = format!("{}... [truncated]", truncated);
    }

    message
}

/// Configuration settings for Telegram bot operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramConfig {
    pub bot_token: String,
    pub chat_id: String,
    pub domain: Option<String>,
    pub max_message_len: usize,
}

impl TelegramConfig {
    pub fn new(
        bot_token: impl Into<String>,
        chat_id: impl Into<String>,
        domain: Option<String>,
        max_message_len: usize,
    ) -> Self {
        Self {
            bot_token: bot_token.into(),
            chat_id: chat_id.into(),
            domain,
            max_message_len,
        }
    }

    /// Attempts to read Telegram configuration from standard environment variables.
    pub fn from_env() -> Option<Self> {
        let token = std::env::var("BOT_TOKEN")
            .or_else(|_| std::env::var("AGENT_TELEGRAM_BOT_TOKEN"))
            .ok()?;
        let chat_id = std::env::var("CHAT_ID")
            .or_else(|_| std::env::var("AGENT_TELEGRAM_CHAT_ID"))
            .ok()?;
        let domain = std::env::var("DOMAIN")
            .or_else(|_| std::env::var("AGENT_DOMAIN"))
            .ok()
            .filter(|d| !d.trim().is_empty());
        let max_len = std::env::var("AGENT_NOTIFY_RESPONSE_MAX")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(3000);

        Some(Self::new(token, chat_id, domain, max_len))
    }
}

/// Strongly typed user intents parsed from natural language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserIntent {
    Create {
        prompt: String,
    },
    Edit {
        task_code: Option<String>,
        text: String,
    },
    List,
    Chatter,
}

/// Extracts a task code (`T<N>`) from text if present.
pub fn extract_task_code(text: &str) -> Option<String> {
    for word in text.split_whitespace() {
        let clean = word.trim_matches(|c: char| !c.is_alphanumeric());
        if clean.starts_with('T') || clean.starts_with('t') {
            let num_part = &clean[1..];
            if !num_part.is_empty() && num_part.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!("T{}", num_part));
            }
        }
    }
    None
}

/// Deterministically classifies incoming user messages into intents.
pub fn classify_user_intent(input: &str) -> UserIntent {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return UserIntent::Chatter;
    }

    let lower = trimmed.to_lowercase();

    // 1. Chatter detection
    let chatter_tokens = [
        "hi",
        "hello",
        "hey",
        "thanks",
        "thank you",
        "thx",
        "cheers",
        "good morning",
        "good evening",
        "ok",
        "cool",
        "bye",
        "test",
    ];
    if chatter_tokens.iter().any(|&c| lower == c) {
        return UserIntent::Chatter;
    }

    // 2. List / status detection
    let list_patterns = [
        "list",
        "tasks",
        "status",
        "show tasks",
        "ls",
        "/list",
        "list tasks",
        "active tasks",
        "what's active",
        "queue",
    ];
    if list_patterns
        .iter()
        .any(|&p| lower == p || lower == format!("/{}", p))
    {
        return UserIntent::List;
    }

    // 3. Edit / clarification / start detection
    let task_code = extract_task_code(trimmed);
    let approval_words = [
        "start",
        "ready",
        "proceed",
        "approve",
        "approved",
        "looks good",
        "done",
        "continue",
        "go ahead",
    ];
    let is_approval = approval_words
        .iter()
        .any(|&w| lower == w || lower.starts_with(&format!("{} ", w)));

    if task_code.is_some() || is_approval {
        return UserIntent::Edit {
            task_code,
            text: trimmed.to_string(),
        };
    }

    // 4. Default: Create new requirement
    UserIntent::Create {
        prompt: trimmed.to_string(),
    }
}

/// Derives a clean kebab-case slug (2 to 5 words) from natural language text.
pub fn derive_slug(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();

    let stop_words = [
        "a", "an", "the", "in", "on", "at", "to", "for", "of", "and", "or", "is", "we", "need",
        "please", "can", "you", "i", "want", "with", "from", "by", "as", "via",
    ];
    let filtered: Vec<&str> = words
        .into_iter()
        .filter(|w| !stop_words.contains(&w.to_lowercase().as_str()))
        .take(5)
        .collect();

    if filtered.is_empty() {
        return "new-task".to_string();
    }

    let mut slug = filtered.join("-").to_lowercase();
    if slug.len() > 50 {
        slug.truncate(50);
        slug = slug.trim_end_matches('-').to_string();
    }
    slug
}

/// Payload sent to Telegram Bot API `/sendMessage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramMessagePayload {
    pub chat_id: String,
    pub text: String,
    pub parse_mode: String,
}

/// Single update event from Telegram `/getUpdates`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramUpdate {
    pub update_id: u64,
    pub message: Option<TelegramIncomingMessage>,
}

/// Incoming Telegram message details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramIncomingMessage {
    pub message_id: u64,
    pub text: Option<String>,
}

/// Telegram API response wrapper for `/getUpdates`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramUpdatesResponse {
    pub ok: bool,
    pub result: Vec<TelegramUpdate>,
}

/// Telegram user / bot profile returned by `/getMe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramUser {
    pub id: u64,
    #[serde(default)]
    pub is_bot: bool,
    pub first_name: String,
    #[serde(default)]
    pub username: Option<String>,
}

/// Telegram API response wrapper for `/getMe`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramGetMeResponse {
    pub ok: bool,
    pub result: TelegramUser,
}

/// Abstract transport trait for sending messages and querying updates.
pub trait TelegramTransport: Send + Sync {
    fn send_message(&self, token: &str, payload: &TelegramMessagePayload) -> Result<()>;
    fn get_updates(
        &self,
        token: &str,
        offset: Option<u64>,
        timeout_secs: u64,
    ) -> Result<Vec<TelegramUpdate>>;
    fn get_me(&self, token: &str) -> Result<TelegramUser>;
}

/// In-memory mock transport for testing Telegram operations without network access.
#[derive(Debug, Default)]
pub struct MockTelegramTransport {
    pub sent: std::sync::Mutex<Vec<(String, TelegramMessagePayload)>>,
    pub updates: std::sync::Mutex<Vec<TelegramUpdate>>,
    pub bot_user: std::sync::Mutex<Option<TelegramUser>>,
}

impl MockTelegramTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_updates(updates: Vec<TelegramUpdate>) -> Self {
        Self {
            sent: std::sync::Mutex::new(Vec::new()),
            updates: std::sync::Mutex::new(updates),
            bot_user: std::sync::Mutex::new(None),
        }
    }

    pub fn with_bot_user(self, user: TelegramUser) -> Self {
        *self.bot_user.lock().unwrap() = Some(user);
        self
    }

    pub fn sent_messages(&self) -> Vec<TelegramMessagePayload> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .map(|(_, p)| p.clone())
            .collect()
    }
}

impl TelegramTransport for MockTelegramTransport {
    fn send_message(&self, token: &str, payload: &TelegramMessagePayload) -> Result<()> {
        let mut sent = self.sent.lock().unwrap();
        sent.push((token.to_string(), payload.clone()));
        Ok(())
    }

    fn get_updates(
        &self,
        _token: &str,
        offset: Option<u64>,
        _timeout_secs: u64,
    ) -> Result<Vec<TelegramUpdate>> {
        let updates = self.updates.lock().unwrap();
        let off = offset.unwrap_or(0);
        let matching: Vec<TelegramUpdate> = updates
            .iter()
            .filter(|u| u.update_id >= off)
            .cloned()
            .collect();
        Ok(matching)
    }

    fn get_me(&self, _token: &str) -> Result<TelegramUser> {
        let guard = self.bot_user.lock().unwrap();
        if let Some(user) = guard.as_ref() {
            Ok(user.clone())
        } else {
            Ok(TelegramUser {
                id: 12345678,
                is_bot: true,
                first_name: "DuskyMockBot".to_string(),
                username: Some("dusky_mock_bot".to_string()),
            })
        }
    }
}

/// Persistent store for Telegram message offset tracking (`.telegram-offset.txt`).
pub struct OffsetStore;

impl OffsetStore {
    pub fn load(path: &Path) -> Option<u64> {
        let content = fs::read_to_string(path).ok()?;
        content.trim().parse::<u64>().ok()
    }

    pub fn save(path: &Path, offset: u64) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| OrchestratorError::Io {
                    context: format!("creating parent dir for offset file {}", path.display()),
                    source: e,
                })?;
            }
        }
        fs::write(path, format!("{}\n", offset)).map_err(|e| OrchestratorError::Io {
            context: format!("saving telegram offset to {}", path.display()),
            source: e,
        })
    }
}

/// Intake proposal containing extracted task parameters and clarifying questionnaire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntakeProposal {
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub questions: Vec<String>,
}

/// Extracts an intake proposal from raw user message using deterministic heuristics.
pub fn heuristic_intake_parse(user_msg: &str) -> IntakeProposal {
    let slug = derive_slug(user_msg);
    let first_line = user_msg.lines().next().unwrap_or(&slug).trim();
    let title = if first_line.len() > 60 {
        format!("{}...", &first_line[..57])
    } else if first_line.is_empty() {
        slug.replace('-', " ")
    } else {
        first_line.to_string()
    };

    let summary = user_msg.trim().to_string();
    let questions = vec![
        "What constraints or acceptance criteria should be verified?".to_string(),
        "Are any specific CLI flags or configuration parameters required?".to_string(),
    ];

    IntakeProposal {
        slug,
        title,
        summary,
        questions,
    }
}

/// Parses an intake proposal using an LLM caller closure, falling back to heuristics on failure.
pub fn parse_intake_proposal<F: Fn(&str, &str) -> Result<String>>(
    llm_caller: Option<F>,
    user_msg: &str,
) -> IntakeProposal {
    if let Some(caller) = llm_caller {
        let system_prompt = "You are a task intake parser. Analyze the user requirement and generate a JSON object:\n\
            - slug: 2-5 words kebab-case description (e.g. 'circuit-breaker-backoff')\n\
            - title: concise title\n\
            - summary: 1-2 sentences describing what needs to be built\n\
            - questions: array of 1-3 targeted clarifying questions about edge cases or missing parameters.\n\
            Output ONLY valid JSON.";

        if let Ok(raw_res) = caller(system_prompt, user_msg) {
            let trimmed = raw_res.trim();
            let json_candidate = if let Some(start) = trimmed.find('{') {
                if let Some(end) = trimmed.rfind('}') {
                    &trimmed[start..=end]
                } else {
                    trimmed
                }
            } else {
                trimmed
            };

            if let Ok(proposal) = serde_json::from_str::<IntakeProposal>(json_candidate) {
                if !proposal.slug.trim().is_empty() && !proposal.title.trim().is_empty() {
                    let clean_slug = derive_slug(&proposal.slug);
                    return IntakeProposal {
                        slug: clean_slug,
                        title: proposal.title.trim().to_string(),
                        summary: proposal.summary.trim().to_string(),
                        questions: proposal
                            .questions
                            .into_iter()
                            .filter(|q| !q.trim().is_empty())
                            .collect(),
                    };
                }
            }
        }
    }

    heuristic_intake_parse(user_msg)
}

type ProposalParser<'a> = Box<dyn Fn(&str) -> IntakeProposal + Send + Sync + 'a>;

/// Interactive intake questionnaire engine managing task creation and clarification cycles.
pub struct IntakeEngine<'a> {
    index_path: &'a Path,
    active_dir: &'a Path,
    proposal_parser: Option<ProposalParser<'a>>,
}

impl<'a> IntakeEngine<'a> {
    pub fn new(index_path: &'a Path, active_dir: &'a Path) -> Self {
        Self {
            index_path,
            active_dir,
            proposal_parser: None,
        }
    }

    pub fn with_custom_parser<F: Fn(&str) -> IntakeProposal + Send + Sync + 'a>(
        mut self,
        parser: F,
    ) -> Self {
        self.proposal_parser = Some(Box::new(parser));
        self
    }

    /// Handles `list` intent by querying the task index.
    pub fn handle_list(&self) -> Result<String> {
        if !self.index_path.is_file() {
            return Ok("📋 No active tasks found (index.json does not exist).".to_string());
        }

        let tasks = TaskQueue::load_index(self.index_path)?;
        if tasks.is_empty() {
            return Ok("📋 Task queue is currently empty.".to_string());
        }

        let mut lines = vec!["📋 Active Tasks:".to_string()];
        for task in &tasks {
            let (icon, status_str) = match task.status.lifecycle() {
                TaskStatus::Completed => ("✅", "COMPLETED"),
                TaskStatus::ReviewDone => ("👀", "REVIEW_DONE"),
                TaskStatus::Pending => ("🚀", "PENDING"),
                TaskStatus::TaskStarted => ("🔄", "STARTED"),
                TaskStatus::TaskCreated => ("📝", "CREATED"),
                TaskStatus::TimedOut => ("⏱️", "TIMED_OUT"),
                TaskStatus::Failed => ("❌", "FAILED"),
                _ => ("🔄", task.status.as_str()),
            };
            let status_str = if task.status.is_detailed() {
                task.status.as_str()
            } else {
                status_str
            };
            lines.push(format!(
                "{} [{}] {}: {}",
                icon, status_str, task.code, task.slug
            ));
        }

        Ok(lines.join("\n"))
    }

    /// Handles `edit` intent by appending clarifications or delivering answers to waiting tasks.
    pub fn handle_edit(
        &self,
        target_code: Option<&str>,
        user_msg: &str,
        now_iso: &str,
    ) -> Result<String> {
        let code_str = match target_code {
            Some(c) => c.to_string(),
            None => {
                // If code not provided, find the latest active task in index
                let tasks = TaskQueue::load_index(self.index_path).unwrap_or_default();
                let latest = tasks
                    .iter()
                    .rev()
                    .find(|t| t.status.lifecycle() != TaskStatus::Completed);
                match latest {
                    Some(t) => t.code.as_str().to_string(),
                    None => return Ok("⚠️ No active task found to update.".to_string()),
                }
            }
        };

        // Locate task workspace directory
        let entries = fs::read_dir(self.active_dir).map_err(|e| OrchestratorError::Io {
            context: format!("listing task directory {}", self.active_dir.display()),
            source: e,
        })?;

        let mut task_dir: Option<PathBuf> = None;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name == code_str || name.starts_with(&format!("{}-", code_str)) {
                        task_dir = Some(path);
                        break;
                    }
                }
            }
        }

        let task_dir = match task_dir {
            Some(d) => d,
            None => {
                return Ok(format!(
                    "⚠️ Task {} workspace directory not found.",
                    code_str
                ))
            }
        };

        // 1. Check if task is waiting for an in-flight answer (.waiting-answer)
        let waiting_answer_file = task_dir.join(".waiting-answer");
        if waiting_answer_file.is_file() {
            let answer_file = task_dir.join(".answer");
            fs::write(&answer_file, format!("{}\n", user_msg.trim())).map_err(|e| {
                OrchestratorError::Io {
                    context: format!("writing answer to {}", answer_file.display()),
                    source: e,
                }
            })?;
            return Ok(format!(
                "✅ Answer delivered to {}. Resuming flow execution.",
                code_str
            ));
        }

        // 2. Check for readiness approval
        let lower = user_msg.trim().to_lowercase();
        let approval_terms = [
            "start",
            "ready",
            "proceed",
            "approve",
            "approved",
            "looks good",
            "done",
            "continue",
        ];
        let is_ready = approval_terms
            .iter()
            .any(|&term| lower == term || lower.starts_with(&format!("{} ", term)));

        // 3. Append clarification to requirement-spec.md and mark checklist items
        let req_spec = task_dir.join("requirement-spec.md");
        if req_spec.is_file() {
            let update_text = format!("\n\n### Clarification ({})\n{}\n", now_iso, user_msg.trim());
            let existing = fs::read_to_string(&req_spec).unwrap_or_default();
            let resolved_spec = if is_ready {
                existing.replace("- [ ]", "- [x]") + &update_text
            } else {
                existing + &update_text
            };
            let _ = fs::write(&req_spec, resolved_spec);
        }

        if is_ready {
            // Transition task to BACKLOG in index.json
            let target_code_parsed = TaskCode::new(&code_str)?;
            TaskQueue::update_index(self.index_path, |tasks| {
                if let Some(t) = tasks
                    .iter_mut()
                    .find(|entry| entry.code == target_code_parsed)
                {
                    t.status = TaskStatus::Backlog;
                    t.last_updated = now_iso.to_string();
                }
                Ok(())
            })?;
            Ok(format!(
                "✅ Task {} transitioned to BACKLOG. Ready for flow execution.",
                code_str
            ))
        } else {
            Ok(format!(
                "ℹ️ Update recorded for {}. Reply 'start {}' when ready to begin execution.",
                code_str, code_str
            ))
        }
    }

    /// Handles `create` intent by scaffolding a new task under lock with questionnaire proposals.
    pub fn handle_create(&self, user_msg: &str, now_iso: &str) -> Result<String> {
        let proposal = match &self.proposal_parser {
            Some(p) => p(user_msg),
            None => heuristic_intake_parse(user_msg),
        };

        let initial_status = if proposal.questions.is_empty() {
            TaskStatus::Pending
        } else {
            TaskStatus::TaskCreated
        };

        let params = NewTaskParams {
            slug: &proposal.slug,
            title: Some(&proposal.title),
            description: Some(&proposal.summary),
            priority: Some("HIGH"),
            now_iso,
            initial_status: Some(initial_status),
            paused: None,
            blocked_by: None,
            mode: None,
        };

        let entry = crate::task_writer::TaskWriter::create_indexed(
            self.index_path,
            self.active_dir,
            params,
            Vec::new(),
        )?;
        let code = entry.code.as_str();

        // Append initial questions checklist to requirement-spec.md
        let task_dir = self.active_dir.join(format!("{}-{}", code, proposal.slug));
        let req_spec = task_dir.join("requirement-spec.md");
        if req_spec.is_file() && !proposal.questions.is_empty() {
            let mut questions_md = String::from("\n## Initial Clarifying Questions\n");
            for q in &proposal.questions {
                questions_md.push_str(&format!("- [ ] {}\n", q));
            }
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(&req_spec)
                .map_err(|e| OrchestratorError::Io {
                    context: format!("appending questions to {}", req_spec.display()),
                    source: e,
                })?;
            use std::io::Write;
            let _ = file.write_all(questions_md.as_bytes());
        }

        let reply = if initial_status == TaskStatus::TaskCreated {
            let mut q_lines = String::new();
            for (i, q) in proposal.questions.iter().enumerate() {
                q_lines.push_str(&format!("{}. {}\n", i + 1, q));
            }
            format!(
                "📝 Created task {}-{} (Status: TASK_CREATED)\n\n\
                 Summary: {}\n\n\
                 ❓ Clarifying questions:\n\
                 {}\n\n\
                 Reply with clarifications or say 'start {}' when ready to begin execution.",
                code,
                proposal.slug,
                proposal.title,
                q_lines.trim_end(),
                code
            )
        } else {
            format!(
                "🚀 Created task {}-{} (Status: BACKLOG)\n\n\
                 Summary: {}\n\n\
                 Task queued for immediate execution.",
                code, proposal.slug, proposal.title
            )
        };

        Ok(reply)
    }

    /// Dispatches an incoming user message through the intent classifier and returns the optional reply.
    pub fn process_message(&self, message_text: &str, now_iso: &str) -> Result<Option<String>> {
        let intent = classify_user_intent(message_text);
        match intent {
            UserIntent::Chatter => Ok(None),
            UserIntent::List => self.handle_list().map(Some),
            UserIntent::Edit { task_code, text } => self
                .handle_edit(task_code.as_deref(), &text, now_iso)
                .map(Some),
            UserIntent::Create { prompt } => self.handle_create(&prompt, now_iso).map(Some),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_telegram_icon_mapping() {
        assert_eq!(telegram_icon("started"), "🚀");
        assert_eq!(telegram_icon("complete"), "✅");
        assert_eq!(telegram_icon("failed"), "❌");
        assert_eq!(telegram_icon("warn"), "⚠️");
        assert_eq!(telegram_icon("info"), "ℹ️");
        assert_eq!(telegram_icon("unknown"), "📢");
    }

    #[test]
    fn test_format_telegram_notification() {
        let msg = format_telegram_notification(Some("done"), "Task finished", Some("dusky"), 100);
        assert!(msg.contains("✅ <b>[dusky] DONE</b>"));
        assert!(msg.contains("Task finished"));

        let msg_no_domain = format_telegram_notification(Some("info"), "System ready", None, 100);
        assert!(msg_no_domain.contains("ℹ️ <b>INFO</b>"));
        assert!(msg_no_domain.contains("System ready"));

        let msg_raw = format_telegram_notification(None, "Raw notification", None, 100);
        assert_eq!(msg_raw, "Raw notification");
    }

    #[test]
    fn test_format_telegram_notification_truncation() {
        let long_body = "A".repeat(100);
        let formatted = format_telegram_notification(None, &long_body, None, 40);
        assert!(formatted.ends_with("... [truncated]"));
        assert!(formatted.len() <= 40);
    }

    #[test]
    fn test_classify_user_intent() {
        assert_eq!(classify_user_intent(""), UserIntent::Chatter);
        assert_eq!(classify_user_intent("hi"), UserIntent::Chatter);
        assert_eq!(classify_user_intent("thanks"), UserIntent::Chatter);

        assert_eq!(classify_user_intent("list"), UserIntent::List);
        assert_eq!(classify_user_intent("tasks"), UserIntent::List);
        assert_eq!(classify_user_intent("show tasks"), UserIntent::List);
        assert_eq!(classify_user_intent("/list"), UserIntent::List);

        assert_eq!(
            classify_user_intent("T64: implement timeout"),
            UserIntent::Edit {
                task_code: Some("T64".to_string()),
                text: "T64: implement timeout".to_string(),
            }
        );
        assert_eq!(
            classify_user_intent("start T10"),
            UserIntent::Edit {
                task_code: Some("T10".to_string()),
                text: "start T10".to_string(),
            }
        );
        assert_eq!(
            classify_user_intent("looks good"),
            UserIntent::Edit {
                task_code: None,
                text: "looks good".to_string(),
            }
        );

        assert_eq!(
            classify_user_intent("Build an authentication service with OAuth2"),
            UserIntent::Create {
                prompt: "Build an authentication service with OAuth2".to_string(),
            }
        );
    }

    #[test]
    fn test_derive_slug() {
        assert_eq!(
            derive_slug("Add timeout support for MCP"),
            "add-timeout-support-mcp"
        );
        assert_eq!(derive_slug(""), "new-task");
        assert_eq!(
            derive_slug("Please we need to fix bug in runner"),
            "fix-bug-runner"
        );
    }

    #[test]
    fn test_offset_store_load_save() {
        let temp = tempdir().unwrap();
        let offset_file = temp.path().join("sub").join(".telegram-offset.txt");

        assert_eq!(OffsetStore::load(&offset_file), None);
        OffsetStore::save(&offset_file, 42).unwrap();
        assert_eq!(OffsetStore::load(&offset_file), Some(42));
        OffsetStore::save(&offset_file, 100).unwrap();
        assert_eq!(OffsetStore::load(&offset_file), Some(100));
    }

    #[test]
    fn test_intake_engine_list_and_create() {
        let temp = tempdir().unwrap();
        let index_path = temp.path().join("index.json");
        let active_dir = temp.path().join("log");
        fs::create_dir_all(&active_dir).unwrap();

        let engine = IntakeEngine::new(&index_path, &active_dir);

        // Initially empty
        let list_res = engine.handle_list().unwrap();
        assert!(list_res.contains("No active tasks"));

        // Create new task
        let reply = engine
            .process_message(
                "Add Prometheus metrics exporter endpoint",
                "2026-11-08T10:00:00Z",
            )
            .unwrap()
            .expect("reply expected");

        assert!(reply.contains("Created task T1-add-prometheus-metrics-exporter-endpoint"));
        assert!(reply.contains("Status: TASK_CREATED"));

        // Initially in holding review state (TASK_CREATED)
        let list_res_init = engine.handle_list().unwrap();
        assert!(list_res_init.contains("CREATED"));

        // When user replies 'start T1', task transitions to BACKLOG
        let start_reply = engine
            .process_message("start T1", "2026-11-08T10:05:00Z")
            .unwrap()
            .expect("reply expected");
        assert!(start_reply.contains("transitioned to BACKLOG"));

        // Now list should display BACKLOG
        let list_res2 = engine.handle_list().unwrap();
        assert!(list_res2.contains("T1: add-prometheus-metrics-exporter-endpoint"));
        assert!(list_res2.contains("BACKLOG"));
    }

    #[test]
    fn test_heuristic_intake_parse() {
        let proposal = heuristic_intake_parse("Implement structured health check endpoint");
        assert_eq!(proposal.slug, "implement-structured-health-check-endpoint");
        assert_eq!(proposal.title, "Implement structured health check endpoint");
        assert_eq!(proposal.questions.len(), 2);
    }

    #[test]
    fn test_parse_intake_proposal_with_mock_llm() {
        let mock_llm = |_sys: &str, _usr: &str| -> Result<String> {
            Ok(r#"{
                "slug": "custom-llm-slug",
                "title": "Custom LLM Title",
                "summary": "Custom summary of task",
                "questions": ["Question 1?", "Question 2?"]
            }"#
            .to_string())
        };

        let proposal = parse_intake_proposal(Some(mock_llm), "Raw user text");
        assert_eq!(proposal.slug, "custom-llm-slug");
        assert_eq!(proposal.title, "Custom LLM Title");
        assert_eq!(proposal.summary, "Custom summary of task");
        assert_eq!(proposal.questions.len(), 2);
        assert_eq!(proposal.questions[0], "Question 1?");
    }

    #[test]
    fn test_intake_engine_waiting_answer_delivery() {
        let temp = tempdir().unwrap();
        let index_path = temp.path().join("index.json");
        let active_dir = temp.path().join("log");
        fs::create_dir_all(&active_dir).unwrap();

        let engine = IntakeEngine::new(&index_path, &active_dir);

        // Create task
        engine
            .process_message("Support webhook notifications", "2026-11-08T10:00:00Z")
            .unwrap();

        let task_dir = active_dir.join("T1-support-webhook-notifications");
        let waiting_file = task_dir.join(".waiting-answer");
        fs::write(&waiting_file, "Which format?").unwrap();

        // Deliver answer
        let reply = engine
            .process_message(
                "T1: We want JSON format with HMAC header",
                "2026-11-08T10:01:00Z",
            )
            .unwrap()
            .expect("reply expected");

        assert!(reply.contains("Answer delivered to T1"));
        let answer_content = fs::read_to_string(task_dir.join(".answer")).unwrap();
        assert!(answer_content.contains("JSON format with HMAC header"));
    }
}
