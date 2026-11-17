use crate::error::Result;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

/// Structured validation failure returned when parsing an ISO-8601 timestamp strictly.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TimestampParseError {
    #[error("invalid ISO-8601 timestamp format: {0}")]
    InvalidFormat(&'static str),

    #[error("invalid calendar date {year:04}-{month:02}-{day:02}")]
    InvalidDate { year: u32, month: u32, day: u32 },

    #[error("invalid wall-clock time {hour:02}:{minute:02}:{second:02}")]
    InvalidTime { hour: u32, minute: u32, second: u32 },

    #[error("invalid fractional seconds specification")]
    InvalidFractionalSeconds,

    #[error("missing or invalid timezone specifier: {0}")]
    InvalidTimezone(&'static str),

    #[error("timestamp precedes Unix epoch (1970-01-01T00:00:00Z)")]
    BeforeUnixEpoch,
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    let mut acc: u32 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add((b - b'0') as u32)?;
    }
    Some(acc)
}

/// Decoupled sink for emitting output lines without direct reliance on println/eprintln.
pub trait OutputSink: Send + Sync {
    fn write_line(&self, line: &str);
    fn write_err(&self, line: &str);
}

/// Decoupled Git repository inspector for commit evidence and workspace tree verification.
pub trait GitProvider: Send + Sync {
    fn current_short_head(&self, repo_root: &Path) -> Result<Option<String>>;
    fn commit_exists(&self, repo_root: &Path, commit_hash: &str) -> bool;

    /// Computes a deterministic fingerprint of the repository working tree
    /// (`HEAD`, staged diff, unstaged diff, and untracked files outside `exclude_dirs`).
    /// Returns `Ok(None)` when `repo_root` is not a git repository or unsupported by the provider.
    fn workspace_tree_fingerprint(
        &self,
        _repo_root: &Path,
        _exclude_dirs: &[&Path],
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// Returns `Ok(Some(true))` when the repository has uncommitted changes outside `exclude_dirs`,
    /// `Ok(Some(false))` when the working tree is clean, or `Ok(None)` when unsupported.
    fn has_working_tree_changes(
        &self,
        _repo_root: &Path,
        _exclude_dirs: &[&Path],
    ) -> Result<Option<bool>> {
        Ok(None)
    }
}

/// Minimal FIPS 180-4 SHA-256 hasher with zero external crate dependencies.
struct Sha256Hasher {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_bytes: u64,
}

impl Sha256Hasher {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buffer: [0u8; 64],
            buffer_len: 0,
            total_bytes: 0,
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (&k, &wi) in Self::K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.saturating_add(data.len() as u64);
        if self.buffer_len > 0 {
            let need = 64 - self.buffer_len;
            if data.len() < need {
                self.buffer[self.buffer_len..self.buffer_len + data.len()].copy_from_slice(data);
                self.buffer_len += data.len();
                return;
            }
            self.buffer[self.buffer_len..64].copy_from_slice(&data[..need]);
            let block = self.buffer;
            Self::compress(&mut self.state, &block);
            self.buffer_len = 0;
            data = &data[need..];
        }
        for chunk in data.chunks_exact(64) {
            let mut block = [0u8; 64];
            block.copy_from_slice(chunk);
            Self::compress(&mut self.state, &block);
        }
        let rem = data.chunks_exact(64).remainder();
        if !rem.is_empty() {
            self.buffer[..rem.len()].copy_from_slice(rem);
            self.buffer_len = rem.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;
        if self.buffer_len > 56 {
            self.buffer[self.buffer_len..64].fill(0);
            let block = self.buffer;
            Self::compress(&mut self.state, &block);
            self.buffer.fill(0);
        } else {
            self.buffer[self.buffer_len..56].fill(0);
        }
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        Self::compress(&mut self.state, &block);

        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write;
            let _ = write!(out, "{word:08x}");
        }
        out
    }
}

