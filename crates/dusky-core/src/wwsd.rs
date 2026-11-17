//! Global "What Would Self Do?" (WWSD) preference store (`~/.dusky/wwsd`).
//!
//! Stores promoted operator decisions and standing guidance in a human-readable
//! Markdown file with owner-only (`0600`) permissions and atomic replacement.
//! Tests may override the target path via `DUSKY_WWSD_PATH` so the user's real
//! `~/.dusky/wwsd` is never touched.

use crate::error::{OrchestratorError, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Maximum WWSD file size read into memory (1 MiB).
const MAX_WWSD_FILE_BYTES: u64 = 1024 * 1024;
const WWSD_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
static WWSD_PROCESS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static WWSD_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Environment variable overriding the default `~/.dusky/wwsd` file path.
pub const WWSD_PATH_ENV: &str = "DUSKY_WWSD_PATH";

/// Maximum UTF-8 byte length injected from `~/.dusky/wwsd` into a stage prompt.
pub const MAX_WWSD_PROMPT_BYTES: usize = 8192;

const WWSD_HEADER: &str = "\
# What Would Self Do? (WWSD)

Standing operator preferences and promoted decisions applied automatically to Dusky agent prompts.
";

/// A single promoted entry recorded in the WWSD file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WwsdEntry {
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    pub decision: String,
}

/// Result returned when promoting a decision into WWSD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WwsdPromoteOutcome {
    pub path: PathBuf,
    pub already_present: bool,
}

/// Resolve the active WWSD path: `DUSKY_WWSD_PATH` if set and non-empty,
/// otherwise `$HOME/.dusky/wwsd` (or `%USERPROFILE%\.dusky\wwsd`).
pub fn resolve_wwsd_path() -> Option<PathBuf> {
    if let Ok(override_path) = std::env::var(WWSD_PATH_ENV) {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    let home = std::env::var("HOME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            std::env::var("USERPROFILE")
                .ok()
                .filter(|v| !v.trim().is_empty())
        })?;
    Some(PathBuf::from(home).join(".dusky").join("wwsd"))
}

fn io_err(path: &Path, source: std::io::Error) -> OrchestratorError {
    OrchestratorError::Io {
        context: path.display().to_string(),
        source,
    }
}

fn ensure_not_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(io_err(
                    path,
                    std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!("Refusing to access symlinked WWSD path: {}", path.display()),
                    ),
                ));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_err(path, e)),
    }
}

struct WwsdLockGuard {
    _lock: crate::file_lock::FileLockGuard,
}

impl WwsdLockGuard {
    fn acquire(wwsd_path: &Path) -> Result<Self> {
        let parent = wwsd_path.parent().unwrap_or_else(|| Path::new("."));
        let file_name = wwsd_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("wwsd");
        let lock_path = parent.join(format!(".{file_name}.lock"));
        ensure_not_symlink(&lock_path)?;

        let mut opts = OpenOptions::new();
        opts.create(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(&lock_path).map_err(|e| io_err(&lock_path, e))?;
        let _lock = crate::file_lock::FileLockGuard::acquire_exclusive(
            file,
            WWSD_LOCK_TIMEOUT,
            Duration::from_millis(10),
        )
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut {
                io_err(
                    &lock_path,
                    std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "Timed out waiting for WWSD lock",
                    ),
                )
            } else {
                io_err(&lock_path, e)
            }
        })?;
        Ok(Self { _lock })
    }
}

fn normalise_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalise_key(question: Option<&str>, decision: &str) -> (String, String) {
    let q = question
        .map(normalise_line)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let d = normalise_line(decision).to_ascii_lowercase();
    (q, d)
}

