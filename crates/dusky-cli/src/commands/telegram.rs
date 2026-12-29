use crate::runner::{CommandSpec, ProcessOutput, ProcessRunner};
use dusky_core::config::AgentConfig;
use dusky_core::error::{OrchestratorError, Result};
use dusky_core::telegram::{
    format_telegram_notification, is_authorized_chat, parse_telegram_chat_id, IntakeEngine,
    OffsetStore, TelegramConfig, TelegramGetMeResponse, TelegramMessagePayload, TelegramTransport,
    TelegramUpdate, TelegramUpdatesResponse, TelegramUser,
};
use dusky_core::traits::{Clock, OutputSink, SystemClock};
use std::time::Duration;

pub(crate) struct ProcessRunnerTelegramTransport;

fn validate_bot_token(token: &str) -> Result<()> {
    if token.trim().is_empty() {
        return Err(OrchestratorError::Telegram(
            "telegram bot token must not be empty".to_string(),
        ));
    }
    if token.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        return Err(OrchestratorError::Telegram(
            "telegram bot token contains invalid control characters".to_string(),
        ));
    }
    Ok(())
}

fn format_curl_url_config(url: &str) -> Vec<u8> {
    let mut escaped = String::with_capacity(url.len() + 16);
    escaped.push_str("url = \"");
    for ch in url.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            other => escaped.push(other),
        }
    }
    escaped.push_str("\"\n");
    escaped.into_bytes()
}

fn redact_token(message: &str, token: &str) -> String {
    if token.is_empty() {
        message.to_string()
    } else {
        message.replace(token, "[REDACTED]")
    }
}

fn build_send_message_spec(token: &str, json_body: &str) -> Result<CommandSpec> {
    validate_bot_token(token)?;
    let url = format!("https://api.telegram.org/bot{}/sendMessage", token);
    let mut spec = CommandSpec::new("curl");
    spec.args([
        "-sf",
        "--config",
        "-",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "-d",
        json_body,
    ]);
    spec.stdin(format_curl_url_config(&url));
    spec.timeout(Duration::from_secs(15));
    Ok(spec)
}

fn build_get_updates_spec(
    token: &str,
    offset: Option<u64>,
    timeout_secs: u64,
) -> Result<CommandSpec> {
    validate_bot_token(token)?;
    let mut url = format!(
        "https://api.telegram.org/bot{}/getUpdates?timeout={}",
        token, timeout_secs
    );
    if let Some(off) = offset {
        url.push_str(&format!("&offset={}", off));
    }
    let mut spec = CommandSpec::new("curl");
    spec.args(["-sf", "--config", "-"]);
    spec.stdin(format_curl_url_config(&url));
    spec.timeout(Duration::from_secs(timeout_secs.saturating_add(15)));
    Ok(spec)
}

fn build_get_me_spec(token: &str) -> Result<CommandSpec> {
    validate_bot_token(token)?;
    let url = format!("https://api.telegram.org/bot{}/getMe", token);
    let mut spec = CommandSpec::new("curl");
    spec.args(["-sf", "--config", "-"]);
    spec.stdin(format_curl_url_config(&url));
    spec.timeout(Duration::from_secs(10));
    Ok(spec)
}

fn execute_telegram_curl(spec: &CommandSpec, token: &str) -> Result<ProcessOutput> {
    match ProcessRunner::run(spec) {
        Ok(out) if out.status.success() => Ok(out),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let trunc = if out.stderr_truncated() {
                format!(
                    " [stderr capture truncated: {} bytes discarded]",
                    out.stderr_discarded_bytes
                )
            } else {
                String::new()
            };
            let msg = format!(
                "curl error (status {}): {}{}",
                out.status,
                stderr.trim(),
                trunc
            );
            Err(OrchestratorError::Telegram(redact_token(&msg, token)))
        }
        Err(e) => {
            let msg = format!("failed to execute curl: {}", e);
            Err(OrchestratorError::Telegram(redact_token(&msg, token)))
        }
    }
}

