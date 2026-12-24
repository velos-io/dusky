use crate::dusky_home::{
    log_dir_for_named_worktree, log_dir_for_named_worktree_with, project_home_dir_for_repo_with,
    DEFAULT_WORKTREE,
};
use crate::error::{OrchestratorError, Result};
use crate::model::{StageKind, TaskStatus};
use crate::queue::TaskQueue;
use crate::status_log::StatusLog;
use crate::worktree::{run_git, write_worktree_task_document, WorktreeTaskDocument};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

pub const MERGE_LOCK_FILE: &str = ".merge.lock";
pub const MAIN_DIRTY_ATTN_USER_INPUT: &str =
    "ATTN: uncommitted changes on main — commit or stash before merge";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostCommitWorktreeOutcome {
    SkippedMainWorktree,
    SkippedRebaseDisabled,
    Rebased,
    RebaseConflict,
    Merged,
    MainDirtyHold,
}

struct MergeLockGuard {
    _lock: crate::file_lock::FileLockGuard,
}

impl MergeLockGuard {
    fn acquire(project_home: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(project_home)?;
        let lock_path = project_home.join(MERGE_LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        let _lock = crate::file_lock::FileLockGuard::acquire_exclusive(
            file,
            std::time::Duration::from_secs(120),
            std::time::Duration::from_millis(10),
        )?;
        Ok(Self { _lock })
    }
}

pub fn merge_lock_path_for_repo(repo_main: &Path) -> PathBuf {
    merge_lock_path_for_repo_with(repo_main, None)
}

pub fn merge_lock_path_for_repo_with(
    repo_main: &Path,
    dusky_home_override: Option<&Path>,
) -> PathBuf {
    project_home_dir_for_repo_with(repo_main, dusky_home_override).join(MERGE_LOCK_FILE)
}

fn rebase_onto_ref(repo_main: &Path) -> Result<String> {
    let mut def = crate::worktree::resolve_default_branch(repo_main)?;
    if let Some(local) = def.strip_prefix("origin/") {
        let verify = run_git(
            repo_main,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{local}"),
            ],
        )?;
        if verify.status.success() {
            def = local.to_string();
        }
    }
    Ok(def)
}

