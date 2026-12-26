#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{CommandOutput, fallow_bin, parse_json, run_fallow};

use std::fs;
use std::process::Command;

/// Run `fallow project info` with the given args and return structured output.
fn run_list(fixture: &str, args: &[&str]) -> CommandOutput {
    run_fallow("project info", fixture, args)
}

fn write_project_with_invalid_tanstack_route_ignore_pattern(root: &std::path::Path) {
    fs::create_dir_all(root.join("src/routes")).expect("create routes dir");
    fs::write(
        root.join("src/routes/index.tsx"),
        "export const Route = {}\n",
    )
    .expect("write route file");
    fs::write(
        root.join("package.json"),
        r#"{
            "name": "invalid-tanstack-regex",
            "dependencies": {
                "@tanstack/react-router": "latest",
                "@tanstack/router-plugin": "latest",
                "vite": "latest"
            }
        }"#,
    )
    .expect("write package json");
    fs::write(
        root.join("vite.config.ts"),
        r#"import { tanstackRouter } from "@tanstack/router-plugin/vite";

export default {
    plugins: [
        tanstackRouter({
            routeFileIgnorePattern: "^(?!layout\\.tsx$|__root\\.tsx$).+\\.tsx$",
        }),
    ],
};
"#,
    )
    .expect("write vite config");
}

fn run_fallow_combined_in_root(root: &std::path::Path, args: &[&str]) -> CommandOutput {
    let output = Command::new(fallow_bin())
        .arg("--root")
        .arg(root)
        .args(args)
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .output()
        .expect("failed to run fallow binary");

    CommandOutput::from_process(output)
}

#[test]
fn list_show_all_json_includes_plugins_files_and_entry_points() {
    let output = run_list("basic-project", &["--format", "json"]);
    assert_eq!(
        output.code, 0,
        "expected exit code 0, stderr might have details"
    );

    let json = parse_json(&output);

    assert!(json.get("plugins").is_some(), "missing 'plugins' key");
    assert!(json.get("files").is_some(), "missing 'files' key");
    assert!(json.get("file_count").is_some(), "missing 'file_count' key");
    assert!(
        json.get("entry_points").is_some(),
        "missing 'entry_points' key"
    );
    assert!(
        json.get("entry_point_count").is_some(),
        "missing 'entry_point_count' key"
    );
    assert!(
        json.get("boundaries").is_none(),
        "show_all mode should omit 'boundaries' unless --boundaries is requested"
    );
}

#[test]
fn list_plugins_only_json_omits_files_and_entry_points() {
    let output = run_list("basic-project", &["--plugins", "--format", "json"]);
    assert_eq!(output.code, 0);

    let json = parse_json(&output);
    assert!(json.get("plugins").is_some(), "should include 'plugins'");
    assert!(json.get("files").is_none(), "should omit 'files'");
    assert!(json.get("file_count").is_none(), "should omit 'file_count'");
    assert!(
        json.get("entry_points").is_none(),
        "should omit 'entry_points'"
    );
}

#[test]
fn list_files_only_json_omits_plugins_and_entry_points() {
    let output = run_list("basic-project", &["--files", "--format", "json"]);
    assert_eq!(output.code, 0);

    let json = parse_json(&output);
    assert!(json.get("plugins").is_none(), "should omit 'plugins'");
    assert!(json.get("files").is_some(), "should include 'files'");
    assert!(
        json.get("file_count").is_some(),
        "should include 'file_count'"
    );
    assert!(
        json.get("entry_points").is_none(),
        "should omit 'entry_points'"
    );
}

#[test]
fn list_entry_points_only_json_omits_plugins_and_files() {
    let output = run_list("basic-project", &["--entry-points", "--format", "json"]);
    assert_eq!(output.code, 0);

    let json = parse_json(&output);
    assert!(json.get("plugins").is_none(), "should omit 'plugins'");
    assert!(json.get("files").is_none(), "should omit 'files'");
    assert!(
        json.get("entry_points").is_some(),
        "should include 'entry_points'"
    );
    assert!(
        json.get("entry_point_count").is_some(),
        "should include 'entry_point_count'"
    );
}

#[test]
fn list_show_all_json_omits_boundaries_even_when_configured() {
    let output = run_list("boundary-violations", &["--format", "json"]);
    assert_eq!(output.code, 0);

    let json = parse_json(&output);
    assert!(
        json.get("boundaries").is_none(),
        "show_all mode should not include boundaries without --boundaries"
    );
    assert!(
        json.get("files").is_some(),
        "show_all mode should still include files"
    );
    assert!(
        json.get("entry_points").is_some(),
        "show_all mode should still include entry points"
    );
}

#[test]
fn list_boundaries_only_json_omits_plugins_files_and_entry_points() {
    let output = run_fallow(
        "project boundaries",
        "boundary-violations",
        &["--format", "json"],
    );
    assert_eq!(output.code, 0);

    let json = parse_json(&output);
    assert!(json.get("plugins").is_none(), "should omit 'plugins'");
    assert!(json.get("files").is_none(), "should omit 'files'");
    assert!(
        json.get("entry_points").is_none(),
        "should omit 'entry_points'"
    );
    assert!(
        json.get("boundaries").is_some(),
        "should include 'boundaries'"
    );
}

#[test]
fn list_basic_project_detects_typescript_plugin() {
    let output = run_list("basic-project", &["--plugins", "--format", "json"]);
    let json = parse_json(&output);

    let plugins = json["plugins"].as_array().unwrap();
    let names: Vec<&str> = plugins
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"typescript"),
        "basic-project has typescript devDep, should detect typescript plugin. Got: {names:?}"
    );
}

#[test]
fn list_external_plugin_detected() {
    let output = run_list("external-plugins", &["--plugins", "--format", "json"]);
    let json = parse_json(&output);

    let plugins = json["plugins"].as_array().unwrap();
    let names: Vec<&str> = plugins
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"my-framework"),
        "external-plugins fixture should detect my-framework plugin. Got: {names:?}"
    );
}

#[test]
fn list_entry_points_only_includes_plugin_entries() {
    let all_output = run_list("external-plugins", &["--format", "json"]);
    let all_json = parse_json(&all_output);
    let all_eps = all_json["entry_points"].as_array().unwrap();

    let ep_output = run_list("external-plugins", &["--entry-points", "--format", "json"]);
    let ep_json = parse_json(&ep_output);
    let ep_only = ep_json["entry_points"].as_array().unwrap();

    assert!(
        ep_only
            .iter()
            .any(|ep| ep["source"].as_str().is_some_and(|s| s == "my-framework")),
        "--entry-points output should include plugin-discovered entry points",
    );
    assert_eq!(
        all_eps.len(),
        ep_only.len(),
        "show_all mode ({}) and --entry-points only mode ({}) should report the same entry points",
        all_eps.len(),
        ep_only.len(),
    );
}

