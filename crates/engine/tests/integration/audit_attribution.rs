//! Attribution of `fallow_engine::programmatic::run_audit`, the audit behind the MCP typed
//! route. It must agree with `fallow audit`: a finding that moved with a
//! renamed file is inherited, and an old dependency finding is in scope only
//! when its manifest changed.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use fallow_config::AuditGate;
use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::{AuditOptions, serialize_audit_programmatic_json};
use serde_json::Value;

use crate::common::{commit, git, run_audit, write};

fn audit(root: &Path) -> Value {
    audit_with_gate(root, AuditGate::NewOnly)
}

fn audit_with_gate(root: &Path, gate: AuditGate) -> Value {
    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD~1".to_string()),
        gate: Some(gate),
        ..AuditOptions::default()
    };
    run_audit(&options)
        .and_then(serialize_audit_programmatic_json)
        .map(crate::common::analysis)
        .expect("run the programmatic audit")
}

/// The `introduced` flags of every item in one dead-code array, by symbol.
fn introduced_by_name(report: &Value, kind: &str, field: &str) -> Vec<(String, bool)> {
    report["dead_code"][kind]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            (
                item[field].as_str().unwrap_or_default().to_string(),
                item["introduced"]
                    .as_bool()
                    .expect("each finding has an introduced flag"),
            )
        })
        .collect()
}

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("project");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    dir
}

#[test]
fn a_finding_in_a_renamed_file_is_inherited() {
    let dir = repository();
    let root = dir.path().join("project");
    write(
        &root,
        "package.json",
        r#"{"name":"rename-fixture","private":true,"main":"src/index.ts"}"#,
    );
    write(
        &root,
        "src/index.ts",
        "import { used } from \"./util\";\nconsole.log(used);\n",
    );
    write(
        &root,
        "src/util.ts",
        "export const used = 1;\nexport const oldUnused = 2;\n",
    );
    commit(&root, "base");
    git(&root, &["mv", "src/util.ts", "src/helpers.ts"]);
    write(
        &root,
        "src/index.ts",
        "import { used } from \"./helpers\";\nconsole.log(used);\n",
    );
    commit(&root, "rename");

    let report = audit(&root);

    assert_eq!(
        introduced_by_name(&report, "unused_exports", "export_name"),
        vec![("oldUnused".to_string(), false)],
        "{report:#}"
    );
    assert_eq!(
        report["attribution"]["dead_code_introduced"], 0,
        "{report:#}"
    );
    assert_eq!(report["verdict"], "pass", "{report:#}");
}

fn dependency_repository() -> tempfile::TempDir {
    let dir = repository();
    let root = dir.path().join("project");
    write(
        &root,
        "package.json",
        r#"{"name":"dep-fixture","private":true,"main":"src/index.ts","dependencies":{"left-pad":"1.0.0"}}"#,
    );
    write(&root, "src/index.ts", "export {};\n");
    write(&root, "src/util.ts", "export const value = 1;\n");
    commit(&root, "base");
    dir
}

#[test]
fn a_dependency_finding_of_an_unchanged_manifest_is_out_of_scope() {
    let dir = dependency_repository();
    let root = dir.path().join("project");
    write(
        &root,
        "src/util.ts",
        "export const value = 1;\nexport const other = 2;\n",
    );
    commit(&root, "edit a source file");

    let report = audit(&root);

    assert_eq!(
        introduced_by_name(&report, "unused_dependencies", "package_name"),
        Vec::<(String, bool)>::new(),
        "{report:#}"
    );
}

#[test]
fn a_dependency_finding_of_a_changed_manifest_is_in_scope() {
    let dir = dependency_repository();
    let root = dir.path().join("project");
    write(
        &root,
        "package.json",
        r#"{"name":"dep-fixture","private":true,"description":"changed","main":"src/index.ts","dependencies":{"left-pad":"1.0.0"}}"#,
    );
    commit(&root, "edit the manifest");

    let report = audit(&root);

    assert_eq!(
        introduced_by_name(&report, "unused_dependencies", "package_name"),
        vec![("left-pad".to_string(), false)],
        "{report:#}"
    );
}

