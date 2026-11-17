use super::store::SqliteStore;
use rusqlite::{params, Connection, OpenFlags};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub fn default_queue_database_path(active_dir: &Path) -> PathBuf {
    active_dir.join("dusky.db")
}

/// Create parent directories if needed and open the default wall orchestration database.
pub fn prepare_wall_database(repo_root: Option<&Path>) -> std::result::Result<PathBuf, String> {
    let path = crate::dusky_home::resolve_wall_database_path()
        .ok_or_else(|| "wall database path is disabled".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create wall database parent directory {}: {e}",
                parent.display()
            )
        })?;
    }
    if let Some(repo_root) = repo_root {
        crate::dusky_home::migrate_wall_database_if_needed(repo_root, &path)
            .map_err(|e| format!("failed to migrate wall database from repo agent-work: {e}"))?;
    }
    SqliteStore::open(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Outcome of resolving the default SQLite database for a task queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueDatabaseResolution {
    /// The queue already has its own SQLite database at `<active_dir>/dusky.db`.
    ExistingQueueDb(PathBuf),
    /// No queue database or parent legacy database exists; start a fresh queue store.
    FreshQueueDb(PathBuf),
    /// A single-queue legacy `<parent>/dusky.db` was proven to belong exclusively to
    /// `active_dir` and was adopted non-destructively into `<active_dir>/dusky.db`.
    AdoptedFromLegacy {
        queue_db: PathBuf,
        legacy_db: PathBuf,
    },
    /// A parent legacy `<parent>/dusky.db` belongs exclusively to another sibling queue
    /// that has already adopted it; start a fresh isolated store for `active_dir`.
    FreshQueueDbPreservingSiblingLegacy {
        queue_db: PathBuf,
        legacy_db: PathBuf,
        owner_dir: PathBuf,
    },
}

impl QueueDatabaseResolution {
    pub fn db_path(&self) -> &Path {
        match self {
            Self::ExistingQueueDb(path)
            | Self::FreshQueueDb(path)
            | Self::AdoptedFromLegacy { queue_db: path, .. }
            | Self::FreshQueueDbPreservingSiblingLegacy { queue_db: path, .. } => path,
        }
    }
}

/// Error returned when a legacy parent database cannot be safely attributed or adopted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueDatabaseError {
    AmbiguousLegacy {
        legacy_db: PathBuf,
        active_dir: PathBuf,
        reason: String,
    },
    AdoptionFailed {
        legacy_db: PathBuf,
        queue_db: PathBuf,
        reason: String,
    },
}

impl std::fmt::Display for QueueDatabaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AmbiguousLegacy {
                legacy_db,
                active_dir,
                reason,
            } => write!(
                f,
                "Legacy database {} cannot be safely attributed to queue {} ({reason}). Preserving {} untouched; pass --db {} to open it explicitly or --db {} to start a fresh queue database.",
                legacy_db.display(),
                active_dir.display(),
                legacy_db.display(),
                legacy_db.display(),
                default_queue_database_path(active_dir).display(),
            ),
            Self::AdoptionFailed {
                legacy_db,
                queue_db,
                reason,
            } => write!(
                f,
                "Failed to adopt legacy database {} into {} ({reason}). Preserving {} untouched.",
                legacy_db.display(),
                queue_db.display(),
                legacy_db.display(),
            ),
        }
    }
}

impl std::error::Error for QueueDatabaseError {}

static LEGACY_ADOPT_SEQ: AtomicU64 = AtomicU64::new(0);

struct StagingDirGuard(PathBuf);

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct LegacyTaskRow {
    code_upper: String,
    slug: String,
    created: String,
    deleted: bool,
}

#[derive(Debug)]
struct LegacyRunRow {
    code_upper: String,
    extracted_slug: Option<String>,
}

#[derive(Debug)]
struct LegacyDatabaseEvidence {
    tasks: Vec<LegacyTaskRow>,
    runs: Vec<LegacyRunRow>,
}

#[derive(Debug, Default)]
struct QueueDirectoryEvidence {
    index_tasks: HashMap<String, (String, String)>,
    dir_identities: HashSet<(String, String)>,
    known_codes: HashSet<String>,
    index_unreadable: bool,
}

