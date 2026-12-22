use std::fmt::Write;
use std::io;
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::{Format, payload, stream};

const VIZ_JS: &str = include_str!("../assets/viz.js");
const VIZ_CSS: &str = include_str!("../assets/viz.css");
/// Page frame that shows before the script runs. The source is
/// `tools/viz-frontend/src/shell.html`, next to the code that replaces it.
const VIZ_SHELL: &str = include_str!("../assets/shell.html");
/// The token in [`VIZ_SHELL`] that takes the escaped project name.
const SHELL_ROOT_PLACEHOLDER: &str = "__FALLOW_ROOT__";

/// Render the serialized engine payload without access to the project.
pub fn render(format: Format, data: Value) -> io::Result<String> {
    match format {
        Format::Html => render_html(data),
        Format::Dot => Ok(generate_dot(&serde_json::from_value(data)?)),
        Format::Mermaid => Ok(generate_mermaid(&serde_json::from_value(data)?)),
    }
}

/// Open a map that the host has written through its output guard.
pub fn open_browser(path: &Path) -> io::Result<()> {
    open::that(path)
}

// Text diagrams use only the graph projection of the engine payload.
#[derive(Deserialize)]
struct Graph {
    files: Vec<File>,
    edges: Vec<[u32; 3]>,
}

#[derive(Deserialize)]
struct File {
    path: String,
    status: VizFileStatus,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum VizFileStatus {
    Clean,
    HasUnusedExports,
    Unused,
    EntryPoint,
}

/// Escape HTML special characters to prevent injection in text content.
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Escape every `<` so no script-content sequence (`</script`, `<!--`,
/// `<script`) can terminate or re-enter the script element; the `<`
/// escape is transparent to the JS value the browser materializes.
fn escape_payload_json(json: &str) -> String {
    json.replace('<', "\\u003c")
}

fn render_html(data: Value) -> io::Result<String> {
    let title = html_escape(
        data["root"]
            .as_str()
            .ok_or_else(|| stream::invalid("Missing visualization root"))?,
    );
    let payload = payload::encode_value(data)?;
    let core = escape_payload_json(&payload.core);
    let tables = if payload.tables { " data-tables" } else { "" };
    let mut lazy = String::new();
    for (path, section) in &payload.lazy {
        let section = escape_payload_json(section);
        let _ = writeln!(
            lazy,
            r#"<script type="application/json" data-fallow-lazy="{path}">{section}</script>"#,
        );
    }
    let shell = VIZ_SHELL.replacen(SHELL_ROOT_PLACEHOLDER, &title, 1);

    let css = VIZ_CSS;
    let js = VIZ_JS;
    Ok(format!(
        r#"<!DOCTYPE html>
<html lang="en" data-theme="dark">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="dark light">
<title>fallow map: {title}</title>
<style>{css}</style>
</head>
<body>
{shell}<script type="application/json" id="fallow-data"{tables}>{core}</script>
{lazy}<script>{js}</script>
</body>
</html>"#,
    ))
}

// ── DOT generation ──────────────────────────────────────────────

const fn status_color(status: VizFileStatus) -> &'static str {
    match status {
        VizFileStatus::Unused => "#e5484d",
        VizFileStatus::HasUnusedExports => "#ffc53d",
        VizFileStatus::EntryPoint => "#30a46c",
        VizFileStatus::Clean => "#62605b",
    }
}

/// Strip control characters so a hostile file name cannot split a node
/// definition across lines in the line-oriented DOT and Mermaid outputs. Also
/// strip the bidirectional embeddings, overrides and isolates, which can show
/// a file name in another order than its characters have.
fn sanitize_label(path: &str) -> String {
    path.chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}

fn generate_dot(data: &Graph) -> String {
    let mut out =
        String::from("digraph fallow {\n  rankdir=LR;\n  node [shape=box, style=filled];\n\n");

    for (i, f) in data.files.iter().enumerate() {
        let color = status_color(f.status);
        let font = match f.status {
            VizFileStatus::HasUnusedExports => "#111110",
            _ => "#eeeeec",
        };
        let escaped_path = sanitize_label(&f.path)
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let _ = writeln!(
            out,
            "  n{i} [label=\"{escaped_path}\", fillcolor=\"{color}\", fontcolor=\"{font}\"];",
        );
    }

    out.push('\n');

    for [src, tgt, _flags] in &data.edges {
        let _ = writeln!(out, "  n{src} -> n{tgt};");
    }

    out.push_str("}\n");
    out
}

// ── Mermaid generation ──────────────────────────────────────────

/// Write each character with a meaning in a Mermaid label or in HTML as a
/// Mermaid entity (`#<name or code>;`). Mermaid renders a label as HTML, and a
/// host with the `loose` security level does not encode the tags in it.
fn escape_mermaid_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for c in label.chars() {
        match c {
            '#' => out.push_str("#35;"),
            '&' => out.push_str("#amp;"),
            '<' => out.push_str("#lt;"),
            '>' => out.push_str("#gt;"),
            '"' => out.push_str("#quot;"),
            '[' => out.push_str("#91;"),
            ']' => out.push_str("#93;"),
            _ => out.push(c),
        }
    }
    out
}

