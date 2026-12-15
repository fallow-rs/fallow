#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use fallow_engine::programmatic::{
    AnalysisOptions, DeadCodeOptions, run_dead_code, serialize_dead_code_programmatic_json,
};
use fallow_types::issue_filter_set::Selection;
use fallow_types::rules::{Selector, SelectorSet};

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
