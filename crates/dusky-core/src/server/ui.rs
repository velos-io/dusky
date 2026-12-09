//! Embedded single-binary web UI renderer backed by static assets in `crates/dusky-core/assets/ui/`.

const UI_HTML_TEMPLATE: &str = include_str!("../../assets/ui/index.html");
const UI_STYLES_CSS: &str = include_str!("../../assets/ui/styles.css");
const UI_APP_JS: &str = include_str!("../../assets/ui/app.js");

/// Render the self-contained Agentic Dev UI HTML page with version, styles, and script inlined.
pub fn render_agentic_dev_ui() -> String {
    let version = env!("CARGO_PKG_VERSION");
    UI_HTML_TEMPLATE
        .replacen(
            "/* __DUSKY_STYLES__ */",
            UI_STYLES_CSS.trim_end_matches('\n'),
            1,
        )
        .replacen("// __DUSKY_SCRIPT__", UI_APP_JS.trim_end_matches('\n'), 1)
        .replace("__DUSKY_VERSION__", version)
}
