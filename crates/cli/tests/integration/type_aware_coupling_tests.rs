#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! A project-wide type-coupling report must not become partial only because it
//! has more edges than one per-symbol result may carry (#3563).

use std::fmt::Write as _;

use crate::common::{parse_analysis, run_fallow_raw_with_type_aware_sidecar};

/// More coupled modules than the per-symbol evidence limit of 40.
const MODULE_COUNT: usize = 45;

fn write_wide_coupling_project(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"wide-coupling","private":true,"exports":{".":"./src/index.ts"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"strict":true},"include":["src/**/*.ts"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/model.ts"),
        "export interface Model { value: string }\n",
    )
    .unwrap();
    let mut index = String::new();
    for module in 0..MODULE_COUNT {
        std::fs::write(
            root.join(format!("src/api{module}.ts")),
            format!(
                "import type {{ Model }} from \"./model\";\nexport interface Api{module} {{ model: Model }}\n"
            ),
        )
        .unwrap();
        writeln!(
            index,
            "export type {{ Api{module} }} from \"./api{module}\";"
        )
        .unwrap();
    }
    std::fs::write(root.join("src/index.ts"), index).unwrap();
}

#[test]
fn health_type_coupling_reports_every_edge_under_require_complete() {
    let dir = tempfile::tempdir().expect("temp project");
    write_wide_coupling_project(dir.path());
    let root = dir.path().to_string_lossy().to_string();

    let output = run_fallow_raw_with_type_aware_sidecar(&[
        "health",
        "--root",
        &root,
        "--type-aware",
        "--type-coupling",
        "--type-aware-require",
        "complete",
        "--format",
        "json",
        "--quiet",
    ]);

    assert_eq!(
        output.code, 0,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let json = parse_analysis(&output);
    let coupling = &json["_meta"]["type_aware"]["type_coupling"];
    assert_eq!(coupling["status"], "complete", "coupling: {coupling}");
    assert!(
        coupling["omissions"]
            .as_array()
            .is_none_or(std::vec::Vec::is_empty),
        "coupling: {coupling}"
    );
    let summary = &coupling["summary"];
    assert!(
        summary["edge_count"].as_u64().expect("edge_count") > 40,
        "summary: {summary}"
    );
    let files = coupling["files"].as_array().expect("files");
    assert_eq!(
        files.len() as u64,
        summary["distinct_coupled_files"]
            .as_u64()
            .expect("distinct_coupled_files"),
        "summary: {summary}"
    );
}

/// An application package with no `exports`, `main`, `module` or `types`
/// field, and no `src/index.ts`. The configured runtime `entry` is not a
/// public API entry point.
fn write_application_without_api_entry(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"coupling-app","private":true,"type":"module"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"strict":true},"include":["src/**/*.ts"]}"#,
    )
    .unwrap();
    std::fs::write(root.join(".fallowrc.json"), r#"{"entry":["src/main.ts"]}"#).unwrap();
    std::fs::write(
        root.join("src/model.ts"),
        "export interface Model { id: string }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/main.ts"),
        "import type { Model } from \"./model\";\nexport function label(model: Model): string { return model.id; }\n",
    )
    .unwrap();
}

