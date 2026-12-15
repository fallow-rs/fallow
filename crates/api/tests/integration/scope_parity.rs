//! Scope flags of `fallow_api`, the runtime behind the MCP typed route and the
//! Node bindings. A scope must narrow the same way as on the CLI.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::{
    CombinedOptions, DeadCodeOptions, DuplicationOptions, run_combined, run_dead_code,
    run_duplication, serialize_combined_programmatic_json, serialize_dead_code_programmatic_json,
    serialize_duplication_programmatic_json,
};
use fallow_types::issue_filter_set::Selection;
use fallow_types::rules::{Selector, SelectorSet};
use serde_json::Value;

use crate::common::{commit, git, rerun_with_type_aware_sidecar, write};

fn analysis(root: &Path) -> AnalysisOptions {
    AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache: true,
        ..AnalysisOptions::default()
    }
}

fn dead_code(analysis: AnalysisOptions) -> Value {
    let options = DeadCodeOptions {
        analysis,
        ..DeadCodeOptions::default()
    };
    run_dead_code(&options)
        .and_then(serialize_dead_code_programmatic_json)
        .map(crate::common::analysis)
        .expect("run the programmatic dead-code analysis")
}

#[test]
fn package_git_baselines_apply_to_programmatic_dead_code() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"workspaces":{"changedSince":{"packages/web":"HEAD~1","packages/legacy":"HEAD"}}}"#,
    );
    for name in ["web", "legacy"] {
        write(
            root,
            &format!("packages/{name}/package.json"),
            &format!(r#"{{"name":"{name}","main":"src/index.ts"}}"#),
        );
        write(
            root,
            &format!("packages/{name}/src/index.ts"),
            "import { used } from './utils';\nused();\n",
        );
        write(
            root,
            &format!("packages/{name}/src/utils.ts"),
            &format!("export const used = () => 1;\nexport const unused_{name} = 1;\n"),
        );
    }
    git(root, &["init", "-q"]);
    commit(root, "base");
    write(
        root,
        "packages/web/src/utils.ts",
        "export const used = () => 2;\nexport const unused_web = 2;\n",
    );
    commit(root, "web change");
    write(
        root,
        "packages/legacy/src/utils.ts",
        "export const used = () => 3;\nexport const unused_legacy = 3;\n",
    );

    let paths = |report: &Value| {
        report["unused_exports"]
            .as_array()
            .expect("unused exports")
            .iter()
            .filter_map(|finding| finding["path"].as_str())
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>()
    };
    let package_report = dead_code(analysis(root));
    assert_eq!(
        package_report["package_baselines"],
        serde_json::json!([
            {"workspace_root":"packages/legacy","reference":"HEAD"},
            {"workspace_root":"packages/web","reference":"HEAD~1"}
        ])
    );
    let package_paths = paths(&package_report);
    assert!(
        package_paths
            .iter()
            .any(|path| path.contains("packages/web/"))
    );
    assert!(
        package_paths
            .iter()
            .any(|path| path.contains("packages/legacy/"))
    );

    let query_report = run_dead_code(&DeadCodeOptions {
        finding_ids: vec!["dc1:unused-export:0000000000000000".to_owned()],
        analysis: analysis(root),
        ..DeadCodeOptions::default()
    })
    .and_then(serialize_dead_code_programmatic_json)
    .map(crate::common::analysis)
    .expect("query a missing id with package baselines");
    assert_eq!(
        query_report["package_baselines"],
        package_report["package_baselines"]
    );
    assert_eq!(query_report["finding_id_query"]["conclusive"], false);
    assert_eq!(
        query_report["finding_id_query"]["inconclusive_reasons"],
        serde_json::json!(["package-baselines"])
    );

    let opted_out = dead_code(AnalysisOptions {
        no_package_baselines: true,
        ..analysis(root)
    });
    assert!(opted_out.get("package_baselines").is_none());
    assert!(opted_out.get("request_outcomes").is_none());
    let opted_out_paths = paths(&opted_out);
    for package in ["packages/web/", "packages/legacy/"] {
        assert!(
            opted_out_paths.iter().any(|path| path.contains(package)),
            "{package} is in full scope: {opted_out_paths:?}"
        );
    }

    let global_report = dead_code(AnalysisOptions {
        changed_since: Some("HEAD".to_owned()),
        ..analysis(root)
    });
    assert!(global_report.get("package_baselines").is_none());
    let global_paths = paths(&global_report);
    assert!(
        !global_paths
            .iter()
            .any(|path| path.contains("packages/web/"))
    );
    assert!(
        global_paths
            .iter()
            .any(|path| path.contains("packages/legacy/"))
    );
}

