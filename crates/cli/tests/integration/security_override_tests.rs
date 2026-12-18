//! Per-path `overrides[].rules` for the security rules (issue #2985): an `off`
//! override drops the security candidates in matching files, an `error`
//! override makes `fallow security` exit 1, and files outside the override
//! glob keep the top-level severity. The tests cover `security-sink` and
//! `security-client-server-leak`. A leak override matches the `"use client"`
//! file, not the server module on the trace.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap/expect to keep fixture setup concise"
)]

use crate::common::fallow_bin;
use std::path::Path;
use std::process::{Command, Stdio};

const SINK_SOURCE: &str = "export function run(code) {\n  return eval(code);\n}\n";

/// Write a project with one `eval` sink in `src/generated/client.js` and one in
/// `src/handwritten.js`, plus a `.fallowrc.json` with `overrides`.
fn write_project(root: &Path, overrides: &str) {
    std::fs::create_dir_all(root.join("src/generated")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "security-override-fixture", "private": true, "type": "module", "main": "src/index.js" }"#,
    )
    .expect("package");
    std::fs::write(root.join("src/generated/client.js"), SINK_SOURCE).expect("client");
    std::fs::write(root.join("src/handwritten.js"), SINK_SOURCE).expect("handwritten");
    std::fs::write(
        root.join("src/index.js"),
        "import { run } from \"./generated/client.js\";\nimport { run as runLocal } from \"./handwritten.js\";\nexport const result = run(\"1 + 1\") + runLocal(\"2\");\n",
    )
    .expect("index");
    std::fs::write(
        root.join(".fallowrc.json"),
        format!(r#"{{ "overrides": {overrides} }}"#),
    )
    .expect("config");
}

/// Run `fallow security --format json` and return `(exit_code, sink paths)`.
fn run_security(root: &Path) -> (i32, Vec<String>) {
    let out = Command::new(fallow_bin())
        .args(["security", "--format", "json", "--quiet", "--no-cache"])
        .arg("--root")
        .arg(root)
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run fallow security");
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("security output should be valid JSON");
    let mut paths: Vec<String> = json["security_findings"]
        .as_array()
        .expect("security_findings array")
        .iter()
        .filter(|finding| finding["kind"] == "tainted-sink")
        .map(|finding| finding["path"].as_str().expect("path").replace('\\', "/"))
        .collect();
    paths.sort();
    (crate::common::exit_code(&out), paths)
}

#[test]
fn security_override_off_drops_findings_in_matching_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_project(
        dir.path(),
        r#"[{ "files": ["src/generated/**"], "rules": { "security-sink": "off" } }]"#,
    );

    let (code, paths) = run_security(dir.path());

    assert_eq!(code, 0);
    assert_eq!(paths, vec!["src/handwritten.js".to_owned()]);
}

#[test]
fn security_override_error_fails_the_run_while_top_level_is_warn() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_project(
        dir.path(),
        r#"[{ "files": ["src/generated/**"], "rules": { "security-sink": "error" } }]"#,
    );

    let (code, paths) = run_security(dir.path());

    assert_eq!(code, 1);
    assert_eq!(
        paths,
        vec![
            "src/generated/client.js".to_owned(),
            "src/handwritten.js".to_owned()
        ]
    );
}

#[test]
fn v359_security_advisory_reports_errors_without_enforcing_them() {
    let dir = tempfile::tempdir().unwrap();
    write_project(
        dir.path(),
        r#"[{ "files": ["src/generated/**"], "rules": { "security-sink": "error" } }]"#,
    );
    let output = crate::common::run_fallow_raw(&[
        "security",
        "--no-findings-gate",
        "--format",
        "json",
        "--quiet",
        "--root",
        dir.path().to_str().unwrap(),
    ]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = crate::common::parse_json(&output);
    let advisory = &json["gate_outcomes"]["security-advisory"];
    assert_eq!(advisory["status"], "fail");
    assert_eq!(advisory["enforced"], false);
}

#[test]
fn security_override_does_not_change_files_outside_its_glob() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_project(
        dir.path(),
        r#"[{ "files": ["src/vendor/**"], "rules": { "security-sink": "error" } },
            { "files": ["src/legacy/**"], "rules": { "security-sink": "off" } }]"#,
    );

    let (code, paths) = run_security(dir.path());

    assert_eq!(code, 0);
    assert_eq!(
        paths,
        vec![
            "src/generated/client.js".to_owned(),
            "src/handwritten.js".to_owned()
        ]
    );
}