/// A scan with no resolved public API entry point has an empty scope. It must
/// not report complete negative evidence that passes the complete gate (#5506).
#[test]
fn health_type_coupling_without_api_entry_point_fails_require_complete() {
    let dir = tempfile::tempdir().expect("temp project");
    write_application_without_api_entry(dir.path());
    let root = dir.path().to_string_lossy().to_string();

    let output = run_fallow_raw_with_type_aware_sidecar(&[
        "health",
        "--root",
        &root,
        "--type-aware",
        "--type-coupling",
        "--type-aware-require",
        "complete",
        "--format",
        "json",
        "--quiet",
    ]);

    assert_eq!(
        output.code, 1,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let json = parse_analysis(&output);
    let coupling = &json["_meta"]["type_aware"]["type_coupling"];
    assert_eq!(coupling["status"], "partial", "coupling: {coupling}");
    assert_eq!(
        coupling["omissions"],
        serde_json::json!([{ "reason_code": "no-api-entry-point", "count": 1 }]),
        "coupling: {coupling}"
    );
    assert_eq!(
        coupling["summary"]["api_entry_point_count"], 0,
        "coupling: {coupling}"
    );
    assert_eq!(
        coupling["summary"]["files_analyzed"], 2,
        "coupling: {coupling}"
    );
}

#[test]
fn health_type_coupling_human_scope_names_the_api_entry_point_count() {
    let dir = tempfile::tempdir().expect("temp project");
    write_wide_coupling_project(dir.path());
    let root = dir.path().to_string_lossy().to_string();

    let output = run_fallow_raw_with_type_aware_sidecar(&[
        "health",
        "--root",
        &root,
        "--type-aware",
        "--type-coupling",
        "--quiet",
    ]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        output.stdout.contains(", 1 API entry point, "),
        "stdout: {}",
        output.stdout
    );
}

fn combined_json(args: &[&str]) -> serde_json::Value {
    let dir = tempfile::tempdir().expect("temp project");
    write_wide_coupling_project(dir.path());
    let root = dir.path().to_string_lossy().to_string();
    let mut full = vec![
        "--root",
        &root,
        "--type-aware",
        "--format",
        "json",
        "--quiet",
    ];
    full.extend_from_slice(args);
    let output = run_fallow_raw_with_type_aware_sidecar(&full);
    assert!(output.code <= 1, "stderr: {}", output.stderr);
    parse_analysis(&output)
}

/// A combined run without dead code computes type coupling for health. The
/// JSON output must carry that report, as the human output does (#5585).
#[test]
fn combined_health_only_json_carries_the_type_coupling_report() {
    let json = combined_json(&["--only-analyses", "health"]);

    let health = &json["_meta"]["health"]["type_aware"];
    let coupling = &health["type_coupling"];
    assert_eq!(coupling["status"], "complete", "{json}");
    assert_eq!(health["required_completeness"], "best-effort", "{json}");
    assert_eq!(coupling["summary"]["api_entry_point_count"], 1, "{json}");
}

/// With dead code and health, the health section reports the coupling result
/// of the shared dead-code batch, and dead code keeps its full metadata.
#[test]
fn combined_dead_code_and_health_json_report_type_coupling_in_both_sections() {
    let json = combined_json(&["--only-analyses", "dead-code,health"]);

    let health = &json["_meta"]["health"]["type_aware"];
    assert_eq!(health["type_coupling"]["status"], "complete", "{json}");
    assert_eq!(
        health["identity"]["capabilities"],
        serde_json::json!(["type-coupling"]),
        "{json}"
    );
    let queries = health["queries"].as_array().unwrap();
    assert!(!queries.is_empty(), "{json}");
    assert!(
        queries
            .iter()
            .all(|query| query["capability"] == "type-coupling"),
        "{json}"
    );
    assert_eq!(
        json["_meta"]["check"]["type_aware"]["type_coupling"]["status"], "complete",
        "{json}"
    );
    assert!(
        json["_meta"]["check"]["type_aware"]["identity"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cap| cap == "type-coupling"),
        "{json}"
    );
}

/// When dead code has all semantic rules turned off, a combined run that
/// piggybacks health `type-coupling` must still pass `--type-aware-require complete`.
#[test]
fn combined_coupling_only_batch_passes_require_complete() {
    let dir = tempfile::tempdir().expect("temp project");
    write_wide_coupling_project(dir.path());
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{
            "typeAware": { "enabled": true, "require": "complete" },
            "rules": {
                "unused-export": "off",
                "unused-type": "off",
                "unused-class-member": "off",
                "test-only-export": "off",
                "private-type-leak": "off"
            }
        }"#,
    )
    .unwrap();
    let output = crate::common::type_aware_sidecar_command(&[
        "--root",
        &dir.path().to_string_lossy(),
        "--only-analyses",
        "dead-code,health",
        "--format",
        "json",
        "--quiet",
    ])
    .output()
    .unwrap();
    let output = crate::common::CommandOutput::from_process(output);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_analysis(&output);
    assert_eq!(
        json["_meta"]["health"]["type_aware"]["type_coupling"]["status"], "complete",
        "{json}"
    );
}

/// Dead code and type coupling in one combined run use one companion process,
/// so each TypeScript project gets one Program build (#5585).
#[cfg(unix)]
#[test]
fn combined_dead_code_and_type_coupling_start_one_companion_process() {
    let dir = tempfile::tempdir().expect("temp project");
    let project = dir.path().join("project");
    write_wide_coupling_project(&project);
    let sidecar = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../../tools/type-aware-sidecar/fallow-type-aware.mjs");
    let starts = dir.path().join("starts.log");
    let wrapper = dir.path().join("count-starts.sh");
    fallow_engine::stub_executable::write_stub_executable(
        &wrapper,
        &format!(
            "#!/bin/sh\necho start >> '{}'\nexec '{}' \"$@\"\n",
            starts.display(),
            sidecar.display()
        ),
    );

    let output = crate::common::type_aware_sidecar_command(&[
        "--root",
        &project.to_string_lossy(),
        "--type-aware",
        "--only-analyses",
        "dead-code,health",
        "--format",
        "json",
        "--quiet",
    ])
    .env("FALLOW_TYPE_AWARE_BIN", &wrapper)
    .output()
    .unwrap();
    let output = crate::common::CommandOutput::from_process(output);
    assert!(output.code <= 1, "stderr: {}", output.stderr);
    let json = parse_analysis(&output);
    assert_eq!(
        json["_meta"]["health"]["type_aware"]["type_coupling"]["status"], "complete",
        "{json}"
    );
    let starts = std::fs::read_to_string(&starts).unwrap();
    assert_eq!(starts.lines().count(), 1, "companion starts: {starts}");
}