/// The locations of each `duplicate_exports` finding, as relative paths.
fn duplicate_export_owners(report: &Value) -> Vec<Vec<String>> {
    report["duplicate_exports"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|finding| {
            finding["locations"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|location| location["path"].as_str().unwrap().to_string())
                .collect()
        })
        .collect()
}

/// `dup` is exported by three files. `ignoreFindings` matches two of them, so
/// the full run reports the finding: not every owner is ignored.
fn duplicate_export_repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"scope-parity","version":"1.0.0","main":"src/index.ts"}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"ignoreFindings":["src/x.ts","src/y.ts"]}"#,
    );
    write(
        root,
        "src/index.ts",
        "export * from \"./x\";\nexport * from \"./y\";\nexport * from \"./z\";\n",
    );
    for name in ["x", "y", "z"] {
        write(root, &format!("src/{name}.ts"), "export const dup = 1;\n");
    }
    git(root, &["init", "-q"]);
    commit(root, "base");
    write(root, "src/x.ts", "export const dup = 2;\n");
    write(root, "src/y.ts", "export const dup = 3;\n");
    commit(root, "head");
    dir
}

#[test]
fn a_full_run_reports_a_duplicate_export_with_one_owner_not_ignored() {
    let dir = duplicate_export_repository();
    let report = dead_code(analysis(dir.path()));
    assert_eq!(
        duplicate_export_owners(&report),
        vec![vec!["src/x.ts", "src/y.ts", "src/z.ts"]]
    );
}

#[test]
fn a_duplicate_export_that_only_ignored_owners_hold_after_the_scope_is_hidden() {
    let dir = duplicate_export_repository();
    let report = dead_code(AnalysisOptions {
        changed_since: Some("HEAD~1".to_string()),
        ..analysis(dir.path())
    });
    assert_eq!(
        duplicate_export_owners(&report),
        Vec::<Vec<String>>::new(),
        "`--changed-since` keeps the owners src/x.ts and src/y.ts, which \
         `ignoreFindings` both match, so the finding is hidden as on the CLI"
    );
}

/// The same 13-line function in `packages/a` (`pkg-a`) and `packages/b`
/// (`pkg-b`): one clone group with one instance in each workspace.
fn cross_workspace_clone_repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    );
    let function = "export function compute(input: number): number {\n  let total = input;\n  \
                    for (let index = 0; index < 10; index += 1) {\n    total += index * 2;\n    \
                    if (total > 100) {\n      total -= 7;\n    }\n  }\n  const scaled = total * 3;\n  \
                    const shifted = scaled - 11;\n  const clamped = Math.min(shifted, 999);\n  \
                    return clamped + input;\n}\n";
    for (dir_name, package) in [("a", "pkg-a"), ("b", "pkg-b")] {
        write(
            root,
            &format!("packages/{dir_name}/package.json"),
            &format!(r#"{{"name":"{package}","version":"1.0.0","main":"src/index.ts"}}"#),
        );
        write(
            root,
            &format!("packages/{dir_name}/src/index.ts"),
            "export { compute } from \"./clone\";\n",
        );
        write(root, &format!("packages/{dir_name}/src/clone.ts"), function);
    }
    git(root, &["init", "-q"]);
    commit(root, "base");
    dir
}

/// The instance paths of each clone group, relative to the root.
fn clone_group_files(report: &Value) -> Vec<Vec<String>> {
    report["clone_groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|group| {
            let mut files: Vec<String> = group["instances"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|instance| instance["file"].as_str().unwrap().to_string())
                .collect();
            files.sort();
            files.dedup();
            files
        })
        .collect()
}

