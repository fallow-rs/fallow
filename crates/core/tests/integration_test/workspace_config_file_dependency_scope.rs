//! A config file in a workspace, such as `.prettierrc.json` or
//! `.browserslistrc`, names packages that the tool resolves from the directory
//! of the config upward. These packages count as used by that workspace and by
//! the root manifest, not by a sibling workspace that declares them too.

use super::common::{create_config, fixture_path};

fn unused_dev_dependencies() -> Vec<(String, String)> {
    unused_dev_dependencies_of("workspace-config-file-dependency-scope")
}

fn unused_dev_dependencies_of(fixture: &str) -> Vec<(String, String)> {
    let root = fixture_path(fixture);
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    results
        .unused_dev_dependencies
        .iter()
        .map(|dep| {
            let manifest = dep
                .dep
                .path
                .strip_prefix(&root)
                .unwrap_or(&dep.dep.path)
                .to_string_lossy()
                .replace('\\', "/");
            (dep.dep.package_name.clone(), manifest)
        })
        .collect()
}

fn pair(name: &str, manifest: &str) -> (String, String) {
    (name.to_string(), manifest.to_string())
}

#[test]
fn workspace_config_file_credits_only_its_own_manifest() {
    let unused = unused_dev_dependencies();

    for name in [
        "prettier-plugin-example",
        "browserslist-config-example",
        "eslint-plugin-example",
        "typescript-plugin-example",
    ] {
        assert!(
            !unused.contains(&pair(name, "packages/a/package.json")),
            "a config file of packages/a names {name}, got {unused:?}"
        );
        assert!(
            unused.contains(&pair(name, "packages/b/package.json")),
            "packages/b declares {name} without a config that names it, got {unused:?}"
        );
    }
}

#[test]
fn script_config_of_sibling_workspace_credits_the_workspace_that_runs_it() {
    let unused = unused_dev_dependencies();

    assert!(
        !unused.contains(&pair("prettier-plugin-example", "packages/d/package.json")),
        "a script of packages/d runs prettier with the config of packages/a, got {unused:?}"
    );
}

#[test]
fn config_file_of_workspace_without_source_files_credits_its_manifest() {
    let unused = unused_dev_dependencies();

    for name in ["prettier-plugin-example", "browserslist-config-example"] {
        assert!(
            !unused.contains(&pair(name, "packages/c/package.json")),
            "a config file of packages/c names {name}, got {unused:?}"
        );
    }
}

#[test]
fn root_config_credits_only_workspaces_without_their_own_config() {
    let unused = unused_dev_dependencies_of("root-config-nearest-dependency-scope");

    for name in ["prettier-plugin-root", "browserslist-config-root"] {
        assert!(
            !unused.contains(&pair(name, "package.json")),
            "the root config names {name}, got {unused:?}"
        );
        assert!(
            !unused.contains(&pair(name, "packages/b/package.json")),
            "packages/b has no config, so the root config applies, got {unused:?}"
        );
        for manifest in ["packages/a/package.json", "packages/c/package.json"] {
            assert!(
                unused.contains(&pair(name, manifest)),
                "{manifest} has its own config, so the root config does not apply, got {unused:?}"
            );
        }
    }
}