/// The CI templates gate `--type-aware-require complete` on the
/// `required_completeness` field. A health-only combined run must carry the
/// policy that the run resolved.
#[test]
fn combined_health_only_json_names_the_required_completeness() {
    let json = combined_json(&[
        "--only-analyses",
        "health",
        "--type-aware-require",
        "complete",
    ]);

    assert_eq!(
        json["_meta"]["health"]["type_aware"]["required_completeness"], "complete",
        "{json}"
    );
}

/// The application of [`write_application_without_api_entry`] with
/// `typeAware.apiEntryPoints` in the config.
fn write_application_with_api_entry_points(root: &std::path::Path, patterns: &[&str]) {
    write_application_without_api_entry(root);
    let config = serde_json::json!({
        "entry": ["src/main.ts"],
        "typeAware": { "apiEntryPoints": patterns },
    });
    std::fs::write(root.join(".fallowrc.json"), config.to_string()).unwrap();
}

fn health_coupling_json(root: &std::path::Path, require: &str) -> (i32, serde_json::Value) {
    let root = root.to_string_lossy().to_string();
    let output = run_fallow_raw_with_type_aware_sidecar(&[
        "health",
        "--root",
        &root,
        "--type-aware",
        "--type-coupling",
        "--type-aware-require",
        require,
        "--format",
        "json",
        "--quiet",
    ]);
    assert!(
        output.code <= 1,
        "stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    let json = parse_analysis(&output);
    (
        output.code,
        json["_meta"]["type_aware"]["type_coupling"].clone(),
    )
}

/// An application selects its API entry points in the config, so the
/// coupling scope is complete without an `exports` field (#5564).
#[test]
fn health_type_coupling_reads_api_entry_points_from_the_config() {
    let dir = tempfile::tempdir().expect("temp project");
    write_application_with_api_entry_points(dir.path(), &["src/main.ts"]);

    let (code, coupling) = health_coupling_json(dir.path(), "complete");

    assert_eq!(code, 0, "coupling: {coupling}");
    assert_eq!(coupling["status"], "complete", "coupling: {coupling}");
    assert_eq!(
        coupling["summary"]["api_entry_point_count"], 1,
        "coupling: {coupling}"
    );
}

/// A glob in `typeAware.apiEntryPoints` selects each matching source file.
#[test]
fn health_type_coupling_expands_api_entry_point_globs() {
    let dir = tempfile::tempdir().expect("temp project");
    write_application_with_api_entry_points(dir.path(), &["./src/**/*.ts"]);

    let (code, coupling) = health_coupling_json(dir.path(), "complete");

    assert_eq!(code, 0, "coupling: {coupling}");
    assert_eq!(
        coupling["summary"]["api_entry_point_count"], 2,
        "coupling: {coupling}"
    );
}

/// A configured pattern that selects no file is an unknown entry point. The
/// run does not go back to the `package.json` entry points.
#[test]
fn health_type_coupling_reports_an_unmatched_api_entry_point() {
    let dir = tempfile::tempdir().expect("temp project");
    write_wide_coupling_project(dir.path());
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"typeAware":{"apiEntryPoints":["src/missing.ts","lib/**/*.ts"]}}"#,
    )
    .unwrap();

    let (code, coupling) = health_coupling_json(dir.path(), "complete");

    assert_eq!(code, 1, "coupling: {coupling}");
    assert_eq!(coupling["status"], "partial", "coupling: {coupling}");
    assert_eq!(
        coupling["omissions"],
        serde_json::json!([{ "reason_code": "unknown-entry-point", "count": 2 }]),
        "coupling: {coupling}"
    );
    assert_eq!(
        coupling["summary"]["api_entry_point_count"], 0,
        "coupling: {coupling}"
    );
}

/// The combined run sends type coupling in the dead-code batch. That query
/// also reads the configured API entry points.
#[test]
fn combined_type_coupling_reads_api_entry_points_from_the_config() {
    let dir = tempfile::tempdir().expect("temp project");
    write_application_with_api_entry_points(dir.path(), &["src/main.ts"]);
    let root = dir.path().to_string_lossy().to_string();

    let output = run_fallow_raw_with_type_aware_sidecar(&[
        "--root",
        &root,
        "--type-aware",
        "--only-analyses",
        "dead-code,health",
        "--format",
        "json",
        "--quiet",
    ]);

    assert!(output.code <= 1, "stderr: {}", output.stderr);
    let json = parse_analysis(&output);
    let coupling = &json["_meta"]["health"]["type_aware"]["type_coupling"];
    assert_eq!(coupling["status"], "complete", "{json}");
    assert_eq!(coupling["summary"]["api_entry_point_count"], 1, "{json}");
}
