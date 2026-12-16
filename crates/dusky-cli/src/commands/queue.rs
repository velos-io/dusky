//! Queue subcommands: `list`, `new`, `next-code` (T345).

use dusky_core::config::AgentConfig;
use dusky_core::model::TaskStatus;
use dusky_core::queue::{NewTaskParams, TaskQueue};
use dusky_core::traits::{Clock, OutputSink};
use dusky_core::TaskWriter;

/// Parsed `dusky new` subcommand fields.
pub(crate) struct NewTaskOptions<'a> {
    pub slug: &'a str,
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub priority: &'a str,
    pub status: Option<&'a str>,
    pub created: bool,
}

pub(crate) fn run_list(sink: &dyn OutputSink, config: &AgentConfig) {
    let index_path = config.active_dir.join("index.json");
    match TaskQueue::load_index(&index_path) {
        Ok(tasks) => {
            for code in TaskQueue::list_pending_flow_codes(&tasks) {
                sink.write_line(code.as_str());
            }
        }
        Err(e) => {
            sink.write_err(&format!("Error loading index: {}", e));
            std::process::exit(1);
        }
    }
}

pub(crate) fn run_next_code(sink: &dyn OutputSink, config: &AgentConfig) {
    let index_path = config.active_dir.join("index.json");
    match TaskQueue::next_task_code(&index_path) {
        Ok(code) => sink.write_line(code.as_str()),
        Err(e) => {
            sink.write_err(&format!("Error resolving next task code: {}", e));
            std::process::exit(1);
        }
    }
}

pub(crate) fn run_new<C: Clock>(
    sink: &dyn OutputSink,
    clock: &C,
    config: &AgentConfig,
    opts: NewTaskOptions<'_>,
) {
    let initial_status = resolve_initial_status(sink, opts.created, opts.status);

    let index_path = config.active_dir.join("index.json");
    let now_iso = clock.now_iso8601();
    match TaskWriter::create_indexed(
        &index_path,
        &config.active_dir,
        NewTaskParams {
            slug: opts.slug,
            title: opts.title,
            description: opts.description,
            priority: Some(opts.priority),
            now_iso: &now_iso,
            initial_status,
            paused: None,
            blocked_by: None,
            mode: None,
        },
        Vec::new(),
    ) {
        Ok(entry) => sink.write_line(&format!(
            "Created task {} ({}-{}) in {}",
            entry.code,
            entry.code,
            entry.slug,
            config.active_dir.display()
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