#[test]
fn list_workspace_project_discovers_files_across_packages() {
    let output = run_list("workspace-project", &["--files", "--format", "json"]);
    assert_eq!(output.code, 0);

    let json = parse_json(&output);
    let files = json["files"].as_array().unwrap();

    let has_app = files.iter().any(|f| {
        let p = f.as_str().unwrap();
        p.starts_with("packages/app/") || p.starts_with("packages\\app\\")
    });
    let has_shared = files.iter().any(|f| {
        let p = f.as_str().unwrap();
        p.starts_with("packages/shared/") || p.starts_with("packages\\shared\\")
    });
    let has_utils = files.iter().any(|f| {
        let p = f.as_str().unwrap();
        p.starts_with("packages/utils/") || p.starts_with("packages\\utils\\")
    });

    assert!(has_app, "should discover files in packages/app/");
    assert!(has_shared, "should discover files in packages/shared/");
    assert!(has_utils, "should discover files in packages/utils/");
}

#[test]
fn list_boundaries_json_reports_zone_and_rule_counts() {
    let output = run_fallow(
        "project boundaries",
        "boundary-violations",
        &["--format", "json"],
    );
    assert_eq!(output.code, 0);

    let json = parse_json(&output);
    let boundaries = &json["boundaries"];

    assert_eq!(
        boundaries["configured"].as_bool(),
        Some(true),
        "boundary fixture should report configured=true"
    );
    assert_eq!(
        boundaries["zone_count"].as_u64(),
        Some(3),
        "boundary fixture should expose 3 zones"
    );
    assert_eq!(
        boundaries["rule_count"].as_u64(),
        Some(2),
        "boundary fixture should expose 2 rules"
    );

    let zones = boundaries["zones"].as_array().unwrap();
    let ui_zone = zones
        .iter()
        .find(|zone| zone["name"].as_str() == Some("ui"))
        .expect("should include ui zone");
    assert_eq!(
        ui_zone["file_count"].as_u64(),
        Some(1),
        "ui zone should match one file in the fixture"
    );
}

#[test]
fn boundary_file_count_follows_production_overrides() {
    let dir = crate::common::copy_fixture("workspace-cross-imports");
    let root = dir.path();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"boundaries":{"zones":[{"name":"core","patterns":["packages/core/src/**"]}]}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/core/src/helpers.test.ts"),
        "import './helpers';\n",
    )
    .unwrap();
    let count = |flags: &[&str], production: &str| {
        let mut args = vec![
            "project",
            "boundaries",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ];
        args.extend_from_slice(flags);
        let output =
            crate::common::run_fallow_raw_with_env(&args, &[("FALLOW_PRODUCTION", production)]);
        assert_eq!(output.code, 0, "{}", output.stderr);
        parse_json(&output)["boundaries"]["zones"][0]["file_count"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(count(&[], "0"), 4);
    assert_eq!(count(&["--production"], "0"), 3);
    assert_eq!(count(&[], "1"), 3);
    assert_eq!(count(&["--no-production"], "1"), 4);
}

#[test]
fn list_boundaries_json_reports_not_configured_when_absent() {
    let output = run_fallow("project boundaries", "basic-project", &["--format", "json"]);
    assert_eq!(output.code, 0);

    let json = parse_json(&output);
    let boundaries = &json["boundaries"];

    assert_eq!(
        boundaries["configured"].as_bool(),
        Some(false),
        "projects without boundaries should report configured=false"
    );
    assert_eq!(
        boundaries["zones"].as_array().map(std::vec::Vec::len),
        Some(0),
        "projects without boundaries should expose an empty zones array"
    );
    assert_eq!(
        boundaries["rules"].as_array().map(std::vec::Vec::len),
        Some(0),
        "projects without boundaries should expose an empty rules array"
    );
}

#[test]
fn list_human_show_all_omits_boundaries_when_not_requested() {
    let output = run_list("boundary-violations", &[]);
    assert_eq!(output.code, 0);

    assert!(
        !output.stdout.contains("Boundaries:") && !output.stderr.contains("Boundaries:"),
        "show_all human output should omit boundaries without --boundaries. Got stdout: {}, stderr: {}",
        output.stdout,
        output.stderr
    );
    assert!(
        output.stderr.contains("Discovered"),
        "show_all human output should still include the files section. Got stderr: {}",
        output.stderr
    );
    assert!(
        output.stderr.contains("Found"),
        "show_all human output should still include the entry points section. Got stderr: {}",
        output.stderr
    );
}

#[test]
fn list_human_output_boundaries_section() {
    let output = run_fallow("project boundaries", "boundary-violations", &[]);
    assert_eq!(output.code, 0);

    assert!(
        output.stdout.contains("Boundaries: 3 zones, 2 rules"),
        "human output should write configured boundaries summary to stdout. Got stdout: {}, stderr: {}",
        output.stdout,
        output.stderr
    );
    assert!(
        output.stdout.contains("Zones:"),
        "human output should write the zones section to stdout. Got stdout: {}",
        output.stdout
    );
    assert!(
        output.stdout.contains("Rules:"),
        "human output should write the rules section to stdout. Got stdout: {}",
        output.stdout
    );
    assert!(
        !output.stderr.contains("Boundaries:") && !output.stderr.contains("Zones:"),
        "human boundaries report must not write to stderr. Got stderr: {}",
        output.stderr
    );
}

#[test]
fn project_list_commands_reject_unsupported_formats() {
    for subcommand in ["project info", "project workspaces", "project boundaries"] {
        for format in ["sarif", "compact"] {
            let output = run_fallow(subcommand, "basic-project", &["--format", format]);
            assert_eq!(
                output.code, 2,
                "{subcommand} --format {format} must exit 2, stdout={}, stderr={}",
                output.stdout, output.stderr
            );
            assert!(
                output.stderr.contains("--format human") && output.stderr.contains("--format json"),
                "{subcommand} --format {format} error must list supported formats, stderr={}",
                output.stderr
            );
        }
    }
}

#[test]
fn project_list_grouped_short_format_precedence_over_env() {
    let root = crate::common::fixture_path("basic-project");
    let root = root.to_str().expect("fixture path should be UTF-8");

    let rejected_boundaries = crate::common::run_fallow_raw_with_env(
        &["project", "boundaries", "--root", root, "-qfsarif"],
        &[("FALLOW_FORMAT", "human")],
    );
    assert_eq!(
        rejected_boundaries.code, 2,
        "FALLOW_FORMAT=human project boundaries -qfsarif must exit 2, stdout={}, stderr={}",
        rejected_boundaries.stdout, rejected_boundaries.stderr
    );

    let accepted_json = crate::common::run_fallow_raw_with_env(
        &["project", "info", "--root", root, "-qfjson"],
        &[("FALLOW_FORMAT", "sarif")],
    );
    assert_eq!(
        accepted_json.code, 0,
        "FALLOW_FORMAT=sarif project info -qfjson must exit 0, stderr={}",
        accepted_json.stderr
    );
    let json = parse_json(&accepted_json);
    assert_eq!(json["kind"].as_str(), Some("project-info"));

    let rejected_env = crate::common::run_fallow_raw_with_env(
        &["project", "info", "--root", root, "--quiet"],
        &[("FALLOW_FORMAT", "sarif")],
    );
    assert_eq!(
        rejected_env.code, 2,
        "FALLOW_FORMAT=sarif project info must exit 2, stdout={}, stderr={}",
        rejected_env.stdout, rejected_env.stderr
    );
}

#[test]
fn list_json_files_are_sorted_alphabetically() {
    let output = run_list("basic-project", &["--files", "--format", "json"]);
    let json = parse_json(&output);

    let files: Vec<&str> = json["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();

    let mut sorted = files.clone();
    sorted.sort_unstable();
    assert_eq!(files, sorted, "files should be in sorted order");
}

#[test]
fn combined_json_errors_on_invalid_plugin_regex() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project_with_invalid_tanstack_route_ignore_pattern(dir.path());

    let output = run_fallow_combined_in_root(dir.path(), &["--format", "json", "--quiet"]);

    assert_eq!(output.code, 2, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["error"], serde_json::Value::Bool(true));
    assert_eq!(json["exit_code"], serde_json::Value::from(2));
    let message = json["message"]
        .as_str()
        .expect("message should be a string");
    assert!(
        message.contains("invalid plugin regex configuration"),
        "message: {message}"
    );
    assert!(message.contains("tanstack-router"), "message: {message}");
    assert!(
        message.contains("entry_patterns[].exclude_segment_regexes"),
        "message: {message}"
    );
    assert!(
        message.contains("Rewrite the plugin config with Rust-compatible regex syntax"),
        "message: {message}"
    );
    assert!(message.contains("vite.config.ts"), "message: {message}");
    assert!(
        !message.contains("future release"),
        "message should not include old warning tail: {message}"
    );
}

#[test]
fn list_plugins_json_errors_on_invalid_plugin_regex() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project_with_invalid_tanstack_route_ignore_pattern(dir.path());

    let output = run_fallow_combined_in_root(
        dir.path(),
        &[
            "project",
            "info",
            "--plugins",
            "--format",
            "json",
            "--quiet",
        ],
    );

    assert_eq!(output.code, 2, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["error"], serde_json::Value::Bool(true));
    assert_eq!(json["exit_code"], serde_json::Value::from(2));
    let message = json["message"]
        .as_str()
        .expect("message should be a string");
    assert!(
        message.contains("invalid plugin regex configuration"),
        "message: {message}"
    );
    assert!(message.contains("tanstack-router"), "message: {message}");
    assert!(
        message.contains("entry_patterns[].exclude_segment_regexes"),
        "message: {message}"
    );
    assert!(
        message.contains("Rewrite the plugin config with Rust-compatible regex syntax"),
        "message: {message}"
    );
}

