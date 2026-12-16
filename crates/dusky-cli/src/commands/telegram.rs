//! Telegram `listen` / `notify` and curl-backed transport (T347).

use crate::runner::{CommandSpec, ProcessRunner};
use dusky_core::config::AgentConfig;
use dusky_core::error::{OrchestratorError, Result};
use dusky_core::telegram::{
    format_telegram_notification, IntakeEngine, OffsetStore, TelegramConfig, TelegramGetMeResponse,
    TelegramMessagePayload, TelegramTransport, TelegramUpdate, TelegramUpdatesResponse,
    TelegramUser,
};
use dusky_core::traits::{Clock, OutputSink, SystemClock};
use std::time::Duration;

pub(crate) struct ProcessRunnerTelegramTransport;

impl TelegramTransport for ProcessRunnerTelegramTransport {
    fn send_message(&self, token: &str, payload: &TelegramMessagePayload) -> Result<()> {
        let url = format!("https://api.telegram.org/bot{}/sendMessage", token);
        let json_body =
            serde_json::to_string(payload).map_err(|e| OrchestratorError::JsonParse {
                context: "serializing telegram message payload".to_string(),
                source: e,
            })?;

        let mut spec = CommandSpec::new("curl");
        spec.args([
            "-sf",
            "-X",
            "POST",
            &url,
            "-H",
            "Content-Type: application/json",
            "-d",
            &json_body,
        ]);
        spec.timeout(Duration::from_secs(15));

        match ProcessRunner::run(&spec) {
            Ok(out) if out.status.success() => Ok(()),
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
                Err(OrchestratorError::Telegram(format!(
                    "curl error (status {}): {}{}",
                    out.status,
                    stderr.trim(),
                    trunc
                )))
            }
            Err(e) => Err(OrchestratorError::Telegram(format!(
                "failed to execute curl: {}",
                e
            ))),
        }
    }

    fn get_updates(
        &self,
        token: &str,
        offset: Option<u64>,
        timeout_secs: u64,
    ) -> Result<Vec<TelegramUpdate>> {
        let mut url = format!(
            "https://api.telegram.org/bot{}/getUpdates?timeout={}",
            token, timeout_secs
        );
        if let Some(off) = offset {
            url.push_str(&format!("&offset={}", off));
        }

        let mut spec = CommandSpec::new("curl");
        spec.args(["-sf", &url]);
        spec.timeout(Duration::from_secs(timeout_secs.saturating_add(15)));

        let out = match ProcessRunner::run(&spec) {
            Ok(out) if out.status.success() => out,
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
                return Err(OrchestratorError::Telegram(format!(
                    "curl error (status {}): {}{}",
                    out.status,
                    stderr.trim(),
                    trunc
                )));
            }
            Err(e) => {
                return Err(OrchestratorError::Telegram(format!(
                    "failed to execute curl: {}",
                    e
                )))
            }
        };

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
        let url = format!("https://api.telegram.org/bot{}/getMe", token);
        let mut spec = CommandSpec::new("curl");
        spec.args(["-sf", &url]);
        spec.timeout(Duration::from_secs(10));

        let out = match ProcessRunner::run(&spec) {
            Ok(out) if out.status.success() => out,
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
                return Err(OrchestratorError::Telegram(format!(
                    "curl error (status {}): {}{}",
                    out.status,
                    stderr.trim(),
                    trunc
                )));
            }
            Err(e) => {
                return Err(OrchestratorError::Telegram(format!(
                    "failed to execute curl: {}",
                    e
                )));
            }
        };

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

    let offset_file = config.repo_root.join("agent-work/log/.telegram-offset.txt");
    let mut current_offset = OffsetStore::load(&offset_file);

    let index_path = config.active_dir.join("index.json");
    let engine = IntakeEngine::new(&index_path, &config.active_dir).with_custom_parser(|msg| {
        dusky_core::telegram::parse_intake_proposal(Some(call_local_chat_llm), msg)
    });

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
    timeout_secs: u64,
    once: bool,
    sink: &dyn OutputSink,
) {
    let transport = ProcessRunnerTelegramTransport;
    if let Err(e) = run_telegram_listen(config, &transport, timeout_secs, once, sink) {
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