fn porcelain_clean(repo: &Path) -> Result<bool> {
    let out = run_git(repo, &["status", "--porcelain"])?;
    if !out.status.success() {
        return Err(OrchestratorError::TaskInputInvalid {
            path: repo.to_path_buf(),
            reason: format!(
                "git status failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

fn conflicting_files(worktree_path: &Path) -> Vec<String> {
    let Ok(out) = run_git(worktree_path, &["diff", "--name-only", "--diff-filter=U"]) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn log_rebase_conflict(worktree_path: &Path, files: &[String]) {
    crate::diagnostics::emit(&format!(
        "rebase conflict in worktree {}: {}",
        worktree_path.display(),
        if files.is_empty() {
            "(files unknown)".to_string()
        } else {
            files.join(", ")
        }
    ));
}

fn reconcile_task_to_main_index(main_index: &Path, doc: &WorktreeTaskDocument) -> Result<()> {
    let entry = doc.task.clone();
    TaskQueue::update_index(main_index, |tasks| {
        if let Some(existing) = tasks.iter_mut().find(|t| t.code == entry.code) {
            *existing = entry.clone();
        } else {
            tasks.push(entry.clone());
        }
        Ok(())
    })
}

fn persist_worktree_document(doc: &WorktreeTaskDocument) -> Result<()> {
    let repo =
        doc.task
            .target_repos
            .first()
            .ok_or_else(|| OrchestratorError::TaskInputInvalid {
                path: PathBuf::new(),
                reason: "worktree task missing target_repos for persistence".to_string(),
            })?;
    let log_dir = log_dir_for_named_worktree(Path::new(repo), &doc.worktree_name);
    write_worktree_task_document(&log_dir, doc)
}

fn git_head_in(worktree_path: &Path) -> Result<String> {
    let out = run_git(worktree_path, &["rev-parse", "HEAD"])?;
    if !out.status.success() {
        return Err(OrchestratorError::TaskInputInvalid {
            path: worktree_path.to_path_buf(),
            reason: format!(
                "git rev-parse HEAD failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn ensure_main_index_file(repo_main: &Path, dusky_home_override: Option<&Path>) -> Result<PathBuf> {
    let main_log =
        log_dir_for_named_worktree_with(repo_main, DEFAULT_WORKTREE, dusky_home_override);
    let main_index = main_log.join("index.json");
    if !main_index.is_file() {
        fs::write(&main_index, "[]").map_err(|source| OrchestratorError::Io {
            context: format!("initialising {}", main_index.display()),
            source,
        })?;
    }
    Ok(main_index)
}

fn record_and_persist(main_index: &Path, doc: &WorktreeTaskDocument) -> Result<()> {
    reconcile_task_to_main_index(main_index, doc)?;
    persist_worktree_document(doc)
}

fn handle_rebase_conflict(
    worktree_path: &Path,
    main_index: &Path,
    doc: &mut WorktreeTaskDocument,
    merge_on_complete: bool,
) -> Result<PostCommitWorktreeOutcome> {
    let conflicts = conflicting_files(worktree_path);
    log_rebase_conflict(worktree_path, &conflicts);
    let _ = run_git(worktree_path, &["rebase", "--abort"]);
    doc.task.status = TaskStatus::RebaseConflict;
    doc.task.paused = true;
    doc.task.user_input = None;
    doc.rebase_on_complete = true;
    doc.merge_on_complete = merge_on_complete;
    record_and_persist(main_index, doc)?;
    Ok(PostCommitWorktreeOutcome::RebaseConflict)
}

fn merge_rebased_branch(
    repo_main: &Path,
    branch: &str,
    main_index: &Path,
    doc: &mut WorktreeTaskDocument,
    now_iso: &str,
) -> Result<PostCommitWorktreeOutcome> {
    if !porcelain_clean(repo_main)? {
        doc.task.paused = true;
        doc.task.user_input = Some(MAIN_DIRTY_ATTN_USER_INPUT.to_string());
        doc.merge_on_complete = true;
        doc.rebase_on_complete = true;
        record_and_persist(main_index, doc)?;
        return Ok(PostCommitWorktreeOutcome::MainDirtyHold);
    }

    let merge = run_git(repo_main, &["merge", "--ff-only", branch])?;
    if !merge.status.success() {
        return Err(OrchestratorError::TaskInputInvalid {
            path: repo_main.to_path_buf(),
            reason: format!(
                "git merge --ff-only {branch} failed: {}",
                String::from_utf8_lossy(&merge.stderr)
            ),
        });
    }
    doc.merged_at = Some(now_iso.to_string());
    doc.task.merged_at = Some(now_iso.to_string());
    doc.task.status = TaskStatus::TaskCompleted;
    doc.task.paused = false;
    doc.task.user_input = None;
    doc.rebase_on_complete = true;
    doc.merge_on_complete = true;
    record_and_persist(main_index, doc)?;
    Ok(PostCommitWorktreeOutcome::Merged)
}

#[allow(clippy::too_many_arguments)]
pub fn post_commit_worktree_flow(
    repo_main: &Path,
    worktree_path: &Path,
    branch: &str,
    doc: &mut WorktreeTaskDocument,
    rebase_on_complete: bool,
    merge_on_complete: bool,
    now_iso: &str,
    dusky_home_override: Option<&Path>,
) -> Result<PostCommitWorktreeOutcome> {
    if doc.worktree_name == DEFAULT_WORKTREE {
        return Ok(PostCommitWorktreeOutcome::SkippedMainWorktree);
    }

    let project_home = project_home_dir_for_repo_with(repo_main, dusky_home_override);
    let _merge_guard =
        MergeLockGuard::acquire(&project_home).map_err(|source| OrchestratorError::Io {
            context: format!(
                "acquiring merge lock at {}",
                merge_lock_path_for_repo_with(repo_main, dusky_home_override).display()
            ),
            source,
        })?;

    let main_index = ensure_main_index_file(repo_main, dusky_home_override)?;

    doc.task.last_updated = now_iso.to_string();
    if let Ok(head) = git_head_in(worktree_path) {
        doc.task.commit = Some(head);
    }

    if !rebase_on_complete {
        doc.rebase_on_complete = false;
        doc.merge_on_complete = merge_on_complete;
        if doc.task.status != TaskStatus::RebaseConflict {
            doc.task.status = TaskStatus::TaskCompleted;
            doc.task.paused = false;
        }
        record_and_persist(&main_index, doc)?;
        return Ok(PostCommitWorktreeOutcome::SkippedRebaseDisabled);
    }

    if doc.task.status == TaskStatus::RebaseConflict {
        record_and_persist(&main_index, doc)?;
        return Ok(PostCommitWorktreeOutcome::RebaseConflict);
    }

    let onto = rebase_onto_ref(repo_main)?;
    let rebase = run_git(worktree_path, &["rebase", &onto])?;
    if !rebase.status.success() {
        return handle_rebase_conflict(worktree_path, &main_index, doc, merge_on_complete);
    }

    if let Ok(head) = git_head_in(worktree_path) {
        doc.task.commit = Some(head);
    }

    if merge_on_complete {
        return merge_rebased_branch(repo_main, branch, &main_index, doc, now_iso);
    }

    doc.task.status = TaskStatus::TaskCompleted;
    doc.task.paused = false;
    doc.rebase_on_complete = true;
    doc.merge_on_complete = false;
    record_and_persist(&main_index, doc)?;
    Ok(PostCommitWorktreeOutcome::Rebased)
}

fn task_folder_name(doc: &WorktreeTaskDocument) -> String {
    format!("{}-{}", doc.task.code.as_str(), doc.task.slug)
}

fn git_commit_complete_for_worktree_task(
    repo_main: &Path,
    doc: &WorktreeTaskDocument,
) -> Option<(PathBuf, String)> {
    let log_dir = log_dir_for_named_worktree(repo_main, &doc.worktree_name);
    let task_dir = log_dir.join(task_folder_name(doc));
    let status_path = task_dir.join("status.log");
    if !status_path.is_file() {
        return None;
    }
    let log = StatusLog::load_from_file(&status_path).ok()?;
    if log.get_stage_status(StageKind::Commit) != "complete" {
        return None;
    }
    let worktree_path = doc
        .task
        .worktree_path
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&doc.worktree_path));
    let commit = git_head_in(&worktree_path).ok()?;
    Some((log_dir, commit))
}

fn should_run_post_commit(doc: &WorktreeTaskDocument, worktree_head: &str) -> bool {
    if doc.task.status == TaskStatus::RebaseConflict {
        return false;
    }
    if doc.rebase_on_complete
        && doc.merge_on_complete
        && doc.merged_at.is_none()
        && doc.task.user_input.as_deref() == Some(MAIN_DIRTY_ATTN_USER_INPUT)
    {
        return true;
    }
    if doc.merged_at.is_some() {
        return false;
    }
    if matches!(
        doc.task.status,
        TaskStatus::TaskCompleted | TaskStatus::Completed
    ) && doc.task.commit.as_deref() == Some(worktree_head)
    {
        return false;
    }
    doc.task.commit.as_deref() != Some(worktree_head)
}

pub fn reconcile_worktree_tasks_for_repo(
    repo_main: &Path,
    now_iso: &str,
) -> Result<Vec<WorktreeTaskDocument>> {
    reconcile_worktree_tasks_for_repo_with(repo_main, now_iso, None)
}

pub fn reconcile_worktree_tasks_for_repo_with(
    repo_main: &Path,
    now_iso: &str,
    dusky_home_override: Option<&Path>,
) -> Result<Vec<WorktreeTaskDocument>> {
    let project_home = project_home_dir_for_repo_with(repo_main, dusky_home_override);
    let mut docs = crate::worktree::scan_worktree_task_documents(&project_home);
    for doc in &mut docs {
        let Some((_log_dir, worktree_head)) = git_commit_complete_for_worktree_task(repo_main, doc)
        else {
            continue;
        };
        if !should_run_post_commit(doc, &worktree_head) {
            continue;
        }
        let worktree_path = doc
            .task
            .worktree_path
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&doc.worktree_path));
        let branch = doc
            .branch
            .as_deref()
            .or(doc.task.branch.as_deref())
            .unwrap_or("")
            .to_string();
        if branch.is_empty() {
            continue;
        }
        let rebase = doc.rebase_on_complete;
        let merge = doc.merge_on_complete;
        let mut mutable = doc.clone();
        let _ = post_commit_worktree_flow(
            repo_main,
            &worktree_path,
            &branch,
            &mut mutable,
            rebase,
            merge,
            now_iso,
            dusky_home_override,
        )?;
        *doc = mutable;
    }
    Ok(docs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dusky_home::log_dir_for_named_worktree_with;
    use crate::model::TaskCode;
    use crate::model::TaskEntry;
    use crate::worktree::{
        create_managed_worktree, ensure_worktrees_gitignored, MANAGED_WORKTREES_DIR,
    };
    #[cfg(test)]
    use std::process::Command;
    use std::sync::MutexGuard;

    fn env_lock() -> MutexGuard<'static, ()> {
        crate::dusky_home::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn test_dusky_home(tmp: &tempfile::TempDir) -> PathBuf {
        tmp.path().join("dusky-state")
    }

    fn init_git_repo(path: &Path) {
        Command::new("git")
            .args(["init", "-b", "main"])
            .current_dir(path)
            .status()
            .expect("git init");
        Command::new("git")
            .args(["config", "user.email", "test@example.com"])
            .current_dir(path)
            .status()
            .unwrap();
        Command::new("git")
            .args(["config", "user.name", "test"])
            .current_dir(path)
            .status()
            .unwrap();
    }

    fn commit_file(repo: &Path, path: &str, content: &str, msg: &str) {
        fs::write(repo.join(path), content).unwrap();
        Command::new("git")
            .args(["add", path])
            .current_dir(repo)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", msg])
            .current_dir(repo)
            .status()
            .unwrap();
    }

    fn scaffold_worktree_task_doc(
        repo: &Path,
        wt_name: &str,
        wt_path: &Path,
        branch: &str,
        rebase: bool,
        merge: bool,
        dusky_home: &Path,
    ) -> (WorktreeTaskDocument, PathBuf) {
        let log_dir = log_dir_for_named_worktree_with(repo, wt_name, Some(dusky_home));
        fs::create_dir_all(&log_dir).unwrap();
        let main_log = log_dir_for_named_worktree_with(repo, DEFAULT_WORKTREE, Some(dusky_home));
        fs::create_dir_all(&main_log).unwrap();
        fs::write(main_log.join("index.json"), "[]").unwrap();

        let doc = WorktreeTaskDocument {
            task: TaskEntry {
                code: TaskCode::new("T1".to_string()).unwrap(),
                slug: "feature-work".to_string(),
                title: "Feature Work".to_string(),
                status: TaskStatus::ReviewDone,
                priority: "HIGH".to_string(),
                created: "2026-01-01T00:00:00Z".to_string(),
                last_updated: "2026-01-01T00:00:00Z".to_string(),
                description: None,
                commit: None,
                user_input: None,
                paused: false,
                pid: None,
                blocked_by: vec![],
                mode: None,
                cli_override: None,
                archived: false,
                started_at: None,
                archived_at: None,
                deleted_at: None,
                target_repos: vec![repo.to_string_lossy().into_owned()],
                worktree_name: Some(wt_name.to_string()),
                worktree_path: Some(wt_path.to_string_lossy().into_owned()),
                worktree_key: None,
                branch: Some(branch.to_string()),
                rebase_on_complete: Some(rebase),
                merge_on_complete: Some(merge),
                merged_at: None,
            },
            worktree_name: wt_name.to_string(),
            worktree_path: wt_path.to_string_lossy().into_owned(),
            branch: Some(branch.to_string()),
            rebase_on_complete: rebase,
            merge_on_complete: merge,
            merged_at: None,
        };
        write_worktree_task_document(&log_dir, &doc).unwrap();
        let task_dir = log_dir.join("T1-feature-work");
        fs::create_dir_all(&task_dir).unwrap();
        fs::write(
            task_dir.join("status.log"),
            "git-commit:\n  status: complete\n  commit: deadbeef\n",
        )
        .unwrap();
        (doc, log_dir)
    }

    #[test]
    fn post_commit_clean_rebase_ff_merge_updates_index() {
        let _guard = env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let home = test_dusky_home(&tmp);
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);
        commit_file(&repo, "base.txt", "base\n", "base");

        ensure_worktrees_gitignored(&repo).unwrap();
        let wt = create_managed_worktree(&repo, "feat").unwrap();
        if repo.join(".gitignore").is_file() {
            Command::new("git")
                .args(["add", ".gitignore"])
                .current_dir(&repo)
                .status()
                .unwrap();
            Command::new("git")
                .args(["commit", "-m", "ignore worktrees"])
                .current_dir(&repo)
                .status()
                .unwrap();
        }
        commit_file(&wt, "feature.txt", "feature\n", "feature commit");

        Command::new("git")
            .args(["checkout", "main"])
            .current_dir(&repo)
            .status()
            .unwrap();
        commit_file(&repo, "mainline.txt", "main\n", "advance main");

        let branch = "dusky/feat".to_string();
        let (mut doc, _log_dir) =
            scaffold_worktree_task_doc(&repo, "feat", &wt, &branch, true, true, &home);

        let outcome = post_commit_worktree_flow(
            &repo,
            &wt,
            &branch,
            &mut doc,
            true,
            true,
            "2026-02-01T00:00:00Z",
            Some(&home),
        )
        .unwrap();
        assert_eq!(outcome, PostCommitWorktreeOutcome::Merged);
        assert!(doc.merged_at.is_some());
        assert!(porcelain_clean(&repo).unwrap());

        let main_index = log_dir_for_named_worktree_with(&repo, DEFAULT_WORKTREE, Some(&home))
            .join("index.json");
        let tasks = TaskQueue::load_index(&main_index).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].code.as_str(), "T1");
        assert!(tasks[0].merged_at.is_some());
    }

    #[test]
    fn post_commit_rebase_conflict_aborts_and_blocks() {
        let _guard = env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let home = test_dusky_home(&tmp);
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);
        commit_file(&repo, "shared.txt", "base line\n", "init");

        let wt_path = repo.join(MANAGED_WORKTREES_DIR).join("conf");
        fs::create_dir_all(wt_path.parent().unwrap()).unwrap();
        Command::new("git")
            .args([
                "worktree",
                "add",
                "-b",
                "dusky/conf",
                wt_path.to_str().unwrap(),
                "main",
            ])
            .current_dir(&repo)
            .status()
            .unwrap();

        fs::write(wt_path.join("shared.txt"), "worktree change\n").unwrap();
        Command::new("git")
            .args(["add", "shared.txt"])
            .current_dir(&wt_path)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "wt commit"])
            .current_dir(&wt_path)
            .status()
            .unwrap();
        let wt_head_before = git_head_in(&wt_path).unwrap();

        Command::new("git")
            .args(["checkout", "main"])
            .current_dir(&repo)
            .status()
            .unwrap();
        fs::write(repo.join("shared.txt"), "main change\n").unwrap();
        Command::new("git")
            .args(["add", "shared.txt"])
            .current_dir(&repo)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "main diverge"])
            .current_dir(&repo)
            .status()
            .unwrap();

        let branch = "dusky/conf".to_string();
        let (mut doc, _) =
            scaffold_worktree_task_doc(&repo, "conf", &wt_path, &branch, true, true, &home);

        let outcome = post_commit_worktree_flow(
            &repo,
            &wt_path,
            &branch,
            &mut doc,
            true,
            true,
            "2026-02-01T00:00:00Z",
            Some(&home),
        )
        .unwrap();
        assert_eq!(outcome, PostCommitWorktreeOutcome::RebaseConflict);
        assert_eq!(doc.task.status, TaskStatus::RebaseConflict);
        assert!(doc.task.paused);
        assert_eq!(git_head_in(&wt_path).unwrap(), wt_head_before);
    }

    #[test]
    fn post_commit_dirty_main_holds_before_merge() {
        let _guard = env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let home = test_dusky_home(&tmp);
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);
        commit_file(&repo, "base.txt", "base\n", "base");

        let wt = create_managed_worktree(&repo, "hold").unwrap();
        commit_file(&wt, "feature.txt", "f\n", "feature");

        fs::write(repo.join("dirty-local.txt"), "uncommitted\n").unwrap();

        let branch = "dusky/hold".to_string();
        let (mut doc, _) =
            scaffold_worktree_task_doc(&repo, "hold", &wt, &branch, true, true, &home);

        let outcome = post_commit_worktree_flow(
            &repo,
            &wt,
            &branch,
            &mut doc,
            true,
            true,
            "2026-02-01T00:00:00Z",
            Some(&home),
        )
        .unwrap();
        assert_eq!(outcome, PostCommitWorktreeOutcome::MainDirtyHold);
        assert_eq!(
            doc.task.user_input.as_deref(),
            Some(MAIN_DIRTY_ATTN_USER_INPUT)
        );
        assert!(doc.merged_at.is_none());
        assert!(doc.task.paused);
        assert!(repo.join("dirty-local.txt").is_file());
        assert!(fs::read_to_string(repo.join("dirty-local.txt"))
            .unwrap()
            .contains("uncommitted"));
    }

    #[test]
    fn post_commit_skips_rebase_when_disabled() {
        let _guard = env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let home = test_dusky_home(&tmp);
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);
        commit_file(&repo, "base.txt", "base\n", "base");
        let wt = create_managed_worktree(&repo, "skip").unwrap();
        commit_file(&wt, "feature.txt", "f\n", "feature");

        Command::new("git")
            .args(["checkout", "main"])
            .current_dir(&repo)
            .status()
            .unwrap();
        commit_file(&repo, "mainline.txt", "m\n", "main advance");

        let branch = "dusky/skip".to_string();
        let (mut doc, _) =
            scaffold_worktree_task_doc(&repo, "skip", &wt, &branch, false, true, &home);
        let main_before = git_head_in(&repo).unwrap();

        let outcome = post_commit_worktree_flow(
            &repo,
            &wt,
            &branch,
            &mut doc,
            false,
            true,
            "2026-02-01T00:00:00Z",
            Some(&home),
        )
        .unwrap();
        assert_eq!(outcome, PostCommitWorktreeOutcome::SkippedRebaseDisabled);
        assert_eq!(git_head_in(&repo).unwrap(), main_before);

        let main_index = log_dir_for_named_worktree_with(&repo, DEFAULT_WORKTREE, Some(&home))
            .join("index.json");
        let tasks = TaskQueue::load_index(&main_index).unwrap();
        assert_eq!(tasks.len(), 1);
    }
}