/// Computes a deterministic SHA-256 fingerprint of a Git workspace covering `HEAD`,
/// staged changes, unstaged changes, and untracked files, excluding any paths under
/// `exclude_dirs` (typically `active_dir` so flow bookkeeping such as `status.log`,
/// `index.json`, `review-report.md`, and `dusky.db*` does not spuriously invalidate
/// verification evidence).
pub fn compute_git_workspace_tree_fingerprint(
    repo_root: &Path,
    exclude_dirs: &[&Path],
) -> Result<Option<String>> {
    use std::io::Read;

    let inside = crate::bounded_cmd::run_git_bounded(
        repo_root,
        ["rev-parse", "--is-inside-work-tree"],
        crate::bounded_cmd::DEFAULT_GIT_READ_TIMEOUT,
    );
    let Ok(inside_out) = inside else {
        return Ok(None);
    };
    if !inside_out.status.success() || String::from_utf8_lossy(&inside_out.stdout).trim() != "true"
    {
        return Ok(None);
    }

    let canon_root = std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let mut pathspecs: Vec<String> = vec![".".to_string()];
    let mut seen_excludes = std::collections::BTreeSet::new();
    for &ex in exclude_dirs {
        let canon_ex = std::fs::canonicalize(ex).unwrap_or_else(|_| ex.to_path_buf());
        if let Ok(rel) = canon_ex.strip_prefix(&canon_root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let trimmed = rel_str.trim_matches('/');
            if !trimmed.is_empty() && seen_excludes.insert(trimmed.to_string()) {
                pathspecs.push(format!(":(exclude){trimmed}"));
                // Also exclude parent agent-work/dusky.db* files when active_dir is `<parent>/log`.
                if let Some(parent) = rel.parent() {
                    let p_str = parent.to_string_lossy().replace('\\', "/");
                    let p_trim = p_str.trim_matches('/');
                    if !p_trim.is_empty() {
                        for suffix in ["dusky.db", "dusky.db-wal", "dusky.db-shm"] {
                            let db_rel = format!("{p_trim}/{suffix}");
                            if seen_excludes.insert(db_rel.clone()) {
                                pathspecs.push(format!(":(exclude){db_rel}"));
                            }
                        }
                    }
                }
            }
        }
    }

    let mut hasher = Sha256Hasher::new();

    // 1. HEAD commit hash (or UNBORN if repo has no commits yet)
    hasher.update(b"HEAD\0");
    let head_out = crate::bounded_cmd::run_git_bounded(
        repo_root,
        ["rev-parse", "HEAD"],
        crate::bounded_cmd::DEFAULT_GIT_READ_TIMEOUT,
    )?;
    if head_out.status.success() {
        hasher.update(String::from_utf8_lossy(&head_out.stdout).trim().as_bytes());
    } else {
        hasher.update(b"UNBORN");
    }
    hasher.update(b"\0");

    // 2. Staged diff
    hasher.update(b"STAGED\0");
    let staged_out = crate::bounded_cmd::run_git_bounded(
        repo_root,
        ["diff", "--cached", "--binary", "--"]
            .into_iter()
            .chain(pathspecs.iter().map(String::as_str)),
        crate::bounded_cmd::DEFAULT_GIT_READ_TIMEOUT,
    )?;
    if !staged_out.status.success() {
        return Ok(None);
    }
    hasher.update(&staged_out.stdout);
    hasher.update(b"\0");

    // 3. Unstaged diff
    hasher.update(b"UNSTAGED\0");
    let unstaged_out = crate::bounded_cmd::run_git_bounded(
        repo_root,
        ["diff", "--binary", "--"]
            .into_iter()
            .chain(pathspecs.iter().map(String::as_str)),
        crate::bounded_cmd::DEFAULT_GIT_READ_TIMEOUT,
    )?;
    if !unstaged_out.status.success() {
        return Ok(None);
    }
    hasher.update(&unstaged_out.stdout);
    hasher.update(b"\0");

    // 4. Untracked non-ignored files (sorted deterministically)
    hasher.update(b"UNTRACKED\0");
    let ls_out = crate::bounded_cmd::run_git_bounded(
        repo_root,
        ["ls-files", "--others", "--exclude-standard", "-z", "--"]
            .into_iter()
            .chain(pathspecs.iter().map(String::as_str)),
        crate::bounded_cmd::DEFAULT_GIT_READ_TIMEOUT,
    )?;
    if !ls_out.status.success() {
        return Ok(None);
    }
    let mut untracked: Vec<String> = ls_out
        .stdout
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    untracked.sort();

    let mut chunk_buf = [0u8; 64 * 1024];
    for rel in untracked {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        let full = repo_root.join(&rel);
        match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.file_type().is_symlink() => {
                hasher.update(b"L");
                if let Ok(target) = std::fs::read_link(&full) {
                    hasher.update(target.to_string_lossy().as_bytes());
                }
            }
            Ok(meta) if meta.is_file() => {
                hasher.update(b"F");
                hasher.update(&meta.len().to_be_bytes());
                if let Ok(mut file) = std::fs::File::open(&full) {
                    loop {
                        match file.read(&mut chunk_buf) {
                            Ok(0) => break,
                            Ok(n) => hasher.update(&chunk_buf[..n]),
                            Err(_) => break,
                        }
                    }
                }
            }
            _ => {
                hasher.update(b"O");
            }
        }
        hasher.update(b"\0");
    }

    Ok(Some(format!("sha256:{}", hasher.finalize_hex())))
}

