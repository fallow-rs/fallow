//! Workspace packages whose `name` matches an external npm registry package.
//!
//! A monorepo workspace such as `apps/storybook` can have `"name": "storybook"`
//! while sibling packages or the root manifest declare `"storybook"` from the
//! registry. Imports of that registry dependency must resolve as an npm package
//! rather than as an unresolved subpath of the local workspace.

use std::path::Path;

use super::common::create_config;

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (relative, content) in files {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("file has parent directory"))
            .expect("create directory");
        std::fs::write(path, content).expect("write file");
    }
}

fn unresolved_specifiers(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    results
        .unresolved_imports
        .iter()
        .map(|finding| finding.import.specifier.clone())
        .collect()
}

fn unused_file_paths(root: &Path, results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    results
        .unused_files
        .iter()
        .map(|finding| {
            finding
                .file
                .path
                .strip_prefix(root)
                .unwrap_or(&finding.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

fn unused_dev_dependency_names(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone())
        .collect()
}

/// Case A1: A sibling workspace declares `"storybook": "catalog:"` while another
/// workspace has `"name": "storybook"`. Neither `storybook/test` nor `storybook`
/// resolves to files inside the sibling app workspace.
#[test]
fn catalog_dependency_is_not_shadowed_by_sibling_workspace_name() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", r#"{"name":"root","private":true}"#),
            (
                "pnpm-workspace.yaml",
                "packages:\n  - 'apps/*'\ncatalog:\n  storybook: ^9.0.0\n",
            ),
            (
                "apps/storybook/package.json",
                r#"{"name":"storybook","private":true}"#,
            ),
            ("apps/storybook/index.ts", "export const localRoot = 1;\n"),
            ("apps/storybook/test.ts", "export const localTest = 1;\n"),
            (
                "apps/web/package.json",
                r#"{"name":"web","private":true,"main":"src/test-helper.ts","devDependencies":{"storybook":"catalog:"}}"#,
            ),
            (
                "apps/web/src/test-helper.ts",
                "import { fn } from 'storybook/test';\nimport * as sb from 'storybook';\nexport const run = [fn, sb];\n",
            ),
        ],
    );

    let results = fallow_core::analyze(&create_config(root.to_path_buf())).expect("analysis");

    assert!(
        unresolved_specifiers(&results).is_empty(),
        "catalog dependency must resolve as npm package: {:?}",
        unresolved_specifiers(&results)
    );
    assert!(
        !unused_dev_dependency_names(&results).contains(&"storybook".to_string()),
        "storybook devDependency must receive usage credit: {:?}",
        unused_dev_dependency_names(&results)
    );
    let unused_files = unused_file_paths(root, &results);
    assert!(
        unused_files.contains(&"apps/storybook/test.ts".to_string()),
        "registry import must not link to files inside apps/storybook: {unused_files:?}"
    );
}

/// Case A2: A sibling workspace declares a semver range (`^9.0.0`) that does
/// not satisfy the local workspace version (`0.1.0`).
#[test]
fn mismatched_semver_dependency_is_not_shadowed_by_sibling_workspace() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"workspaces":["apps/*"]}"#,
            ),
            (
                "apps/storybook/package.json",
                r#"{"name":"storybook","private":true,"version":"0.1.0"}"#,
            ),
            ("apps/storybook/src/index.ts", "export const app = 1;\n"),
            (
                "apps/web/package.json",
                r#"{"name":"web","private":true,"main":"src/test-helper.ts","devDependencies":{"storybook":"^9.0.0"}}"#,
            ),
            (
                "apps/web/src/test-helper.ts",
                "import { fn } from 'storybook/test';\nexport const run = fn;\n",
            ),
        ],
    );

    let results = fallow_core::analyze(&create_config(root.to_path_buf())).expect("analysis");

    assert!(
        unresolved_specifiers(&results).is_empty(),
        "mismatched semver dependency must resolve as npm package: {:?}",
        unresolved_specifiers(&results)
    );
    assert!(
        !unused_dev_dependency_names(&results).contains(&"storybook".to_string()),
        "storybook devDependency must receive usage credit: {:?}",
        unused_dev_dependency_names(&results)
    );
}

/// Case B1: A workspace named `"storybook"` declares `"storybook": "^9.0.0"` in
/// its own `devDependencies`. Imports of `storybook/manager-api` resolve as the
/// external npm package.
#[test]
fn self_shadowed_package_resolves_external_subpath_as_npm_package() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"workspaces":["apps/*"]}"#,
            ),
            (
                "apps/storybook/package.json",
                r#"{"name":"storybook","private":true,"main":"src/manager.ts","devDependencies":{"storybook":"^9.0.0"}}"#,
            ),
            (
                "apps/storybook/src/manager.ts",
                "import { addons } from 'storybook/manager-api';\nexport const setup = addons;\n",
            ),
        ],
    );

    let results = fallow_core::analyze(&create_config(root.to_path_buf())).expect("analysis");

    assert!(
        unresolved_specifiers(&results).is_empty(),
        "self-shadowed dependency must resolve as npm package: {:?}",
        unresolved_specifiers(&results)
    );
    assert!(
        !unused_dev_dependency_names(&results).contains(&"storybook".to_string()),
        "self-shadowed devDependency must receive usage credit: {:?}",
        unused_dev_dependency_names(&results)
    );
}