/// Parse structured entries from a WWSD Markdown document.
pub fn parse_wwsd_entries(content: &str) -> Vec<WwsdEntry> {
    let mut entries = Vec::new();
    let mut current: Option<WwsdEntry> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("## ") {
            if let Some(prev) = current.take() {
                if !prev.decision.trim().is_empty() {
                    entries.push(prev);
                }
            }
            let (timestamp, task_code) = if let Some((ts, tail)) = rest.split_once(" [") {
                let code = tail.trim_end_matches(']').trim();
                let code_opt = if code.is_empty() {
                    None
                } else {
                    Some(code.to_string())
                };
                (ts.trim().to_string(), code_opt)
            } else {
                (rest.trim().to_string(), None)
            };
            current = Some(WwsdEntry {
                timestamp,
                task_code,
                question: None,
                decision: String::new(),
            });
            continue;
        }

        if let Some(ref mut entry) = current {
            if let Some(q) = line.strip_prefix("- **Question:**") {
                let trimmed = q.trim();
                if !trimmed.is_empty() {
                    entry.question = Some(trimmed.to_string());
                }
            } else if let Some(d) = line.strip_prefix("- **Decision:**") {
                entry.decision = d.trim().to_string();
            }
        }
    }

    if let Some(prev) = current {
        if !prev.decision.trim().is_empty() {
            entries.push(prev);
        }
    }

    entries
}

/// Check whether a question/decision pair is already recorded in `entries`.
pub fn is_decision_promoted(entries: &[WwsdEntry], question: Option<&str>, decision: &str) -> bool {
    let target_decision = normalise_line(decision).to_ascii_lowercase();
    if target_decision.is_empty() {
        return false;
    }
    let target_question = question
        .map(normalise_line)
        .unwrap_or_default()
        .to_ascii_lowercase();

    let direct = entries.iter().any(|entry| {
        let entry_decision = normalise_line(&entry.decision).to_ascii_lowercase();
        if entry_decision != target_decision {
            return false;
        }
        if target_question.is_empty() {
            true
        } else {
            let entry_question = entry
                .question
                .as_deref()
                .map(normalise_line)
                .unwrap_or_default()
                .to_ascii_lowercase();
            entry_question.is_empty() || entry_question == target_question
        }
    });
    if direct {
        return true;
    }
    let synth = synthesize_wwsd_principle(question, decision, None);
    let synth_decision = normalise_line(&synth.principle).to_ascii_lowercase();
    if synth_decision.is_empty() {
        return false;
    }
    entries
        .iter()
        .any(|entry| normalise_line(&entry.decision).to_ascii_lowercase() == synth_decision)
}

/// Read the raw WWSD file content from `path` (if present, regular file, and non-symlink).
pub fn read_wwsd_file(path: &Path) -> Result<Option<String>> {
    let sym_meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_err(path, e)),
    };
    if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
        return Err(io_err(
            path,
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to access non-regular WWSD path: {}",
                    path.display()
                ),
            ),
        ));
    }
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_err(path, e)),
    };
    let fd_meta = file.metadata().map_err(|e| io_err(path, e))?;
    if !fd_meta.is_file() {
        return Err(io_err(
            path,
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to access non-regular WWSD file: {}",
                    path.display()
                ),
            ),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if sym_meta.dev() != fd_meta.dev() || sym_meta.ino() != fd_meta.ino() {
            return Err(io_err(
                path,
                std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!(
                        "WWSD path changed concurrently during open: {}",
                        path.display()
                    ),
                ),
            ));
        }
    }
    let mut content = String::new();
    file.take(MAX_WWSD_FILE_BYTES)
        .read_to_string(&mut content)
        .map_err(|e| io_err(path, e))?;
    Ok(Some(content))
}

/// Load standing WWSD guidance from `path`, safely bounded to `MAX_WWSD_PROMPT_BYTES`.
pub fn load_wwsd_guidance_from_path(path: &Path) -> Option<String> {
    let raw = read_wwsd_file(path).ok()??;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() <= MAX_WWSD_PROMPT_BYTES {
        return Some(trimmed.to_string());
    }
    let mut end = MAX_WWSD_PROMPT_BYTES;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    let mut bounded = trimmed[..end].trim_end().to_string();
    bounded.push_str("\n\n[WWSD guidance truncated to prompt budget]");
    Some(bounded)
}

/// Load standing WWSD guidance from the default WWSD path (`DUSKY_WWSD_PATH` or `~/.dusky/wwsd`).
pub fn load_default_wwsd_guidance() -> Option<String> {
    let path = resolve_wwsd_path()?;
    load_wwsd_guidance_from_path(&path)
}