/// Returns `Ok(Some(true))` when `repo_root` has uncommitted tracked or untracked changes
/// outside `exclude_dirs`, `Ok(Some(false))` when clean, or `Ok(None)` if not a Git worktree.
pub fn git_has_working_tree_changes(
    repo_root: &Path,
    exclude_dirs: &[&Path],
) -> Result<Option<bool>> {
    let inside = crate::bounded_cmd::run_git_bounded(
        repo_root,
        ["rev-parse", "--is-inside-work-tree"],
        crate::bounded_cmd::DEFAULT_GIT_READ_TIMEOUT,
    );
    let Ok(inside_out) = inside else {
        return Ok(None);
    };
    if !inside_out.status.success() || String::from_utf8_lossy(&inside_out.stdout).trim() != "true"
    {
        return Ok(None);
    }

    let canon_root = std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let mut pathspecs: Vec<String> = vec![".".to_string()];
    let mut seen_excludes = std::collections::BTreeSet::new();
    for &ex in exclude_dirs {
        let canon_ex = std::fs::canonicalize(ex).unwrap_or_else(|_| ex.to_path_buf());
        if let Ok(rel) = canon_ex.strip_prefix(&canon_root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let trimmed = rel_str.trim_matches('/');
            if !trimmed.is_empty() && seen_excludes.insert(trimmed.to_string()) {
                pathspecs.push(format!(":(exclude){trimmed}"));
                if let Some(parent) = rel.parent() {
                    let p_str = parent.to_string_lossy().replace('\\', "/");
                    let p_trim = p_str.trim_matches('/');
                    if !p_trim.is_empty() {
                        for suffix in ["dusky.db", "dusky.db-wal", "dusky.db-shm"] {
                            let db_rel = format!("{p_trim}/{suffix}");
                            if seen_excludes.insert(db_rel.clone()) {
                                pathspecs.push(format!(":(exclude){db_rel}"));
                            }
                        }
                    }
                }
            }
        }
    }

    let out = crate::bounded_cmd::run_git_bounded(
        repo_root,
        ["status", "--porcelain", "--untracked-files=normal", "--"]
            .into_iter()
            .chain(pathspecs.iter().map(String::as_str)),
        crate::bounded_cmd::DEFAULT_GIT_READ_TIMEOUT,
    )?;
    if !out.status.success() {
        return Ok(None);
    }
    let dirty = !String::from_utf8_lossy(&out.stdout).trim().is_empty();
    Ok(Some(dirty))
}

/// In-memory mock Git provider for hermetic flow unit tests.
#[derive(Debug, Default, Clone)]
pub struct MockGitProvider {
    pub short_head: Arc<Mutex<Option<String>>>,
    pub valid_commits: Arc<Mutex<Vec<String>>>,
    pub tree_fingerprint: Arc<Mutex<Option<String>>>,
    pub working_tree_dirty: Arc<Mutex<Option<bool>>>,
}