/// Case B2: A self-shadowed workspace with an explicit `exports` entry still
/// resolves that self-reference internally while external subpaths resolve as
/// the npm package.
#[test]
fn self_shadowed_package_keeps_matching_exports_and_resolves_other_subpaths_as_npm() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"workspaces":["apps/*"]}"#,
            ),
            (
                "apps/storybook/package.json",
                r#"{"name":"storybook","private":true,"main":"src/manager.ts","exports":{"./local":"./src/local.ts"},"devDependencies":{"storybook":"^9.0.0"}}"#,
            ),
            (
                "apps/storybook/src/local.ts",
                "export const localHelper = 1;\n",
            ),
            (
                "apps/storybook/src/manager.ts",
                "import { localHelper } from 'storybook/local';\nimport { addons } from 'storybook/manager-api';\nexport const setup = [localHelper, addons];\n",
            ),
        ],
    );

    let results = fallow_core::analyze(&create_config(root.to_path_buf())).expect("analysis");

    assert!(
        unresolved_specifiers(&results).is_empty(),
        "local export and external subpath must both resolve: {:?}",
        unresolved_specifiers(&results)
    );
    let unused_files = unused_file_paths(root, &results);
    assert!(
        !unused_files.contains(&"apps/storybook/src/local.ts".to_string()),
        "matching exports self-reference must reach apps/storybook/src/local.ts: {unused_files:?}"
    );
}

/// Case C: An npm or yarn workspace declares a sibling package with `*` or a
/// matching version (`1.0.0`). Missing subpaths remain unresolved.
#[test]
fn matching_npm_or_yarn_workspace_dependency_keeps_missing_subpath_unresolved() {
    for dep_spec in ["*", "1.0.0", "^1.0.0"] {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        write_files(
            root,
            &[
                (
                    "package.json",
                    r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
                ),
                (
                    "packages/ui/package.json",
                    r#"{"name":"@acme/ui","version":"1.0.0","exports":{".":"./src/index.ts"}}"#,
                ),
                ("packages/ui/src/index.ts", "export const ui = 1;\n"),
                (
                    "packages/app/package.json",
                    &format!(
                        r#"{{"name":"@acme/app","private":true,"main":"src/index.ts","dependencies":{{"@acme/ui":"{dep_spec}"}}}}"#
                    ),
                ),
                (
                    "packages/app/src/index.ts",
                    "import { missing } from '@acme/ui/missing-subpath';\nexport const run = missing;\n",
                ),
            ],
        );

        let results = fallow_core::analyze(&create_config(root.to_path_buf())).expect("analysis");

        assert_eq!(
            unresolved_specifiers(&results),
            vec!["@acme/ui/missing-subpath".to_string()],
            "spec `{dep_spec}` links to workspace @acme/ui, so missing subpath must stay unresolved"
        );
    }
}

/// Case D: A pnpm workspace declares a sibling package with `workspace:*`.
/// Missing subpaths remain unresolved.
#[test]
fn pnpm_workspace_protocol_keeps_missing_subpath_unresolved() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", r#"{"name":"root","private":true}"#),
            ("pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n"),
            (
                "packages/ui/package.json",
                r#"{"name":"@acme/ui","version":"0.0.0","exports":{".":"./src/index.ts"}}"#,
            ),
            ("packages/ui/src/index.ts", "export const ui = 1;\n"),
            (
                "packages/app/package.json",
                r#"{"name":"@acme/app","private":true,"main":"src/index.ts","dependencies":{"@acme/ui":"workspace:*"}}"#,
            ),
            (
                "packages/app/src/index.ts",
                "import { missing } from '@acme/ui/missing-subpath';\nexport const run = missing;\n",
            ),
        ],
    );

    let results = fallow_core::analyze(&create_config(root.to_path_buf())).expect("analysis");

    assert_eq!(
        unresolved_specifiers(&results),
        vec!["@acme/ui/missing-subpath".to_string()],
        "workspace:* dependency must keep missing workspace subpath unresolved"
    );
}

