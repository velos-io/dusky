use crate::dusky_home::{
    log_dir_for_named_worktree, log_dir_for_named_worktree_with, project_home_dir_for_repo_with,
    sanitize_path_component, DEFAULT_WORKTREE,
};
use crate::error::{OrchestratorError, Result};
use crate::model::{TaskCode, TaskEntry, TaskStatus};
use crate::queue::{NewTaskParams, TaskQueue};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const MANAGED_WORKTREES_DIR: &str = ".worktrees";
const DUSKY_BRANCH_PREFIX: &str = "dusky/";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeMode {
    Main,
    New,
    Existing,
}

impl WorktreeMode {
    pub fn parse(raw: Option<&str>) -> Result<Self> {
        match raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("main")
            .to_ascii_lowercase()
            .as_str()
        {
            "main" => Ok(Self::Main),
            "new" => Ok(Self::New),
            "existing" => Ok(Self::Existing),
            other => Err(OrchestratorError::TaskInputInvalid {
                path: PathBuf::new(),
                reason: format!("invalid worktree_mode '{other}' (expected: main, new, existing)"),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeTaskDocument {
    pub task: TaskEntry,
    pub worktree_name: String,
    pub worktree_path: String,
    pub branch: Option<String>,
    #[serde(default)]
    pub rebase_on_complete: bool,
    #[serde(default)]
    pub merge_on_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorktreeListEntry {
    pub name: String,
    pub path: String,
    pub branch: Option<String>,
    pub registered: bool,
    pub managed: bool,
}

struct PorcelainWorktree {
    path: PathBuf,
    branch: Option<String>,
}

pub(crate) fn run_git(repo_root: &Path, args: &[&str]) -> Result<std::process::Output> {
    let timeout = crate::bounded_cmd::git_timeout_for_args(args);
    crate::bounded_cmd::run_git_bounded(repo_root, args, timeout)
}

fn parse_git_worktrees(repo_root: &Path) -> Result<Vec<PorcelainWorktree>> {
    let out = run_git(repo_root, &["worktree", "list", "--porcelain"])?;
    if !out.status.success() {
        return Err(OrchestratorError::TaskInputInvalid {
            path: repo_root.to_path_buf(),
            reason: format!(
                "git worktree list failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ),
        });
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    let mut current_path: Option<PathBuf> = None;
    let mut current_branch: Option<String> = None;

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("worktree ") {
            if let Some(path) = current_path.take() {
                entries.push(PorcelainWorktree {
                    path,
                    branch: current_branch.take(),
                });
            }
            current_path = Some(PathBuf::from(rest.trim()));
            current_branch = None;
        } else if let Some(rest) = line.strip_prefix("branch ") {
            let refs = rest.trim();
            if let Some(short) = refs.strip_prefix("refs/heads/") {
                current_branch = Some(short.to_string());
            } else {
                current_branch = Some(refs.to_string());
            }
        }
    }
    if let Some(path) = current_path {
        entries.push(PorcelainWorktree {
            path,
            branch: current_branch,
        });
    }
    Ok(entries)
}

fn canonical_worktree_key(path: &Path) -> Result<String> {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Ok(canon.to_string_lossy().into_owned())
}

fn worktree_display_name(repo_root: &Path, wt_path: &Path) -> String {
    let canon_repo = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let canon_wt = fs::canonicalize(wt_path).unwrap_or_else(|_| wt_path.to_path_buf());
    if canon_repo == canon_wt {
        return DEFAULT_WORKTREE.to_string();
    }
    if let Ok(rel) = canon_wt.strip_prefix(&canon_repo) {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if let Some(rest) = rel_str.strip_prefix(".worktrees/") {
            let name = rest.trim_matches('/');
            if !name.is_empty() && !name.contains('/') {
                return sanitize_path_component(name);
            }
        }
    }
    wt_path
        .file_name()
        .and_then(|s| s.to_str())
        .map(sanitize_path_component)
        .unwrap_or_else(|| DEFAULT_WORKTREE.to_string())
}

pub fn managed_worktree_path(repo_root: &Path, name: &str) -> PathBuf {
    repo_root
        .join(MANAGED_WORKTREES_DIR)
        .join(sanitize_path_component(name))
}

pub fn is_managed_worktree(repo_root: &Path, wt_path: &Path) -> bool {
    let managed_root = repo_root.join(MANAGED_WORKTREES_DIR);
    let canon_managed = fs::canonicalize(&managed_root).unwrap_or(managed_root);
    let canon_wt = fs::canonicalize(wt_path).unwrap_or_else(|_| wt_path.to_path_buf());
    canon_wt.starts_with(&canon_managed)
}

pub fn dusky_branch_for_name(name: &str) -> String {
    format!("{DUSKY_BRANCH_PREFIX}{}", sanitize_path_component(name))
}

pub fn ensure_worktrees_gitignored(repo_root: &Path) -> Result<()> {
    let ignore_check = run_git(repo_root, &["check-ignore", "-q", MANAGED_WORKTREES_DIR])?;
    if ignore_check.status.success() {
        return Ok(());
    }

    let gitignore = repo_root.join(".gitignore");
    let entry = format!("{MANAGED_WORKTREES_DIR}/");
    let existing = if gitignore.is_file() {
        fs::read_to_string(&gitignore).map_err(|source| OrchestratorError::Io {
            context: format!("reading {}", gitignore.display()),
            source,
        })?
    } else {
        String::new()
    };

    if existing.lines().any(|line| {
        let t = line.trim().trim_end_matches('/');
        t == MANAGED_WORKTREES_DIR
    }) {
        return Ok(());
    }

    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&entry);
    if !updated.ends_with('\n') {
        updated.push('\n');
    }
    fs::write(&gitignore, updated).map_err(|source| OrchestratorError::Io {
        context: format!("writing {}", gitignore.display()),
        source,
    })?;
    Ok(())
}

pub(crate) fn resolve_default_branch(repo_root: &Path) -> Result<String> {
    let origin_head = run_git(
        repo_root,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    );
    if let Ok(out) = origin_head {
        if out.status.success() {
            let branch = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !branch.is_empty() {
                return Ok(branch);
            }
        }
    }

    for candidate in ["main", "master"] {
        let verify = run_git(
            repo_root,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{candidate}"),
            ],
        )?;
        if verify.status.success() {
            return Ok(candidate.to_string());
        }
    }

    let head = run_git(repo_root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if head.status.success() {
        let branch = String::from_utf8_lossy(&head.stdout).trim().to_string();
        if !branch.is_empty() && branch != "HEAD" {
            return Ok(branch);
        }
    }
    Err(OrchestratorError::TaskInputInvalid {
        path: repo_root.to_path_buf(),
        reason: "could not resolve default branch for new worktree".to_string(),
    })
}

pub fn create_managed_worktree(repo_root: &Path, name: &str) -> Result<PathBuf> {
    let sanitized = sanitize_path_component(name);
    if sanitized == DEFAULT_WORKTREE {
        return Err(OrchestratorError::TaskInputInvalid {
            path: repo_root.to_path_buf(),
            reason: "worktree name 'main' is reserved".to_string(),
        });
    }
    if sanitized != name.trim() {
        return Err(OrchestratorError::TaskInputInvalid {
            path: repo_root.to_path_buf(),
            reason: format!("invalid worktree name '{}'", name.trim()),
        });
    }

    ensure_worktrees_gitignored(repo_root)?;
    let dest = managed_worktree_path(repo_root, &sanitized);
    if dest.exists() {
        return Err(OrchestratorError::TaskInputInvalid {
            path: dest,
            reason: format!("worktree directory already exists for '{sanitized}'"),
        });
    }

    let branch = dusky_branch_for_name(&sanitized);
    let base = resolve_default_branch(repo_root)?;
    fs::create_dir_all(dest.parent().unwrap_or(repo_root)).map_err(|source| {
        OrchestratorError::Io {
            context: format!("creating {}", dest.parent().unwrap().display()),
            source,
        }
    })?;

    let out = run_git(
        repo_root,
        &[
            "worktree",
            "add",
            "-b",
            &branch,
            dest.to_str()
                .ok_or_else(|| OrchestratorError::TaskInputInvalid {
                    path: dest.clone(),
                    reason: "worktree path is not UTF-8".to_string(),
                })?,
            &base,
        ],
    )?;
    if !out.status.success() {
        return Err(OrchestratorError::TaskInputInvalid {
            path: repo_root.to_path_buf(),
            reason: format!(
                "git worktree add failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ),
        });
    }
    Ok(dest)
}

pub fn resolve_existing_worktree_path(
    repo_root: &Path,
    name: Option<&str>,
    explicit_path: Option<&str>,
) -> Result<(String, PathBuf, Option<String>)> {
    let worktrees = parse_git_worktrees(repo_root)?;
    if let Some(path_raw) = explicit_path.map(str::trim).filter(|s| !s.is_empty()) {
        let explicit = PathBuf::from(path_raw);
        let canon_explicit = fs::canonicalize(&explicit).unwrap_or(explicit);
        for wt in &worktrees {
            let canon = fs::canonicalize(&wt.path).unwrap_or_else(|_| wt.path.clone());
            if canon == canon_explicit {
                let name = worktree_display_name(repo_root, &wt.path);
                return Ok((name, wt.path.clone(), wt.branch.clone()));
            }
        }
        return Err(OrchestratorError::TaskInputInvalid {
            path: canon_explicit,
            reason: "worktree path is not registered with git".to_string(),
        });
    }

    let name = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OrchestratorError::TaskInputInvalid {
            path: repo_root.to_path_buf(),
            reason: "worktree_name or worktree_path is required for existing worktree mode"
                .to_string(),
        })?;
    let sanitized = sanitize_path_component(name);
    for wt in &worktrees {
        let display = worktree_display_name(repo_root, &wt.path);
        if display == sanitized {
            return Ok((display, wt.path.clone(), wt.branch.clone()));
        }
    }
    Err(OrchestratorError::TaskInputInvalid {
        path: repo_root.to_path_buf(),
        reason: format!("git worktree '{sanitized}' not found"),
    })
}

pub fn list_worktrees_for_repo(repo_root: &Path) -> Result<Vec<WorktreeListEntry>> {
    let worktrees = parse_git_worktrees(repo_root)?;
    let mut out = Vec::new();
    for wt in worktrees {
        let name = worktree_display_name(repo_root, &wt.path);
        let registered = is_worktree_registered(repo_root, &name);
        out.push(WorktreeListEntry {
            name,
            path: wt.path.to_string_lossy().into_owned(),
            branch: wt.branch.clone(),
            registered,
            managed: is_managed_worktree(repo_root, &wt.path),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn is_worktree_registered(repo_root: &Path, worktree_name: &str) -> bool {
    let log_dir = log_dir_for_named_worktree(repo_root, worktree_name);
    if worktree_name == DEFAULT_WORKTREE {
        log_dir.join("index.json").is_file()
    } else {
        log_dir.join("task.json").is_file()
    }
}

pub fn read_worktree_task_document(log_dir: &Path) -> Result<WorktreeTaskDocument> {
    let path = log_dir.join("task.json");
    let content = fs::read_to_string(&path).map_err(|source| OrchestratorError::Io {
        context: format!("reading {}", path.display()),
        source,
    })?;
    serde_json::from_str(&content).map_err(|e| OrchestratorError::TaskInputInvalid {
        path,
        reason: format!("invalid task.json: {e}"),
    })
}

pub fn write_worktree_task_document(log_dir: &Path, doc: &WorktreeTaskDocument) -> Result<()> {
    fs::create_dir_all(log_dir).map_err(|source| OrchestratorError::Io {
        context: format!("creating {}", log_dir.display()),
        source,
    })?;
    let path = log_dir.join("task.json");
    let json =
        serde_json::to_string_pretty(doc).map_err(|e| OrchestratorError::TaskInputInvalid {
            path: log_dir.to_path_buf(),
            reason: format!("serializing task.json: {e}"),
        })?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &json).map_err(|source| OrchestratorError::Io {
        context: format!("writing {}", tmp.display()),
        source,
    })?;
    fs::rename(&tmp, &path).map_err(|source| OrchestratorError::Io {
        context: format!("renaming {} to {}", tmp.display(), path.display()),
        source,
    })?;
    Ok(())
}

struct TaskWorkspaceScaffold<'a> {
    active_dir: &'a Path,
    code: &'a TaskCode,
    slug: &'a str,
    title: &'a str,
    description: Option<&'a str>,
    target_repos: &'a [String],
    now_iso: &'a str,
    initial_status: TaskStatus,
}

fn scaffold_task_workspace(scaffold: &TaskWorkspaceScaffold<'_>) -> Result<()> {
    let TaskWorkspaceScaffold {
        active_dir,
        code,
        slug,
        title,
        description,
        target_repos,
        now_iso,
        initial_status,
    } = *scaffold;
    crate::task_writer::scaffold_new_task_workspace(
        active_dir,
        crate::task_writer::WorkspaceScaffoldSpec {
            code,
            slug,
            title,
            description,
            target_repos,
            now_iso,
            initial_status,
        },
    )?;
    Ok(())
}

pub struct CreateWorktreeTaskRequest<'a> {
    pub repo_root: &'a Path,
    pub worktree_name: &'a str,
    pub worktree_path: &'a Path,
    pub branch: Option<String>,
    pub rebase_on_complete: bool,
    pub merge_on_complete: bool,
    pub params: NewTaskParams<'a>,
    pub target_repos: Vec<String>,
    pub dusky_home: Option<&'a Path>,
}

fn ensure_main_index_initialized(repo_root: &Path, dusky_home: Option<&Path>) -> Result<PathBuf> {
    let main_log = log_dir_for_named_worktree_with(repo_root, DEFAULT_WORKTREE, dusky_home);
    fs::create_dir_all(&main_log).map_err(|source| OrchestratorError::Io {
        context: format!("creating {}", main_log.display()),
        source,
    })?;
    let main_index = main_log.join("index.json");
    if !main_index.is_file() {
        fs::write(&main_index, "[]").map_err(|source| OrchestratorError::Io {
            context: format!("initialising {}", main_index.display()),
            source,
        })?;
    }
    Ok(main_index)
}

fn validate_task_slug<'a>(raw_slug: &'a str, repo_root: &Path) -> Result<&'a str> {
    let slug = raw_slug.trim();
    if slug.is_empty()
        || slug.contains('/')
        || slug.contains('\\')
        || slug.contains("..")
        || slug.contains(' ')
    {
        return Err(OrchestratorError::TaskInputInvalid {
            path: repo_root.to_path_buf(),
            reason: "invalid task slug".to_string(),
        });
    }
    Ok(slug)
}

fn derive_task_title(explicit_title: Option<&str>, slug: &str) -> String {
    match explicit_title {
        Some(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => slug
            .split('-')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let mut c = p.chars();
                match c.next() {
                    None => String::new(),
                    Some(f) => f.to_uppercase().chain(c).collect(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

pub fn create_worktree_task(req: CreateWorktreeTaskRequest<'_>) -> Result<TaskEntry> {
    let CreateWorktreeTaskRequest {
        repo_root,
        worktree_name,
        worktree_path,
        branch,
        rebase_on_complete,
        merge_on_complete,
        params,
        target_repos,
        dusky_home,
    } = req;
    let main_index = ensure_main_index_initialized(repo_root, dusky_home)?;
    let project_home = project_home_dir_for_repo_with(repo_root, dusky_home);
    let code = TaskQueue::reserve_next_task_code(&main_index, &project_home)?;

    let slug = validate_task_slug(params.slug, repo_root)?;
    let title = derive_task_title(params.title, slug);
    let description = params.description.map(str::trim).filter(|d| !d.is_empty());
    let priority = params.priority.unwrap_or("HIGH").trim().to_string();
    let initial_status = params.initial_status.unwrap_or(TaskStatus::TaskCreated);

    let log_dir = log_dir_for_named_worktree_with(repo_root, worktree_name, dusky_home);
    scaffold_task_workspace(&TaskWorkspaceScaffold {
        active_dir: &log_dir,
        code: &code,
        slug,
        title: &title,
        description,
        target_repos: &target_repos,
        now_iso: params.now_iso,
        initial_status,
    })?;

    let wt_key = canonical_worktree_key(worktree_path)?;
    let wt_path_str = worktree_path.to_string_lossy().into_owned();

    let entry = TaskEntry {
        code: code.clone(),
        slug: slug.to_string(),
        title,
        status: initial_status,
        priority,
        created: params.now_iso.to_string(),
        last_updated: params.now_iso.to_string(),
        description: description.map(str::to_string),
        commit: None,
        user_input: None,
        paused: params.paused.unwrap_or(true),
        pid: None,
        blocked_by: params.blocked_by.clone().unwrap_or_default(),
        mode: params
            .mode
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string),
        cli_override: None,
        archived: false,
        started_at: None,
        archived_at: None,
        deleted_at: None,
        target_repos,
        worktree_name: Some(worktree_name.to_string()),
        worktree_path: Some(wt_path_str.clone()),
        worktree_key: Some(wt_key),
        branch: branch.clone(),
        rebase_on_complete: Some(rebase_on_complete),
        merge_on_complete: Some(merge_on_complete),
        merged_at: None,
    };

    let doc = WorktreeTaskDocument {
        task: entry.clone(),
        worktree_name: worktree_name.to_string(),
        worktree_path: wt_path_str,
        branch,
        rebase_on_complete,
        merge_on_complete,
        merged_at: None,
    };
    write_worktree_task_document(&log_dir, &doc)?;
    Ok(entry)
}

pub fn scan_worktree_task_documents(project_home: &Path) -> Vec<WorktreeTaskDocument> {
    let Ok(entries) = fs::read_dir(project_home) else {
        return Vec::new();
    };
    let mut docs = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == DEFAULT_WORKTREE || name.starts_with('.') {
            continue;
        }
        let log_dir = entry.path().join("agent-work").join("log");
        let task_json = log_dir.join("task.json");
        if !task_json.is_file() {
            continue;
        }
        if let Ok(doc) = read_worktree_task_document(&log_dir) {
            docs.push(doc);
        }
    }
    docs
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(test)]
    use std::process::Command;

    fn init_git_repo(path: &Path) {
        Command::new("git")
            .args(["init", "-b", "main"])
            .current_dir(path)
            .status()
            .expect("git init");
        fs::write(path.join("README.md"), "hello").unwrap();
        Command::new("git")
            .args(["add", "README.md"])
            .current_dir(path)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "init"])
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .current_dir(path)
            .status()
            .unwrap();
    }

    #[test]
    fn ensure_worktrees_gitignore_appends_once() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);

        ensure_worktrees_gitignored(&repo).unwrap();
        let first = fs::read_to_string(repo.join(".gitignore")).unwrap();
        assert!(first.contains(".worktrees/"));

        ensure_worktrees_gitignored(&repo).unwrap();
        let second = fs::read_to_string(repo.join(".gitignore")).unwrap();
        assert_eq!(
            first.matches(".worktrees/").count(),
            second.matches(".worktrees/").count()
        );
    }

    #[test]
    fn create_managed_worktree_registers_branch_and_path() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);

        let wt_path = create_managed_worktree(&repo, "feature-a").unwrap();
        assert!(wt_path.is_dir());
        assert!(repo.join(".gitignore").is_file());

        let listed = list_worktrees_for_repo(&repo).unwrap();
        assert!(listed.iter().any(|e| e.name == "feature-a"
            && e.managed
            && e.branch.as_deref() == Some("dusky/feature-a")));
        let _ = home;
    }

    #[test]
    fn reserve_and_write_worktree_task_json() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);
        let wt = create_managed_worktree(&repo, "dev").unwrap();
        let now = "2026-01-01T00:00:00Z";
        let entry = create_worktree_task(CreateWorktreeTaskRequest {
            repo_root: &repo,
            worktree_name: "dev",
            worktree_path: &wt,
            branch: Some("dusky/dev".to_string()),
            rebase_on_complete: true,
            merge_on_complete: true,
            params: NewTaskParams {
                slug: "my-task",
                title: Some("My Task"),
                description: None,
                priority: Some("HIGH"),
                now_iso: now,
                initial_status: Some(TaskStatus::TaskCreated),
                paused: Some(true),
                blocked_by: None,
                mode: None,
            },
            target_repos: vec![repo.to_string_lossy().into_owned()],
            dusky_home: Some(home),
        })
        .unwrap();
        assert_eq!(entry.code.as_str(), "T1");
        let log_dir = log_dir_for_named_worktree_with(&repo, "dev", Some(home));
        assert!(log_dir.join("task.json").is_file());
        assert!(!log_dir.join("index.json").exists());
        let doc = read_worktree_task_document(&log_dir).unwrap();
        assert_eq!(doc.task.code.as_str(), "T1");
    }
}