impl TelegramTransport for ProcessRunnerTelegramTransport {
    fn send_message(&self, token: &str, payload: &TelegramMessagePayload) -> Result<()> {
        let json_body =
            serde_json::to_string(payload).map_err(|e| OrchestratorError::JsonParse {
                context: "serializing telegram message payload".to_string(),
                source: e,
            })?;
        let spec = build_send_message_spec(token, &json_body)?;
        execute_telegram_curl(&spec, token)?;
        Ok(())
    }

    fn get_updates(
        &self,
        token: &str,
        offset: Option<u64>,
        timeout_secs: u64,
    ) -> Result<Vec<TelegramUpdate>> {
        let spec = build_get_updates_spec(token, offset, timeout_secs)?;
        let out = execute_telegram_curl(&spec, token)?;

        let response: TelegramUpdatesResponse =
            serde_json::from_slice(&out.stdout).map_err(|e| OrchestratorError::JsonParse {
                context: if out.stdout_truncated() {
                    format!(
                        "parsing telegram getUpdates response (stdout capture truncated: {} bytes discarded)",
                        out.stdout_discarded_bytes
                    )
                } else {
                    "parsing telegram getUpdates response".to_string()
                },
                source: e,
            })?;

        if !response.ok {
            return Err(OrchestratorError::Telegram(
                "telegram getUpdates response contained ok: false".to_string(),
            ));
        }

        Ok(response.result)
    }

    fn get_me(&self, token: &str) -> Result<TelegramUser> {
        let spec = build_get_me_spec(token)?;
        let out = execute_telegram_curl(&spec, token)?;

        let response: TelegramGetMeResponse =
            serde_json::from_slice(&out.stdout).map_err(|e| OrchestratorError::JsonParse {
                context: if out.stdout_truncated() {
                    format!(
                        "parsing telegram getMe response (stdout capture truncated: {} bytes discarded)",
                        out.stdout_discarded_bytes
                    )
                } else {
                    "parsing telegram getMe response".to_string()
                },
                source: e,
            })?;

        if !response.ok {
            return Err(OrchestratorError::Telegram(
                "telegram getMe response contained ok: false".to_string(),
            ));
        }

        Ok(response.result)
    }
}

pub(crate) fn run_telegram_notify<T: TelegramTransport>(
    transport: &T,
    label_or_body: &str,
    body_parts: &[String],
    token_override: Option<&str>,
    chat_id_override: Option<&str>,
    domain_override: Option<&str>,
    sink: &dyn OutputSink,
) -> Result<()> {
    let config = TelegramConfig::from_env();
    let token = token_override
        .map(|s| s.to_string())
        .or_else(|| config.as_ref().map(|c| c.bot_token.clone()));
    let chat_id = chat_id_override
        .map(|s| s.to_string())
        .or_else(|| config.as_ref().map(|c| c.chat_id.clone()));
    let domain = domain_override
        .map(|s| s.to_string())
        .or_else(|| config.as_ref().and_then(|c| c.domain.clone()));
    let max_len = config.as_ref().map(|c| c.max_message_len).unwrap_or(3000);

    let (label, body) = if body_parts.is_empty() {
        (None, label_or_body.to_string())
    } else {
        (Some(label_or_body), body_parts.join(" "))
    };

    let formatted = format_telegram_notification(label, &body, domain.as_deref(), max_len);

    let token = match token {
        Some(t) if !t.is_empty() => t,
        _ => {
            sink.write_err("Telegram BOT_TOKEN is required for notifications");
            return Err(OrchestratorError::Telegram("missing bot token".to_string()));
        }
    };
    let chat_id = match chat_id {
        Some(c) if !c.is_empty() => c,
        _ => {
            sink.write_err("Telegram CHAT_ID is required for notifications");
            return Err(OrchestratorError::Telegram("missing chat id".to_string()));
        }
    };

    let payload = TelegramMessagePayload {
        chat_id,
        text: formatted,
        parse_mode: "HTML".to_string(),
    };

    transport.send_message(&token, &payload)?;
    sink.write_line("Notification sent successfully");
    Ok(())
}