impl MockGitProvider {
    pub fn with_head(head: impl Into<String>) -> Self {
        let h = head.into();
        Self {
            short_head: Arc::new(Mutex::new(Some(h.clone()))),
            valid_commits: Arc::new(Mutex::new(vec![h])),
            tree_fingerprint: Arc::new(Mutex::new(None)),
            working_tree_dirty: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_working_tree_dirty(&self, dirty: Option<bool>) {
        *self.working_tree_dirty.lock().unwrap() = dirty;
    }

    pub fn set_head(&self, head: impl Into<String>) {
        let h = head.into();
        let mut guard = self.short_head.lock().unwrap();
        *guard = Some(h.clone());
        let mut commits = self.valid_commits.lock().unwrap();
        if !commits.contains(&h) {
            commits.push(h);
        }
    }

    pub fn set_tree_fingerprint(&self, fp: Option<String>) {
        *self.tree_fingerprint.lock().unwrap() = fp;
    }
}

impl GitProvider for MockGitProvider {
    fn current_short_head(&self, _repo_root: &Path) -> Result<Option<String>> {
        Ok(self.short_head.lock().unwrap().clone())
    }

    fn commit_exists(&self, _repo_root: &Path, commit_hash: &str) -> bool {
        self.valid_commits
            .lock()
            .unwrap()
            .iter()
            .any(|c| c == commit_hash)
    }

    fn workspace_tree_fingerprint(
        &self,
        _repo_root: &Path,
        _exclude_dirs: &[&Path],
    ) -> Result<Option<String>> {
        Ok(self.tree_fingerprint.lock().unwrap().clone())
    }

    fn has_working_tree_changes(
        &self,
        _repo_root: &Path,
        _exclude_dirs: &[&Path],
    ) -> Result<Option<bool>> {
        Ok(*self.working_tree_dirty.lock().unwrap())
    }
}

/// Decoupled time source for deterministic and production timestamp generation.
pub trait Clock: Send + Sync {
    fn now_iso8601(&self) -> String;
}

/// Production wall-clock implementation formatting UTC ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl SystemClock {
    pub fn new() -> Self {
        Self
    }

    pub fn format_unix_secs(secs: u64) -> String {
        let days = (secs / 86_400) as i64;
        let rem = secs % 86_400;
        let hour = rem / 3_600;
        let minute = (rem % 3_600) / 60;
        let second = rem % 60;

        // Howard Hinnant's civil_from_days algorithm (UTC proleptic Gregorian)
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let y = (yoe as i64) + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = if m <= 2 { y + 1 } else { y };

        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            year, m, d, hour, minute, second
        )
    }

    /// Strictly validate and parse an ISO-8601 timestamp into UTC Unix epoch seconds.
    ///
    /// Supported forms:
    /// - Canonical UTC (`YYYY-MM-DDTHH:MM:SSZ` or lowercase `z`), with `T`, `t`, or space separator.
    /// - Optional fractional seconds (`.` or `,` followed by one or more ASCII digits, truncated to whole seconds).
    /// - Explicit timezone offsets (`+HH:MM`, `-HH:MM`, `+HHMM`, `-HHMM`, `+HH`, `-HH`), normalised to UTC.
    ///
    /// Leap-second policy: `second == 60` is accepted and clamped to `59` for Unix epoch mapping.
    /// Calendar dates are checked against Gregorian month lengths and leap-year rules.
    /// Naive timestamps without a timezone designator, malformed separators, trailing text,
    /// impossible dates, and pre-epoch instants are rejected with a typed [`TimestampParseError`].
    pub fn parse_iso8601_strict(s: &str) -> std::result::Result<u64, TimestampParseError> {
        let clean = s.trim();
        let bytes = clean.as_bytes();
        if bytes.len() < 19 {
            return Err(TimestampParseError::InvalidFormat(
                "timestamp shorter than YYYY-MM-DDTHH:MM:SS",
            ));
        }

        if bytes[4] != b'-'
            || bytes[7] != b'-'
            || !matches!(bytes[10], b'T' | b't' | b' ')
            || bytes[13] != b':'
            || bytes[16] != b':'
        {
            return Err(TimestampParseError::InvalidFormat(
                "malformed date/time separators",
            ));
        }

        let year = parse_ascii_digits(&bytes[0..4])
            .ok_or(TimestampParseError::InvalidFormat("non-digit year"))?;
        let month = parse_ascii_digits(&bytes[5..7])
            .ok_or(TimestampParseError::InvalidFormat("non-digit month"))?;
        let day = parse_ascii_digits(&bytes[8..10])
            .ok_or(TimestampParseError::InvalidFormat("non-digit day"))?;
        let hour = parse_ascii_digits(&bytes[11..13])
            .ok_or(TimestampParseError::InvalidFormat("non-digit hour"))?;
        let minute = parse_ascii_digits(&bytes[14..16])
            .ok_or(TimestampParseError::InvalidFormat("non-digit minute"))?;
        let second = parse_ascii_digits(&bytes[17..19])
            .ok_or(TimestampParseError::InvalidFormat("non-digit second"))?;

        let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
        let max_days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if is_leap => 29,
            2 => 28,
            _ => return Err(TimestampParseError::InvalidDate { year, month, day }),
        };
        if day < 1 || day > max_days {
            return Err(TimestampParseError::InvalidDate { year, month, day });
        }

