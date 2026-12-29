use dusky_core::control_plane::{CommandEnvelope, SubmitTask, TaskControlPlane};
use dusky_core::model::TaskStatus;
use dusky_core::traits::OutputSink;
use std::path::Path;

pub(crate) struct NewTaskOptions<'a> {
    pub slug: &'a str,
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub priority: &'a str,
    pub status: Option<&'a str>,
    pub created: bool,
}

pub(crate) fn run_list(sink: &dyn OutputSink, control_plane: &dyn TaskControlPlane) {
    match control_plane.list_pending_flow_codes() {
        Ok(codes) => {
            for code in codes {
                sink.write_line(code.as_str());
            }
        }
        Err(e) => {
            sink.write_err(&format!("Error loading index: {}", e));
            std::process::exit(1);
        }
    }
}

pub(crate) fn run_next_code(sink: &dyn OutputSink, control_plane: &dyn TaskControlPlane) {
    match control_plane.next_task_code() {
        Ok(code) => sink.write_line(code.as_str()),
        Err(e) => {
            sink.write_err(&format!("Error resolving next task code: {}", e));
            std::process::exit(1);
        }
    }
}

pub(crate) fn run_new(
    sink: &dyn OutputSink,
    control_plane: &dyn TaskControlPlane,
    active_dir: &Path,
    opts: NewTaskOptions<'_>,
) {
    let initial_status = resolve_initial_status(sink, opts.created, opts.status);

    let cmd = CommandEnvelope::local(SubmitTask {
        slug: opts.slug.to_string(),
        title: opts.title.map(str::to_string),
        description: opts.description.map(str::to_string),
        priority: Some(opts.priority.to_string()),
        initial_status,
        paused: None,
        blocked_by: None,
        mode: None,
        target_repos: Vec::new(),
    });
    match control_plane.submit_task(cmd) {
        Ok(entry) => sink.write_line(&format!(
            "Created task {} ({}-{}) in {}",
            entry.code,
            entry.code,
            entry.slug,
            active_dir.display()
        )),
        Err(e) => {
            sink.write_err(&format!("Error creating task: {}", e));
            std::process::exit(1);
        }
    }
}

fn resolve_initial_status(
    sink: &dyn OutputSink,
    created: bool,
    status: Option<&str>,
) -> Option<TaskStatus> {
    if created {
        return Some(TaskStatus::TaskCreated);
    }
    let st = status?;
    match st.trim().to_lowercase().as_str() {
        "created" | "task_created" | "taskcreated" => Some(TaskStatus::TaskCreated),
        "pending" => Some(TaskStatus::Pending),
        other => {
            sink.write_err(&format!("Unknown status '{other}', defaulting to PENDING"));
            Some(TaskStatus::Pending)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoSink;

    impl OutputSink for NoSink {
        fn write_line(&self, _line: &str) {}
        fn write_err(&self, _line: &str) {}
    }

    #[test]
    fn test_resolve_initial_status_created_flag() {
        let sink = NoSink;
        assert_eq!(
            resolve_initial_status(&sink, true, None),
            Some(TaskStatus::TaskCreated)
        );
    }

    #[test]
    fn test_resolve_initial_status_pending() {
        let sink = NoSink;
        assert_eq!(
            resolve_initial_status(&sink, false, Some("pending")),
            Some(TaskStatus::Pending)
        );
    }
}
