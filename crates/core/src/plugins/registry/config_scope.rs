//! The manifests that the packages of one config file count as used for.

use std::path::{Component, Path, PathBuf};

use super::{Plugin, PluginResult};

/// Whether the packages that a config file of `plugin` names resolve from the
/// directory of that config file.
///
/// A plugin is on this list only when its config names packages that the tool
/// loads from the config directory upward, and when the plugin reads no other
/// config file. A plugin that follows other configs, such as Vitest projects
/// or a Jest preset, can return the packages of a config in another
/// workspace, so it keeps the shared credit.
fn scopes_config_dependencies(plugin: &dyn Plugin) -> bool {
    matches!(plugin.name(), "browserslist" | "prettier")
}

/// Move the packages that a config file names from the shared credit to the
/// manifests that the tool resolves the packages from.
///
/// A config below a nested package credits its packages only in the nearest
/// manifest above the config and in each manifest above that one, up to the
/// root manifest. A sibling workspace that declares the same package gets no
/// credit.
///
/// A config whose nearest manifest is the root manifest, or that has no
/// manifest above it inside `project_root`, keeps the shared credit. A plugin
/// that [`scopes_config_dependencies`] does not list also keeps it.
pub(super) fn scope_config_dependencies(
    plugin: &dyn Plugin,
    plugin_result: &mut PluginResult,
    config_path: &Path,
    project_root: &Path,
) {
    if plugin_result.referenced_dependencies.is_empty() || !scopes_config_dependencies(plugin) {
        return;
    }
    let config_path = normalize_lexically(config_path);
    if let Some(package_dir) = nearest_package_dir(&config_path, project_root) {
        scope_package_dependencies(plugin_result, package_dir, project_root);
    }
}

/// Remove the `.` and `..` parts of `path` without a read of the disk. A
/// script can name a config by a path such as `../b/.prettierrc.json`.
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
}

/// Move the shared credit of `plugin_result` to the manifest of `package_dir`
/// and to each manifest above it, up to the manifest of `project_root`. The
/// root package itself keeps the shared credit.
pub(super) fn scope_package_dependencies(
    plugin_result: &mut PluginResult,
    package_dir: &Path,
    project_root: &Path,
) {
    if package_dir == project_root || !package_dir.starts_with(project_root) {
        return;
    }
    let manifests: Vec<PathBuf> = package_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(project_root))
        .map(|dir| dir.join("package.json"))
        .collect();
    for dep in std::mem::take(&mut plugin_result.referenced_dependencies) {
        plugin_result.package_referenced_dependencies.extend(
            manifests
                .iter()
                .map(|manifest| (manifest.clone(), dep.clone())),
        );
    }
}

/// The nearest directory above `config_path` with a `package.json`, below
/// `project_root`. `None` when the nearest manifest is the root manifest.
fn nearest_package_dir<'a>(config_path: &'a Path, project_root: &Path) -> Option<&'a Path> {
    config_path
        .parent()?
        .ancestors()
        .take_while(|dir| *dir != project_root && dir.starts_with(project_root))
        .find(|dir| dir.join("package.json").is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{prettier::PrettierPlugin, vitest::VitestPlugin};

    fn write_manifest(dir: &Path) {
        std::fs::create_dir_all(dir).expect("create dir");
        std::fs::write(dir.join("package.json"), "{}").expect("write manifest");
    }

    fn result_with(dep: &str) -> PluginResult {
        PluginResult {
            referenced_dependencies: vec![dep.to_string()],
            ..PluginResult::default()
        }
    }

    #[test]
    fn workspace_config_credits_its_manifest_chain() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        write_manifest(root);
        write_manifest(&root.join("packages/a"));
        let mut result = result_with("prettier-plugin-x");

        scope_config_dependencies(
            &PrettierPlugin,
            &mut result,
            &root.join("packages/a/config/.prettierrc.json"),
            root,
        );

        assert!(result.referenced_dependencies.is_empty());
        assert_eq!(
            result.package_referenced_dependencies,
            vec![
                (
                    root.join("packages/a/package.json"),
                    "prettier-plugin-x".to_string()
                ),
                (
                    root.join("packages/package.json"),
                    "prettier-plugin-x".to_string()
                ),
                (root.join("package.json"), "prettier-plugin-x".to_string()),
            ]
        );
    }

    #[test]
    fn config_owned_by_root_manifest_keeps_shared_credit() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        write_manifest(root);
        let mut result = result_with("prettier-plugin-root");

        scope_config_dependencies(
            &PrettierPlugin,
            &mut result,
            &root.join(".config/.prettierrc.json"),
            root,
        );
        scope_config_dependencies(
            &PrettierPlugin,
            &mut result,
            &root.join(".prettierrc.json"),
            root,
        );

        assert_eq!(result.referenced_dependencies, vec!["prettier-plugin-root"]);
        assert!(result.package_referenced_dependencies.is_empty());
    }

    #[test]
    fn script_path_with_parent_parts_credits_the_named_workspace() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        write_manifest(root);
        write_manifest(&root.join("packages/a"));
        write_manifest(&root.join("packages/b"));
        let mut result = result_with("prettier-plugin-x");

        scope_config_dependencies(
            &PrettierPlugin,
            &mut result,
            &root.join("packages/a/../b/.prettierrc.json"),
            root,
        );

        let manifests: Vec<&PathBuf> = result
            .package_referenced_dependencies
            .iter()
            .map(|(manifest, _)| manifest)
            .collect();
        assert_eq!(
            manifests,
            vec![
                &root.join("packages/b/package.json"),
                &root.join("packages/package.json"),
                &root.join("package.json"),
            ]
        );
    }

    #[test]
    fn plugin_that_follows_other_configs_keeps_shared_credit() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        write_manifest(root);
        write_manifest(&root.join("packages/tools"));
        let mut result = result_with("preact");

        scope_config_dependencies(
            &VitestPlugin,
            &mut result,
            &root.join("packages/tools/vitest.config.ts"),
            root,
        );

        assert_eq!(result.referenced_dependencies, vec!["preact"]);
        assert!(result.package_referenced_dependencies.is_empty());
    }
}