/// Load parsed entries from the default WWSD path (returns empty vector if absent/unreadable).
pub fn load_default_wwsd_entries() -> Vec<WwsdEntry> {
    resolve_wwsd_path()
        .and_then(|path| read_wwsd_file(&path).ok().flatten())
        .map(|content| parse_wwsd_entries(&content))
        .unwrap_or_default()
}

/// Atomically append a promoted decision to the WWSD file at `path` with `0600` permissions.
pub fn promote_to_wwsd_at(path: &Path, entry: &WwsdEntry) -> Result<WwsdPromoteOutcome> {
    let decision_norm = normalise_line(&entry.decision);
    if decision_norm.is_empty() {
        return Err(OrchestratorError::TaskInputInvalid {
            path: path.to_path_buf(),
            reason: "WWSD decision must not be empty".to_string(),
        });
    }

    let _proc_guard = WWSD_PROCESS_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            ensure_not_symlink(parent)?;
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| io_err(parent, e))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
                }
            }
        }
    }

    let _file_lock = WwsdLockGuard::acquire(path)?;
    ensure_not_symlink(path)?;

    let existing = read_wwsd_file(path)?.unwrap_or_default();
    let parsed = parse_wwsd_entries(&existing);
    let candidate_key = normalise_key(entry.question.as_deref(), &decision_norm);
    if parsed.iter().any(|e| {
        normalise_key(e.question.as_deref(), &e.decision) == candidate_key
            || (candidate_key.0.is_empty()
                && normalise_line(&e.decision).eq_ignore_ascii_case(&decision_norm))
    }) {
        return Ok(WwsdPromoteOutcome {
            path: path.to_path_buf(),
            already_present: true,
        });
    }

    let mut next_content = if existing.trim().is_empty() {
        WWSD_HEADER.to_string()
    } else {
        let mut s = existing.trim_end().to_string();
        s.push('\n');
        s
    };

    let ts = normalise_line(&entry.timestamp);
    let heading_ts = if ts.is_empty() {
        "recorded".to_string()
    } else {
        ts
    };
    let heading = match entry
        .task_code
        .as_deref()
        .map(normalise_line)
        .filter(|s| !s.is_empty())
    {
        Some(code) => format!("\n## {heading_ts} [{code}]\n"),
        None => format!("\n## {heading_ts}\n"),
    };
    next_content.push_str(&heading);

    if let Some(q) = entry
        .question
        .as_deref()
        .map(normalise_line)
        .filter(|s| !s.is_empty())
    {
        next_content.push_str(&format!("- **Question:** {q}\n"));
    }
    next_content.push_str(&format!("- **Decision:** {decision_norm}\n"));

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = WWSD_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".wwsd.tmp.{}.{}.{}", std::process::id(), nanos, seq);
    let tmp_path = parent.join(tmp_name);

    {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path).map_err(|e| io_err(&tmp_path, e))?;
        file.write_all(next_content.as_bytes())
            .map_err(|e| io_err(&tmp_path, e))?;
        file.sync_all().map_err(|e| io_err(&tmp_path, e))?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_err(path, err));
    }

    Ok(WwsdPromoteOutcome {
        path: path.to_path_buf(),
        already_present: false,
    })
}

/// Repo-local WWSD file beside the active queue log (`<active_dir>/wwsd`).
pub fn resolve_repo_wwsd_path(active_dir: &Path) -> PathBuf {
    active_dir.join("wwsd")
}

/// Lightweight synthesis output before persisting an operator decision to WWSD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WwsdSynthesis {
    pub principle: String,
    pub generalizable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caution: Option<String>,
}

