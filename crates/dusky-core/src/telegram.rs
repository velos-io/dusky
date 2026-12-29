use crate::control_plane::{
    CommandEnvelope, ControlPlaneError, LocalControlPlane, StartTask, SubmitTask, TaskControlPlane,
    TaskFilter,
};
use crate::error::{OrchestratorError, Result};
use crate::model::{TaskCode, TaskStatus};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

fn is_chatter(lower: &str) -> bool {
    const CHATTER_TOKENS: &[&str] = &[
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
    CHATTER_TOKENS.contains(&lower)
}

fn is_list_command(lower: &str) -> bool {
    const LIST_PATTERNS: &[&str] = &[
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
    LIST_PATTERNS
        .iter()
        .any(|&p| lower == p || lower.strip_prefix('/') == Some(p))
}

fn starts_with_phrase(lower: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|&phrase| {
        lower == phrase
            || lower
                .strip_prefix(phrase)
                .is_some_and(|rest| rest.starts_with(' '))
    })
}

fn is_edit_approval(lower: &str) -> bool {
    const APPROVAL_WORDS: &[&str] = &[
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
    starts_with_phrase(lower, APPROVAL_WORDS)
}

fn is_readiness_approval(lower: &str) -> bool {
    const APPROVAL_TERMS: &[&str] = &[
        "start",
        "ready",
        "proceed",
        "approve",
        "approved",
        "looks good",
        "done",
        "continue",
    ];
    starts_with_phrase(lower, APPROVAL_TERMS)
}

pub fn classify_user_intent(input: &str) -> UserIntent {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return UserIntent::Chatter;
    }

    let lower = trimmed.to_lowercase();
    if is_chatter(&lower) {
        return UserIntent::Chatter;
    }
    if is_list_command(&lower) {
        return UserIntent::List;
    }

    let task_code = extract_task_code(trimmed);
    if task_code.is_some() || is_edit_approval(&lower) {
        return UserIntent::Edit {
            task_code,
            text: trimmed.to_string(),
        };
    }

    UserIntent::Create {
        prompt: trimmed.to_string(),
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramMessagePayload {
    pub chat_id: String,
    pub text: String,
    pub parse_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramUpdate {
    pub update_id: u64,
    pub message: Option<TelegramIncomingMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramChat {
    pub id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramIncomingMessage {
    pub message_id: u64,
    #[serde(default)]
    pub chat: Option<TelegramChat>,
    pub text: Option<String>,
}

pub fn parse_telegram_chat_id(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<i64>().ok()
}

pub fn is_authorized_chat(msg: &TelegramIncomingMessage, expected_chat_id: i64) -> bool {
    msg.chat
        .as_ref()
        .is_some_and(|chat| chat.id == expected_chat_id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramUpdatesResponse {
    pub ok: bool,
    pub result: Vec<TelegramUpdate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramUser {
    pub id: u64,
    #[serde(default)]
    pub is_bot: bool,
    pub first_name: String,
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramGetMeResponse {
    pub ok: bool,
    pub result: TelegramUser,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntakeProposal {
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub questions: Vec<String>,
}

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

pub struct IntakeEngine<'a> {
    control_plane: Arc<dyn TaskControlPlane>,
    index_path: Option<&'a Path>,
    active_dir: &'a Path,
    proposal_parser: Option<ProposalParser<'a>>,
}

fn map_control_plane_error(err: ControlPlaneError) -> OrchestratorError {
    match err {
        ControlPlaneError::Orchestrator(inner) => inner,
        other => OrchestratorError::Telegram(other.to_string()),
    }
}

fn deliver_waiting_answer(task_dir: &Path, user_msg: &str) -> Result<bool> {
    if !task_dir.join(".waiting-answer").is_file() {
        return Ok(false);
    }
    let answer_file = task_dir.join(".answer");
    fs::write(&answer_file, format!("{}\n", user_msg.trim())).map_err(|e| {
        OrchestratorError::Io {
            context: format!("writing answer to {}", answer_file.display()),
            source: e,
        }
    })?;
    Ok(true)
}

fn append_clarification_to_spec(
    task_dir: &Path,
    user_msg: &str,
    now_iso: &str,
    mark_checked: bool,
) {
    let req_spec = task_dir.join("requirement-spec.md");
    if !req_spec.is_file() {
        return;
    }
    let update_text = format!("\n\n### Clarification ({})\n{}\n", now_iso, user_msg.trim());
    let existing = fs::read_to_string(&req_spec).unwrap_or_default();
    let resolved_spec = if mark_checked {
        existing.replace("- [ ]", "- [x]") + &update_text
    } else {
        existing + &update_text
    };
    let _ = fs::write(&req_spec, resolved_spec);
}

fn append_initial_questions_to_spec(task_dir: &Path, questions: &[String]) -> Result<()> {
    let req_spec = task_dir.join("requirement-spec.md");
    if !req_spec.is_file() || questions.is_empty() {
        return Ok(());
    }
    let mut questions_md = String::from("\n## Initial Clarifying Questions\n");
    for q in questions {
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
    Ok(())
}

impl<'a> IntakeEngine<'a> {
    pub fn new(index_path: &'a Path, active_dir: &'a Path) -> Self {
        let control_plane: Arc<dyn TaskControlPlane> = Arc::new(
            LocalControlPlane::new(active_dir, active_dir, None).with_index_path(index_path),
        );
        Self {
            control_plane,
            index_path: Some(index_path),
            active_dir,
            proposal_parser: None,
        }
    }

    pub fn with_control_plane(
        control_plane: Arc<dyn TaskControlPlane>,
        active_dir: &'a Path,
    ) -> Self {
        Self {
            control_plane,
            index_path: None,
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

    fn resolve_edit_target_code(&self, target_code: Option<&str>) -> Option<String> {
        if let Some(code) = target_code {
            return Some(code.to_string());
        }
        let tasks = self
            .control_plane
            .list_tasks(&TaskFilter {
                include_archived: true,
                include_deleted: false,
                status: None,
            })
            .unwrap_or_default();
        tasks
            .iter()
            .rev()
            .find(|t| t.status.lifecycle() != TaskStatus::Completed)
            .map(|t| t.code.as_str().to_string())
    }

    fn find_task_workspace_dir(&self, code: &str) -> Result<Option<PathBuf>> {
        let entries = fs::read_dir(self.active_dir).map_err(|e| OrchestratorError::Io {
            context: format!("listing task directory {}", self.active_dir.display()),
            source: e,
        })?;
        let prefix = format!("{}-", code);
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name == code || name.starts_with(&prefix) {
                        return Ok(Some(path));
                    }
                }
            }
        }
        Ok(None)
    }

    fn transition_task_to_backlog(&self, code: &str, _now_iso: &str) -> Result<()> {
        let task_code = TaskCode::new(code)?;
        self.control_plane
            .start_task(CommandEnvelope::local(StartTask {
                task_code,
                queue_dependencies: false,
            }))
            .map_err(map_control_plane_error)?;
        Ok(())
    }

    pub fn handle_list(&self) -> Result<String> {
        if let Some(index_path) = self.index_path {
            if !index_path.is_file() {
                return Ok("📋 No active tasks found (index.json does not exist).".to_string());
            }
        }

        let tasks = self
            .control_plane
            .list_tasks(&TaskFilter {
                include_archived: true,
                include_deleted: false,
                status: None,
            })
            .map_err(map_control_plane_error)?;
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

    pub fn handle_edit(
        &self,
        target_code: Option<&str>,
        user_msg: &str,
        now_iso: &str,
    ) -> Result<String> {
        let Some(code_str) = self.resolve_edit_target_code(target_code) else {
            return Ok("⚠️ No active task found to update.".to_string());
        };

        let Some(task_dir) = self.find_task_workspace_dir(&code_str)? else {
            return Ok(format!(
                "⚠️ Task {} workspace directory not found.",
                code_str
            ));
        };

        if deliver_waiting_answer(&task_dir, user_msg)? {
            return Ok(format!(
                "✅ Answer delivered to {}. Resuming flow execution.",
                code_str
            ));
        }

        let is_ready = is_readiness_approval(&user_msg.trim().to_lowercase());
        append_clarification_to_spec(&task_dir, user_msg, now_iso, is_ready);

        if is_ready {
            self.transition_task_to_backlog(&code_str, now_iso)?;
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

    pub fn handle_create(&self, user_msg: &str, _now_iso: &str) -> Result<String> {
        let proposal = match &self.proposal_parser {
            Some(p) => p(user_msg),
            None => heuristic_intake_parse(user_msg),
        };

        let initial_status = if proposal.questions.is_empty() {
            TaskStatus::Pending
        } else {
            TaskStatus::TaskCreated
        };

        let entry = self
            .control_plane
            .submit_task(CommandEnvelope::local(SubmitTask {
                slug: proposal.slug.clone(),
                title: Some(proposal.title.clone()),
                description: Some(proposal.summary.clone()),
                priority: Some("HIGH".to_string()),
                initial_status: Some(initial_status),
                paused: None,
                blocked_by: None,
                mode: None,
                target_repos: Vec::new(),
            }))
            .map_err(map_control_plane_error)?;
        let code = entry.code.as_str();

        let task_dir = self.active_dir.join(format!("{}-{}", code, proposal.slug));
        append_initial_questions_to_spec(&task_dir, &proposal.questions)?;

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

        let list_res = engine.handle_list().unwrap();
        assert!(list_res.contains("No active tasks"));

        let reply = engine
            .process_message(
                "Add Prometheus metrics exporter endpoint",
                "2026-11-08T10:00:00Z",
            )
            .unwrap()
            .expect("reply expected");

        assert!(reply.contains("Created task T1-add-prometheus-metrics-exporter-endpoint"));
        assert!(reply.contains("Status: TASK_CREATED"));

        let list_res_init = engine.handle_list().unwrap();
        assert!(list_res_init.contains("CREATED"));

        let start_reply = engine
            .process_message("start T1", "2026-11-08T10:05:00Z")
            .unwrap()
            .expect("reply expected");
        assert!(start_reply.contains("transitioned to BACKLOG"));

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

        engine
            .process_message("Support webhook notifications", "2026-11-08T10:00:00Z")
            .unwrap();

        let task_dir = active_dir.join("T1-support-webhook-notifications");
        let waiting_file = task_dir.join(".waiting-answer");
        fs::write(&waiting_file, "Which format?").unwrap();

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

    #[test]
    fn test_telegram_chat_deserialisation_and_authorisation() {
        let positive: TelegramIncomingMessage = serde_json::from_str(
            r#"{"message_id": 1, "chat": {"id": 123456789, "type": "private"}, "text": "list"}"#,
        )
        .unwrap();
        assert_eq!(positive.chat, Some(TelegramChat { id: 123456789 }));
        assert!(is_authorized_chat(&positive, 123456789));
        assert!(!is_authorized_chat(&positive, 987654321));

        let supergroup: TelegramIncomingMessage = serde_json::from_str(
            r#"{"message_id": 2, "chat": {"id": -1001234567890}, "text": "start T1"}"#,
        )
        .unwrap();
        assert_eq!(supergroup.chat, Some(TelegramChat { id: -1001234567890 }));
        assert!(is_authorized_chat(&supergroup, -1001234567890));
        assert!(!is_authorized_chat(&supergroup, 1001234567890));

        let missing_chat: TelegramIncomingMessage =
            serde_json::from_str(r#"{"message_id": 3, "text": "list"}"#).unwrap();
        assert_eq!(missing_chat.chat, None);
        assert!(!is_authorized_chat(&missing_chat, 123456789));

        assert_eq!(parse_telegram_chat_id(" 123456789 "), Some(123456789));
        assert_eq!(
            parse_telegram_chat_id("-1001234567890"),
            Some(-1001234567890)
        );
        assert_eq!(parse_telegram_chat_id(""), None);
        assert_eq!(parse_telegram_chat_id("   "), None);
        assert_eq!(parse_telegram_chat_id("@mychannel"), None);
    }

    #[test]
    fn test_intake_engine_with_control_plane_delegates_backlog_operations() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path().join("log");
        fs::create_dir_all(&active_dir).unwrap();
        let control_plane: Arc<dyn TaskControlPlane> =
            Arc::new(LocalControlPlane::new(tmp.path(), &active_dir, None));
        let engine = IntakeEngine::with_control_plane(control_plane, &active_dir);

        let empty = engine.handle_list().unwrap();
        assert!(empty.contains("empty"));

        let created = engine
            .process_message("Add rate limiting to API gateway", "2026-12-30T00:00:00Z")
            .unwrap()
            .expect("create reply expected");
        assert!(created.contains("T1-"));

        let listed = engine.handle_list().unwrap();
        assert!(listed.contains("T1"));
    }
}