#[test]
fn list_files_includes_plugin_scoped_hidden_dirs_for_react_router() {
    let output = run_list("react-router-conventions", &["--files", "--format", "json"]);
    assert_eq!(output.code, 0, "stderr was: {}", output.stderr);

    let json = parse_json(&output);
    let files: Vec<&str> = json["files"]
        .as_array()
        .expect("files array")
        .iter()
        .map(|v| v.as_str().expect("file path string"))
        .collect();

    assert!(
        files.contains(&"app/.client/analytics.ts"),
        "expected app/.client/analytics.ts in files: {files:?}"
    );
    assert!(
        files.contains(&"app/.server/db.ts"),
        "expected app/.server/db.ts in files: {files:?}"
    );
}

/// Issue #2366 follow-up: the `fallow project workspaces` / `fallow project workspaces`
/// envelope has no post-serialization root-prefix strip. Unless the paths are
/// made relative before serialization, its `workspace_diagnostics[].path` is the
/// only absolute path in any fallow JSON envelope, next to a relative
/// `workspaces[].path`.
#[test]
fn list_workspaces_json_emits_project_relative_diagnostic_paths() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("packages/inner/src")).expect("create inner package dir");
    fs::create_dir_all(root.join("src")).expect("create source dir");
    fs::write(
        root.join("package.json"),
        r#"{"name":"undeclared-workspace-root","private":true,"workspaces":["packages/declared"]}"#,
    )
    .expect("write root manifest");
    fs::write(
        root.join("packages/inner/package.json"),
        r#"{"name":"inner-pkg","version":"1.0.0"}"#,
    )
    .expect("write inner manifest");
    fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("write source");
    fs::write(
        root.join("packages/inner/src/index.ts"),
        "export const inner = 2;\n",
    )
    .expect("write inner source");

    {
        let args = ["project", "workspaces", "--format", "json", "--quiet"];
        let output = run_fallow_combined_in_root(root, &args);
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);

        let json = parse_json(&output);
        let diagnostics = json["workspace_diagnostics"]
            .as_array()
            .expect("workspace_diagnostics array");
        let path = diagnostics
            .iter()
            .find(|entry| entry["kind"] == "undeclared-workspace")
            .expect("the undeclared workspace is reported")["path"]
            .as_str()
            .expect("diagnostic path string");
        assert_eq!(
            path, "packages/inner",
            "`fallow project workspaces` must emit a project-relative diagnostic path, got {path}"
        );
    }
}