/// Write a project with one `"use client"` file in `src/generated/` and one in
/// `src/app/`. Both import a server module that reads `process.env`.
fn write_leak_project(root: &Path, overrides: &str) {
    std::fs::create_dir_all(root.join("src/generated")).expect("generated dir");
    std::fs::create_dir_all(root.join("src/app")).expect("app dir");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "security-leak-override-fixture", "private": true, "main": "src/index.ts", "dependencies": { "next": "15.0.0", "react": "19.0.0" } }"#,
    )
    .expect("package");
    std::fs::write(
        root.join("src/server.ts"),
        "export function getData(): string | undefined {\n  return process.env.DATABASE_URL;\n}\n",
    )
    .expect("server");
    let client = "\"use client\";\nimport { getData } from \"../server\";\nexport function View() {\n  return getData();\n}\n";
    std::fs::write(root.join("src/generated/view.tsx"), client).expect("generated client");
    std::fs::write(root.join("src/app/view.tsx"), client).expect("app client");
    std::fs::write(
        root.join("src/index.ts"),
        "export { View } from \"./generated/view\";\nexport { View as AppView } from \"./app/view\";\n",
    )
    .expect("index");
    std::fs::write(
        root.join(".fallowrc.json"),
        format!(r#"{{ "overrides": {overrides} }}"#),
    )
    .expect("config");
}

/// Run `fallow security --format json` and return `(exit_code, leak paths)`.
fn run_security_leaks(root: &Path) -> (i32, Vec<String>) {
    let out = Command::new(fallow_bin())
        .args(["security", "--format", "json", "--quiet", "--no-cache"])
        .arg("--root")
        .arg(root)
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run fallow security");
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("security output should be valid JSON");
    let mut paths: Vec<String> = json["security_findings"]
        .as_array()
        .expect("security_findings array")
        .iter()
        .filter(|finding| finding["kind"] == "client-server-leak")
        .map(|finding| finding["path"].as_str().expect("path").replace('\\', "/"))
        .collect();
    paths.sort();
    (crate::common::exit_code(&out), paths)
}

#[test]
fn security_client_server_leak_override_off_drops_the_use_client_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_leak_project(
        dir.path(),
        r#"[{ "files": ["src/generated/**"], "rules": { "security-client-server-leak": "off" } }]"#,
    );

    let (code, paths) = run_security_leaks(dir.path());

    assert_eq!(code, 0);
    assert_eq!(paths, vec!["src/app/view.tsx".to_owned()]);
}

#[test]
fn security_client_server_leak_override_error_fails_the_run() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_leak_project(
        dir.path(),
        r#"[{ "files": ["src/generated/**"], "rules": { "security-client-server-leak": "error" } }]"#,
    );

    let (code, paths) = run_security_leaks(dir.path());

    assert_eq!(code, 1);
    assert_eq!(
        paths,
        vec![
            "src/app/view.tsx".to_owned(),
            "src/generated/view.tsx".to_owned()
        ]
    );
}

#[test]
fn security_client_server_leak_override_on_the_server_module_does_not_apply() {
    // The override matches the anchor path (the "use client" file), not a trace hop.
    let dir = tempfile::tempdir().expect("tempdir");
    write_leak_project(
        dir.path(),
        r#"[{ "files": ["src/server.ts"], "rules": { "security-client-server-leak": "off" } }]"#,
    );

    let (code, paths) = run_security_leaks(dir.path());

    assert_eq!(code, 0);
    assert_eq!(
        paths,
        vec![
            "src/app/view.tsx".to_owned(),
            "src/generated/view.tsx".to_owned()
        ]
    );
}