#[test]
fn package_baselines_scope_standalone_and_combined_duplication() {
    let dir = cross_workspace_clone_repository();
    let root = dir.path();
    write(
        root,
        ".fallowrc.json",
        r#"{"workspaces":{"changedSince":{"packages/a":"HEAD","packages/b":"HEAD"}}}"#,
    );
    assert!(clone_group_files(&duplication(analysis(root))).is_empty());
    assert_eq!(
        duplication(analysis(root))["package_baselines"],
        serde_json::json!([
            {"workspace_root":"packages/a","reference":"HEAD"},
            {"workspace_root":"packages/b","reference":"HEAD"}
        ])
    );

    let combined = serialize_combined_programmatic_json(
        run_combined(&CombinedOptions {
            analysis: analysis(root),
            dead_code: false,
            health: false,
            ..CombinedOptions::default()
        })
        .expect("combined analysis"),
    )
    .map(crate::common::analysis)
    .expect("combined JSON");
    assert!(
        combined["dupes"]["clone_groups"]
            .as_array()
            .is_some_and(Vec::is_empty)
    );
    assert_eq!(
        combined["package_baselines"],
        duplication(analysis(root))["package_baselines"]
    );

    write(
        root,
        ".fallowrc.json",
        r#"{"workspaces":{"changedSince":{"packages/a":"HEAD"}}}"#,
    );
    assert!(
        !clone_group_files(&duplication(analysis(root))).is_empty(),
        "a clone group touching the unmapped full-scope package must survive"
    );

    write(
        root,
        ".fallowrc.json",
        r#"{"workspaces":{"changedSince":{"packages/a":"missing-ref"}}}"#,
    );
    let stood_down = duplication(analysis(root));
    assert!(
        !clone_group_files(&stood_down).is_empty(),
        "an unresolved ref stands the map down to full scope"
    );
    assert!(stood_down.get("package_baselines").is_none());
    assert_eq!(
        stood_down["request_outcomes"]["package-baselines"]["status"],
        "not-applied"
    );
    assert_eq!(
        stood_down["request_outcomes"]["package-baselines"]["reason"],
        "git-failed"
    );

    write(
        root,
        ".fallowrc.json",
        r#"{"workspaces":{"changedSince":{"packages/a":"-malformed"}}}"#,
    );
    let err = run_duplication(&DuplicationOptions {
        analysis: analysis(root),
        ..DuplicationOptions::default()
    })
    .expect_err("a malformed configured ref fails duplication");
    assert_eq!(err.code.as_deref(), Some("FALLOW_PACKAGE_BASELINE_FAILED"));
}

fn duplication(analysis: AnalysisOptions) -> Value {
    let options = DuplicationOptions {
        analysis,
        ..DuplicationOptions::default()
    };
    run_duplication(&options)
        .and_then(serialize_duplication_programmatic_json)
        .map(crate::common::analysis)
        .expect("run the programmatic duplication analysis")
}

#[test]
fn a_workspace_scope_keeps_a_clone_group_with_one_instance_in_the_workspace() {
    let dir = cross_workspace_clone_repository();
    let unscoped = clone_group_files(&duplication(analysis(dir.path())));
    let cross = vec![
        "packages/a/src/clone.ts".to_string(),
        "packages/b/src/clone.ts".to_string(),
    ];
    assert!(
        unscoped.contains(&cross),
        "the fixture must hold a clone group across the two workspaces: {unscoped:?}"
    );

    let scoped = clone_group_files(&duplication(AnalysisOptions {
        workspace: Some(vec!["pkg-a".to_string()]),
        ..analysis(dir.path())
    }));
    assert!(
        scoped.contains(&cross),
        "`workspace: pkg-a` keeps the whole group, as `fallow dupes --workspace pkg-a` \
         does: a clone group is in scope when one of its instances is. Got {scoped:?}"
    );
}

