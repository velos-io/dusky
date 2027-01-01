const UI_HTML_TEMPLATE: &str = include_str!("../../assets/ui/index.html");
const UI_STYLES_CSS: &str = include_str!("../../assets/ui/styles.css");

const UI_JS_MODULES: &[(&str, &str)] = &[
    (
        "task_actions.js",
        include_str!("../../assets/ui/js/task_actions.js"),
    ),
    (
        "inspector_core.js",
        include_str!("../../assets/ui/js/inspector_core.js"),
    ),
    (
        "inspector_render.js",
        include_str!("../../assets/ui/js/inspector_render.js"),
    ),
    (
        "inspector_actions.js",
        include_str!("../../assets/ui/js/inspector_actions.js"),
    ),
    ("board.js", include_str!("../../assets/ui/js/board.js")),
    (
        "settings_bin.js",
        include_str!("../../assets/ui/js/settings_bin.js"),
    ),
    (
        "finops_repos.js",
        include_str!("../../assets/ui/js/finops_repos.js"),
    ),
    (
        "sync_schedules.js",
        include_str!("../../assets/ui/js/sync_schedules.js"),
    ),
];

fn assembled_app_js() -> String {
    let total_len: usize = UI_JS_MODULES.iter().map(|(_, src)| src.len()).sum();
    let mut script = String::with_capacity(total_len);
    for (_, src) in UI_JS_MODULES {
        script.push_str(src);
    }
    script
}

pub fn render_agentic_dev_ui() -> String {
    let version = env!("CARGO_PKG_VERSION");
    let script = assembled_app_js();
    UI_HTML_TEMPLATE
        .replacen(
            "/* __DUSKY_STYLES__ */",
            UI_STYLES_CSS.trim_end_matches('\n'),
            1,
        )
        .replacen("// __DUSKY_SCRIPT__", script.trim_end_matches('\n'), 1)
        .replace("__DUSKY_VERSION__", version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_t16_ui_js_modules_are_bounded_and_assembled_cleanly() {
        assert_eq!(UI_JS_MODULES.len(), 8);
        for (name, src) in UI_JS_MODULES {
            let line_count = src.lines().count();
            assert!(
                line_count > 0 && line_count <= 1000,
                "UI module {name} must stay within 1..=1000 lines (got {line_count})"
            );
        }
        let html = render_agentic_dev_ui();
        assert!(!html.contains("// __DUSKY_SCRIPT__"));
        assert!(html.contains("function duskyFetch("));
        assert!(html.contains("function renderTasks("));
        assert!(html.contains("setInterval(pollTasksOnly, 5000)"));
    }
}