/// Issue #2366: each overlapping workspace glob reports the package-less
/// directory under its own `pattern`. Bare `list` and `list --workspaces`
/// must both preserve those distinct diagnostics.
#[test]
fn list_json_keeps_both_overlapping_glob_diagnostics() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("pkgs/aaa")).expect("create package-less dir");
    fs::create_dir_all(root.join("src")).expect("create source dir");
    fs::write(
        root.join("package.json"),
        r#"{"name":"overlapping-glob-root","private":true,"workspaces":["pkgs/*","pkgs/a*"]}"#,
    )
    .expect("write root manifest");
    fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("write source");
    fs::write(root.join("pkgs/aaa/readme.txt"), "no package.json here\n").expect("write filler");

    for args in [
        ["project", "info", "--format", "json", "--quiet"].as_slice(),
        ["project", "workspaces", "--format", "json", "--quiet"].as_slice(),
    ] {
        let output = run_fallow_combined_in_root(root, args);
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);

        let json = parse_json(&output);
        let patterns: Vec<String> = json["workspace_diagnostics"]
            .as_array()
            .map(|diagnostics| {
                diagnostics
                    .iter()
                    .filter(|entry| entry["kind"] == "glob-matched-no-package-json")
                    .map(|entry| entry["pattern"].as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            patterns,
            ["pkgs/*", "pkgs/a*"],
            "`fallow {args:?}` reports the directory once per matching glob: {}",
            json["workspace_diagnostics"]
        );
    }
}

/// Build the issue-2366 repository shape: one glob declared in both
/// `package.json` (spelled `./pkgs/*`) and `pnpm-workspace.yaml` (spelled
/// `pkgs/*`), over two directories that carry no `package.json`.
fn write_two_manifest_glob_project(root: &std::path::Path) {
    fs::create_dir_all(root.join("pkgs/aaa")).expect("create first package-less dir");
    fs::create_dir_all(root.join("pkgs/bbb")).expect("create second package-less dir");
    fs::create_dir_all(root.join("src")).expect("create source dir");
    fs::write(
        root.join("package.json"),
        r#"{"name":"two-manifest-root","private":true,"workspaces":["./pkgs/*"]}"#,
    )
    .expect("write root manifest");
    fs::write(
        root.join("pnpm-workspace.yaml"),
        "packages:\n  - \"pkgs/*\"\n",
    )
    .expect("write pnpm workspace manifest");
    fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("write source");
    fs::write(root.join("pkgs/aaa/readme.txt"), "no package.json here\n").expect("write filler");
    fs::write(root.join("pkgs/bbb/readme.txt"), "no package.json here\n").expect("write filler");
}

/// Issue #2366: `package.json` `workspaces` and `pnpm-workspace.yaml`
/// `packages` are additive, so one glob declared in both is walked twice.
/// Every envelope that carries `workspace_diagnostics[]` must report one entry
/// per distinct matching pattern, with the same project-relative path shape,
/// whichever manifest happened to be read first.
#[test]
fn every_envelope_reports_one_entry_per_directory_for_a_glob_in_two_manifests() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    write_two_manifest_glob_project(root);

    for args in [
        ["--format", "json", "--quiet"].as_slice(),
        [
            "--skip-analyses",
            "dead-code",
            "--format",
            "json",
            "--quiet",
        ]
        .as_slice(),
        ["--only-analyses", "health", "--format", "json", "--quiet"].as_slice(),
        ["dead-code", "--format", "json", "--quiet"].as_slice(),
        ["health", "--format", "json", "--quiet"].as_slice(),
        ["duplication", "--format", "json", "--quiet"].as_slice(),
        ["project", "info", "--format", "json", "--quiet"].as_slice(),
        ["project", "workspaces", "--format", "json", "--quiet"].as_slice(),
        ["project", "workspaces", "--format", "json", "--quiet"].as_slice(),
    ] {
        let output = run_fallow_combined_in_root(root, args);
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);

        let json = crate::common::parse_analysis(&output);
        // Restricted to the glob kind: a bare fixture also reports environment
        // and unconfigured-detector kinds, which carry no pattern and say
        // nothing about per-directory deduplication.
        let reported: Vec<(String, String)> = json["workspace_diagnostics"]
            .as_array()
            .expect("workspace_diagnostics array")
            .iter()
            .filter(|entry| entry["kind"] == "glob-matched-no-package-json")
            .map(|entry| {
                (
                    entry["pattern"].as_str().unwrap_or_default().to_owned(),
                    entry["path"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            reported,
            vec![
                ("pkgs/*".to_owned(), "pkgs/aaa".to_owned()),
                ("pkgs/*".to_owned(), "pkgs/bbb".to_owned()),
            ],
            "`fallow {args:?}` reports each directory once, project-relative: {}",
            json["workspace_diagnostics"]
        );
    }
}

/// Issue #2366: the `./` normalisation is independent of the deduplication.
/// A repository that declares one glob, once, in one manifest still reports a
/// different `pattern`, `path`, and `message` than before when that glob is
/// spelled with a leading `./`, on the standalone envelopes as well. The
/// CHANGELOG names this as one of the two shapes that move them, so pin it
/// separately from the two-manifest fixture where the fold is also at work.
#[test]
fn a_dotted_glob_declared_once_reports_the_undotted_spelling_everywhere() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("pkgs/aaa")).expect("create package-less dir");
    fs::create_dir_all(root.join("src")).expect("create source dir");
    fs::write(
        root.join("package.json"),
        r#"{"name":"dotted-glob-root","private":true,"workspaces":["./pkgs/*"]}"#,
    )
    .expect("write root manifest");
    fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("write source");
    fs::write(root.join("pkgs/aaa/readme.txt"), "no package.json here\n").expect("write filler");

    for args in [
        ["dead-code", "--format", "json", "--quiet"].as_slice(),
        ["health", "--format", "json", "--quiet"].as_slice(),
        ["duplication", "--format", "json", "--quiet"].as_slice(),
        ["project", "info", "--format", "json", "--quiet"].as_slice(),
        ["project", "workspaces", "--format", "json", "--quiet"].as_slice(),
        ["project", "workspaces", "--format", "json", "--quiet"].as_slice(),
        ["--format", "json", "--quiet"].as_slice(),
    ] {
        let output = run_fallow_combined_in_root(root, args);
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);

        let json = crate::common::parse_analysis(&output);
        // Only the glob diagnostics are the subject here. A bare fixture also
        // reports environment and unconfigured-detector kinds, which carry no
        // pattern and are a separate channel.
        let diagnostics: Vec<&serde_json::Value> = json["workspace_diagnostics"]
            .as_array()
            .expect("workspace_diagnostics array")
            .iter()
            .filter(|entry| entry["kind"] == "glob-matched-no-package-json")
            .collect();
        assert_eq!(
            diagnostics.len(),
            1,
            "`fallow {args:?}` reports the one matched directory once: {}",
            json["workspace_diagnostics"]
        );
        assert_eq!(
            diagnostics[0]["pattern"], "pkgs/*",
            "`fallow {args:?}` drops the no-op `./` prefix from the pattern"
        );
        assert_eq!(
            diagnostics[0]["path"], "pkgs/aaa",
            "`fallow {args:?}` drops the matching no-op `.` component from the path"
        );
        assert!(
            diagnostics[0]["message"]
                .as_str()
                .unwrap_or_default()
                .starts_with("Glob 'pkgs/*' matched 'pkgs/aaa'"),
            "`fallow {args:?}` quotes the canonical spelling in the message: {}",
            diagnostics[0]["message"]
        );
    }
}

