#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use fallow_engine::programmatic::{
    AnalysisOptions, DeadCodeOptions, run_dead_code, serialize_dead_code_programmatic_json,
};
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::Selector;

use crate::common::{commit, git, rerun_with_type_aware_sidecar, write};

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
        r#"{"publicPackages":["a"],"rules":{"private-type-leak":"warn"},"workspaces":{"changedSince":{"packages/a":"HEAD"}}}"#,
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
            semantic_refinement: Some(fallow_type_aware::refine_programmatic_dead_code),
            type_aware: fallow_engine::programmatic::TypeAwareOptions {
                enabled: Some(true),
                projects: Vec::new(),
                require: fallow_config::TypeAwareRequire::Complete,
            },
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        selection: Selection::Only(Selector::PrivateTypeLeaks.rules()),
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

/// The base of an audit can lack projects added by the change. Keeping
/// those names in the request must never select an unrelated tsconfig.
#[test]
fn symbol_inspection_uses_only_existing_named_projects() {
    use fallow_types::semantic::{SemanticNamespace, SemanticSymbol};
    if std::env::var_os("FALLOW_TYPE_AWARE_BIN").is_none() {
        rerun_with_type_aware_sidecar(
            "scope_parity::symbol_inspection_uses_only_existing_named_projects",
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "tsconfig.json", "{}");
    write(root, "existing.json", r#"{"files":["index.ts"]}"#);
    write(
        root,
        "index.ts",
        "export function compute() { return 1; }\n",
    );
    let symbol = SemanticSymbol {
        path: "index.ts".into(),
        namespace: SemanticNamespace::Value,
        declaration_kind: "export".into(),
        exported_name: "compute".into(),
        local_name: "compute".into(),
        owner: None,
        line: 1,
        col: 16,
    };
    for (projects, expected) in [
        (vec!["new.json".into()], vec![]),
        (
            vec!["existing.json".into(), "new.json".into()],
            vec!["existing.json"],
        ),
    ] {
        let report = fallow_type_aware::inspect_type_aware_symbol(
            root,
            &projects,
            symbol.clone(),
            &[root.join("index.ts")],
            fallow_config::TypeAwareUnresolvedTypes::Warn,
        )
        .unwrap();
        assert_eq!(report.type_aware.meta.selected_tsconfigs, expected);
    }
}
