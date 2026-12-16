#[cfg(test)]
mod util_tests {
    use super::{exit_for, normalize_path, resolve_repo_root};
    use dusky_core::error::OrchestratorError;
    use std::fs;
    use std::path::{Path, PathBuf};

#[test]
fn test_busy_error_maps_to_distinct_exit_code() {
    let busy = OrchestratorError::TaskBusy {
        task: "T5".into(),
        owner: "owned by pid 1".into(),
        path: PathBuf::from("/x/.execution.lock"),
        remedy: "r".into(),
    };
    assert_eq!(exit_for(&busy), 75);
    assert_eq!(exit_for(&OrchestratorError::StageFailed("x".into())), 1);
}


#[test]
fn test_path_normalization_lexical_components() {
    assert_eq!(
        normalize_path(Path::new("/a/b/../c")),
        PathBuf::from("/a/c")
    );
    assert_eq!(
        normalize_path(Path::new("/a/./b/./c")),
        PathBuf::from("/a/b/c")
    );
    assert_eq!(normalize_path(Path::new("a/b/../../c")), PathBuf::from("c"));
    assert_eq!(normalize_path(Path::new(".")), PathBuf::from("."));
}

#[test]
fn test_resolve_repo_root_precedence_and_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("sub_project");
    fs::create_dir_all(&project).unwrap();

    // 1. Explicit existing path resolves to absolute normalized path
    let explicit_res = resolve_repo_root(Some(project.clone())).unwrap();
    assert_eq!(explicit_res, project.canonicalize().unwrap());

    // 2. Explicit non-existent path returns Err with diagnostic
    let non_existent = tmp.path().join("missing_dir");
    let err_res = resolve_repo_root(Some(non_existent.clone()));
    assert!(err_res.is_err());
    assert!(err_res.unwrap_err().contains(&format!(
        "repository root not found: {}",
        non_existent.display()
    )));

    // 3. Fallback to current directory when None and env vars unset
    let default_res = resolve_repo_root(None).unwrap();
    assert!(default_res.is_absolute());
}

#[cfg(unix)]
#[test]
fn test_resolve_repo_root_symlink_parent_resolves_intended() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();

    let actual_nested = base.join("actual/nested");
    let actual_project = base.join("actual/project");
    let caller = base.join("caller");
    let caller_project = base.join("caller/project");

    fs::create_dir_all(&actual_nested).unwrap();
    fs::create_dir_all(&actual_project).unwrap();
    fs::create_dir_all(&caller).unwrap();
    fs::create_dir_all(&caller_project).unwrap();

    let symlink_path = caller.join("link");
    std::os::unix::fs::symlink(&actual_nested, &symlink_path).unwrap();

    let input_path = symlink_path.join("../project");
    let resolved = resolve_repo_root(Some(input_path)).unwrap();

    assert_eq!(resolved, actual_project);
    assert_ne!(resolved, caller_project);
}

}