fn call_local_chat_llm(system_prompt: &str, user_message: &str) -> Result<String> {
    let url = std::env::var("LLM_URL")
        .or_else(|_| std::env::var("OLLAMA_URL"))
        .unwrap_or_else(|_| "http://localhost:11434".to_string());
    let clean_url = url.trim_end_matches('/');
    let endpoint = if clean_url.ends_with("/v1") {
        format!("{}/chat/completions", clean_url)
    } else {
        format!("{}/v1/chat/completions", clean_url)
    };
    let model = std::env::var("LLM_MODEL")
        .or_else(|_| std::env::var("OLLAMA_MODEL"))
        .or_else(|_| std::env::var("AGENT_MODEL_LOCAL"))
        .unwrap_or_else(|_| "qwen2.5-coder:latest".to_string());

    let payload = serde_json::json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": user_message}
        ],
        "temperature": 0.2,
        "stream": false
    });

    let payload_str =
        serde_json::to_string(&payload).map_err(|e| OrchestratorError::JsonParse {
            context: "serializing chat completion payload".to_string(),
            source: e,
        })?;

    let mut spec = CommandSpec::new("curl");
    spec.args([
        "-sf",
        "-X",
        "POST",
        &endpoint,
        "-H",
        "Content-Type: application/json",
        "-d",
        &payload_str,
    ]);
    spec.timeout(Duration::from_secs(5));

    let out = ProcessRunner::run(&spec).map_err(|e| {
        OrchestratorError::StageFailed(format!("failed to execute curl for local LLM: {}", e))
    })?;

    if !out.status.success() {
        return Err(OrchestratorError::StageFailed(format!(
            "local LLM returned error status: {}",
            out.status
        )));
    }

    let val: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| OrchestratorError::JsonParse {
            context: "parsing local LLM response".to_string(),
            source: e,
        })?;

    let content = val["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or_default();
    Ok(content.to_string())
}

