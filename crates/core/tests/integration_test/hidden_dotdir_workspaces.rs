use std::fs;
use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat, WorkspaceDiagnosticKind};

use super::common::{analyze_with_diagnostics, create_config};

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (relative, content) in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent directory")).expect("create parent");
        fs::write(path, content).expect("write fixture file");
    }
}

fn config_with_ignore_patterns(
    root: &Path,
    ignore_patterns: Vec<String>,
) -> fallow_config::ResolvedConfig {
    let config = FallowConfig {
        ignore_patterns,
        ..Default::default()
    };
    config.resolve(root.to_path_buf(), OutputFormat::Human, 1, true, true, None)
}

#[test]
fn hidden_dotdir_workspace_skips_unused_deps_and_keeps_coverage_diagnostic() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"workspaces":["packages/*","examples/.test/*"]}"#,
            ),
            (
                "packages/app/package.json",
                r#"{"name":"@repo/app","dependencies":{"used-normal":"^1.0.0"}}"#,
            ),
            ("packages/app/src/index.ts", "import 'used-normal';\n"),
            (
                "examples/.test/app/package.json",
                r#"{"name":"@repo/hidden-app","dependencies":{"@hookform/resolvers":"^3.0.0"}}"#,
            ),
            (
                "examples/.test/app/src/Form.tsx",
                "import { zodResolver } from '@hookform/resolvers/zod';\nexport const r = zodResolver;\n",
            ),
        ],
    );

    let (results, diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));

    let hidden_unused: Vec<&str> = results
        .unused_dependencies
        .iter()
        .filter(|finding| finding.dep.path.to_string_lossy().contains(".test"))
        .map(|finding| finding.dep.package_name.as_str())
        .collect();
    assert!(
        hidden_unused.is_empty(),
        "hidden dotdir workspace must not report false-positive unused deps: {hidden_unused:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            WorkspaceDiagnosticKind::SkippedSourceDotdir
        )),
        "skipped hidden dotdir coverage diagnostic must be preserved: {diagnostics:?}"
    );
}

#[test]
fn hidden_dotdir_workspace_explicit_negation_analyzes_dependencies() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"workspaces":["examples/.experimental/*"]}"#,
            ),
            (
                "examples/.experimental/next-app-dir/package.json",
                r#"{"name":"@repo/next-app-dir","dependencies":{"@hookform/resolvers":"^3.0.0","actually-unused":"^1.0.0"}}"#,
            ),
            (
                "examples/.experimental/next-app-dir/src/Form.tsx",
                "import { zodResolver } from '@hookform/resolvers/zod';\nexport const r = zodResolver;\n",
            ),
            (
                "examples/.experimental/other-hidden/package.json",
                r#"{"name":"@repo/other-hidden","dependencies":{"used-in-other":"^1.0.0"}}"#,
            ),
            (
                "examples/.experimental/other-hidden/src/index.ts",
                "import 'used-in-other';\n",
            ),
        ],
    );

    let config = config_with_ignore_patterns(
        root,
        vec!["!examples/.experimental/next-app-dir/**".to_owned()],
    );
    let (results, _diagnostics) = analyze_with_diagnostics(config);

    let unused_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.as_str())
        .collect();
    assert_eq!(
        unused_names,
        vec!["actually-unused"],
        "opted-in hidden workspace must be analyzed while non-opted sibling stays skipped"
    );
}

#[test]
fn hidden_parent_workspace_stays_skipped_when_only_nested_child_is_opted_in() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"workspaces":["examples/.experimental","examples/.experimental/child"]}"#,
            ),
            (
                "examples/.experimental/package.json",
                r#"{"name":"@repo/hidden-parent","dependencies":{"parent-used":"^1.0.0"}}"#,
            ),
            (
                "examples/.experimental/src/index.ts",
                "import 'parent-used';\n",
            ),
            (
                "examples/.experimental/child/package.json",
                r#"{"name":"@repo/hidden-child","dependencies":{"child-used":"^1.0.0","child-unused":"^1.0.0"}}"#,
            ),
            (
                "examples/.experimental/child/src/index.ts",
                "import 'child-used';\n",
            ),
        ],
    );

    let config =
        config_with_ignore_patterns(root, vec!["!examples/.experimental/child/**".to_owned()]);
    let (results, _diagnostics) = analyze_with_diagnostics(config);

    let unused_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.as_str())
        .collect();
    assert_eq!(
        unused_names,
        vec!["child-unused"],
        "opting in only the nested child must not credit the unwalked hidden parent workspace"
    );
}