#[derive(Debug, Default)]
struct AttributionAssessment {
    strong_matches: usize,
    contradictions: usize,
    unmatched_active_tasks: usize,
    unmatched_slugged_runs: usize,
    bare_run_code_overlaps: usize,
}

fn is_task_code_prefix(segment: &str) -> bool {
    segment
        .strip_prefix('T')
        .or_else(|| segment.strip_prefix('t'))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

fn parse_task_dir_identity(name: &str) -> Option<(String, Option<String>)> {
    if let Some((code_part, slug_part)) = name.split_once('-') {
        if is_task_code_prefix(code_part) {
            let slug = slug_part.trim();
            let slug_opt = (!slug.is_empty()).then(|| slug.to_string());
            return Some((code_part.to_ascii_uppercase(), slug_opt));
        }
    } else if is_task_code_prefix(name) {
        return Some((name.to_ascii_uppercase(), None));
    }
    None
}

fn extract_run_slug(task_code: &str, raw_slug: &str) -> Option<String> {
    let trimmed = raw_slug.trim();
    if trimmed.is_empty() {
        return None;
    }
    let code_upper = task_code.trim().to_ascii_uppercase();
    if trimmed.eq_ignore_ascii_case(&code_upper) {
        return None;
    }
    let prefix = format!("{code_upper}-");
    let slug =
        if trimmed.len() >= prefix.len() && trimmed[..prefix.len()].eq_ignore_ascii_case(&prefix) {
            trimmed[prefix.len()..].trim()
        } else {
            trimmed
        };
    if slug.is_empty() {
        None
    } else {
        Some(slug.to_string())
    }
}

fn scan_task_dir_identities(root: &Path, evidence: &mut QueueDirectoryEvidence) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if let Some((code_upper, slug_opt)) = parse_task_dir_identity(&name_str) {
            evidence.known_codes.insert(code_upper.clone());
            if let Some(slug) = slug_opt {
                evidence.dir_identities.insert((code_upper, slug));
            }
        }
    }
}

fn collect_queue_directory_evidence(dir: &Path) -> QueueDirectoryEvidence {
    let mut evidence = QueueDirectoryEvidence::default();
    let index_path = dir.join("index.json");
    if index_path.exists() {
        if index_path.is_file() {
            match crate::queue::TaskQueue::load_existing_index(&index_path) {
                Ok(entries) => {
                    for entry in entries {
                        let code_upper = entry.code.as_str().to_ascii_uppercase();
                        evidence.known_codes.insert(code_upper.clone());
                        evidence
                            .index_tasks
                            .insert(code_upper, (entry.slug, entry.created));
                    }
                }
                Err(_) => {
                    evidence.index_unreadable = true;
                }
            }
        } else {
            evidence.index_unreadable = true;
        }
    }
    scan_task_dir_identities(dir, &mut evidence);
    scan_task_dir_identities(&dir.join(".bin"), &mut evidence);
    evidence
}

fn has_queue_markers(dir: &Path) -> bool {
    if dir.join("index.json").exists() || dir.join("dusky.db").exists() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        if let Ok(ft) = entry.file_type() {
            if ft.is_dir() {
                let name = entry.file_name();
                if parse_task_dir_identity(&name.to_string_lossy()).is_some() {
                    return true;
                }
            }
        }
    }
    false
}

fn open_legacy_connection(
    legacy_db: &Path,
    read_only_query: bool,
) -> std::result::Result<Connection, String> {
    let ro = Connection::open_with_flags(
        legacy_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    );
    if let Ok(conn) = ro {
        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
        // Probe sqlite_master to catch unrecovered WAL files that need RW shm creation
        if conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |row| {
                row.get::<_, i64>(0)
            })
            .is_ok()
        {
            return Ok(conn);
        }
    }

    let rw = Connection::open_with_flags(
        legacy_db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("failed to open legacy SQLite database: {e}"))?;
    let _ = rw.busy_timeout(std::time::Duration::from_secs(5));
    if read_only_query {
        rw.execute_batch("PRAGMA query_only = ON;")
            .map_err(|e| format!("failed to enable read-only mode on legacy database: {e}"))?;
    }
    rw.query_row("SELECT count(*) FROM sqlite_master", [], |row| {
        row.get::<_, i64>(0)
    })
    .map_err(|e| format!("legacy database is unreadable or corrupt: {e}"))?;
    Ok(rw)
}

