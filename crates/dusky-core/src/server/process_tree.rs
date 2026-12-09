//! Process-tree discovery and bounded SIGTERM/SIGKILL termination helpers.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcessTreeTermination {
    pub success: bool,
    pub killed_pids: Vec<u32>,
}

/// Recursively find all descendant PIDs and process groups for a given root PID.
#[cfg(unix)]
pub(crate) fn find_process_tree(
    root_pid: u32,
) -> (
    std::collections::HashSet<u32>,
    std::collections::HashSet<u32>,
) {
    use std::collections::HashSet;
    let mut tree_pids = HashSet::new();
    let mut tree_pgids = HashSet::new();
    let my_pid = std::process::id();

    let Some(_root) = crate::unix_pid::UnixPid::new(root_pid) else {
        return (tree_pids, tree_pgids);
    };
    if root_pid == my_pid {
        return (tree_pids, tree_pgids);
    }

    tree_pids.insert(root_pid);
    let my_pgid = crate::unix_pid::UnixPid::current_process_group();
    if let Some(root_pgid) = _root.process_group_id() {
        if root_pgid.as_i32() != my_pgid && root_pgid.as_u32() != my_pid {
            tree_pgids.insert(root_pgid.as_u32());
        }
    }

    if let Ok(output) = crate::bounded_cmd::run_command_with_timeout(
        "ps",
        ["-ax", "-o", "pid=,ppid=,pgid="],
        None,
        crate::bounded_cmd::DEFAULT_PS_TIMEOUT,
    ) {
        if let Ok(text) = String::from_utf8(output.stdout) {
            let mut changed = true;
            while changed {
                changed = false;
                for line in text.lines() {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 3 {
                        if let (Ok(pid), Ok(ppid), Ok(pgid)) = (
                            parts[0].parse::<u32>(),
                            parts[1].parse::<u32>(),
                            parts[2].parse::<i32>(),
                        ) {
                            if pid <= 1 || pid == my_pid {
                                continue;
                            }
                            if tree_pids.contains(&ppid) && !tree_pids.contains(&pid) {
                                tree_pids.insert(pid);
                                if let Ok(raw) = u32::try_from(pgid) {
                                    if let Some(g) = crate::unix_pid::UnixPid::new(raw) {
                                        if g.as_i32() != my_pgid && g.as_u32() != my_pid {
                                            tree_pgids.insert(g.as_u32());
                                        }
                                    }
                                }
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
    }

    (tree_pids, tree_pgids)
}

/// Check if a process is still actively running (not exited or in zombie state).
#[cfg(unix)]
pub(super) fn is_process_active(pid: u32) -> bool {
    let Some(proc_id) = crate::unix_pid::UnixPid::new(pid) else {
        return false;
    };
    if !proc_id.probe_alive() {
        return false;
    }

    // Process exists in kernel table; check if it has already terminated into a zombie
    let pid_str = pid.to_string();
    if let Ok(output) = crate::bounded_cmd::run_command_with_timeout(
        "ps",
        ["-o", "state=", "-p", pid_str.as_str()],
        None,
        crate::bounded_cmd::DEFAULT_PS_TIMEOUT,
    ) {
        if let Ok(state) = String::from_utf8(output.stdout) {
            let s = state.trim();
            if s.starts_with('Z') {
                return false;
            }
        }
    }

    true
}

#[cfg(not(unix))]
fn is_process_active(_pid: u32) -> bool {
    false
}

/// Terminate an owned process tree using bounded two-stage escalation (SIGTERM then SIGKILL).
#[cfg(unix)]
pub(crate) fn terminate_process_tree(root_pid: u32) -> ProcessTreeTermination {
    let my_pid = std::process::id();
    let my_pgid = crate::unix_pid::UnixPid::current_process_group();
    if crate::unix_pid::UnixPid::new(root_pid).is_none() || root_pid == my_pid {
        return ProcessTreeTermination {
            success: true,
            killed_pids: Vec::new(),
        };
    }

    let (tree_pids, tree_pgids) = find_process_tree(root_pid);
    if tree_pids.is_empty() {
        return ProcessTreeTermination {
            success: true,
            killed_pids: Vec::new(),
        };
    }

    // 1. Stage 1: Send SIGTERM (15) to all descendant process groups and individual PIDs
    for &pgid in &tree_pgids {
        if let Some(g) = crate::unix_pid::UnixPid::new(pgid) {
            if g.as_i32() != my_pgid && g.as_u32() != my_pid {
                let _ = g.signal_group(15);
            }
        }
    }
    for &pid in &tree_pids {
        if let Some(p) = crate::unix_pid::UnixPid::new(pid) {
            if p.as_u32() != my_pid {
                let _ = p.signal_process(15);
            }
        }
    }

    // Wait up to 100ms for clean termination
    let mut all_exited = false;
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        let any_alive = tree_pids
            .iter()
            .any(|&p| p > 1 && p != my_pid && is_process_active(p));
        if !any_alive {
            all_exited = true;
            break;
        }
    }

    // 2. Stage 2: Escalate to SIGKILL (9) if any process is still alive
    if !all_exited {
        for &pgid in &tree_pgids {
            if let Some(g) = crate::unix_pid::UnixPid::new(pgid) {
                if g.as_i32() != my_pgid && g.as_u32() != my_pid {
                    let _ = g.signal_group(9);
                }
            }
        }
        for &pid in &tree_pids {
            if let Some(p) = crate::unix_pid::UnixPid::new(pid) {
                if p.as_u32() != my_pid {
                    let _ = p.signal_process(9);
                }
            }
        }

        // Wait up to another 100ms for SIGKILL
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            let any_alive = tree_pids
                .iter()
                .any(|&p| p > 1 && p != my_pid && is_process_active(p));
            if !any_alive {
                all_exited = true;
                break;
            }
        }
    }

    let mut killed_list: Vec<u32> = tree_pids.into_iter().collect();
    killed_list.sort_unstable();

    ProcessTreeTermination {
        success: all_exited,
        killed_pids: killed_list,
    }
}

#[cfg(not(unix))]
pub(crate) fn terminate_process_tree(root_pid: u32) -> ProcessTreeTermination {
    ProcessTreeTermination {
        success: true,
        killed_pids: vec![root_pid],
    }
}

/// Terminate a running process by PID using SIGTERM on Unix platforms.
#[cfg(unix)]
pub(super) fn terminate_pid(pid: u32) -> bool {
    terminate_process_tree(pid).success
}

#[cfg(not(unix))]
pub(super) fn terminate_pid(_pid: u32) -> bool {
    false
}
