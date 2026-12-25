//! Issue #7363: the declaration files of a pnpm global virtual store decide
//! results only when the project links to that store.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;

use fallow_engine::programmatic::{
    AnalysisOptions, DeadCodeOptions, run_dead_code, serialize_dead_code_programmatic_json,
};
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::Selector;

use crate::common::{rerun_with_type_aware_sidecar, write};

const PACKAGE: &str =
    "links/@/lit/1.0.0/0123456789abcdef0123456789abcdef/node_modules/lit/index.d.ts";

/// The decision for `render` of a class that extends `LitElement`, and the
/// path of the contract that decides it. The `lit` package is in a directory outside the project, and `node_modules/lit`
/// links to it.
fn render_decision(store_index: Option<&str>) -> (String, Option<String>) {
    let dir = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(dir.path()).unwrap();
    let (root, store) = (base.join("project"), base.join("store/v11"));
    std::fs::create_dir_all(store.join("files")).unwrap();
    if let Some(index) = store_index {
        write(&store, index, "");
    }
    write(&store, PACKAGE, "export declare class LitElement {}\n");
    let package = store.join(Path::new(PACKAGE).parent().unwrap());
    write(
        &package,
        "package.json",
        r#"{"name":"lit","version":"1.0.0","types":"index.d.ts"}"#,
    );
    std::fs::create_dir_all(root.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(&package, root.join("node_modules/lit")).unwrap();
    write(
        &root,
        "package.json",
        r#"{"name":"app","private":true,"main":"src/index.ts","dependencies":{"lit":"1.0.0"}}"#,
    );
    write(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","target":"es2022","types":[]},"include":["src"]}"#,
    );
    write(
        &root,
        "src/element.ts",
        "import { LitElement } from 'lit';\nexport class Element extends LitElement {\n  render(): unknown { return null; }\n}\n",
    );
    write(
        &root,
        "src/index.ts",
        "import { Element } from './element';\nnew Element();\n",
    );
    let options = DeadCodeOptions {
        analysis: AnalysisOptions {
            semantic_refinement: Some(fallow_type_aware::refine_programmatic_dead_code),
            type_aware: fallow_engine::programmatic::TypeAwareOptions {
                enabled: Some(true),
                projects: Vec::new(),
                require: fallow_config::TypeAwareRequire::BestEffort,
            },
            root: Some(root),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        selection: Selection::Only(Selector::UnusedClassMembers.rules()),
        ..DeadCodeOptions::default()
    };
    let report = run_dead_code(&options)
        .and_then(serialize_dead_code_programmatic_json)
        .expect("run the programmatic dead-code analysis");
    let decision = report["_meta"]["type_aware"]["candidate_decisions"]
        .as_array()
        .expect("candidate decisions")
        .iter()
        .find(|decision| decision["subject"]["owner"] == "Element")
        .unwrap_or_else(|| panic!("no decision for the class: {report}"));
    let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
    (
        text(&decision["decision"]).expect("decision"),
        text(&decision["framework_contract"]["declaration"]["path"]),
    )
}

#[test]
fn a_contract_in_a_linked_pnpm_store_decides_a_class_member() {
    if std::env::var_os("FALLOW_TYPE_AWARE_BIN").is_none() {
        rerun_with_type_aware_sidecar(
            "pnpm_store::a_contract_in_a_linked_pnpm_store_decides_a_class_member",
        );
        return;
    }
    assert_eq!(
        render_decision(Some("index.db")),
        (
            "contract-preserved".to_owned(),
            Some(format!("../store/v11/{PACKAGE}"))
        )
    );
    let (decision, contract) = render_decision(None);
    assert_ne!(decision, "contract-preserved", "not a pnpm store layout");
    assert_eq!(contract, None);
}