/// A repository whose base commit imports `lodash` from `src/a.ts`.
fn used_dependency_repository() -> tempfile::TempDir {
    let dir = repository();
    let root = dir.path().join("project");
    write(
        &root,
        "package.json",
        r#"{"name":"dep-fixture","private":true,"main":"src/a.ts","dependencies":{"lodash":"4.17.21"}}"#,
    );
    write(
        &root,
        "src/a.ts",
        "import lodash from \"lodash\";\nconsole.log(lodash);\n",
    );
    commit(&root, "base");
    dir
}

/// A source edit that makes a dependency unused introduces the finding, also
/// with no manifest edit. `fallow dead-code` reports it after the merge.
#[test]
fn a_dependency_that_a_source_edit_made_unused_is_introduced() {
    let dir = used_dependency_repository();
    let root = dir.path().join("project");
    write(&root, "src/a.ts", "console.log(1);\n");
    commit(&root, "remove the import");

    let report = audit(&root);

    assert_eq!(
        introduced_by_name(&report, "unused_dependencies", "package_name"),
        vec![("lodash".to_string(), true)],
        "{report:#}"
    );
    assert_eq!(report["verdict"], "fail", "{report:#}");

    let report = audit_with_gate(&root, AuditGate::All);
    assert_eq!(
        introduced_by_name(&report, "unused_dependencies", "package_name"),
        Vec::<(String, bool)>::new(),
        "{report:#}"
    );
}

/// The typed output counts the findings of the report, not the findings that
/// the comparison dropped.
#[test]
fn the_typed_totals_and_gates_agree_with_the_narrowed_findings() {
    let dir = repository();
    let root = dir.path().join("project");
    write(
        &root,
        "package.json",
        r#"{"name":"totals-fixture","private":true,"main":"src/a.ts","dependencies":{"lodash":"4.17.21"}}"#,
    );
    write(&root, "src/a.ts", "console.log(1);\n");
    commit(&root, "base");
    write(&root, "src/a.ts", "console.log(2);\n");
    commit(&root, "edit");

    let output = run_audit(&AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD~1".to_string()),
        ..AuditOptions::default()
    })
    .expect("run the programmatic audit");
    let dead_code = output.dead_code.expect("the audit ran dead code");

    assert_eq!(dead_code.results().total_findings(), 0);
    assert_eq!(dead_code.output.total_findings, 0);
    assert_eq!(dead_code.output.summary.total_findings, 0);
    assert_eq!(dead_code.exit_code, 0);
    assert!(
        dead_code
            .output
            .gate_outcomes
            .is_none_or(|gates| !gates.fails_run())
    );
}

#[test]
fn a_dependency_that_a_source_edit_made_unused_is_introduced_when_the_manifest_changed() {
    let dir = used_dependency_repository();
    let root = dir.path().join("project");
    write(&root, "src/a.ts", "console.log(1);\n");
    write(
        &root,
        "package.json",
        r#"{"name":"dep-fixture","private":true,"description":"changed","main":"src/a.ts","dependencies":{"lodash":"4.17.21"}}"#,
    );
    commit(&root, "remove the import and edit the manifest");

    let report = audit(&root);

    assert_eq!(
        introduced_by_name(&report, "unused_dependencies", "package_name"),
        vec![("lodash".to_string(), true)],
        "{report:#}"
    );
    assert_eq!(report["verdict"], "fail", "{report:#}");
}

/// Checks the typed output shape only: the typed output has a
/// `base_snapshot`, and a stale suppression is marked `introduced: false`.
#[test]
fn the_typed_output_keeps_the_base_snapshot() {
    let dir = repository();
    let root = dir.path().join("project");
    write(
        &root,
        "package.json",
        r#"{"name":"reuse-fixture","private":true,"main":"src/index.ts"}"#,
    );
    write(
        &root,
        "src/index.ts",
        "import { used } from \"./util\";\nconsole.log(used);\n",
    );
    let util = "/** @expected-unused */\nexport const used = 1;\n";
    write(&root, "src/util.ts", util);
    commit(&root, "base");
    write(&root, "src/util.ts", &format!("{util}\n\n"));
    commit(&root, "whitespace");

    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD~1".to_string()),
        gate: Some(AuditGate::NewOnly),
        ..AuditOptions::default()
    };
    let output = run_audit(&options).expect("run the programmatic audit");
    assert!(output.base_snapshot.is_some());
    let report = serialize_audit_programmatic_json(output)
        .map(crate::common::analysis)
        .expect("serialize the audit");

    let stale = report["dead_code"]["stale_suppressions"]
        .as_array()
        .expect("stale suppressions array");
    assert_eq!(stale.len(), 1, "{report:#}");
    assert_eq!(stale[0]["introduced"], false, "{report:#}");
}