/// Run `fallow security --format json` and return the `dead_code.kind` of each
/// tainted-sink candidate, keyed by path (issue #3853).
fn run_security_dead_code(root: &Path) -> Vec<(String, Option<String>)> {
    let out = Command::new(fallow_bin())
        .args(["security", "--format", "json", "--quiet", "--no-cache"])
        .arg("--root")
        .arg(root)
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run fallow security");
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("security output should be valid JSON");
    let mut rows: Vec<(String, Option<String>)> = json["security_findings"]
        .as_array()
        .expect("security_findings array")
        .iter()
        .filter(|finding| finding["kind"] == "tainted-sink")
        .map(|finding| {
            (
                finding["path"].as_str().expect("path").replace('\\', "/"),
                finding["dead_code"]["kind"].as_str().map(str::to_owned),
            )
        })
        .collect();
    rows.sort();
    rows
}

/// Write a project with an `eval` sink in an unused file (`scripts/inject.js`)
/// and one in an unused export (`src/lib.js`), plus the given `overrides`.
fn write_dead_code_project(root: &Path, overrides: &str) {
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::create_dir_all(root.join("scripts")).expect("scripts dir");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "security-dead-code-fixture", "private": true, "type": "module", "main": "src/index.js" }"#,
    )
    .expect("package");
    std::fs::write(
        root.join("src/index.js"),
        "import { used } from \"./lib.js\";\nexport const value = used();\n",
    )
    .expect("index");
    std::fs::write(
        root.join("src/lib.js"),
        "export function used() {\n  return 1;\n}\nexport const run = (code) => eval(code);\n",
    )
    .expect("lib");
    std::fs::write(root.join("scripts/inject.js"), SINK_SOURCE).expect("inject");
    std::fs::write(
        root.join(".fallowrc.json"),
        format!(r#"{{ "overrides": {overrides} }}"#),
    )
    .expect("config");
}

#[test]
fn security_dead_code_note_follows_unused_files_and_exports_overrides() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_dead_code_project(dir.path(), "[]");
    assert_eq!(
        run_security_dead_code(dir.path()),
        vec![
            (
                "scripts/inject.js".to_owned(),
                Some("unused-file".to_owned())
            ),
            ("src/lib.js".to_owned(), Some("unused-export".to_owned())),
        ],
        "without overrides both sinks carry the dead-code note"
    );

    let dir = tempfile::tempdir().expect("tempdir");
    write_dead_code_project(
        dir.path(),
        r#"[
            { "files": ["scripts/**"], "rules": { "unused-files": "off" } },
            { "files": ["src/lib.js"], "rules": { "unused-exports": "off" } }
        ]"#,
    );
    assert_eq!(
        run_security_dead_code(dir.path()),
        vec![
            ("scripts/inject.js".to_owned(), None),
            ("src/lib.js".to_owned(), None),
        ],
        "an off override removes the dead-code note for matching files"
    );
}

/// Kinds of `workspace_diagnostics` in the JSON output of `subcommand`.
fn diagnostic_kinds(subcommand: &str, root: &Path) -> Vec<String> {
    let out = crate::common::run_fallow_in_root(
        subcommand,
        root,
        &["--format", "json", "--quiet", "--no-cache"],
    );
    let json = crate::common::parse_json(&out);
    json["workspace_diagnostics"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry["kind"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// `fallow security` raises a top-level `off` leak rule to `warn`, so the user
/// cannot silence `client-server-leak-no-client-roots` there. Other commands
/// keep the `off` rule and report no entry.
#[test]
fn security_reports_no_client_roots_also_when_the_config_sets_the_leak_rule_off() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "no-client-roots", "private": true, "type": "module", "main": "src/main.js" }"#,
    )
    .expect("package");
    std::fs::write(
        root.join("src/config.js"),
        "export const apiKey = process.env.API_SECRET;\n",
    )
    .expect("config module");
    std::fs::write(
        root.join("src/main.js"),
        "import { apiKey } from \"./config.js\";\nconsole.log(apiKey);\n",
    )
    .expect("entry");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{ "rules": { "security-client-server-leak": "off" } }"#,
    )
    .expect("fallow config");

    let kind = "client-server-leak-no-client-roots".to_owned();
    assert!(
        diagnostic_kinds("security", root).contains(&kind),
        "fallow security always runs the leak rule"
    );
    assert!(
        !diagnostic_kinds("dead-code", root).contains(&kind),
        "dead-code keeps the rule off"
    );
}