fn generate_mermaid(data: &Graph) -> String {
    let mut out = String::from("graph LR\n");

    for (i, f) in data.files.iter().enumerate() {
        let escaped_path = escape_mermaid_label(&sanitize_label(&f.path));
        let _ = writeln!(out, "  n{i}[\"{escaped_path}\"]");
    }

    out.push('\n');

    for [src, tgt, _flags] in &data.edges {
        let _ = writeln!(out, "  n{src} --> n{tgt}");
    }

    // Style classes for file status
    out.push('\n');
    let mut unused: Vec<usize> = Vec::new();
    let mut has_unused: Vec<usize> = Vec::new();
    let mut entry: Vec<usize> = Vec::new();

    for (i, f) in data.files.iter().enumerate() {
        match f.status {
            VizFileStatus::Unused => unused.push(i),
            VizFileStatus::HasUnusedExports => has_unused.push(i),
            VizFileStatus::EntryPoint => entry.push(i),
            VizFileStatus::Clean => {}
        }
    }

    if !unused.is_empty() {
        let nodes: Vec<String> = unused.iter().map(|i| format!("n{i}")).collect();
        let _ = writeln!(out, "  style {} fill:#e5484d,color:#fff", nodes.join(","));
    }
    if !has_unused.is_empty() {
        let nodes: Vec<String> = has_unused.iter().map(|i| format!("n{i}")).collect();
        let _ = writeln!(out, "  style {} fill:#ffc53d,color:#111", nodes.join(","));
    }
    if !entry.is_empty() {
        let nodes: Vec<String> = entry.iter().map(|i| format!("n{i}")).collect();
        let _ = writeln!(out, "  style {} fill:#30a46c,color:#fff", nodes.join(","));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_data() -> Value {
        json!({
            "root": "proj",
            "files": [
                {"path":"src/index.ts","status":"entryPoint","size":100,"functions":[]},
                {"path":"src/dead.ts","status":"unused","size":100,"functions":[]},
                {"path":"src/lib.ts","status":"clean","size":100,"functions":[]}
            ],
            "edges":[[0,2,0]],
            "health":{"findings":[]}
        })
    }

    fn graph() -> Graph {
        serde_json::from_value(sample_data()).expect("sample graph")
    }

    #[test]
    fn html_escape_escapes_injection_characters() {
        assert_eq!(
            html_escape(r#"<script>"a"&'b'</script>"#),
            "&lt;script&gt;&quot;a&quot;&amp;'b'&lt;/script&gt;"
        );
    }

    #[test]
    fn escaped_payload_round_trips() {
        let mut data = sample_data();
        data["files"][0]["path"] = json!("</script><!--<script>alert(1)");
        let json = serde_json::to_string(&data).expect("serialize viz data");
        let escaped = escape_payload_json(&json);
        // The angle-bracket escape is a plain JSON string escape, so the
        // escaped payload stays valid JSON and decodes to the original text.
        let value: serde_json::Value =
            serde_json::from_str(&escaped).expect("escaped payload stays valid JSON");
        assert_eq!(value["files"][0]["path"], "</script><!--<script>alert(1)");
    }

    #[test]
    fn render_html_embeds_the_payload_and_static_assets() {
        let html = render_html(sample_data()).expect("render viz HTML");

        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains(r#"<script type="application/json" id="fallow-data" data-tables>{"#));
        assert!(html.contains(
            r#"<script type="application/json" data-fallow-lazy="health.findings">[]</script>"#
        ));
        assert!(html.contains("\"files\":{\"$k\":["));
        assert!(html.contains("<style>"));
        assert!(html.contains("</html>"));
    }

    #[test]
    fn render_html_writes_the_static_shell_before_the_scripts() {
        let mut data = sample_data();
        data["root"] = json!("<b>proj</b>");
        let html = render_html(data).expect("render viz HTML");

        assert!(html.contains(r#"<html lang="en" data-theme="dark">"#));
        let shell = html
            .find(r#"<div id="app" data-static-shell>"#)
            .expect("static shell in the page");
        let first_script = html.find("<script").expect("script tag");
        assert!(shell < first_script);
        assert!(html.contains(r#"<span class="project">&lt;b&gt;proj&lt;/b&gt;</span"#));
        assert!(!html.contains("__FALLOW_ROOT__"));
    }

    #[test]
    fn render_html_escapes_markup_in_every_payload_tag() {
        let mut data = sample_data();
        data["files"][0]["path"] = json!("</script><!--<script>alert(1)");
        data["health"]["grade"] = json!("</script>");
        let html = render_html(data).expect("render viz HTML");
        assert!(!html.contains("</script><!--"));
        assert!(!html.contains("\"</script>"));
        assert!(html.contains("\\u003c/script>\\u003c!--\\u003cscript>alert(1)"));
    }

    #[test]
    fn generate_dot_emits_nodes_edges_and_status_colors() {
        let dot = generate_dot(&graph());
        assert!(dot.starts_with("digraph fallow {"));
        // Entry node green, unused node red.
        assert!(dot.contains("n0 [label=\"src/index.ts\", fillcolor=\"#30a46c\""));
        assert!(dot.contains("n1 [label=\"src/dead.ts\", fillcolor=\"#e5484d\""));
        assert!(dot.contains("n0 -> n2;"));
        assert!(dot.trim_end().ends_with('}'));
    }

    #[test]
    fn generate_dot_escapes_quotes_and_backslashes_in_paths() {
        let mut data = graph();
        data.files[0].path = r#"a\b"c.ts"#.to_string();
        let dot = generate_dot(&data);
        assert!(dot.contains(r#"label="a\\b\"c.ts""#));
    }

    #[test]
    fn generate_mermaid_emits_graph_nodes_edges_and_styles() {
        let mermaid = generate_mermaid(&graph());
        assert!(mermaid.starts_with("graph LR\n"));
        assert!(mermaid.contains("n0[\"src/index.ts\"]"));
        assert!(mermaid.contains("n0 --> n2"));
        // Clean files carry no style line; unused + entry do.
        assert!(mermaid.contains("style n1 fill:#e5484d"));
        assert!(mermaid.contains("style n0 fill:#30a46c"));
    }

    #[test]
    fn generate_dot_strips_control_characters_from_paths() {
        let mut data = graph();
        data.files[0].path = "evil\nname\".ts".to_string();
        let dot = generate_dot(&data);
        // Newline collapses to a space so the node stays on one line, and
        // the quote still escapes.
        assert!(dot.contains(r#"n0 [label="evil name\".ts""#));
        assert!(!dot.contains("evil\n"));
    }

    #[test]
    fn mermaid_labels_hold_no_html_and_no_live_entity() {
        let mut data = graph();
        data.files[0].path = "src/<img src=x onerror=alert(1)>&lt;#lt;\u{202e}.ts".into();
        let mermaid = generate_mermaid(&data);
        assert!(
            mermaid.contains("n0[\"src/#lt;img src=x onerror=alert(1)#gt;#amp;lt;#35;lt;.ts\"]"),
            "{mermaid}"
        );
    }

    #[test]
    fn generate_mermaid_strips_control_characters_from_paths() {
        let mut data = graph();
        data.files[0].path = "evil\r\nname\t[].ts".to_string();
        let mermaid = generate_mermaid(&data);
        // CR and LF collapse to spaces, other control characters drop, and
        // both brackets escape; the node stays on one line.
        assert!(mermaid.contains("n0[\"evil  name#91;#93;.ts\"]"));
        assert!(!mermaid.contains("evil\r"));
        assert!(!mermaid.contains("evil\n"));
    }
}