fn strip_task_references(text: &str, task_code: Option<&str>) -> String {
    let mut out = text.trim().to_string();
    if let Some(code) = task_code.map(str::trim).filter(|c| !c.is_empty()) {
        for variant in [code, &code.to_ascii_uppercase(), &code.to_ascii_lowercase()] {
            out = out.replace(&format!("[{variant}]"), "");
            out = out.replace(&format!("{variant}:"), "");
            out = out.replace(&format!("{variant} —"), "");
            out = out.replace(&format!("{variant} -"), "");
        }
    }
    let mut cleaned = String::new();
    let mut uppercase_run = String::new();
    for ch in out.chars() {
        if ch == 'T' && uppercase_run.is_empty() {
            uppercase_run.push(ch);
            continue;
        }
        if !uppercase_run.is_empty() {
            if ch.is_ascii_digit() {
                uppercase_run.push(ch);
                continue;
            }
            if uppercase_run.len() > 1 && uppercase_run.chars().skip(1).all(|c| c.is_ascii_digit())
            {
                uppercase_run.clear();
                if ch.is_whitespace() || matches!(ch, ':' | '-' | '—' | ',' | '.') {
                    continue;
                }
            } else {
                cleaned.push_str(&uppercase_run);
            }
            uppercase_run.clear();
        }
        cleaned.push(ch);
    }
    if !uppercase_run.is_empty()
        && uppercase_run.len() > 1
        && uppercase_run.chars().skip(1).all(|c| c.is_ascii_digit())
    {
        // drop trailing task code fragment
    } else {
        cleaned.push_str(&uppercase_run);
    }
    normalise_line(&cleaned)
}

/// Distil task-bound Q&A into a concise reusable principle and flag low-confidence cases.
pub fn synthesize_wwsd_principle(
    question: Option<&str>,
    decision: &str,
    task_code: Option<&str>,
) -> WwsdSynthesis {
    let decision_clean = strip_task_references(decision, task_code);
    let question_clean = question
        .map(|q| strip_task_references(q, task_code))
        .filter(|s| !s.is_empty());

    let decision_lower = decision_clean.to_ascii_lowercase();
    let mut task_bound = false;
    if let Some(code) = task_code.map(str::trim).filter(|c| !c.is_empty()) {
        if decision
            .to_ascii_lowercase()
            .contains(&code.to_ascii_lowercase())
        {
            task_bound = true;
        }
    }
    if decision_lower.len() < 12 {
        task_bound = true;
    }
    if decision_lower.starts_with("go with ")
        || decision_lower.starts_with("pick ")
        || decision_lower == "a"
        || decision_lower == "b"
    {
        task_bound = true;
    }
    if decision.chars().filter(|c| c.is_ascii_digit()).count() > 0
        && decision.contains('T')
        && task_code.is_some()
    {
        task_bound = true;
    }

    let principle = if let Some(q) = question_clean.as_deref() {
        let q_norm = q.trim_end_matches(['?', '.', ' ']);
        let q_lower = q_norm.to_ascii_lowercase();
        if q_lower.starts_with("should ") {
            let rest = q_norm
                .split_once(' ')
                .map(|(_, tail)| tail.trim())
                .unwrap_or(q_norm);
            format!("When deciding whether {rest}, prefer {decision_clean}.")
        } else if q_lower.starts_with("which ") || q_lower.contains(" or ") {
            format!("When choosing among options ({q_norm}), prefer {decision_clean}.")
        } else {
            format!("When {q_norm}, prefer {decision_clean}.")
        }
    } else {
        decision_clean.clone()
    };

    let generalizable = !task_bound
        && principle.len() >= 24
        && !principle.split_whitespace().any(|w| {
            w.len() > 1 && w.starts_with('T') && w[1..].chars().all(|c| c.is_ascii_digit())
        });

    let caution = if generalizable {
        None
    } else {
        Some(
            "This decision looks task-specific. Edit the principle or keep it repo-scoped only."
                .to_string(),
        )
    };

    WwsdSynthesis {
        principle,
        generalizable,
        caution,
    }
}