        if hour > 23 || minute > 59 || second > 60 {
            return Err(TimestampParseError::InvalidTime {
                hour,
                minute,
                second,
            });
        }

        let mut rest = &bytes[19..];

        // Optional fractional seconds: '.' or ',' followed by >=1 ASCII digit
        if matches!(rest.first(), Some(b'.' | b',')) {
            let frac_digits = rest[1..].iter().take_while(|b| b.is_ascii_digit()).count();
            if frac_digits == 0 {
                return Err(TimestampParseError::InvalidFractionalSeconds);
            }
            rest = &rest[1 + frac_digits..];
        }

        // Mandatory timezone designator covering all remaining bytes
        let offset_secs: i64 = match rest {
            [] => {
                return Err(TimestampParseError::InvalidTimezone(
                    "timezone designator required",
                ));
            }
            [b'Z'] | [b'z'] => 0,
            [sign_byte @ (b'+' | b'-'), tz @ ..] => {
                let sign = if *sign_byte == b'-' { -1i64 } else { 1i64 };
                let (off_h, off_m) = match tz {
                    [h0, h1, b':', m0, m1] => (
                        parse_ascii_digits(&[*h0, *h1]).ok_or(
                            TimestampParseError::InvalidTimezone("non-digit offset hours"),
                        )?,
                        parse_ascii_digits(&[*m0, *m1]).ok_or(
                            TimestampParseError::InvalidTimezone("non-digit offset minutes"),
                        )?,
                    ),
                    [h0, h1, m0, m1] => (
                        parse_ascii_digits(&[*h0, *h1]).ok_or(
                            TimestampParseError::InvalidTimezone("non-digit offset hours"),
                        )?,
                        parse_ascii_digits(&[*m0, *m1]).ok_or(
                            TimestampParseError::InvalidTimezone("non-digit offset minutes"),
                        )?,
                    ),
                    [h0, h1] => (
                        parse_ascii_digits(&[*h0, *h1]).ok_or(
                            TimestampParseError::InvalidTimezone("non-digit offset hours"),
                        )?,
                        0,
                    ),
                    _ => {
                        return Err(TimestampParseError::InvalidTimezone(
                            "unsupported offset format or trailing characters",
                        ));
                    }
                };
                if off_h > 23 || off_m > 59 {
                    return Err(TimestampParseError::InvalidTimezone(
                        "offset hours or minutes out of range",
                    ));
                }
                sign * ((off_h as i64) * 3_600 + (off_m as i64) * 60)
            }
            _ => {
                return Err(TimestampParseError::InvalidTimezone(
                    "unrecognised timezone or trailing characters",
                ));
            }
        };

        let y = if month <= 2 {
            year as i64 - 1
        } else {
            year as i64
        };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = (y - era * 400) as u64;
        let m = if month > 2 { month - 3 } else { month + 9 } as u64;
        let doy = (153 * m + 2) / 5 + (day as u64) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + (doe as i64) - 719_468;

        // Clamp leap second (60) to 59 for Unix epoch projection.
        let sec_clamped = second.min(59) as i64;
        let local_secs = days * 86_400 + (hour as i64) * 3_600 + (minute as i64) * 60 + sec_clamped;
        let utc_secs = local_secs - offset_secs;
        if utc_secs < 0 {
            return Err(TimestampParseError::BeforeUnixEpoch);
        }

        Ok(utc_secs as u64)
    }

    /// Parse a validated ISO-8601 string into UTC unix epoch seconds.
    pub fn parse_iso8601_to_unix_secs(s: &str) -> Option<u64> {
        Self::parse_iso8601_strict(s).ok()
    }
}

impl Clock for SystemClock {
    fn now_iso8601(&self) -> String {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self::format_unix_secs(secs)
    }
}

/// Deterministic clock returning a fixed ISO-8601 string for hermetic tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixedClock {
    timestamp: String,
}

impl FixedClock {
    pub fn new(timestamp: impl Into<String>) -> Self {
        Self {
            timestamp: timestamp.into(),
        }
    }
}

