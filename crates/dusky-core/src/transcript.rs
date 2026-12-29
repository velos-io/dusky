pub const TRANSCRIPT_LIMIT_BYTES: usize = 64 * 1024;
const STDOUT_BUDGET: usize = 28 * 1024;
const STDERR_BUDGET: usize = 28 * 1024;
const NOTE_BUDGET: usize = 4 * 1024;
const TRUNCATION_MARKER: &str = "[output truncated]";

#[derive(Debug, Default, Clone)]
struct Attempt {
    description: String,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    stdout_discarded_bytes: u64,
    stderr_discarded_bytes: u64,
    notes: String,
}

#[derive(Debug, Default, Clone)]
pub struct PhaseTranscript {
    attempts: Vec<Attempt>,
    stdout_used: usize,
    stderr_used: usize,
    notes_used: usize,
    truncated: bool,
    token_usage: crate::provider::TokenUsage,
    executing_provider: Option<String>,
    executing_model: Option<String>,
}

fn clip(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn take_within(budget: usize, used: &mut usize, text: &str, truncated: &mut bool) -> String {
    let remaining = budget.saturating_sub(*used);
    let kept = clip(text, remaining);
    if kept.len() < text.len() {
        *truncated = true;
    }
    *used += kept.len();
    kept.to_string()
}

fn append_stream_section(out: &mut String, label: &str, content: &str, discarded_bytes: u64) {
    if content.is_empty() && discarded_bytes == 0 {
        return;
    }
    if discarded_bytes > 0 {
        out.push_str(&format!(
            "--- {label} (capture truncated: {discarded_bytes} bytes discarded) ---\n"
        ));
    } else {
        out.push_str(&format!("--- {label} ---\n"));
    }
    if !content.is_empty() {
        out.push_str(content);
        if !content.ends_with('\n') {
            out.push('\n');
        }
    }
}

fn enforce_transcript_cap(rendered: String) -> String {
    let reserve = TRUNCATION_MARKER.len() + 1;
    if rendered.len() <= TRANSCRIPT_LIMIT_BYTES {
        return rendered;
    }
    let mut cut = clip(&rendered, TRANSCRIPT_LIMIT_BYTES - reserve).to_string();
    cut.push_str(TRUNCATION_MARKER);
    cut.push('\n');
    cut
}

impl PhaseTranscript {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_unavailable(&self) -> bool {
        self.attempts.is_empty()
    }

    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    pub fn record_token_usage(&mut self, usage: &crate::provider::TokenUsage) {
        if !usage.is_empty() || usage.model.is_some() {
            self.token_usage.merge_add(usage);
        }
    }

    pub fn token_usage(&self) -> &crate::provider::TokenUsage {
        &self.token_usage
    }

    pub fn record_agent(&mut self, provider: &str, model: Option<&str>) {
        let clean_provider = provider.trim();
        if !clean_provider.is_empty() {
            if self.executing_provider.as_deref() != Some(clean_provider) {
                self.executing_model = None;
            }
            self.executing_provider = Some(clean_provider.to_string());
        }
        if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
            self.executing_model = Some(m.to_string());
        }
    }

    pub fn executing_provider(&self) -> Option<&str> {
        self.executing_provider.as_deref()
    }

    pub fn executing_model(&self) -> Option<&str> {
        self.executing_model
            .as_deref()
            .or(self.token_usage.model.as_deref())
    }

    pub fn record_attempt(&mut self, description: &str, stdout: &[u8], stderr: &[u8], exit: i32) {
        self.record_attempt_with_truncation(description, stdout, stderr, exit, 0, 0);
    }

    pub fn record_attempt_with_truncation(
        &mut self,
        description: &str,
        stdout: &[u8],
        stderr: &[u8],
        exit: i32,
        stdout_discarded_bytes: u64,
        stderr_discarded_bytes: u64,
    ) {
        let out = String::from_utf8_lossy(stdout);
        let err = String::from_utf8_lossy(stderr);
        let stdout = take_within(
            STDOUT_BUDGET,
            &mut self.stdout_used,
            &out,
            &mut self.truncated,
        );
        let stderr = take_within(
            STDERR_BUDGET,
            &mut self.stderr_used,
            &err,
            &mut self.truncated,
        );
        if stdout_discarded_bytes > 0 || stderr_discarded_bytes > 0 {
            self.truncated = true;
        }
        self.attempts.push(Attempt {
            description: description.to_string(),
            exit_code: Some(exit),
            stdout,
            stderr,
            stdout_discarded_bytes,
            stderr_discarded_bytes,
            notes: String::new(),
        });
    }

    pub fn record_unavailable_attempt(&mut self, description: &str, diagnostic: &str) {
        let notes = take_within(
            NOTE_BUDGET,
            &mut self.notes_used,
            &format!("stream capture unavailable: {diagnostic}"),
            &mut self.truncated,
        );
        self.attempts.push(Attempt {
            description: description.to_string(),
            exit_code: None,
            notes,
            ..Attempt::default()
        });
    }

    pub fn render(&self) -> Option<String> {
        if self.attempts.is_empty() {
            return None;
        }
        if self.attempts.iter().all(|a| {
            a.stdout.is_empty()
                && a.stderr.is_empty()
                && a.notes.is_empty()
                && a.stdout_discarded_bytes == 0
                && a.stderr_discarded_bytes == 0
        }) {
            return Some(String::new());
        }
        let mut out = String::new();
        for (idx, attempt) in self.attempts.iter().enumerate() {
            out.push_str(&format!("=== attempt {}: {}", idx + 1, attempt.description));
            if let Some(code) = attempt.exit_code {
                out.push_str(&format!(" (exit {code})"));
            }
            out.push_str(" ===\n");
            append_stream_section(
                &mut out,
                "stdout",
                &attempt.stdout,
                attempt.stdout_discarded_bytes,
            );
            append_stream_section(
                &mut out,
                "stderr",
                &attempt.stderr,
                attempt.stderr_discarded_bytes,
            );
            if !attempt.notes.is_empty() {
                out.push_str("--- note ---\n");
                out.push_str(&attempt.notes);
                out.push('\n');
            }
        }
        if self.truncated {
            out.push_str(TRUNCATION_MARKER);
            out.push('\n');
        }
        Some(enforce_transcript_cap(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unavailable_vs_empty_vs_content() {
        let mut t = PhaseTranscript::new();
        assert!(t.is_unavailable());
        assert_eq!(t.render(), None);
        t.record_attempt("quiet", b"", b"", 0);
        assert_eq!(t.render(), Some(String::new()));
        t.record_attempt("loud", b"out-marker", b"err-marker", 1);
        let r = t.render().unwrap();
        assert!(r.contains("--- stdout ---\nout-marker"));
        assert!(r.contains("--- stderr ---\nerr-marker"));
        assert!(r.contains("(exit 1)"));
    }

    #[test]
    fn test_fallback_attempts_are_ordered_and_attributed() {
        let mut t = PhaseTranscript::new();
        t.record_attempt("primary", b"p-out", b"p-err", 1);
        t.record_unavailable_attempt("fallback", "timed out after 5s");
        let r = t.render().unwrap();
        let p = r.find("attempt 1: primary").unwrap();
        let f = r.find("attempt 2: fallback").unwrap();
        assert!(p < f);
        assert!(r.contains("stream capture unavailable: timed out after 5s"));
    }

    #[test]
    fn test_truncation_keeps_stderr_visible_and_char_boundaries() {
        let mut t = PhaseTranscript::new();
        let big = "é".repeat(100 * 1024);
        t.record_attempt("noisy", big.as_bytes(), b"critical-error", 2);
        assert!(t.is_truncated());
        let r = t.render().unwrap();
        assert!(r.contains("critical-error"));
        assert!(r.ends_with("[output truncated]\n"));
        assert!(r.len() <= TRANSCRIPT_LIMIT_BYTES);
        assert!(std::str::from_utf8(r.as_bytes()).is_ok());
    }

    #[test]
    fn test_t278_transcript_labels_truncated_stdout_and_stderr_independently() {
        let mut t = PhaseTranscript::new();
        t.record_attempt_with_truncation("noisy-stdout", b"prefix-out", b"full-err", 0, 4096, 0);
        assert!(t.is_truncated());
        let rendered = t.render().unwrap();
        assert!(rendered.contains("--- stdout (capture truncated: 4096 bytes discarded) ---\n"));
        assert!(rendered.contains("prefix-out\n"));
        assert!(rendered.contains("--- stderr ---\nfull-err\n"));
        assert!(rendered.ends_with("[output truncated]\n"));

        let mut t_err = PhaseTranscript::new();
        t_err.record_attempt_with_truncation("noisy-stderr", b"ok", b"err-head", 1, 0, 8192);
        assert!(t_err.is_truncated());
        let rendered_err = t_err.render().unwrap();
        assert!(rendered_err.contains("--- stdout ---\nok\n"));
        assert!(rendered_err.contains("--- stderr (capture truncated: 8192 bytes discarded) ---\n"));
        assert!(rendered_err.ends_with("[output truncated]\n"));

        let mut t_zero = PhaseTranscript::new();
        t_zero.record_attempt_with_truncation("zero-retained", b"", b"", 0, 128, 64);
        assert!(t_zero.is_truncated());
        let rendered_zero = t_zero.render().unwrap();
        assert!(rendered_zero.contains("--- stdout (capture truncated: 128 bytes discarded) ---\n"));
        assert!(rendered_zero.contains("--- stderr (capture truncated: 64 bytes discarded) ---\n"));
        assert!(rendered_zero.len() <= TRANSCRIPT_LIMIT_BYTES);
    }

    #[test]
    fn test_phase_transcript_records_and_updates_executing_agent_on_fallback() {
        let mut t = PhaseTranscript::new();
        assert_eq!(t.executing_provider(), None);
        assert_eq!(t.executing_model(), None);

        t.record_agent("claude", Some("claude-sonnet-4"));
        assert_eq!(t.executing_provider(), Some("claude"));
        assert_eq!(t.executing_model(), Some("claude-sonnet-4"));

        t.record_agent("openai", Some("gpt-5"));
        assert_eq!(t.executing_provider(), Some("openai"));
        assert_eq!(t.executing_model(), Some("gpt-5"));

        t.record_agent("local", None);
        assert_eq!(t.executing_provider(), Some("local"));
        assert_eq!(t.executing_model(), None);
    }
}
