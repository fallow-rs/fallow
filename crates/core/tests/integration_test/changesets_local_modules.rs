//! End-to-end tests for Changesets local `changelog` and `commit` modules
//! configured in `.changeset/config.json` (issue #6632).

use std::fs;

use super::common::create_config;

fn unused_file_paths(
    results: &fallow_core::results::AnalysisResults,
    root: &std::path::Path,
) -> Vec<String> {
    let mut paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    paths.sort();
    paths
}

fn unused_dev_dep_names(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    let mut names: Vec<String> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.clone())
        .collect();
    names.sort();
    names
}

fn write_stub_pkg(root: &std::path::Path, pkg: &str) {
    let pkg_dir = root.join("node_modules").join(pkg);
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::write(
        pkg_dir.join("package.json"),
        format!(r#"{{"name":"{pkg}","version":"1.0.0","main":"index.js"}}"#),
    )
    .unwrap();
    fs::write(pkg_dir.join("index.js"), "module.exports = {};\n").unwrap();
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn local_changelog_string_path_and_transitive_helper_are_used() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join(".changeset")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    write_stub_pkg(root, "@changesets/cli");

    fs::write(
        root.join("package.json"),
        r#"{
  "name": "repro",
  "version": "1.0.0",
  "private": true,
  "main": "src/index.js",
  "devDependencies": {
    "@changesets/cli": "^2.29.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join(".changeset/config.json"),
        r#"{
  "changelog": "../scripts/changeset-changelog.cjs",
  "commit": false,
  "access": "public",
  "baseBranch": "main"
}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.js"), "export const ok = true;\n").unwrap();
    fs::write(
        root.join("scripts/changelog-helper.cjs"),
        "module.exports = { formatLine: (s) => s };\n",
    )
    .unwrap();
    fs::write(
        root.join("scripts/changeset-changelog.cjs"),
        r#"const { formatLine } = require("./changelog-helper.cjs");
module.exports = {
  getReleaseLine: async (cs) => formatLine(cs.summary),
  getDependencyReleaseLine: async () => "",
};
"#,
    )
    .unwrap();
    fs::write(
        root.join("scripts/unused-control.cjs"),
        "module.exports = { unused: true };\n",
    )
    .unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_file_paths(&results, root),
        vec!["scripts/unused-control.cjs"],
        "only the unrelated script should be reported as unused"
    );
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn local_changelog_tuple_and_extensionless_commit_module_are_used() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join(".changeset")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    write_stub_pkg(root, "@changesets/cli");

    fs::write(
        root.join("package.json"),
        r#"{
  "name": "repro-tuple",
  "version": "1.0.0",
  "private": true,
  "main": "src/index.js",
  "devDependencies": {
    "@changesets/cli": "^2.29.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join(".changeset/config.json"),
        r#"{
  "changelog": ["./changelog.mjs", { "repo": "org/repo" }],
  "commit": ["../scripts/changeset-commit", { "skipCI": "version" }],
  "access": "public",
  "baseBranch": "main"
}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.js"), "export const ok = true;\n").unwrap();
    fs::write(
        root.join(".changeset/changelog.mjs"),
        r#"export default {
  getReleaseLine: async () => "",
  getDependencyReleaseLine: async () => "",
};
"#,
    )
    .unwrap();
    fs::write(
        root.join("scripts/changeset-commit.cjs"),
        r#"module.exports = {
  getAddMessage: async () => "add",
  getVersionMessage: async () => "version",
};
"#,
    )
    .unwrap();
    fs::write(
        root.join("scripts/unrelated.mjs"),
        "export const dead = 1;\n",
    )
    .unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_file_paths(&results, root),
        vec!["scripts/unrelated.mjs"],
        "tuple changelog and extensionless commit modules should be used"
    );
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn package_specifier_credits_dependency_and_disabled_changelog_flags_local_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join(".changeset")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    write_stub_pkg(root, "@changesets/cli");
    write_stub_pkg(root, "custom-changelog-pkg");
    write_stub_pkg(root, "unused-dev-pkg");

    fs::write(
        root.join("package.json"),
        r#"{
  "name": "repro-pkg",
  "version": "1.0.0",
  "private": true,
  "main": "src/index.js",
  "devDependencies": {
    "@changesets/cli": "^2.29.0",
    "custom-changelog-pkg": "^1.0.0",
    "unused-dev-pkg": "^1.0.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join(".changeset/config.json"),
        r#"{
  "changelog": ["custom-changelog-pkg", { "repo": "org/repo" }],
  "commit": false
}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.js"), "export const ok = true;\n").unwrap();
    fs::write(
        root.join("scripts/changeset-changelog.cjs"),
        "module.exports = {};\n",
    )
    .unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_dev_dep_names(&results),
        vec!["unused-dev-pkg"],
        "custom changelog package should be credited as a dependency"
    );
    assert_eq!(
        unused_file_paths(&results, root),
        vec!["scripts/changeset-changelog.cjs"],
        "package specifier must not credit local files"
    );

    // Control: setting changelog to false keeps local file unused and uncredits package.
    fs::write(
        root.join(".changeset/config.json"),
        r#"{ "changelog": false, "commit": false }"#,
    )
    .unwrap();
    let disabled_results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        unused_file_paths(&disabled_results, root),
        vec!["scripts/changeset-changelog.cjs"]
    );
    assert_eq!(
        unused_dev_dep_names(&disabled_results),
        vec!["custom-changelog-pkg", "unused-dev-pkg"]
    );
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn include_entry_exports_credits_changelog_hooks_but_flags_extra_exports() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join(".changeset")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    write_stub_pkg(root, "@changesets/cli");

    fs::write(
        root.join("package.json"),
        r#"{
  "name": "repro-entry-exports",
  "version": "1.0.0",
  "private": true,
  "main": "src/index.js",
  "devDependencies": {
    "@changesets/cli": "^2.29.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join(".changeset/config.json"),
        r#"{ "changelog": "./changelog.mjs", "commit": false }"#,
    )
    .unwrap();
    fs::write(root.join("src/index.js"), "export const ok = true;\n").unwrap();
    fs::write(
        root.join(".changeset/changelog.mjs"),
        r#"export async function getReleaseLine() { return ""; }
export async function getDependencyReleaseLine() { return ""; }
export const unusedExtra = 42;
export default { getReleaseLine, getDependencyReleaseLine };
"#,
    )
    .unwrap();

    let mut config = create_config(root.to_path_buf());
    config.force_include_entry_exports();
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .filter(|e| e.export.path.ends_with(".changeset/changelog.mjs"))
        .map(|e| e.export.export_name.clone())
        .collect();
    assert_eq!(
        unused_exports,
        vec!["unusedExtra"],
        "Changesets hook exports should be credited under includeEntryExports while extra exports remain flagged"
    );
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn workspace_changeset_config_scopes_entries_and_dependencies_to_its_package() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join("tools/.changeset")).unwrap();
    fs::create_dir_all(root.join("tools/src")).unwrap();
    fs::create_dir_all(root.join("other/src")).unwrap();
    write_stub_pkg(root, "@changesets/cli");
    write_stub_pkg(root, "custom-changelog-pkg");

    fs::write(
        root.join("package.json"),
        r#"{
  "name": "mono",
  "private": true,
  "workspaces": ["tools", "other"]
}"#,
    )
    .unwrap();
    fs::write(
        root.join("tools/package.json"),
        r#"{
  "name": "tools",
  "version": "1.0.0",
  "main": "src/index.js",
  "devDependencies": {
    "@changesets/cli": "^2.29.0",
    "custom-changelog-pkg": "^1.0.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join("other/package.json"),
        r#"{
  "name": "other",
  "version": "1.0.0",
  "main": "src/index.js",
  "devDependencies": {
    "custom-changelog-pkg": "^1.0.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join("tools/.changeset/config.json"),
        r#"{
  "changelog": ["custom-changelog-pkg", {}],
  "commit": "../tools.cjs"
}"#,
    )
    .unwrap();
    fs::write(root.join("tools/src/index.js"), "export const a = 1;\n").unwrap();
    fs::write(root.join("other/src/index.js"), "export const b = 2;\n").unwrap();
    fs::write(root.join("tools/tools.cjs"), "module.exports = {};\n").unwrap();
    fs::write(root.join("tools.cjs"), "module.exports = {};\n").unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_file_paths(&results, root),
        vec!["tools.cjs"],
        "workspace entry tools/tools.cjs must be prefixed and must not credit root tools.cjs"
    );

    let unused_dev: Vec<(String, String)> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| {
            let rel = dep
                .dep
                .path
                .strip_prefix(root)
                .unwrap_or(&dep.dep.path)
                .to_string_lossy()
                .replace('\\', "/");
            (rel, dep.dep.package_name.clone())
        })
        .collect();
    assert_eq!(
        unused_dev,
        vec![(
            "other/package.json".to_string(),
            "custom-changelog-pkg".to_string()
        )],
        "workspace changeset config must not credit dependencies in a sibling workspace"
    );
}
