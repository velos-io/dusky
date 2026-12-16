//! `doc` and `version` subcommands (T346).

use crate::commands::VERSION_WITH_BUILD_DATE;
use crate::runner::{CommandSpec, ProcessRunner};
use dusky_core::error::{OrchestratorError, Result};
use dusky_core::traits::OutputSink;
use std::fs;
use std::path::Path;

pub(crate) const USER_GUIDE_HTML: &str = include_str!("../../../../docs/user-guide.html");

pub(crate) fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn render_guide_html(raw_html: &str, raw_bin_name: &str) -> String {
    let escaped = html_escape(raw_bin_name);
    raw_html.replace(
        "<span class=\"cli-exe\">dusky</span>",
        &format!("<span class=\"cli-exe\">{}</span>", escaped),
    )
}

pub(crate) fn run_version(sink: &dyn OutputSink) {
    sink.write_line(&format!("dusky {}", VERSION_WITH_BUILD_DATE));
}

pub(crate) fn open_user_guide(sink: &dyn OutputSink) -> Result<()> {
    let raw_bin = std::env::args()
        .next()
        .unwrap_or_else(|| "dusky".to_string());
    let bin_name = Path::new(&raw_bin)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("dusky");

    let rendered = render_guide_html(USER_GUIDE_HTML, bin_name);

    let doc_dir = std::env::temp_dir().join(format!("dusky-doc-{}", std::process::id()));
    fs::create_dir_all(&doc_dir).map_err(|e| OrchestratorError::Io {
        context: format!("creating doc temporary directory {}", doc_dir.display()),
        source: e,
    })?;

    let doc_path = doc_dir.join("user-guide.html");
    fs::write(&doc_path, rendered).map_err(|e| OrchestratorError::Io {
        context: format!("writing rendered user guide {}", doc_path.display()),
        source: e,
    })?;

    if let Ok(custom_opener) = std::env::var("AGENT_DOC_OPENER") {
        if !custom_opener.is_empty() {
            let mut spec = CommandSpec::new(custom_opener);
            spec.arg(&doc_path);
            let _ = ProcessRunner::run(&spec);
            sink.write_line(&format!("Opened user guide: {}", doc_path.display()));
            return Ok(());
        }
    }

    if std::env::var("AGENT_SKIP_BROWSER_OPEN").as_deref() == Ok("1") {
        sink.write_line(&format!("Documentation rendered: {}", doc_path.display()));
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        let mut spec = CommandSpec::new("open");
        spec.arg(&doc_path);
        if let Err(e) = ProcessRunner::run(&spec) {
            sink.write_err(&format!("failed to open browser: {}", e));
            return Err(e);
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mut spec = CommandSpec::new("xdg-open");
        spec.arg(&doc_path);
        let _ = ProcessRunner::run(&spec);
    }

    #[cfg(target_os = "windows")]
    {
        let mut spec = CommandSpec::new("cmd");
        spec.args(["/C", "start", ""]).arg(&doc_path);
        let _ = ProcessRunner::run(&spec);
    }

    sink.write_line(&format!("Opened user guide: {}", doc_path.display()));
    Ok(())
}

pub(crate) fn run_doc(sink: &dyn OutputSink) {
    if let Err(e) = open_user_guide(sink) {
        sink.write_err(&format!("Failed to open guide: {}", e));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::render_guide_html;

    #[test]
    fn test_render_guide_html_and_escaping() {
        let sample = "<code><span class=\"cli-exe\">dusky</span> doc</code>";
        assert_eq!(
            render_guide_html(sample, "agent"),
            "<code><span class=\"cli-exe\">agent</span> doc</code>"
        );

        let special_bin = "agent<script>alert(1)</script>&";
        let rendered = render_guide_html(sample, special_bin);
        assert!(!rendered.contains("<script>"));
        assert!(rendered.contains("&lt;script&gt;"));
        assert!(rendered.contains("&amp;"));
    }
}
