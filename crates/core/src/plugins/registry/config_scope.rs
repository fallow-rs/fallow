//! The manifests that the packages of one config file count as used for.

use std::path::{Component, Path, PathBuf};

use rustc_hash::FxHashSet;

use super::{AggregatedPluginResult, Plugin, PluginResult};
use crate::plugins::DependencyReference;

/// Whether the packages that a config file of `plugin` names resolve from the
/// directory of that config file.
///
/// A plugin is on this list only when its config names packages that the tool
/// loads from the config directory upward. ESLint also reads the files that a
/// config extends or imports. The packages of these files count for the
/// workspace of the config that names them, because ESLint loads them for
/// that config.
///
/// A plugin that follows other configs, such as Vitest projects or a Jest
/// preset, can return the packages of a config in another workspace, so it
/// keeps the shared credit. A plugin whose config extraction misses packages
/// keeps the shared credit too: a scope would report the packages that it
/// misses as unused. Webpack, Babel and Vite are such plugins.
fn scopes_config_dependencies(plugin: &dyn Plugin) -> bool {
    matches!(
        plugin.name(),
        "browserslist" | "eslint" | "prettier" | "typescript"
    )
}

/// Whether the tool of `plugin` reads only the nearest config above a file.
/// A config in a workspace then hides each config above that workspace, so a
/// root config does not apply there. A tool that merges configs, such as an
/// ESLint flat config that imports a root config, is not on this list.
fn uses_nearest_config_only(plugin: &dyn Plugin) -> bool {
    matches!(plugin.name(), "browserslist" | "prettier")
}

/// Move the packages that a root config of a nearest-config tool names from
/// the shared credit to the root manifest and to each workspace manifest
/// without a config of its own.
///
/// A root config is a config whose nearest manifest is the root manifest. The
/// tool ignores that config for a workspace with its own config, so the
/// packages of the root config do not count as used there. A package that
/// another plugin or another tool config also names keeps the shared credit.
pub(super) fn scope_root_config_dependencies<'p>(
    plugins: impl Iterator<Item = &'p dyn Plugin>,
    result: &mut AggregatedPluginResult,
    project_root: &Path,
    workspace_roots: &[&Path],
) {
    for plugin in plugins.filter(|plugin| uses_nearest_config_only(*plugin)) {
        scope_root_config_of_plugin(plugin, result, project_root, workspace_roots);
    }
}

fn scope_root_config_of_plugin(
    plugin: &dyn Plugin,
    result: &mut AggregatedPluginResult,
    project_root: &Path,
    workspace_roots: &[&Path],
) {
    let name = plugin.name();
    let is_root_credit =
        |reference: &DependencyReference| reference.plugin == name && reference.manifest.is_none();
    if !result.dependency_references.iter().any(is_root_credit) {
        return;
    }
    let (owners, credited): (Vec<&Path>, Vec<&Path>) = workspace_roots
        .iter()
        .partition(|dir| has_own_config(plugin, dir, project_root));
    if owners.is_empty() {
        return;
    }
    let manifests: Vec<PathBuf> = std::iter::once(project_root)
        .chain(credited)
        .map(|dir| dir.join("package.json"))
        .collect();
    let shared_elsewhere: FxHashSet<&str> = result
        .dependency_references
        .iter()
        .filter(|reference| reference.manifest.is_none() && reference.plugin != name)
        .map(|reference| reference.name.as_str())
        .collect();
    let scoped: FxHashSet<String> = result
        .dependency_references
        .iter()
        .filter(|reference| is_root_credit(reference))
        .map(|reference| reference.name.clone())
        .filter(|dep| !shared_elsewhere.contains(dep.as_str()))
        .collect();
    if scoped.is_empty() {
        return;
    }
    result
        .referenced_dependencies
        .retain(|dep| !scoped.contains(dep));
    for dep in &scoped {
        result.package_referenced_dependencies.extend(
            manifests
                .iter()
                .map(|manifest| (manifest.clone(), dep.clone())),
        );
    }
    let references = std::mem::take(&mut result.dependency_references);
    for reference in references {
        if is_root_credit(&reference) && scoped.contains(&reference.name) {
            result
                .dependency_references
                .extend(manifests.iter().map(|manifest| DependencyReference {
                    manifest: Some(manifest.clone()),
                    ..reference.clone()
                }));
        } else {
            result.dependency_references.push(reference);
        }
    }
}

/// Whether `workspace_root`, or a directory between it and `project_root`,
/// holds a config file of `plugin` or a manifest with the inline config key of
/// `plugin`.
fn has_own_config(plugin: &dyn Plugin, workspace_root: &Path, project_root: &Path) -> bool {
    let matchers = super::cached_plugin_config_matchers(plugin);
    let config_key = plugin.package_json_config_key();
    workspace_root
        .ancestors()
        .take_while(|dir| *dir != project_root && dir.starts_with(project_root))
        .any(|dir| {
            let has_config_file = std::fs::read_dir(dir).is_ok_and(|entries| {
                entries.flatten().any(|entry| {
                    entry.file_type().is_ok_and(|kind| !kind.is_dir())
                        && entry
                            .file_name()
                            .to_str()
                            .is_some_and(|file| matchers.iter().any(|m| m.is_match(file)))
                })
            });
            has_config_file
                || config_key.is_some_and(|key| {
                    fallow_config::PackageJson::load_inside(project_root, &dir.join("package.json"))
                        .is_ok_and(|pkg| pkg.inline_tool_config(key).is_some())
                })
        })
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
    let has_credit = !plugin_result.referenced_dependencies.is_empty()
        || !plugin_result.required_dependencies.is_empty();
    if !has_credit || !scopes_config_dependencies(plugin) {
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
/// credit of each required dependency and of its providers moves too, and the
/// requirement itself stays for the unlisted-dependency check. The root
/// package itself keeps the shared credit.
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
    let mut scoped = std::mem::take(&mut plugin_result.referenced_dependencies);
    for requirement in &mut plugin_result.required_dependencies {
        requirement.credits_every_manifest = false;
        scoped.push(requirement.package_name.clone());
        scoped.extend(requirement.provided_by.iter().map(ToString::to_string));
    }
    scoped.sort_unstable();
    scoped.dedup();
    for dep in scoped {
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