/// An edit that only removes a `@expected-unused` tag changes no token, but
/// it changes the findings. The head run must not stand in for the base, so
/// the new unused export is introduced and the `new-only` gate fails.
#[test]
fn removing_an_expected_unused_tag_introduces_the_unused_export() {
    let dir = repository();
    let root = dir.path().join("project");
    write(
        &root,
        "package.json",
        r#"{"name":"tag-fixture","private":true,"main":"src/index.ts"}"#,
    );
    write(
        &root,
        "src/index.ts",
        "import { used } from \"./util\";\nconsole.log(used);\n",
    );
    write(
        &root,
        "src/util.ts",
        "export const used = 1;\n/** @expected-unused */\nexport const x = 1;\n",
    );
    commit(&root, "base");
    write(
        &root,
        "src/util.ts",
        "export const used = 1;\n/** */\nexport const x = 1;\n",
    );
    commit(&root, "remove the tag");

    let report = audit(&root);

    assert_eq!(
        introduced_by_name(&report, "unused_exports", "export_name"),
        vec![("x".to_string(), true)],
        "{report:#}"
    );
    assert_eq!(report["verdict"], "fail", "{report:#}");
}

/// A repository whose head commit adds one unused and one misconfigured
/// dependency override to `package.json`. The config sets the two rules to
/// `base` and a per-file override for `package.json` sets them to `manifest`.
fn dependency_override_repository(base: &str, manifest: &str) -> tempfile::TempDir {
    let dir = repository();
    let root = dir.path().join("project");
    write(
        &root,
        ".fallowrc.json",
        &format!(
            r#"{{
  "rules": {{
    "unused-dependency-override": "{base}",
    "misconfigured-dependency-override": "{base}"
  }},
  "overrides": [{{
    "files": ["package.json"],
    "rules": {{
      "unused-dependency-override": "{manifest}",
      "misconfigured-dependency-override": "{manifest}"
    }}
  }}]
}}
"#
        ),
    );
    write(
        &root,
        "package.json",
        r#"{"name":"override-fixture","private":true,"main":"src/index.ts"}"#,
    );
    write(&root, "src/index.ts", "export {};\n");
    commit(&root, "base");
    write(
        &root,
        "package.json",
        r#"{"name":"override-fixture","private":true,"main":"src/index.ts","overrides":{"never-installed":"^1.0.0","":"^1.0.0"}}"#,
    );
    commit(&root, "add dependency overrides");
    dir
}

/// Both gates judge the introduced findings by the same per-file severity.
fn assert_gates_agree(report_all: &Value, report_new_only: &Value, expected: &str) {
    for (gate, report) in [("all", report_all), ("new-only", report_new_only)] {
        for kind in [
            "unused_dependency_overrides",
            "misconfigured_dependency_overrides",
        ] {
            assert_eq!(
                report["dead_code"][kind].as_array().map(Vec::len),
                Some(1),
                "gate {gate} must report one {kind} finding: {report:#}"
            );
        }
        assert_eq!(report["verdict"], expected, "gate {gate}: {report:#}");
    }
}

#[test]
fn a_manifest_override_to_warn_passes_both_gates() {
    let dir = dependency_override_repository("error", "warn");
    let root = dir.path().join("project");

    let report_all = audit_with_gate(&root, AuditGate::All);
    let report_new_only = audit_with_gate(&root, AuditGate::NewOnly);

    assert_gates_agree(&report_all, &report_new_only, "warn");
}

#[test]
fn a_manifest_override_to_error_fails_both_gates() {
    let dir = dependency_override_repository("warn", "error");
    let root = dir.path().join("project");

    let report_all = audit_with_gate(&root, AuditGate::All);
    let report_new_only = audit_with_gate(&root, AuditGate::NewOnly);

    assert_gates_agree(&report_all, &report_new_only, "fail");
}

/// A typed audit must move the head and base joins off the host worker
/// (#6519). A stack overflow aborts the process, so isolate the probe.
#[test]
fn typed_audit_uses_its_own_workers() {
    const CHILD: &str = "FALLOW_AUDIT_POOL_PROBE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "audit_attribution::typed_audit_uses_its_own_workers",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    let dir = dependency_repository();
    let root = dir.path().join("project");
    write(&root, "src/util.ts", "export const value = 2;\n");
    commit(&root, "change value");
    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root),
            threads: Some(1),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD~1".to_string()),
        ..AuditOptions::default()
    };
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .stack_size(384 * 1024)
        .build_global()
        .unwrap();
    let report = fallow_engine::programmatic::run_audit(&options).unwrap();
    assert_eq!(report.changed_files_count, 1);
}