/// Case E: A workspace imports a broken subpath of a sibling workspace package
/// without declaring it anywhere. The import remains unresolved.
#[test]
fn undeclared_workspace_package_import_keeps_missing_subpath_unresolved() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
            ),
            (
                "packages/ui/package.json",
                r#"{"name":"@acme/ui","version":"1.0.0","exports":{".":"./src/index.ts"}}"#,
            ),
            ("packages/ui/src/index.ts", "export const ui = 1;\n"),
            (
                "packages/app/package.json",
                r#"{"name":"@acme/app","private":true,"main":"src/index.ts","dependencies":{}}"#,
            ),
            (
                "packages/app/src/index.ts",
                "import { missing } from '@acme/ui/missing-subpath';\nexport const run = missing;\n",
            ),
        ],
    );

    let results = fallow_core::analyze(&create_config(root.to_path_buf())).expect("analysis");

    assert_eq!(
        unresolved_specifiers(&results),
        vec!["@acme/ui/missing-subpath".to_string()],
        "undeclared import of workspace package must stay unresolved"
    );
}

/// Case F: A private workspace does not declare `"storybook"`, while the root
/// `package.json` declares `"storybook": "^9.0.0"` or `"catalog:"`. The import
/// resolves as the npm package and credits the root dependency.
#[test]
fn root_registry_dependency_is_not_shadowed_by_sibling_workspace() {
    for (root_spec, extra_workspace_file) in [
        ("^9.0.0", None),
        (
            "catalog:",
            Some((
                "pnpm-workspace.yaml",
                "packages:\n  - 'apps/*'\ncatalog:\n  storybook: ^9.0.0\n",
            )),
        ),
    ] {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let mut files = vec![
            (
                "package.json",
                format!(
                    r#"{{"name":"root","private":true,"workspaces":["apps/*"],"devDependencies":{{"storybook":"{root_spec}"}}}}"#
                ),
            ),
            (
                "apps/storybook/package.json",
                r#"{"name":"storybook","private":true,"version":"0.0.0"}"#.to_string(),
            ),
            (
                "apps/storybook/src/index.ts",
                "export const app = 1;\n".to_string(),
            ),
            (
                "apps/web/package.json",
                r#"{"name":"web","private":true,"main":"src/story.ts"}"#.to_string(),
            ),
            (
                "apps/web/src/story.ts",
                "import { fn } from 'storybook/test';\nexport const run = fn;\n".to_string(),
            ),
        ];
        if let Some((path, content)) = extra_workspace_file {
            files.push((path, content.to_string()));
        }
        let refs: Vec<(&str, &str)> = files.iter().map(|(p, c)| (*p, c.as_str())).collect();
        write_files(root, &refs);

        let results = fallow_core::analyze(&create_config(root.to_path_buf())).expect("analysis");

        assert!(
            unresolved_specifiers(&results).is_empty(),
            "root dependency `{root_spec}` must resolve as npm package: {:?}",
            unresolved_specifiers(&results)
        );
        assert!(
            !unused_dev_dependency_names(&results).contains(&"storybook".to_string()),
            "root storybook devDependency `{root_spec}` must receive usage credit: {:?}",
            unused_dev_dependency_names(&results)
        );
    }
}

/// Installed `node_modules` path: when `storybook` is installed in `node_modules`
/// and `apps/storybook` also contains `test.ts`, a registry dependency in
/// `apps/web` resolves to the installed npm package rather than the sibling
/// workspace file, leaving `apps/storybook/test.ts` unused.
#[test]
fn installed_node_modules_registry_package_is_not_shadowed_by_workspace() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"workspaces":["apps/*"]}"#,
            ),
            (
                "apps/storybook/package.json",
                r#"{"name":"storybook","private":true,"version":"0.0.0"}"#,
            ),
            ("apps/storybook/test.ts", "export const wrong = 1;\n"),
            (
                "apps/web/package.json",
                r#"{"name":"web","private":true,"main":"src/helper.ts","devDependencies":{"storybook":"^9.0.0"}}"#,
            ),
            (
                "apps/web/src/helper.ts",
                "import { fn } from 'storybook/test';\nexport const run = fn;\n",
            ),
            (
                "node_modules/storybook/package.json",
                r#"{"name":"storybook","version":"9.0.0","exports":{"./test":"./dist/test.js"}}"#,
            ),
            (
                "node_modules/storybook/dist/test.js",
                "export const fn = () => 1;\n",
            ),
        ],
    );

    let results = fallow_core::analyze(&create_config(root.to_path_buf())).expect("analysis");

    assert!(
        unresolved_specifiers(&results).is_empty(),
        "installed registry package must resolve cleanly: {:?}",
        unresolved_specifiers(&results)
    );
    assert!(
        !unused_dev_dependency_names(&results).contains(&"storybook".to_string()),
        "storybook devDependency must receive npm package credit: {:?}",
        unused_dev_dependency_names(&results)
    );
    assert!(
        results
            .unused_files
            .iter()
            .any(|file| file.file.path.ends_with("apps/storybook/test.ts")),
        "sibling workspace file apps/storybook/test.ts must stay unused: {:?}",
        results.unused_files
    );
}
