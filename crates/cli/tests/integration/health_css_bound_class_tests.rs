//! Bound class attributes (`:class`, `v-bind:class`, `:root-class`) carry
//! dynamic expressions, not static class lists (issue #5757).

use std::path::Path;

use crate::common::{git, parse_json, run_fallow_in_root, run_fallow_raw};

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, contents).expect("write fixture file");
}

#[test]
fn audit_css_deep_ignores_vue_bound_class_expressions() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    git(root, &["init", "-q"]);
    git(
        root,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "base",
        ],
    );

    write(
        root,
        "package.json",
        r#"{"name":"fallow-vue-repro","private":true}"#,
    );
    write(
        root,
        "App.vue",
        concat!(
            "<script setup>\n",
            "defineProps({ disabled: Boolean })\n",
            "</script>\n",
            "<template>\n",
            "  <button :class=\"!disabled && 'clickable'\" />\n",
            "  <div class=\"card-tite\" />\n",
            "  <MyComp :root-class=\"!disabled && 'clickable'\" />\n",
            "  <button\n",
            "    :class=\"\n",
            "      cn(\n",
            "        !disabled && 'clickable'\n",
            "      )\n",
            "    \"\n",
            "  />\n",
            "</template>\n",
        ),
    );
    write(
        root,
        "style.css",
        ".disabled, .clickable, .card-title { color: red; }\n",
    );
    git(root, &["add", "-N", "package.json", "App.vue", "style.css"]);

    let root_str = root.to_str().expect("utf-8 root");
    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root_str,
        "--base",
        "HEAD",
        "--gate",
        "all",
        "--only-analyses",
        "health",
        "--css-deep",
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_analysis(&output);
    let findings: Vec<(String, u64, String, String)> = json["complexity"]["styling_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| finding["code"].as_str() == Some("css-broken-reference"))
        .map(|finding| {
            (
                finding["path"].as_str().unwrap_or_default().to_string(),
                finding["line"].as_u64().unwrap_or_default(),
                finding["sub_kind"].as_str().unwrap_or_default().to_string(),
                finding["value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();

    assert_eq!(
        findings,
        vec![(
            "App.vue".to_string(),
            6,
            "unresolved-class-reference".to_string(),
            "card-tite -> card-title".to_string(),
        )]
    );
}

#[test]
fn health_css_bound_custom_class_prop_credits_dynamic_classes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"fallow-vue-prop","private":true}"#,
    );
    write(
        root,
        "App.vue",
        concat!(
            "<template>\n",
            "  <div class=\"panel-shell\" />\n",
            "  <MyComp :root-class=\"!disabled && 'clickable'\" />\n",
            "</template>\n",
        ),
    );
    write(
        root,
        "style.css",
        ".panel-shell, .clickable, .disabled, .unused-class { color: red; }\n",
    );

    let output = run_fallow_in_root("health", root, &["--css", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);

    let unresolved = json["css_analytics"]["unresolved_class_references"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        unresolved.is_empty(),
        "bound :root-class expression must not emit unresolved-class-reference: {unresolved:#?}"
    );

    let unreferenced: Vec<&str> = json["css_analytics"]["unreferenced_css_classes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["class"].as_str())
        .collect();
    assert!(
        !unreferenced.contains(&"clickable"),
        "bound :root-class marks file dynamic so .clickable stays referenced: {unreferenced:#?}"
    );
    assert!(
        unreferenced.contains(&"unused-class"),
        "genuinely unused class stays reported: {unreferenced:#?}"
    );
}