impl Clock for FixedClock {
    fn now_iso8601(&self) -> String {
        self.timestamp.clone()
    }
}

/// In-memory buffer sink for deterministic test verification.
#[derive(Debug, Default, Clone)]
pub struct BufferSink {
    lines: Arc<Mutex<Vec<String>>>,
    err_lines: Arc<Mutex<Vec<String>>>,
}

impl BufferSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn err_lines(&self) -> Vec<String> {
        self.err_lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl OutputSink for BufferSink {
    fn write_line(&self, line: &str) {
        self.lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(line.to_string());
    }

    fn write_err(&self, line: &str) {
        self.err_lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(line.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_system_clock_epoch_and_known_dates() {
        assert_eq!(SystemClock::format_unix_secs(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            SystemClock::format_unix_secs(1_794_037_698),
            "2026-11-07T07:48:18Z"
        );
        assert_eq!(
            SystemClock::parse_iso8601_to_unix_secs("1970-01-01T00:00:00Z"),
            Some(0)
        );
        assert_eq!(
            SystemClock::parse_iso8601_to_unix_secs("2026-11-07T07:48:18Z"),
            Some(1_794_037_698)
        );
        assert_eq!(SystemClock::parse_iso8601_to_unix_secs("invalid"), None);
    }

    #[test]
    fn test_fixed_clock() {
        let clock = FixedClock::new("2026-11-07T08:00:00Z");
        assert_eq!(clock.now_iso8601(), "2026-11-07T08:00:00Z");
    }

    #[test]
    fn test_t118_iso8601_strict_validation_offsets_and_calendar_rules() {
        // Canonical UTC round trip
        let canonical = "2026-11-01T11:00:00Z";
        let utc_secs = SystemClock::parse_iso8601_strict(canonical).expect("canonical UTC");
        assert_eq!(SystemClock::format_unix_secs(utc_secs), canonical);

        // Equivalent offset forms normalise to identical UTC instant
        for equivalent in [
            "2026-11-01T00:00:00-11:00",
            "2026-11-01T00:00:00-1100",
            "2026-11-01T00:00:00-11",
            "2026-11-01T13:00:00+02:00",
            "2026-11-01T13:00:00+0200",
            "2026-11-01T13:00:00+02",
            "2026-11-01T11:00:00+00:00",
            "2026-11-01T11:00:00-00:00",
            "2026-11-01T11:00:00z",
            "2026-11-01 11:00:00Z",
            "2026-11-01t11:00:00.987654Z",
            "2026-11-01T11:00:00,5Z",
        ] {
            assert_eq!(
                SystemClock::parse_iso8601_strict(equivalent),
                Ok(utc_secs),
                "expected {equivalent} to normalise to {utc_secs}"
            );
        }

        // Epoch boundary via negative offset (1969-12-31T23:00:00-01:00 == epoch 0)
        assert_eq!(
            SystemClock::parse_iso8601_strict("1969-12-31T23:00:00-01:00"),
            Ok(0)
        );
        // Pre-epoch via positive offset rejected
        assert_eq!(
            SystemClock::parse_iso8601_strict("1970-01-01T00:30:00+02:00"),
            Err(TimestampParseError::BeforeUnixEpoch)
        );

        // Gregorian leap years accepted; non-leap years rejected
        assert!(SystemClock::parse_iso8601_strict("2024-02-29T00:00:00Z").is_ok());
        assert!(SystemClock::parse_iso8601_strict("2000-02-29T00:00:00Z").is_ok());
        assert!(matches!(
            SystemClock::parse_iso8601_strict("2025-02-29T00:00:00Z"),
            Err(TimestampParseError::InvalidDate {
                year: 2025,
                month: 2,
                day: 29
            })
        ));
        assert!(matches!(
            SystemClock::parse_iso8601_strict("1900-02-29T00:00:00Z"),
            Err(TimestampParseError::InvalidDate {
                year: 1900,
                month: 2,
                day: 29
            })
        ));

        // Impossible calendar dates rejected
        for bad_date in [
            "2026-02-31T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2026-00-10T00:00:00Z",
            "2026-13-10T00:00:00Z",
            "2026-01-00T00:00:00Z",
        ] {
            assert!(
                matches!(
                    SystemClock::parse_iso8601_strict(bad_date),
                    Err(TimestampParseError::InvalidDate { .. })
                ),
                "expected InvalidDate for {bad_date}"
            );
        }

        // Malformed separators, signed numeric slices, UTF-8 garbage, naive timestamps, bad offsets
        for invalid in [
            "2026/11/01X00:00:00garbage",
            "2026-11-01T00:00:00Zextra",
            "2026-11-01T00:00:00",
            "2026-11-01T00:00:00.Z",
            "+202-11-01T00:00:00Z",
            "2026-11-01T00:00:00😀",
            "2026-11-01T24:00:00Z",
            "2026-11-01T12:60:00Z",
            "2026-11-01T12:00:61Z",
            "2026-11-01T00:00:00+24:00",
            "2026-11-01T00:00:00+05:60",
            "2026-11-01T00:00:00+05:00extra",
        ] {
            assert!(
                SystemClock::parse_iso8601_strict(invalid).is_err(),
                "expected error for {invalid}"
            );
            assert_eq!(SystemClock::parse_iso8601_to_unix_secs(invalid), None);
        }

        // Leap second clamped explicitly to second 59
        assert_eq!(
            SystemClock::parse_iso8601_strict("2026-11-01T23:59:60Z"),
            SystemClock::parse_iso8601_strict("2026-11-01T23:59:59Z")
        );
    }

    #[test]
    fn test_t291_git_workspace_tree_fingerprint_detects_changes_and_excludes_active_dir() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let active_dir = repo.join("agent-work/log");
        std::fs::create_dir_all(&active_dir).unwrap();

        // Non-git directory returns Ok(None)
        assert_eq!(
            compute_git_workspace_tree_fingerprint(repo, &[&active_dir]).unwrap(),
            None
        );

        assert!(Command::new("git")
            .args(["init", "-q"])
            .current_dir(repo)
            .status()
            .unwrap()
            .success());
        assert!(Command::new("git")
            .args(["config", "user.email", "test@example.com"])
            .current_dir(repo)
            .status()
            .unwrap()
            .success());
        assert!(Command::new("git")
            .args(["config", "user.name", "Tester"])
            .current_dir(repo)
            .status()
            .unwrap()
            .success());

        std::fs::write(repo.join("src.txt"), "v1\n").unwrap();
        assert!(Command::new("git")
            .args(["add", "src.txt"])
            .current_dir(repo)
            .status()
            .unwrap()
            .success());
        assert!(Command::new("git")
            .args(["commit", "-q", "-m", "init"])
            .current_dir(repo)
            .status()
            .unwrap()
            .success());

        let fp1 = compute_git_workspace_tree_fingerprint(repo, &[&active_dir])
            .unwrap()
            .expect("git fingerprint");
        assert!(fp1.starts_with("sha256:"));
        assert_eq!(fp1.len(), "sha256:".len() + 64);

        // Orchestration writes inside active_dir and parent dusky.db must NOT change fingerprint
        std::fs::write(
            active_dir.join("status.log"),
            "verify:\n  status: complete\n",
        )
        .unwrap();
        std::fs::write(repo.join("agent-work/dusky.db"), "sqlite-bytes").unwrap();
        let fp_after_logs = compute_git_workspace_tree_fingerprint(repo, &[&active_dir])
            .unwrap()
            .unwrap();
        assert_eq!(fp1, fp_after_logs);

        // Unstaged edit invalidates fingerprint
        std::fs::write(repo.join("src.txt"), "v2\n").unwrap();
        let fp_unstaged = compute_git_workspace_tree_fingerprint(repo, &[&active_dir])
            .unwrap()
            .unwrap();
        assert_ne!(fp1, fp_unstaged);

        // Staging changes fingerprint from unstaged
        assert!(Command::new("git")
            .args(["add", "src.txt"])
            .current_dir(repo)
            .status()
            .unwrap()
            .success());
        let fp_staged = compute_git_workspace_tree_fingerprint(repo, &[&active_dir])
            .unwrap()
            .unwrap();
        assert_ne!(fp_unstaged, fp_staged);

        // Adding untracked source file invalidates fingerprint
        std::fs::write(repo.join("extra.rs"), "fn hi() {}\n").unwrap();
        let fp_untracked = compute_git_workspace_tree_fingerprint(repo, &[&active_dir])
            .unwrap()
            .unwrap();
        assert_ne!(fp_staged, fp_untracked);
    }
}
