#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests keep fixture setup concise"
)]

use crate::common::{commit_all, git, parse_json, run_fallow_in_root};
use tempfile::tempdir;

fn write_project(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"inspect-fixture","type":"module"}"#,
    )
    .unwrap();
    std::fs::write(root.join("tsconfig.json"), r#"{"include":["src"]}"#).unwrap();
    std::fs::write(root.join(".fallowrc.json"), r#"{"entry":["src/index.ts"]}"#).unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import { fetchUser } from './api';\nexport const boot = () => fetchUser('1');\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/api.ts"),
        "export const fetchUser = (id: string) => ({ id });\n",
    )
    .unwrap();
}

#[test]
fn inspect_file_outputs_typed_evidence_bundle() {
    let dir = tempdir().unwrap();
    write_project(dir.path());

    let output = run_fallow_in_root(
        "inspect",
        dir.path(),
        &["--file", "src/api.ts", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "inspect should exit 0: {}", output.stderr);

    let json = crate::common::parse_analysis(&output);
    assert_eq!(json["kind"].as_str(), Some("inspect-target"));
    assert_eq!(json["target"]["type"].as_str(), Some("file"));
    assert_eq!(json["target"]["file"].as_str(), Some("src/api.ts"));
    assert_eq!(json["identity"]["file"].as_str(), Some("src/api.ts"));
    assert_eq!(
        json["evidence"]["trace_file"]["status"].as_str(),
        Some("ok")
    );
    assert_eq!(
        json["evidence"]["dead_code"]["scope"].as_str(),
        Some("file")
    );
    assert_eq!(
        json["evidence"]["duplication"]["scope"].as_str(),
        Some("project_filtered_to_file")
    );
    assert!(json["evidence"].get("churn").is_none());
}

#[test]
fn inspect_churn_reports_explicit_unavailable_status_outside_git() {
    let dir = tempdir().unwrap();
    write_project(dir.path());

    let output = run_fallow_in_root(
        "inspect",
        dir.path(),
        &[
            "--file",
            "src/api.ts",
            "--churn",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 0, "inspect should exit 0: {}", output.stderr);

    let json = parse_json(&output);
    assert_eq!(
        json["evidence"]["churn"]["status"].as_str(),
        Some("unavailable")
    );
    assert!(
        json["warnings"]
            .as_array()
            .is_some_and(|warnings| warnings.iter().any(|warning| warning
                .as_str()
                .is_some_and(|warning| warning.contains("churn evidence unavailable"))))
    );
}

#[test]
fn inspect_churn_returns_only_normalized_target_evidence() {
    let dir = tempdir().unwrap();
    write_project(dir.path());
    git(dir.path(), &["init", "-q"]);
    git(
        dir.path(),
        &["config", "user.email", "inspect@example.test"],
    );
    git(dir.path(), &["config", "user.name", "Inspect Test"]);
    commit_all(dir.path(), "initial");
    std::fs::write(
        dir.path().join("src/api.ts"),
        "export const fetchUser = (id: string) => ({ id, revision: 2 });\n",
    )
    .unwrap();
    commit_all(dir.path(), "update api once");
    std::fs::write(
        dir.path().join("src/api.ts"),
        "export const fetchUser = (id: string) => ({ id, revision: 3 });\n",
    )
    .unwrap();
    commit_all(dir.path(), "update api twice");

    let output = run_fallow_in_root(
        "inspect",
        dir.path(),
        &[
            "--file",
            "src/api.ts",
            "--churn",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 0, "inspect should exit 0: {}", output.stderr);

    let json = parse_json(&output);
    let churn = &json["evidence"]["churn"];
    assert_eq!(churn["status"].as_str(), Some("ok"));
    assert_eq!(churn["scope"].as_str(), Some("project_filtered_to_file"));
    assert_eq!(churn["data"]["file"].as_str(), Some("src/api.ts"));
    assert_eq!(churn["data"]["matched_count"].as_u64(), Some(1));
    assert_eq!(churn["data"]["commits"].as_u64(), Some(3));
}

#[test]
fn inspect_file_accepts_absolute_path_inside_root() {
    let dir = tempdir().unwrap();
    write_project(dir.path());

    let file = dir.path().join("src/api.ts");
    let output = run_fallow_in_root(
        "inspect",
        dir.path(),
        &[
            "--file",
            file.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 0, "inspect should exit 0: {}", output.stderr);

    let json = parse_json(&output);
    assert_eq!(json["target"]["file"].as_str(), Some("src/api.ts"));
    assert_eq!(json["identity"]["file"].as_str(), Some("src/api.ts"));
}

#[test]
fn inspect_symbol_outputs_trace_export_section() {
    let dir = tempdir().unwrap();
    write_project(dir.path());

    let output = run_fallow_in_root(
        "inspect",
        dir.path(),
        &[
            "--symbol",
            "src/api.ts:fetchUser",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 0, "inspect should exit 0: {}", output.stderr);

    let json = parse_json(&output);
    assert_eq!(json["kind"].as_str(), Some("inspect-target"));
    assert_eq!(json["target"]["type"].as_str(), Some("symbol"));
    assert_eq!(json["target"]["export_name"].as_str(), Some("fetchUser"));
    assert_eq!(json["identity"]["export_name"].as_str(), Some("fetchUser"));
    assert_eq!(
        json["evidence"]["trace_export"]["status"].as_str(),
        Some("ok")
    );
    assert!(
        json["warnings"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    );
}

#[test]
fn inspect_human_output_includes_evidence_summary() {
    let dir = tempdir().unwrap();
    write_project(dir.path());

    let output = run_fallow_in_root("inspect", dir.path(), &["--file", "src/api.ts"]);
    assert_eq!(output.code, 0, "inspect should exit 0: {}", output.stderr);

    assert!(output.stdout.contains("Evidence"));
    assert!(output.stdout.contains("trace_file: ok [file]"));
    assert!(
        output
            .stdout
            .contains("duplication: ok [project filtered to file]")
    );
}

/// The human view renders the target and identity blocks as `key: value`
/// lines, not as raw JSON.
#[test]
fn inspect_human_output_renders_target_and_identity_as_fields() {
    let dir = tempdir().unwrap();
    write_project(dir.path());

    let file = run_fallow_in_root("inspect", dir.path(), &["--file", "src/api.ts"]);
    assert_eq!(file.code, 0, "inspect should exit 0: {}", file.stderr);
    let symbol = run_fallow_in_root(
        "inspect",
        dir.path(),
        &["--symbol", "src/api.ts:fetchUser", "--quiet"],
    );
    assert_eq!(symbol.code, 0, "inspect should exit 0: {}", symbol.stderr);

    let head = |stdout: &str| {
        stdout
            .lines()
            .take_while(|line| *line != "Evidence")
            .collect::<Vec<_>>()
            .join("\n")
    };
    for output in [&file, &symbol] {
        assert!(
            !output.stdout.contains(": {\""),
            "human output must not print raw JSON: {}",
            output.stdout
        );
    }
    insta::assert_snapshot!("inspect_human_file_target", head(&file.stdout));
    insta::assert_snapshot!("inspect_human_symbol_target", head(&symbol.stdout));
}

#[test]
fn inspect_file_includes_impact_closure_evidence() {
    let dir = tempdir().unwrap();
    write_project(dir.path());

    // index.ts imports fetchUser from api.ts. Inspecting api.ts as the seed yields
    // an impact closure whose affected-not-shown set is {src/index.ts} and whose
    // coordination gap fires on index.ts consuming fetchUser (outside the seed).
    let output = run_fallow_in_root(
        "inspect",
        dir.path(),
        &["--file", "src/api.ts", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "inspect should exit 0: {}", output.stderr);

    let json = parse_json(&output);
    let closure = &json["evidence"]["impact_closure"];
    assert_eq!(closure["status"].as_str(), Some("ok"), "{json}");
    assert_eq!(closure["scope"].as_str(), Some("project_filtered_to_file"));
    let data = &closure["data"];
    assert_eq!(data["seed"].as_str(), Some("src/api.ts"));
    let affected: Vec<&str> = data["affected_not_shown"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(affected, vec!["src/index.ts"]);
    let gaps = data["coordination_gap"].as_array().unwrap();
    assert_eq!(gaps.len(), 1, "exactly one coordination gap: {data}");
    assert_eq!(gaps[0]["consumer_file"].as_str(), Some("src/index.ts"));
    let symbols: Vec<&str> = gaps[0]["consumed_symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(symbols, vec!["fetchUser"]);
}

#[test]
fn dead_code_impact_closure_flag_emits_closure_json() {
    let dir = tempdir().unwrap();
    write_project(dir.path());

    let output = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &[
            "--impact-closure",
            "src/api.ts",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 0,
        "impact-closure should exit 0: {}",
        output.stderr
    );

    let json = parse_json(&output);
    assert_eq!(json["seed"].as_str(), Some("src/api.ts"));
    let affected: Vec<&str> = json["affected_not_shown"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(affected, vec!["src/index.ts"]);
    assert_eq!(
        json["coordination_gap"][0]["consumer_file"].as_str(),
        Some("src/index.ts")
    );
    assert!(
        json["coordination_gap"][0]["note"]
            .as_str()
            .is_some_and(|n| n.contains("attention pointer"))
    );
}

#[test]
fn impact_closure_follows_jsx_import_source_pragma() {
    // `src/index.tsx` imports `./jsx/jsx-runtime` only through its
    // `@jsxImportSource ./jsx` pragma, and the runtime imports
    // `./context`. A change to the context reaches the `.tsx` file.
    let output = crate::common::run_fallow(
        "dead-code",
        "jsx-import-source-pragma",
        &[
            "--impact-closure",
            "src/jsx/context.ts",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 0,
        "impact-closure should exit 0: {}",
        output.stderr
    );

    let json = parse_json(&output);
    let affected: Vec<&str> = json["affected_not_shown"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        affected.contains(&"src/jsx/jsx-runtime.ts") && affected.contains(&"src/index.tsx"),
        "the closure must follow the pragma edge, affected: {affected:?}"
    );
}

#[test]
fn impact_closure_follows_vitest_jsx_import_source() {
    // The Vitest config sets `oxc.jsx.importSource: './src/jsx'` for
    // `src/**/*.test.tsx`. The nested test file has JSX and no pragma, so it
    // imports `src/jsx/jsx-dev-runtime.ts`, which imports `./context`. A
    // change to the context reaches the test file.
    let output = crate::common::run_fallow(
        "dead-code",
        "vitest-jsx-import-source",
        &[
            "--impact-closure",
            "src/jsx/context.ts",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 0,
        "impact-closure should exit 0: {}",
        output.stderr
    );

    let json = parse_json(&output);
    let affected: Vec<&str> = json["affected_not_shown"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        affected.contains(&"src/jsx/jsx-dev-runtime.ts")
            && affected.contains(&"src/deep/widget.test.tsx"),
        "the closure must follow the config JSX runtime edge, affected: {affected:?}"
    );
}