/// Two workspace packages with one unused export each, a package map for
/// both packages, and an uncommitted change to the used function of
/// `packages/b`.
fn audit_package_map_repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"workspaces":{"changedSince":{"packages/a":"HEAD","packages/b":"HEAD"}}}"#,
    );
    for name in ["a", "b"] {
        write(
            root,
            &format!("packages/{name}/package.json"),
            &format!(r#"{{"name":"{name}","main":"src/index.ts"}}"#),
        );
        write(
            root,
            &format!("packages/{name}/src/index.ts"),
            "import { used } from './utils';\nused();\n",
        );
        write(
            root,
            &format!("packages/{name}/src/utils.ts"),
            &format!("export const used = () => 1;\nexport const unused_{name} = 1;\n"),
        );
    }
    git(root, &["init", "-q"]);
    commit(root, "base");
    write(
        root,
        "packages/b/src/utils.ts",
        "export const used = () => 2;\nexport const unused_b = 1;\n",
    );
    dir
}

/// Audit scopes head and base itself. No section may read the package map,
/// whichever production modes split the sections into separate runs.
#[test]
fn audit_ignores_package_baselines_for_every_production_mode_split() {
    let dir = audit_package_map_repository();
    for mask in 0_u8..8 {
        let output = crate::common::run_audit(&fallow_engine::programmatic::AuditOptions {
            analysis: analysis(dir.path()),
            base: Some("HEAD".to_string()),
            production_dead_code: Some(mask & 1 != 0),
            production_health: Some(mask & 2 != 0),
            production_dupes: Some(mask & 4 != 0),
            ..fallow_engine::programmatic::AuditOptions::default()
        })
        .unwrap_or_else(|error| panic!("audit mask {mask:03b} failed: {error}"));
        let json = fallow_engine::programmatic::serialize_audit_programmatic_json(output)
            .map_or_else(
                |error| panic!("serialize mask {mask:03b}: {error}"),
                crate::common::analysis,
            );
        assert_eq!(json["verdict"], "pass", "mask {mask:03b}: {json}");
        let exports = json["dead_code"]["unused_exports"]
            .as_array()
            .unwrap_or_else(|| panic!("mask {mask:03b}: {json}"));
        assert_eq!(exports.len(), 1, "mask {mask:03b}: {json}");
        assert_eq!(exports[0]["export_name"], "unused_b");
        assert_eq!(exports[0]["introduced"], false, "mask {mask:03b}: {json}");
    }
}