/// `list` loads no baseline and saves none. The global baseline flags must
/// fail with exit 2 and a structured error instead of a silent exit 0.
#[test]
fn list_rejects_global_baseline_flags() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    fs::write(root.join("package.json"), r#"{"name": "list-baseline"}"#)
        .expect("write package json");
    let target = root.join("out.json");
    for flag in ["--baseline", "--save-baseline"] {
        let output = crate::common::run_fallow_in_root(
            "project info",
            root,
            &[
                flag,
                target.to_str().unwrap(),
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_eq!(
            output.code, 2,
            "list {flag} should exit 2. stdout: {} stderr: {}",
            output.stdout, output.stderr
        );
        let doc = parse_json(&output);
        assert_eq!(doc["error"], true, "list {flag}: {doc}");
        let message = doc["message"].as_str().unwrap_or_default();
        assert!(message.contains("`fallow project info`"), "{message}");
        assert!(message.contains(flag), "{message}");
        for supported in [
            "`fallow dead-code`",
            "`fallow duplication`",
            "`fallow health`",
        ] {
            assert!(
                message.contains(supported),
                "list {flag}: message names {supported}: {message}"
            );
        }
        assert!(!target.exists(), "list {flag} must not write a file");
    }
}

/// `fallow project info` uses the plugin stage and the entry-point discovery of the
/// analysis, auto-import gate included, so `--entry-points` names the entry
/// points the analysis uses (issue #2804). With `autoImports: true`, Nuxt components and composables
/// are reached through their auto-imports, not as entry points, and the
/// analysis reports the unreferenced ones as unused files. The fixture sets
/// `autoImports: true` explicitly: without it, the two paths agree anyway.
#[test]
fn list_entry_points_match_the_analysis_under_auto_imports() {
    let listed = parse_json(&run_list(
        "list-nuxt-auto-imports-gate",
        &["--entry-points", "--format", "json", "--quiet"],
    ));
    let paths: Vec<&str> = listed["entry_points"]
        .as_array()
        .expect("entry_points array")
        .iter()
        .filter_map(|entry| entry["path"].as_str())
        .collect();
    assert!(
        !paths.contains(&"app/components/DeadCard.vue")
            && !paths.contains(&"app/composables/useDead.ts"),
        "the analysis reports these files as unused, so list must not name them as entry points: {paths:?}"
    );

    let analysis = parse_json(&run_fallow(
        "dead-code",
        "list-nuxt-auto-imports-gate",
        &["--format", "json", "--quiet"],
    ));
    assert_eq!(
        listed["entry_point_count"], analysis["entry_points"]["total"],
        "list and the analysis must count the same entry points: {paths:?}"
    );
}

/// The plugin stage records `plugin-effect-not-modeled` when it cannot read a
/// Nuxt config key. The analysis envelopes carry it; `fallow project info` now does
/// too, in its own `workspace_diagnostics`, including on an entry-point-only
/// listing where the plugin stage ran.
#[test]
fn list_records_the_plugin_diagnostics_the_analysis_records() {
    let analysis = parse_json(&run_fallow(
        "dead-code",
        "list-nuxt-auto-imports-unreadable",
        &["--format", "json", "--quiet"],
    ));
    let plugin_kinds = |json: &serde_json::Value| -> Vec<String> {
        json["workspace_diagnostics"]
            .as_array()
            .map(|diagnostics| {
                diagnostics
                    .iter()
                    .filter_map(|diagnostic| diagnostic["kind"].as_str())
                    .filter(|kind| kind.starts_with("plugin-"))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let expected = plugin_kinds(&analysis);
    assert_eq!(
        expected,
        vec!["plugin-effect-not-modeled", "plugin-effect-not-modeled"],
        "the fixture must reproduce the analysis-side diagnostics"
    );

    for args in [
        vec!["--format", "json", "--quiet"],
        vec!["--entry-points", "--format", "json", "--quiet"],
    ] {
        let listed = parse_json(&run_list("list-nuxt-auto-imports-unreadable", &args));
        assert_eq!(
            plugin_kinds(&listed),
            expected,
            "`list {args:?}` must record what the analysis recorded: {}",
            listed["workspace_diagnostics"]
        );
    }
}

// ---------------------------------------------------------------------------
// --entry-weight
// ---------------------------------------------------------------------------

const ENTRY_WEIGHT_FIXTURE: &str = "startup-import-weight";

fn fixture_file_bytes(paths: &[&str]) -> u64 {
    let root = crate::common::fixture_path(ENTRY_WEIGHT_FIXTURE);
    paths
        .iter()
        .map(|path| fs::metadata(root.join(path)).expect("fixture file").len())
        .sum()
}

#[test]
fn list_entry_weight_json_reports_eager_deferred_and_out_of_thread_weight() {
    let output = run_list(
        ENTRY_WEIGHT_FIXTURE,
        &["--entry-weight", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);

    assert!(
        json.get("entry_points").is_none(),
        "--entry-weight alone does not list the entry points"
    );
    let weight = &json["entry_weight"];
    assert_eq!(weight["unit"], "source_bytes");
    assert_eq!(weight["entry_count"], 1);
    let entry = &weight["entries"][0];
    assert_eq!(entry["path"], "src/index.ts");
    assert_eq!(entry["eager_modules"], 9);
    assert_eq!(
        entry["eager_bytes"],
        fixture_file_bytes(&[
            "src/index.ts",
            "src/heavy/view.ts",
            "src/heavy/chart-data.ts",
            "src/heavy/formatters.ts",
            "src/shared.ts",
            "src/styles.css",
            "src/reexported.ts",
            "src/legacy.js",
            "src/eager/one.ts",
        ])
    );
    assert_eq!(
        entry["eager_css_bytes"],
        fixture_file_bytes(&["src/styles.css"])
    );
    assert_eq!(entry["deferred_modules"], 4);
    assert_eq!(
        entry["deferred_bytes"],
        fixture_file_bytes(&[
            "src/lazy.ts",
            "src/lazy-only.ts",
            "src/pages/home.ts",
            "src/lazy-glob/two.ts",
        ])
    );
    assert_eq!(entry["out_of_thread_modules"], 3);
    assert_eq!(
        entry["out_of_thread_bytes"],
        fixture_file_bytes(&["src/worker.ts", "src/worker-only.ts", "src/child.js"])
    );

    let packages: Vec<(&str, Vec<&str>)> = entry["eager_packages"]
        .as_array()
        .expect("eager_packages array")
        .iter()
        .map(|package| {
            (
                package["name"].as_str().expect("name"),
                package["specifiers"]
                    .as_array()
                    .expect("specifiers")
                    .iter()
                    .map(|s| s.as_str().expect("specifier"))
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        packages,
        [
            ("clsx", vec!["clsx"]),
            ("lodash", vec!["lodash/debounce"]),
            ("react", vec!["react"]),
            ("zod", vec!["zod"])
        ],
        "a package re-export loads eagerly; a type-only re-export (type-fest) and a package behind import() (chart-lib) do not"
    );
    assert_eq!(entry["eager_package_count"], 4);
    assert!(
        entry["dominating_imports"]
            .as_array()
            .expect("dominating_imports array")
            .iter()
            .all(|import| import["target"] != "src/decl.d.ts"),
        "a value import of a declaration file loads nothing, so it is not counted"
    );

    let first = &entry["dominating_imports"][0];
    assert_eq!(first["importer"], "src/index.ts");
    assert_eq!(first["line"], 5);
    assert_eq!(first["target"], "src/heavy/view.ts");
    assert_eq!(first["exclusive_modules"], 3);
    assert_eq!(
        first["exclusive_bytes"],
        fixture_file_bytes(&[
            "src/heavy/view.ts",
            "src/heavy/chart-data.ts",
            "src/heavy/formatters.ts",
        ])
    );
}

fn run_entry_weight(args: &[&str]) -> CommandOutput {
    let mut all = vec!["--entry-weight", "--format", "json", "--quiet"];
    all.extend_from_slice(args);
    run_list(ENTRY_WEIGHT_FIXTURE, &all)
}

/// Save an entry weight baseline, then let `edit` change the saved JSON.
fn saved_entry_weight_baseline(
    dir: &std::path::Path,
    edit: impl FnOnce(&mut serde_json::Value),
) -> String {
    let path = dir.join("regression-baseline.json");
    let path_str = path.to_string_lossy().to_string();
    let save = run_entry_weight(&["--save-regression-baseline", &path_str]);
    assert_eq!(save.code, 0, "stderr: {}", save.stderr);
    let mut baseline: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("baseline written"))
            .expect("baseline is JSON");
    edit(&mut baseline);
    fs::write(&path, serde_json::to_string_pretty(&baseline).unwrap()).unwrap();
    path_str
}

fn shrink_saved_eager_bytes(baseline: &mut serde_json::Value, by: u64) {
    let entry = &mut baseline["entry_weight"]["entries"][0];
    let bytes = entry["eager_bytes"].as_u64().expect("eager_bytes saved");
    entry["eager_bytes"] = serde_json::json!(bytes - by);
}

#[test]
fn entry_weight_baseline_saves_each_entry_and_passes_on_an_unchanged_tree() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let baseline = saved_entry_weight_baseline(dir.path(), |saved| {
        let entry = &saved["entry_weight"]["entries"][0];
        assert_eq!(entry["path"], "src/index.ts");
        assert_eq!(entry["eager_modules"], 9);
        assert_eq!(
            entry["eager_packages"],
            serde_json::json!(["clsx", "lodash", "react", "zod"])
        );
    });

    let output = run_entry_weight(&["--regression-baseline", &baseline, "--fail-on-regression"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let regression = &parse_json(&output)["entry_weight"]["regression"];
    assert_eq!(regression["enforced"], true);
    assert_eq!(regression["exceeded"], false);
    assert_eq!(regression["entries"][0]["exceeded"], false);
}

#[test]
fn entry_weight_growth_is_report_only_unless_fail_on_regression_is_set() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let baseline = saved_entry_weight_baseline(dir.path(), |saved| {
        shrink_saved_eager_bytes(saved, 100);
        saved["entry_weight"]["entries"][0]["eager_packages"] =
            serde_json::json!(["clsx", "lodash", "zod"]);
    });

    let report_only = run_entry_weight(&["--regression-baseline", &baseline]);
    assert_eq!(report_only.code, 0, "stderr: {}", report_only.stderr);
    let regression = &parse_json(&report_only)["entry_weight"]["regression"];
    assert_eq!(regression["enforced"], false);
    assert_eq!(regression["exceeded"], true);
    let row = &regression["entries"][0];
    assert_eq!(
        row["current_eager_bytes"].as_u64().unwrap()
            - row["baseline_eager_bytes"].as_u64().unwrap(),
        100
    );
    assert_eq!(row["new_eager_packages"], serde_json::json!(["react"]));

    let before = std::fs::read(&baseline).unwrap();
    let gated = run_entry_weight(&[
        "--regression-baseline",
        &baseline,
        "--fail-on-regression",
        "--save-regression-baseline",
        &baseline,
    ]);
    assert_eq!(std::fs::read(&baseline).unwrap(), before);
    assert_eq!(gated.code, 1, "stderr: {}", gated.stderr);
    assert_eq!(parse_json(&gated)["exit_code"], gated.code);

    let tolerated = run_entry_weight(&[
        "--regression-baseline",
        &baseline,
        "--fail-on-regression",
        "--tolerance",
        "100",
    ]);
    assert_eq!(
        tolerated.code, 0,
        "a byte tolerance of 100 allows 100 bytes of growth"
    );
    let percent = run_entry_weight(&[
        "--regression-baseline",
        &baseline,
        "--fail-on-regression",
        "--tolerance",
        "5%",
    ]);
    assert_eq!(percent.code, 0, "5% of the baseline bytes allows 100 bytes");

    let update = [
        "--regression-baseline",
        &baseline,
        "--save-regression-baseline",
        &baseline,
    ];
    let advisory =
        run_entry_weight(&[&update[..], &["--fail-on-regression", "--report-only"]].concat());
    assert_eq!(advisory.code, 0, "{}", advisory.stderr);
    assert_eq!(fs::read(&baseline).unwrap(), before);
    let accepted = run_entry_weight(&update);
    assert_eq!(accepted.code, 0, "{}", accepted.stderr);
    let next = run_entry_weight(&["--regression-baseline", &baseline, "--fail-on-regression"]);
    assert_eq!(next.code, 0, "{}", next.stderr);
    assert_eq!(
        parse_json(&next)["entry_weight"]["regression"]["exceeded"],
        false
    );
}

#[test]
fn entry_weight_baseline_save_keeps_the_saved_finding_counts() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let path = dir.path().join("regression-baseline.json");
    fs::write(
        &path,
        r#"{"schema_version":3,"fallow_version":"0.0.0","timestamp":"t","count_settings":["production"],"dead_code":{"total_findings":3,"unused_files":3}}"#,
    )
    .unwrap();
    let save = run_entry_weight(&["--save-regression-baseline", &path.to_string_lossy()]);
    assert_eq!(save.code, 0, "stderr: {}", save.stderr);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["dead_code"]["total_findings"], 3);
    assert_eq!(saved["count_settings"], serde_json::json!(["production"]));
    assert!(saved["entry_weight"]["entries"].is_array());
}

#[test]
fn entry_weight_list_rejects_an_invalid_tolerance() {
    let output = run_entry_weight(&["--tolerance", "lots"]);
    assert_eq!(output.code, 2, "stdout: {}", output.stdout);
}

#[test]
fn configured_workspace_patterns_add_workspaces_to_the_listing() {
    let output = run_fallow(
        "project workspaces",
        "workspaces-config-patterns",
        &["--format", "json", "--quiet"],
    );
    let json = parse_json(&output);
    let mut names: Vec<&str> = json["workspaces"]
        .as_array()
        .expect("workspaces array")
        .iter()
        .filter_map(|workspace| workspace["name"].as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(names, vec!["@test/one", "@test/two"]);
}

#[test]
fn workspace_selection_finds_a_workspace_declared_by_config_patterns() {
    let output = run_fallow(
        "dead-code",
        "workspaces-config-patterns",
        &[
            "--workspace",
            "@test/one",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_ne!(
        output.code, 2,
        "--workspace must find the workspace that the config declares: {}",
        output.stderr
    );
}

#[test]
fn ignore_workspaces_omits_workspaces_from_list_and_workspace_flag() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("apps/web/src")).unwrap();
    fs::create_dir_all(root.join("services/api/src")).unwrap();
    fs::create_dir_all(root.join("infra/cdk/src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"mono","private":true,"workspaces":["apps/*","services/*","infra/*"]}"#,
    )
    .unwrap();
    fs::write(
        root.join("apps/web/package.json"),
        r#"{"name":"@acme/web","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("apps/web/src/index.ts"), "export const a = 1;\n").unwrap();
    fs::write(
        root.join("services/api/package.json"),
        r#"{"name":"@acme/api","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("services/api/src/index.ts"),
        "export const b = 2;\n",
    )
    .unwrap();
    fs::write(
        root.join("services/api/src/unused.ts"),
        "export const dead = 3;\n",
    )
    .unwrap();
    fs::write(
        root.join("infra/cdk/package.json"),
        r#"{"name":"@acme/cdk","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("infra/cdk/src/index.ts"), "export const c = 4;\n").unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"ignoreWorkspaces":["services/*","@acme/cdk"]}"#,
    )
    .unwrap();

    let list_out = run_fallow_combined_in_root(
        root,
        &["project", "workspaces", "--format", "json", "--quiet"],
    );
    assert_eq!(list_out.code, 0, "stderr: {}", list_out.stderr);
    let json = parse_json(&list_out);
    let names: Vec<&str> = json["workspaces"]
        .as_array()
        .expect("workspaces array")
        .iter()
        .filter_map(|w| w["name"].as_str())
        .collect();
    assert_eq!(names, vec!["@acme/web"]);

    // Targeting an ignored workspace with --workspace must fail as unmatched.
    let ws_out = run_fallow_combined_in_root(
        root,
        &[
            "dead-code",
            "--workspace",
            "@acme/api",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        ws_out.code, 2,
        "stdout: {} stderr: {}",
        ws_out.stdout, ws_out.stderr
    );
}

/// A workspace entry outside the project root is skipped before the walk.
/// Every envelope reports one `workspace-glob-outside-root` entry anchored at
/// the declaring file, and no envelope or stderr line names an outside path.
#[test]
fn workspace_entries_outside_the_root_report_the_entry_and_not_the_directory() {
    let sandbox = tempfile::tempdir().expect("create temp dir");
    fs::create_dir_all(sandbox.path().join("outside/secret-dir")).expect("create outside dir");
    let root = sandbox.path().join("repo");
    fs::create_dir_all(root.join("packages/pkg-in/src")).expect("create package dir");
    fs::create_dir_all(root.join("src")).expect("create source dir");
    fs::write(
        root.join("package.json"),
        r#"{"name":"outside-root","private":true,"workspaces":["packages/*","../outside/*"]}"#,
    )
    .expect("write root manifest");
    fs::write(
        root.join("packages/pkg-in/package.json"),
        r#"{"name":"pkg-in"}"#,
    )
    .expect("write package manifest");
    fs::write(
        root.join("packages/pkg-in/src/index.ts"),
        "export const a = 1;\n",
    )
    .expect("write package source");
    fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("write source");

    for args in [
        ["project", "workspaces", "--format", "json"].as_slice(),
        ["dead-code", "--format", "json"].as_slice(),
    ] {
        let output = run_fallow_combined_in_root(&root, args);
        assert!(output.code <= 1, "stderr: {}", output.stderr);
        assert!(
            !output.stdout.contains("secret-dir") && !output.stderr.contains("secret-dir"),
            "`fallow {args:?}` must not name a directory outside the root: {}{}",
            output.stdout,
            output.stderr
        );

        let json = parse_json(&output);
        let skipped: Vec<(String, String)> = json["workspace_diagnostics"]
            .as_array()
            .map(|diagnostics| {
                diagnostics
                    .iter()
                    .filter(|entry| entry["kind"] == "workspace-glob-outside-root")
                    .map(|entry| {
                        (
                            entry["path"].as_str().unwrap_or_default().to_owned(),
                            entry["pattern"].as_str().unwrap_or_default().to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            skipped,
            [("package.json".to_owned(), "../outside/*".to_owned())],
            "`fallow {args:?}` reports the skipped entry once: {json}"
        );
    }
}

/// A `workspaces.patterns` entry outside the root is anchored at the root.
/// Every envelope must emit `"."` there, not the absolute root path.
#[test]
fn configured_workspace_entry_outside_the_root_is_anchored_at_dot() {
    let sandbox = tempfile::tempdir().expect("create temp dir");
    fs::create_dir_all(sandbox.path().join("cfg/secret-dir")).expect("create outside dir");
    let root = sandbox.path().join("repo");
    fs::create_dir_all(root.join("src")).expect("create source dir");
    fs::write(
        root.join("package.json"),
        r#"{"name":"cfg-root","private":true}"#,
    )
    .expect("write root manifest");
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"workspaces":{"patterns":["../cfg/*"]}}"#,
    )
    .expect("write config");
    fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("write source");

    for args in [
        ["dead-code", "--format", "json", "--quiet"].as_slice(),
        ["--format", "json", "--quiet"].as_slice(),
        ["project", "workspaces", "--format", "json", "--quiet"].as_slice(),
    ] {
        let output = run_fallow_combined_in_root(&root, args);
        assert!(output.code <= 1, "stderr: {}", output.stderr);
        let json = parse_json(&output);
        let paths: Vec<String> = json["workspace_diagnostics"]
            .as_array()
            .map(|diagnostics| {
                diagnostics
                    .iter()
                    .filter(|entry| entry["kind"] == "workspace-glob-outside-root")
                    .map(|entry| entry["path"].as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(paths, ["."], "`fallow {args:?}`: {json}");
        assert!(
            !output.stdout.contains("secret-dir"),
            "`fallow {args:?}`: {json}"
        );
    }
}

/// The members that a nested `pnpm-workspace.yaml` declares are listed as
/// workspaces under the nested project root, with no undeclared-workspace
/// diagnostic.
#[test]
fn list_workspaces_includes_nested_pnpm_project_members() {
    let output = run_fallow(
        "project workspaces",
        "pnpm-nested-workspace-members",
        &["--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);

    let mut workspaces: Vec<(String, String)> = json["workspaces"]
        .as_array()
        .expect("workspaces array")
        .iter()
        .map(|workspace| {
            (
                workspace["name"].as_str().unwrap_or_default().to_owned(),
                workspace["path"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    workspaces.sort();
    assert_eq!(
        workspaces,
        [
            ("@root/app".into(), "packages/app".into()),
            ("site-root".into(), "site".into()),
            ("site-web".into(), "site/packages/web".into()),
        ]
    );

    let kinds: Vec<&str> = json["workspace_diagnostics"]
        .as_array()
        .expect("workspace_diagnostics array")
        .iter()
        .filter_map(|entry| entry["kind"].as_str())
        .collect();
    assert_eq!(kinds, ["nested-project-root", "node-modules-missing"]);
}

/// A nested directory with its own `pnpm-workspace.yaml` is listed as a
/// workspace with a `nested-project-root` note. A workspace pattern whose
/// directory is missing gets `workspace-pattern-dir-missing`, anchored at the
/// declaring file. A manifest with no name and no dependencies is not reported
/// as an undeclared workspace.
#[test]
fn list_workspaces_reports_nested_projects_and_missing_pattern_dirs() {
    let output = run_fallow(
        "project workspaces",
        "pnpm-workspace-layout-diagnostics",
        &["--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);

    let names: Vec<&str> = json["workspaces"]
        .as_array()
        .expect("workspaces array")
        .iter()
        .filter_map(|workspace| workspace["name"].as_str())
        .collect();
    assert!(names.contains(&"layout-docs"), "{names:?}");

    let mut diagnostics: Vec<(String, String, String)> = json["workspace_diagnostics"]
        .as_array()
        .expect("workspace_diagnostics array")
        .iter()
        .map(|entry| {
            (
                entry["kind"].as_str().unwrap_or_default().to_owned(),
                entry["path"].as_str().unwrap_or_default().to_owned(),
                entry["pattern"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    diagnostics.sort();
    assert_eq!(
        diagnostics,
        [
            ("nested-project-root".into(), "docs".into(), String::new()),
            (
                "node-modules-missing".into(),
                "node_modules".into(),
                String::new(),
            ),
            (
                "workspace-pattern-dir-missing".into(),
                "pnpm-workspace.yaml".into(),
                "vite".into()
            ),
            (
                "workspace-pattern-dir-missing".into(),
                "pnpm-workspace.yaml".into(),
                "vite/packages/*".into()
            ),
        ]
    );
}

#[cfg(feature = "viz")]
#[test]
fn list_files_omits_the_default_viz_map_after_viz() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("create src dir");
    fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("write index");
    fs::write(
        root.join("package.json"),
        r#"{"name": "viz-map", "main": "src/index.ts"}"#,
    )
    .expect("write package json");

    let viz = run_fallow_combined_in_root(root, &["viz", "--no-open", "--quiet"]);
    assert_eq!(viz.code, 0, "viz should succeed: {}", viz.stderr);
    assert!(
        root.join("fallow-viz.html").is_file(),
        "viz should write the map to the project root"
    );

    let list =
        run_fallow_combined_in_root(root, &["project", "info", "--files", "--format", "json"]);
    assert_eq!(list.code, 0, "list should succeed: {}", list.stderr);
    let json = parse_json(&list);
    let files: Vec<&str> = json["files"]
        .as_array()
        .expect("files array")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert!(
        files.contains(&"src/index.ts"),
        "list should still name the source file: {files:?}"
    );
    assert!(
        !files.iter().any(|file| file.ends_with("fallow-viz.html")),
        "list should not name the viz map: {files:?}"
    );
}

fn write_project_with_rooted_zone(root: &std::path::Path) {
    fs::create_dir_all(root.join("packages/app/src")).expect("create app dir");
    fs::write(root.join("packages/app/src/a.ts"), "export const a = 1;\n").expect("write a");
    fs::write(
        root.join("package.json"),
        r#"{"name": "rooted-zone", "main": "packages/app/src/a.ts"}"#,
    )
    .expect("write package json");
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"boundaries": {"zones": [{"name": "app", "root": "packages/app", "patterns": ["src/**"]}], "rules": []}}"#,
    )
    .expect("write config");
}

#[test]
fn list_boundaries_json_names_the_zone_root_only_when_set() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project_with_rooted_zone(dir.path());

    let output =
        run_fallow_combined_in_root(dir.path(), &["project", "boundaries", "--format", "json"]);
    assert_eq!(output.code, 0, "list should succeed: {}", output.stderr);
    let json = parse_json(&output);
    let zone = &json["boundaries"]["zones"][0];
    assert_eq!(zone["name"].as_str(), Some("app"));
    assert_eq!(zone["root"].as_str(), Some("packages/app"));
    assert_eq!(zone["file_count"].as_u64(), Some(1));

    let unrooted = run_fallow(
        "project boundaries",
        "boundary-violations",
        &["--format", "json"],
    );
    let unrooted_json = parse_json(&unrooted);
    let zones = unrooted_json["boundaries"]["zones"]
        .as_array()
        .expect("zones array");
    assert!(
        zones.iter().all(|zone| zone.get("root").is_none()),
        "a zone without a root should omit the field: {zones:?}"
    );
}