pub(crate) fn run_telegram_listen<T: TelegramTransport>(
    config: &AgentConfig,
    control_plane: std::sync::Arc<dyn dusky_core::TaskControlPlane>,
    transport: &T,
    timeout_secs: u64,
    once: bool,
    sink: &dyn OutputSink,
) -> Result<()> {
    let telegram_cfg = match TelegramConfig::from_env() {
        Some(c) => c,
        None => {
            sink.write_err(
                "Telegram BOT_TOKEN or CHAT_ID not configured in environment or .agent.env",
            );
            return Err(OrchestratorError::Telegram(
                "missing telegram credentials".to_string(),
            ));
        }
    };
    run_telegram_listen_with_config(
        config,
        control_plane,
        &telegram_cfg,
        transport,
        timeout_secs,
        once,
        true,
        sink,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_telegram_listen_with_config<T: TelegramTransport>(
    config: &AgentConfig,
    control_plane: std::sync::Arc<dyn dusky_core::TaskControlPlane>,
    telegram_cfg: &TelegramConfig,
    transport: &T,
    timeout_secs: u64,
    once: bool,
    use_local_llm: bool,
    sink: &dyn OutputSink,
) -> Result<()> {
    if telegram_cfg.bot_token.trim().is_empty() {
        sink.write_err("Telegram BOT_TOKEN must not be empty");
        return Err(OrchestratorError::Telegram(
            "missing telegram bot token".to_string(),
        ));
    }
    let Some(expected_chat_id) = parse_telegram_chat_id(&telegram_cfg.chat_id) else {
        sink.write_err("Telegram CHAT_ID must be a valid numeric chat ID");
        return Err(OrchestratorError::Telegram(
            "invalid or missing telegram chat id".to_string(),
        ));
    };

    let offset_file = config.repo_root.join("agent-work/log/.telegram-offset.txt");
    let mut current_offset = OffsetStore::load(&offset_file);

    let engine = if use_local_llm {
        IntakeEngine::with_control_plane(control_plane, &config.active_dir).with_custom_parser(
            |msg| dusky_core::telegram::parse_intake_proposal(Some(call_local_chat_llm), msg),
        )
    } else {
        IntakeEngine::with_control_plane(control_plane, &config.active_dir)
    };

    sink.write_line(&format!(
        ">>> Telegram Requirement Receiver active (active dir: {}) <<<",
        config.active_dir.display()
    ));

    if current_offset.is_none() {
        if let Ok(updates) = transport.get_updates(&telegram_cfg.bot_token, Some(0), 1) {
            if let Some(last) = updates.last() {
                let next_off = last.update_id + 1;
                let _ = OffsetStore::save(&offset_file, next_off);
                current_offset = Some(next_off);
                sink.write_line(&format!("Fast-forwarded to initial offset {}", next_off));
            }
        }
    }

    let clock = SystemClock::new();

    loop {
        let updates =
            match transport.get_updates(&telegram_cfg.bot_token, current_offset, timeout_secs) {
                Ok(u) => u,
                Err(e) => {
                    sink.write_err(&format!("Telegram polling warning: {}", e));
                    if once {
                        return Err(e);
                    }
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
            };

        for update in updates {
            let next_offset = update.update_id + 1;
            let _ = OffsetStore::save(&offset_file, next_offset);
            current_offset = Some(next_offset);

            if let Some(msg) = update.message {
                if !is_authorized_chat(&msg, expected_chat_id) {
                    let reason = if msg.chat.is_none() {
                        "missing chat metadata"
                    } else {
                        "chat id mismatch"
                    };
                    sink.write_err(&format!(
                        "Ignoring Telegram update {} from unauthorised chat ({})",
                        update.update_id, reason
                    ));
                    continue;
                }
                if let Some(text) = msg.text {
                    let now_iso = clock.now_iso8601();
                    sink.write_line(&format!("Received message: {}", text));

                    match engine.process_message(&text, &now_iso) {
                        Ok(Some(reply)) => {
                            let payload = TelegramMessagePayload {
                                chat_id: telegram_cfg.chat_id.clone(),
                                text: reply,
                                parse_mode: "HTML".to_string(),
                            };
                            if let Err(e) =
                                transport.send_message(&telegram_cfg.bot_token, &payload)
                            {
                                sink.write_err(&format!("Failed to send Telegram reply: {}", e));
                            }
                        }
                        Ok(None) => {}
                        Err(e) => {
                            sink.write_err(&format!("Error processing message: {}", e));
                        }
                    }
                }
            }
        }

        if once {
            break;
        }
    }

    Ok(())
}

pub(crate) fn run_listen_or_exit(
    config: &AgentConfig,
    control_plane: std::sync::Arc<dyn dusky_core::TaskControlPlane>,
    timeout_secs: u64,
    once: bool,
    sink: &dyn OutputSink,
) {
    let transport = ProcessRunnerTelegramTransport;
    if let Err(e) = run_telegram_listen(config, control_plane, &transport, timeout_secs, once, sink)
    {
        sink.write_err(&format!("Telegram listener failed: {}", e));
        std::process::exit(1);
    }
}

pub(crate) fn run_notify_or_exit(
    label_or_body: &str,
    body: &[String],
    token: Option<&str>,
    chat_id: Option<&str>,
    domain: Option<&str>,
    sink: &dyn OutputSink,
) {
    let transport = ProcessRunnerTelegramTransport;
    if let Err(e) = run_telegram_notify(
        &transport,
        label_or_body,
        body,
        token,
        chat_id,
        domain,
        sink,
    ) {
        sink.write_err(&format!("Notification failed: {}", e));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dusky_core::queue::TaskQueue;
    use dusky_core::telegram::{MockTelegramTransport, TelegramChat, TelegramIncomingMessage};
    use dusky_core::traits::BufferSink;
    use std::fs;
    use tempfile::tempdir;

    fn test_agent_config(root: &std::path::Path) -> AgentConfig {
        let active_dir = root.join("agent-work/log");
        fs::create_dir_all(&active_dir).unwrap();
        let mut cfg = AgentConfig::default_for_root(root.to_path_buf());
        cfg.active_dir = active_dir;
        cfg
    }

    fn seed_offset(root: &std::path::Path, offset: u64) {
        let offset_file = root.join("agent-work/log/.telegram-offset.txt");
        OffsetStore::save(&offset_file, offset).unwrap();
    }

    #[test]
    fn test_telegram_curl_specs_omit_bot_token_from_argv() {
        let secret = "123456:AAH_SECRET_BOT_TOKEN_987654";
        let payload = r#"{"chat_id":"123","text":"hello","parse_mode":"HTML"}"#;

        let specs = [
            build_send_message_spec(secret, payload).unwrap(),
            build_get_updates_spec(secret, Some(42), 30).unwrap(),
            build_get_me_spec(secret).unwrap(),
        ];

        for spec in &specs {
            let args_joined: Vec<String> = spec
                .args_slice()
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            assert!(
                args_joined.iter().all(|arg| !arg.contains(secret)),
                "bot token leaked into curl argv: {:?}",
                args_joined
            );
            assert!(
                args_joined.windows(2).any(|w| w == ["--config", "-"]),
                "expected --config - in curl argv: {:?}",
                args_joined
            );
            let stdin = String::from_utf8(spec.stdin_bytes().unwrap().to_vec()).unwrap();
            assert!(stdin.starts_with("url = \"https://api.telegram.org/bot"));
            assert!(stdin.contains(secret));
            assert!(stdin.ends_with("\"\n"));
        }
    }

    #[test]
    fn test_telegram_token_validation_escaping_and_redaction() {
        assert!(build_get_me_spec("").is_err());
        assert!(build_get_me_spec("   ").is_err());
        assert!(build_get_me_spec("bad\ntoken").is_err());
        assert!(build_get_me_spec("bad\rtoken").is_err());
        assert!(build_get_me_spec("bad\0token").is_err());

        let escaped =
            String::from_utf8(format_curl_url_config(r#"https://example/bot"a\b"/getMe"#)).unwrap();
        assert_eq!(
            escaped,
            "url = \"https://example/bot\\\"a\\\\b\\\"/getMe\"\n"
        );

        let scrubbed = redact_token(
            "curl failed for https://api.telegram.org/botSUPERSECRET/getMe",
            "SUPERSECRET",
        );
        assert!(!scrubbed.contains("SUPERSECRET"));
        assert!(scrubbed.contains("[REDACTED]"));
    }

    #[test]
    fn test_telegram_listen_rejects_foreign_and_missing_chat_without_mutating_queue() {
        let tmp = tempdir().unwrap();
        let cfg = test_agent_config(tmp.path());
        seed_offset(tmp.path(), 100);

        let index_path = cfg.active_dir.join("index.json");
        TaskQueue::save_index(&index_path, &[]).unwrap();

        let existing_task_dir = cfg.active_dir.join("T1-existing");
        fs::create_dir_all(&existing_task_dir).unwrap();
        fs::write(existing_task_dir.join(".waiting-answer"), "Pick option").unwrap();

        let transport = MockTelegramTransport::with_updates(vec![
            TelegramUpdate {
                update_id: 100,
                message: Some(TelegramIncomingMessage {
                    message_id: 1,
                    chat: Some(TelegramChat { id: 999999 }),
                    text: Some("Create malicious task from stranger".to_string()),
                }),
            },
            TelegramUpdate {
                update_id: 101,
                message: Some(TelegramIncomingMessage {
                    message_id: 2,
                    chat: None,
                    text: Some("T1: injected answer without chat metadata".to_string()),
                }),
            },
        ]);

        let telegram_cfg = TelegramConfig::new("SECRET_TOKEN_ABC", "12345", None, 3000);
        let sink = BufferSink::new();
        let control_plane = std::sync::Arc::new(dusky_core::LocalControlPlane::new(
            &cfg.repo_root,
            &cfg.active_dir,
            None,
        ));
        run_telegram_listen_with_config(
            &cfg,
            control_plane,
            &telegram_cfg,
            &transport,
            1,
            true,
            false,
            &sink,
        )
        .unwrap();

        assert!(TaskQueue::load_index(&index_path).unwrap().is_empty());
        assert!(!existing_task_dir.join(".answer").exists());
        assert!(transport.sent_messages().is_empty());
        assert_eq!(
            OffsetStore::load(&tmp.path().join("agent-work/log/.telegram-offset.txt")),
            Some(102)
        );

        let err_log = sink.err_lines().join("\n");
        assert!(err_log.contains("Ignoring Telegram update 100"));
        assert!(err_log.contains("Ignoring Telegram update 101"));
        assert!(!err_log.contains("Create malicious task"));
        assert!(!err_log.contains("injected answer"));
        assert!(!err_log.contains("SECRET_TOKEN_ABC"));
    }

    #[test]
    fn test_telegram_listen_processes_authorised_positive_and_negative_chat_ids() {
        for chat_id in [123456789_i64, -1001234567890_i64] {
            let tmp = tempdir().unwrap();
            let cfg = test_agent_config(tmp.path());
            seed_offset(tmp.path(), 50);

            let transport = MockTelegramTransport::with_updates(vec![
                TelegramUpdate {
                    update_id: 50,
                    message: Some(TelegramIncomingMessage {
                        message_id: 10,
                        chat: Some(TelegramChat { id: chat_id + 1 }),
                        text: Some("Unauthorised noise".to_string()),
                    }),
                },
                TelegramUpdate {
                    update_id: 51,
                    message: Some(TelegramIncomingMessage {
                        message_id: 11,
                        chat: Some(TelegramChat { id: chat_id }),
                        text: Some("Add Prometheus health metrics".to_string()),
                    }),
                },
            ]);

            let telegram_cfg = TelegramConfig::new("BOT_SECRET", chat_id.to_string(), None, 3000);
            let sink = BufferSink::new();
            let control_plane = std::sync::Arc::new(dusky_core::LocalControlPlane::new(
                &cfg.repo_root,
                &cfg.active_dir,
                None,
            ));
            run_telegram_listen_with_config(
                &cfg,
                control_plane,
                &telegram_cfg,
                &transport,
                1,
                true,
                false,
                &sink,
            )
            .unwrap();

            let tasks = TaskQueue::load_index(&cfg.active_dir.join("index.json")).unwrap();
            assert_eq!(tasks.len(), 1);
            assert_eq!(tasks[0].code.as_str(), "T1");
            assert_eq!(transport.sent_messages().len(), 1);
            assert_eq!(transport.sent_messages()[0].chat_id, chat_id.to_string());
            assert_eq!(
                OffsetStore::load(&tmp.path().join("agent-work/log/.telegram-offset.txt")),
                Some(52)
            );
        }
    }

    #[test]
    fn test_telegram_listen_fails_closed_on_invalid_startup_credentials() {
        let tmp = tempdir().unwrap();
        let cfg = test_agent_config(tmp.path());
        let transport = MockTelegramTransport::new();

        for (token, chat_id) in [("", "12345"), ("valid", ""), ("valid", "@channelname")] {
            let telegram_cfg = TelegramConfig::new(token, chat_id, None, 3000);
            let sink = BufferSink::new();
            let control_plane = std::sync::Arc::new(dusky_core::LocalControlPlane::new(
                &cfg.repo_root,
                &cfg.active_dir,
                None,
            ));
            let res = run_telegram_listen_with_config(
                &cfg,
                control_plane,
                &telegram_cfg,
                &transport,
                1,
                true,
                false,
                &sink,
            );
            assert!(
                res.is_err(),
                "expected startup rejection for ({token:?}, {chat_id:?})"
            );
        }
    }
}