/// Type-aware reconciliation adds private-type leaks after the syntactic
/// pass. A leak in a package without changes stays out of the report.
#[test]
fn type_aware_leaks_follow_the_package_scope() {
    if std::env::var_os("FALLOW_TYPE_AWARE_BIN").is_none() {
        rerun_with_type_aware_sidecar("scope_parity::type_aware_leaks_follow_the_package_scope");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"leak-root","private":true,"workspaces":["packages/*"]}"#,
    );
    write(
        root,
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","target":"es2022"},"include":["packages/*/src"]}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"publicPackages":["a"],"rules":{"private-type-leaks":"warn"},"workspaces":{"changedSince":{"packages/a":"HEAD"}}}"#,
    );
    write(
        root,
        "packages/a/package.json",
        r#"{"name":"a","main":"src/index.ts"}"#,
    );
    write(root, "packages/a/src/index.ts", "export * from './lib';\n");
    write(
        root,
        "packages/a/src/lib.ts",
        "type Internal = { id: string };\nconst make = (): Internal => ({ id: 'a' });\nexport const build = () => make();\n",
    );
    git(root, &["init", "-q"]);
    commit(root, "base");

    let options = DeadCodeOptions {
        analysis: AnalysisOptions {
            semantic_refinement: Some(fallow_api::refine_programmatic_dead_code),
            type_aware: fallow_engine::programmatic::TypeAwareOptions {
                enabled: Some(true),
                projects: Vec::new(),
                require: fallow_config::TypeAwareRequire::Complete,
            },
            ..analysis(root)
        },
        selection: Selection::Only(SelectorSet::empty().with(Selector::PrivateTypeLeaks)),
        ..DeadCodeOptions::default()
    };
    let report = run_dead_code(&options)
        .and_then(serialize_dead_code_programmatic_json)
        .map(crate::common::analysis)
        .expect("run the programmatic dead-code analysis");
    assert_eq!(
        report["package_baselines"],
        serde_json::json!([{"workspace_root":"packages/a","reference":"HEAD"}])
    );
    assert_eq!(
        report["private_type_leaks"],
        serde_json::json!([]),
        "a leak in an unchanged package must stay out of the report"
    );
}

/// The combined run shares one session between dead code and duplication.
/// Its clone groups follow the same change scope as a standalone run, for a
/// global ref and for the package map.
#[test]
fn shared_combined_duplication_follows_the_change_scope() {
    let dir = cross_workspace_clone_repository();
    let root = dir.path();
    write(root, "notes.ts", "export const note = 1;\n");
    let combined_groups = |analysis: AnalysisOptions| {
        let combined = serialize_combined_programmatic_json(
            run_combined(&CombinedOptions {
                analysis,
                health: false,
                ..CombinedOptions::default()
            })
            .expect("combined analysis"),
        )
        .map(crate::common::analysis)
        .expect("combined JSON");
        clone_group_files(&combined["dupes"])
    };

    let global = AnalysisOptions {
        changed_since: Some("HEAD".to_string()),
        ..analysis(root)
    };
    assert!(clone_group_files(&duplication(global.clone())).is_empty());
    assert!(
        combined_groups(global).is_empty(),
        "a global ref must narrow shared combined clone groups as it narrows a standalone run"
    );

    write(
        root,
        ".fallowrc.json",
        r#"{"workspaces":{"changedSince":{"packages/a":"HEAD","packages/b":"HEAD"}}}"#,
    );
    assert!(combined_groups(analysis(root)).is_empty());
}

/// A trace never applies the change scope, so it never reads the package map.
/// A map that would fail a scoped run leaves the trace unaffected.
#[test]
fn trace_does_not_read_the_package_map() {
    let dir = audit_package_map_repository();
    let root = dir.path();
    write(
        root,
        ".fallowrc.json",
        r#"{"workspaces":{"changedSince":{"packages/a":"-malformed"}}}"#,
    );
    fallow_engine::programmatic::run_trace_file(&fallow_engine::programmatic::TraceFileOptions {
        analysis: analysis(root),
        file: "packages/a/src/utils.ts".to_string(),
    })
    .expect("a trace ignores workspaces.changedSince");
    let err = run_dead_code(&DeadCodeOptions {
        analysis: analysis(root),
        ..DeadCodeOptions::default()
    })
    .expect_err("a scoped run rejects the malformed ref");
    assert_eq!(err.code.as_deref(), Some("FALLOW_PACKAGE_BASELINE_FAILED"));
}

/// The fixture declares its workspaces only through `workspaces.patterns`.
fn config_patterns_fixture() -> std::path::PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../../tests/fixtures/workspaces-config-patterns")
}

fn select_config_pattern_workspace() -> AnalysisOptions {
    AnalysisOptions {
        workspace: Some(vec!["@test/one".to_string()]),
        ..analysis(&config_patterns_fixture())
    }
}

#[test]
fn programmatic_health_selects_a_workspace_declared_by_config_patterns() {
    let output =
        fallow_engine::programmatic::run_health(&fallow_engine::programmatic::ComplexityOptions {
            analysis: select_config_pattern_workspace(),
            complexity: true,
            ..fallow_engine::programmatic::ComplexityOptions::default()
        })
        .and_then(fallow_engine::programmatic::serialize_health_programmatic_json)
        .map(crate::common::analysis)
        .expect("`workspace` finds the workspace that the config declares");
    assert_eq!(output["summary"]["files_analyzed"], 1);
}

#[test]
fn programmatic_project_info_accepts_a_workspace_declared_by_config_patterns() {
    fallow_engine::programmatic::run_project_info(
        &fallow_engine::programmatic::ProjectInfoOptions {
            analysis: select_config_pattern_workspace(),
            entry_points: false,
            files: true,
            plugins: false,
            boundaries: false,
        },
    )
    .expect("`workspace` finds the workspace that the config declares");
}

fn nested_diff_repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    write(
        dir.path(),
        "packages/web/package.json",
        r#"{"name":"web","main":"src/index.ts"}"#,
    );
    write(
        dir.path(),
        "packages/web/src/index.ts",
        "import './a';\nimport './b';\n",
    );
    write(
        dir.path(),
        "packages/web/src/a.ts",
        "export const deadA = 1;\n",
    );
    write(
        dir.path(),
        "packages/web/src/b.ts",
        "export const deadB = 2;\n",
    );
    git(dir.path(), &["init", "-q"]);
    dir
}

fn diff_exports(options: AnalysisOptions) -> Value {
    run_dead_code(&DeadCodeOptions {
        analysis: options,
        selection: Selection::Only(SelectorSet::empty().with(Selector::UnusedExports)),
        ..DeadCodeOptions::default()
    })
    .and_then(serialize_dead_code_programmatic_json)
    .map(crate::common::analysis)
    .expect("analyze explicit diff scope")
}

fn export_locations(report: &Value) -> Vec<(&str, &str)> {
    report["unused_exports"]
        .as_array()
        .expect("unused exports")
        .iter()
        .map(|item| {
            (
                item["path"].as_str().unwrap(),
                item["export_name"].as_str().unwrap(),
            )
        })
        .collect()
}

#[test]
fn explicit_diff_places_repository_relative_headers() {
    let dir = nested_diff_repository();
    let root = dir.path().join("packages/web");
    let full = diff_exports(analysis(&root));
    assert_eq!(
        export_locations(&full),
        [("src/a.ts", "deadA"), ("src/b.ts", "deadB")]
    );
    assert!(full["request_outcomes"].get("diff-filter").is_none());
    write(
        &root,
        "input.diff",
        &single_line_diff("packages/web/src/a.ts"),
    );
    for path in [
        std::path::PathBuf::from("input.diff"),
        root.join("input.diff"),
    ] {
        let report = diff_exports(AnalysisOptions {
            diff_file: Some(path.clone()),
            ..analysis(&root)
        });
        assert_eq!(export_locations(&report), [("src/a.ts", "deadA")]);
        let outcome = &report["request_outcomes"]["diff-filter"];
        assert_eq!(outcome["status"], "applied");
        assert_eq!(outcome["scope_size"], 1);
        assert_eq!(outcome["requested"], format!("diffFile {}", path.display()));
    }
}

fn single_line_diff(header: &str) -> String {
    format!(
        "diff --git a/{header} b/{header}\n--- a/{header}\n+++ b/{header}\n@@ -0,0 +1 @@\n+export const deadA = 1;\n"
    )
}

#[test]
fn explicit_diff_stands_down_without_ambient_fallback() {
    for (header, ambiguous, reason) in [
        ("foreign/src/a.ts", false, "foreign-namespace"),
        ("src/a.ts", true, "ambiguous-base"),
    ] {
        let dir = nested_diff_repository();
        let root = dir.path().join("packages/web");
        if ambiguous {
            write(dir.path(), "src/a.ts", "export const outside = 1;\n");
        }
        write(
            &root,
            "ambient.diff",
            &single_line_diff("packages/web/src/a.ts"),
        );
        let ambient = diff_exports(AnalysisOptions {
            ambient_diff_file: Some("ambient.diff".into()),
            ..analysis(&root)
        });
        assert_eq!(export_locations(&ambient), [("src/a.ts", "deadA")]);
        write(&root, "input.diff", &single_line_diff(header));
        let report = diff_exports(AnalysisOptions {
            diff_file: Some("input.diff".into()),
            ambient_diff_file: Some("ambient.diff".into()),
            ..analysis(&root)
        });
        assert_eq!(
            export_locations(&report),
            [("src/a.ts", "deadA"), ("src/b.ts", "deadB")]
        );
        let outcome = &report["request_outcomes"]["diff-filter"];
        assert_eq!(outcome["status"], "not-applied");
        assert_eq!(outcome["reason"], reason);
        assert_eq!(outcome["requested"], "diffFile input.diff");
        assert_eq!(outcome["affects"], "scope");
        assert!(outcome["message"].as_str().unwrap().contains("input.diff"));
        assert!(outcome.get("scope_size").is_none());
    }
}

#[test]
fn explicit_diff_keeps_root_relative_and_empty_scopes() {
    let dir = nested_diff_repository();
    let root = dir.path().join("packages/web");
    assert_eq!(
        export_locations(&diff_exports(analysis(&root))),
        [("src/a.ts", "deadA"), ("src/b.ts", "deadB")]
    );
    write(&root, "input.diff", &single_line_diff("src/a.ts"));
    let options = AnalysisOptions {
        diff_file: Some("input.diff".into()),
        ..analysis(&root)
    };
    let root_relative = diff_exports(options.clone());
    assert_eq!(export_locations(&root_relative), [("src/a.ts", "deadA")]);
    assert_eq!(
        root_relative["request_outcomes"]["diff-filter"]["status"],
        "applied"
    );
    for patch in [
        "",
        "diff --git a/packages/web/src/removed.ts b/packages/web/src/removed.ts\n--- a/packages/web/src/removed.ts\n+++ /dev/null\n@@ -1 +0,0 @@\n-export const removed = 1;\n",
    ] {
        write(&root, "input.diff", patch);
        let report = diff_exports(options.clone());
        assert!(export_locations(&report).is_empty());
        let outcome = &report["request_outcomes"]["diff-filter"];
        assert_eq!(outcome["status"], "applied");
        assert_eq!(outcome["scope_size"], 0);
        assert!(outcome.get("reason").is_none());
    }
}

#[test]
fn explicit_diff_read_errors_ignore_valid_ambient() {
    let dir = nested_diff_repository();
    let root = dir.path().join("packages/web");
    write(
        &root,
        "ambient.diff",
        &single_line_diff("packages/web/src/a.ts"),
    );
    let options = AnalysisOptions {
        ambient_diff_file: Some("ambient.diff".into()),
        ..analysis(&root)
    };
    assert_eq!(
        export_locations(&diff_exports(options.clone())),
        [("src/a.ts", "deadA")]
    );
    std::fs::create_dir(root.join("directory.diff")).unwrap();
    std::fs::write(root.join("non-utf8.diff"), [0xff]).unwrap();
    let oversized = std::fs::File::create(root.join("oversize.diff")).unwrap();
    oversized
        .set_len(fallow_output::MAX_DIFF_BYTES + 1)
        .unwrap();
    for path in [
        "missing.diff",
        "directory.diff",
        "non-utf8.diff",
        "oversize.diff",
        "-",
    ] {
        let error = run_dead_code(&DeadCodeOptions {
            analysis: AnalysisOptions {
                diff_file: Some(path.into()),
                ..options.clone()
            },
            ..DeadCodeOptions::default()
        })
        .expect_err("invalid explicit input must not fall back to the ambient patch");
        assert_eq!(error.code.as_deref(), Some("FALLOW_INVALID_DIFF_FILE"));
        assert_eq!(error.context.as_deref(), Some("analysis.diffFile"));
    }
}

#[test]
fn explicit_diff_places_the_combined_report_scope() {
    let dir = nested_diff_repository();
    let root = dir.path().join("packages/web");
    let options = CombinedOptions {
        analysis: analysis(&root),
        duplication: false,
        health: false,
        ..CombinedOptions::default()
    };
    let full = run_combined(&options)
        .and_then(serialize_combined_programmatic_json)
        .map(crate::common::analysis)
        .unwrap();
    assert_eq!(
        export_locations(&full["check"]),
        [("src/a.ts", "deadA"), ("src/b.ts", "deadB")]
    );
    write(
        &root,
        "input.diff",
        &single_line_diff("packages/web/src/a.ts"),
    );
    let report = run_combined(&CombinedOptions {
        analysis: AnalysisOptions {
            diff_file: Some("input.diff".into()),
            ..analysis(&root)
        },
        ..options
    })
    .and_then(serialize_combined_programmatic_json)
    .map(crate::common::analysis)
    .unwrap();
    assert_eq!(export_locations(&report["check"]), [("src/a.ts", "deadA")]);
    assert_eq!(
        report["request_outcomes"]["diff-filter"]["status"],
        "applied"
    );
    assert_eq!(report["request_outcomes"]["diff-filter"]["scope_size"], 1);
}