/// Promote a decision into the default WWSD file (`DUSKY_WWSD_PATH` or `~/.dusky/wwsd`).
pub fn promote_to_default_wwsd(entry: &WwsdEntry) -> Result<WwsdPromoteOutcome> {
    let path = resolve_wwsd_path().ok_or_else(|| {
        OrchestratorError::Server(
            "Unable to resolve ~/.dusky/wwsd path (HOME is unset)".to_string(),
        )
    })?;
    promote_to_wwsd_at(&path, entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_t357_wwsd_synthesis_strips_task_codes_and_flags_task_bound() {
        let syn = synthesize_wwsd_principle(
            Some("T312: Pick approach A or B?"),
            "T312: go with A",
            Some("T312"),
        );
        assert!(!syn.generalizable);
        assert!(syn.caution.is_some());
        assert!(!syn.principle.contains("T312"));
        assert!(syn.principle.to_ascii_lowercase().contains("prefer"));

        let good = synthesize_wwsd_principle(
            Some("Should API errors return structured JSON?"),
            "Always return structured JSON error objects with stable fields.",
            Some("T1"),
        );
        assert!(good.generalizable);
        assert!(good.principle.contains("structured JSON"));
    }

    #[test]
    fn test_t286_wwsd_atomic_promote_permissions_and_deduplication() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let wwsd_path = dir.path().join(".dusky").join("wwsd");

        let entry = WwsdEntry {
            timestamp: "2026-12-16T14:30:00Z".to_string(),
            task_code: Some("T286".to_string()),
            question: Some("Which database mode should be preferred?".to_string()),
            decision: "Always enable SQLite WAL mode with strict foreign keys.".to_string(),
        };

        let first = promote_to_wwsd_at(&wwsd_path, &entry).expect("first promote");
        assert!(!first.already_present);
        assert!(wwsd_path.is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&wwsd_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "WWSD file must have owner-only 0600 mode");
        }

        // Duplicate promotion is idempotent
        let second = promote_to_wwsd_at(&wwsd_path, &entry).expect("second promote");
        assert!(second.already_present);

        let raw = read_wwsd_file(&wwsd_path).unwrap().unwrap();
        assert!(raw.contains("# What Would Self Do? (WWSD)"));
        let parsed = parse_wwsd_entries(&raw);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].task_code.as_deref(), Some("T286"));
        assert_eq!(
            parsed[0].question.as_deref(),
            Some("Which database mode should be preferred?")
        );
        assert!(is_decision_promoted(
            &parsed,
            Some("Which database mode should be preferred?"),
            "Always enable SQLite WAL mode with strict foreign keys."
        ));
    }

    #[test]
    fn test_t286_wwsd_bounds_large_guidance_and_rejects_symlinks() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let big_path = dir.path().join("wwsd");
        let huge = "Prefer concise Australian English.\n".repeat(400);
        fs::write(&big_path, &huge).unwrap();

        let loaded = load_wwsd_guidance_from_path(&big_path).expect("load bounded guidance");
        assert!(loaded.contains("[WWSD guidance truncated to prompt budget]"));
        assert!(loaded.len() <= MAX_WWSD_PROMPT_BYTES + 64);

        #[cfg(unix)]
        {
            let target = dir.path().join("real-target");
            fs::write(&target, "secret").unwrap();
            let link = dir.path().join("symlink-wwsd");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let err = promote_to_wwsd_at(
                &link,
                &WwsdEntry {
                    timestamp: "2026-12-16T14:30:00Z".to_string(),
                    task_code: None,
                    question: None,
                    decision: "Should fail".to_string(),
                },
            );
            assert!(err.is_err(), "symlink WWSD path must be rejected");
        }
    }

    #[test]
    fn test_wave1_concurrent_wwsd_promotions_preserve_all_entries() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let wwsd_path = dir.path().join(".dusky").join("wwsd");

        let handles: Vec<_> = (0..8)
            .map(|i| {
                let p = wwsd_path.clone();
                std::thread::spawn(move || {
                    promote_to_wwsd_at(
                        &p,
                        &WwsdEntry {
                            timestamp: format!("2026-12-17T00:00:0{i}Z"),
                            task_code: Some(format!("T{i}")),
                            question: Some(format!("Question {i}?")),
                            decision: format!("Decision number {i}"),
                        },
                    )
                    .expect("concurrent WWSD promote must succeed");
                })
            })
            .collect();

        for h in handles {
            h.join().expect("thread join");
        }

        let content = read_wwsd_file(&wwsd_path).unwrap().unwrap();
        let entries = parse_wwsd_entries(&content);
        assert_eq!(entries.len(), 8, "all 8 concurrent promotions must survive");
        for i in 0..8 {
            assert!(is_decision_promoted(
                &entries,
                Some(&format!("Question {i}?")),
                &format!("Decision number {i}")
            ));
        }
    }
}