fn inspect_legacy_database(
    legacy_db: &Path,
) -> std::result::Result<LegacyDatabaseEvidence, String> {
    if !legacy_db.is_file() {
        return Err("legacy database path is not a regular file".to_string());
    }
    let conn = open_legacy_connection(legacy_db, true)?;

    let mut tables = HashSet::new();
    {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .map_err(|e| format!("failed to inspect legacy schema: {e}"))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| format!("failed to query legacy schema: {e}"))?;
        for row in rows {
            tables.insert(
                row.map_err(|e| format!("failed to read legacy schema row: {e}"))?
                    .to_ascii_lowercase(),
            );
        }
    }

    if !tables.contains("tasks") && !tables.contains("task_runs") {
        return Err("legacy database does not contain Dusky task or run tables".to_string());
    }

    let mut tasks = Vec::new();
    if tables.contains("tasks") {
        let mut stmt = conn
            .prepare("SELECT code, slug, created, deleted_at FROM tasks")
            .map_err(|e| format!("failed to inspect legacy tasks table: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|e| format!("failed to query legacy tasks table: {e}"))?;
        for row in rows {
            let (code, slug, created, deleted_at) =
                row.map_err(|e| format!("failed to decode legacy task row: {e}"))?;
            tasks.push(LegacyTaskRow {
                code_upper: code.trim().to_ascii_uppercase(),
                slug: slug.trim().to_string(),
                created: created.trim().to_string(),
                deleted: deleted_at.is_some(),
            });
        }
    }

    let mut runs = Vec::new();
    if tables.contains("task_runs") {
        let mut stmt = conn
            .prepare("SELECT task_code, slug FROM task_runs")
            .map_err(|e| format!("failed to inspect legacy task_runs table: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| format!("failed to query legacy task_runs table: {e}"))?;
        for row in rows {
            let (code, raw_slug) =
                row.map_err(|e| format!("failed to decode legacy run row: {e}"))?;
            let extracted_slug = extract_run_slug(&code, &raw_slug);
            runs.push(LegacyRunRow {
                code_upper: code.trim().to_ascii_uppercase(),
                extracted_slug,
            });
        }
    }

    Ok(LegacyDatabaseEvidence { tasks, runs })
}

fn assess_directory_against_legacy(
    legacy: &LegacyDatabaseEvidence,
    dir: &QueueDirectoryEvidence,
) -> AttributionAssessment {
    let mut assessment = AttributionAssessment::default();

    for task in &legacy.tasks {
        let slug_non_empty = !task.slug.is_empty();
        let dir_match = slug_non_empty
            && dir
                .dir_identities
                .contains(&(task.code_upper.clone(), task.slug.clone()));
        let (index_match, index_contradiction) = match dir.index_tasks.get(&task.code_upper) {
            Some((idx_slug, idx_created)) => {
                let slug_matches = slug_non_empty && idx_slug == &task.slug;
                let created_compatible = task.created.is_empty()
                    || idx_created.is_empty()
                    || idx_created == &task.created;
                if slug_matches && created_compatible {
                    (true, false)
                } else {
                    (false, true)
                }
            }
            None => (false, false),
        };

        if index_contradiction {
            assessment.contradictions += 1;
        }
        if index_match || dir_match {
            assessment.strong_matches += 1;
        } else if !task.deleted {
            assessment.unmatched_active_tasks += 1;
        }
    }

    for run in &legacy.runs {
        if let Some(ref run_slug) = run.extracted_slug {
            let dir_match = dir
                .dir_identities
                .contains(&(run.code_upper.clone(), run_slug.clone()));
            let (index_match, index_contradiction) = match dir.index_tasks.get(&run.code_upper) {
                Some((idx_slug, _)) => {
                    if idx_slug == run_slug {
                        (true, false)
                    } else {
                        (false, true)
                    }
                }
                None => (false, false),
            };
            if index_contradiction {
                assessment.contradictions += 1;
            }
            if index_match || dir_match {
                assessment.strong_matches += 1;
            } else {
                assessment.unmatched_slugged_runs += 1;
            }
        } else if dir.known_codes.contains(&run.code_upper) {
            assessment.bare_run_code_overlaps += 1;
        }
    }

    assessment
}

fn is_proven_sole_owner(
    target_idx: usize,
    assessments: &[(PathBuf, QueueDirectoryEvidence, AttributionAssessment)],
) -> bool {
    let (_, ref target_dir, ref target) = assessments[target_idx];
    if target_dir.index_unreadable {
        return false;
    }
    if target.strong_matches == 0
        || target.contradictions > 0
        || target.unmatched_active_tasks > 0
        || target.unmatched_slugged_runs > 0
    {
        return false;
    }
    for (idx, (_, sibling_dir, sibling)) in assessments.iter().enumerate() {
        if idx == target_idx {
            continue;
        }
        if sibling_dir.index_unreadable
            || sibling.strong_matches > 0
            || sibling.bare_run_code_overlaps > 0
        {
            return false;
        }
    }
    true
}

pub(crate) fn canonical_or_original(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn adopt_legacy_database_atomic(
    legacy_db: &Path,
    queue_db: &Path,
) -> std::result::Result<(), String> {
    let active_dir = queue_db.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(active_dir).map_err(|e| {
        format!(
            "failed to create queue directory {}: {e}",
            active_dir.display()
        )
    })?;

    let seq = LEGACY_ADOPT_SEQ.fetch_add(1, Ordering::Relaxed);
    let staging_dir = active_dir.join(format!(".dusky-adopt-{}-{seq}", std::process::id()));
    std::fs::create_dir(&staging_dir).map_err(|e| {
        format!(
            "failed to create staging directory {}: {e}",
            staging_dir.display()
        )
    })?;
    let _guard = StagingDirGuard(staging_dir.clone());

    let staging_db = staging_dir.join("dusky.db");
    let staging_db_str = staging_db
        .to_str()
        .ok_or_else(|| format!("staging path {} is not valid UTF-8", staging_db.display()))?;

    {
        let conn = open_legacy_connection(legacy_db, false)?;
        conn.execute("VACUUM INTO ?1", params![staging_db_str])
            .map_err(|e| format!("SQLite VACUUM INTO failed: {e}"))?;
    }

    #[cfg(unix)]
    let publish_res = std::fs::hard_link(&staging_db, queue_db);
    #[cfg(not(unix))]
    let publish_res = if queue_db.exists() {
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "queue database already exists",
        ))
    } else {
        std::fs::rename(&staging_db, queue_db)
    };

    match publish_res {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(format!(
            "failed to publish adopted database to {}: {e}",
            queue_db.display()
        )),
    }
}

/// Resolve and prepare the default queue-scoped SQLite database for `active_dir`.
///
/// Uses `<active_dir>/dusky.db`. When `<active_dir>/dusky.db` does not yet exist and a
/// legacy parent `<parent>/dusky.db` exists, proves single-queue ownership before adopting
/// non-destructively via SQLite `VACUUM INTO` and atomic publication. Preserves the legacy
/// database untouched and reports an error whenever ownership cannot be proven safely.
pub fn prepare_default_queue_database(
    active_dir: &Path,
) -> std::result::Result<QueueDatabaseResolution, QueueDatabaseError> {
    let queue_db = default_queue_database_path(active_dir);
    if queue_db.exists() {
        return Ok(QueueDatabaseResolution::ExistingQueueDb(queue_db));
    }

    let Some(parent_dir) = active_dir
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(QueueDatabaseResolution::FreshQueueDb(queue_db));
    };

    let legacy_db = parent_dir.join("dusky.db");
    if legacy_db == queue_db || !legacy_db.exists() {
        return Ok(QueueDatabaseResolution::FreshQueueDb(queue_db));
    }

    let legacy_evidence = inspect_legacy_database(&legacy_db).map_err(|reason| {
        QueueDatabaseError::AmbiguousLegacy {
            legacy_db: legacy_db.clone(),
            active_dir: active_dir.to_path_buf(),
            reason,
        }
    })?;

    if legacy_evidence.tasks.is_empty() && legacy_evidence.runs.is_empty() {
        return Err(QueueDatabaseError::AmbiguousLegacy {
            legacy_db,
            active_dir: active_dir.to_path_buf(),
            reason: "legacy database contains no task or run provenance linking it to this queue"
                .to_string(),
        });
    }

    let active_canonical = canonical_or_original(active_dir);
    let mut candidates: Vec<PathBuf> = vec![active_dir.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(parent_dir) {
        let mut siblings = Vec::new();
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let path = entry.path();
            if canonical_or_original(&path) == active_canonical {
                continue;
            }
            if has_queue_markers(&path) {
                siblings.push(path);
            }
        }
        siblings.sort();
        candidates.extend(siblings);
    }

    let assessments: Vec<(PathBuf, QueueDirectoryEvidence, AttributionAssessment)> = candidates
        .into_iter()
        .map(|dir| {
            let evidence = collect_queue_directory_evidence(&dir);
            let assessment = assess_directory_against_legacy(&legacy_evidence, &evidence);
            (dir, evidence, assessment)
        })
        .collect();

    if is_proven_sole_owner(0, &assessments) {
        adopt_legacy_database_atomic(&legacy_db, &queue_db).map_err(|reason| {
            QueueDatabaseError::AdoptionFailed {
                legacy_db: legacy_db.clone(),
                queue_db: queue_db.clone(),
                reason,
            }
        })?;
        return Ok(QueueDatabaseResolution::AdoptedFromLegacy {
            queue_db,
            legacy_db,
        });
    }

    // If another sibling queue is the proven exclusive owner AND has already adopted it,
    // this queue can safely start its own fresh isolated store without touching legacy_db.
    for idx in 1..assessments.len() {
        if is_proven_sole_owner(idx, &assessments) {
            let owner_dir = &assessments[idx].0;
            if default_queue_database_path(owner_dir).is_file() {
                return Ok(
                    QueueDatabaseResolution::FreshQueueDbPreservingSiblingLegacy {
                        queue_db,
                        legacy_db,
                        owner_dir: owner_dir.clone(),
                    },
                );
            }
        }
    }

    let (_, ref active_ev, ref active_assessment) = assessments[0];
    let reason = if active_ev.index_unreadable {
        format!(
            "queue index at {} could not be read to verify legacy ownership",
            active_dir.join("index.json").display()
        )
    } else if assessments
        .iter()
        .skip(1)
        .any(|(_, sib_ev, _)| sib_ev.index_unreadable)
    {
        "a sibling queue index could not be read to rule out competing ownership".to_string()
    } else if assessments
        .iter()
        .skip(1)
        .any(|(_, _, sib)| sib.strong_matches > 0 || sib.bare_run_code_overlaps > 0)
    {
        let competing: Vec<String> = assessments
            .iter()
            .skip(1)
            .filter(|(_, _, sib)| sib.strong_matches > 0 || sib.bare_run_code_overlaps > 0)
            .map(|(dir, _, _)| dir.display().to_string())
            .collect();
        format!(
            "legacy history also matches sibling queue(s): {}",
            competing.join(", ")
        )
    } else if active_assessment.contradictions > 0 {
        "legacy task or run slugs conflict with this queue's index (matching task codes alone do not prove ownership)".to_string()
    } else if active_assessment.unmatched_active_tasks > 0
        || active_assessment.unmatched_slugged_runs > 0
    {
        "legacy database contains tasks or runs not attributable to this queue".to_string()
    } else {
        "legacy database has no distinguishing task or run slug matching this queue".to_string()
    };

    Err(QueueDatabaseError::AmbiguousLegacy {
        legacy_db,
        active_dir: active_dir.to_path_buf(),
        reason,
    })
}