fn audit_options(root: &Path) -> AuditOptions {
    AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD~1".to_string()),
        ..AuditOptions::default()
    }
}

fn audit_report(options: &AuditOptions) -> Value {
    run_audit(options)
        .and_then(serialize_audit_programmatic_json)
        .map(crate::common::analysis)
        .expect("run the programmatic audit")
}

/// The workspace setting hid the unused dependency at the base, so its removal
/// only shows an old finding.
#[test]
fn removing_a_workspace_setting_does_not_introduce_an_old_finding() {
    let dir = repository();
    let root = dir.path().join("project");
    write(
        &root,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    );
    write(
        &root,
        "packages/a/package.json",
        r#"{"name":"@org/a","private":true,"main":"index.ts","dependencies":{"left-pad":"1.0.0"}}"#,
    );
    write(&root, "packages/a/index.ts", "console.log(1);\n");
    write(
        &root,
        ".fallowrc.json",
        r#"{"workspaces":{"settings":{"packages/a":{"ignoreDependencies":["left-pad"]}}}}"#,
    );
    commit(&root, "base");
    write(&root, ".fallowrc.json", "{}");
    commit(&root, "remove the setting");

    let report = audit_report(&audit_options(&root));

    assert_eq!(
        report["attribution"]["dead_code_introduced"], 0,
        "{report:#}"
    );
    assert_eq!(report["verdict"], "pass");
}

/// The path of the diff is relative to the head root. The base pass has another
/// root and does not read the diff.
#[test]
fn a_relative_diff_file_works_with_a_base() {
    let dir = dependency_repository();
    let root = dir.path().join("project");
    write(&root, "src/util.ts", "export const value = 2;\n");
    commit(&root, "change value");
    git(&root, &["diff", "--output=.git/pr.diff", "HEAD~1", "HEAD"]);
    let mut options = audit_options(&root);
    options.analysis.diff_file = Some(".git/pr.diff".into());

    assert_eq!(audit_report(&options)["changed_files_count"], 1);
}

/// The compiler options of the two sides differ, so their semantic findings do
/// not compare. A finding that only the semantic pass gives is then inherited.
#[test]
fn a_degraded_comparison_does_not_introduce_a_semantic_finding() {
    use fallow_types::semantic::{
        SemanticAnalysisIdentity, SemanticAnalysisMode, SemanticCompleteness,
    };
    let dir = dependency_repository();
    let root = dir.path().join("project");
    write(
        &root,
        "src/index.ts",
        "import { value } from \"./util\";\nconsole.log(value);\n",
    );
    write(&root, "src/util.ts", "export const value = 2;\n");
    write(&root, "semantic", "");
    commit(&root, "change the project");
    let mut options = audit_options(&root);
    options.analysis.type_aware.enabled = Some(true);
    options.analysis.semantic_refinement = Some(|_, _, session, results| {
        let head = session.root().join("semantic").exists();
        if head {
            results.unused_exports.push(
                fallow_types::output_dead_code::UnusedExportFinding::with_actions(
                    fallow_types::results::UnusedExport {
                        path: session.root().join("src/util.ts"),
                        export_name: "value".to_string(),
                        is_type_only: false,
                        line: 1,
                        col: 0,
                        span_start: 0,
                        is_re_export: false,
                        deprecated: false,
                        deprecated_reason: None,
                    },
                ),
            );
        }
        Ok(Some(fallow_types::envelope::TypeAwareMeta {
            identity: Some(SemanticAnalysisIdentity {
                mode: SemanticAnalysisMode::TypeAware,
                semantic_schema_version: 1,
                capabilities: Vec::new(),
                project_config_hash: format!("head-{head}"),
                backend_family: "test".to_string(),
                completeness: SemanticCompleteness::Complete,
            }),
            executed: true,
            ..Default::default()
        }))
    });

    let report = audit_report(&options);

    assert_eq!(
        introduced_by_name(&report, "unused_exports", "export_name"),
        [("value".to_string(), false)],
        "{report:#}"
    );
}
