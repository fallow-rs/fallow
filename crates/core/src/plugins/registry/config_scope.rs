//! The manifests that the packages of one config file count as used for.

use std::path::{Component, Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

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
        "browserslist" | "changesets" | "eslint" | "prettier" | "typescript"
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
/// the shared credit to the root manifest and to each workspace manifest that
/// the config applies to.
///
/// A root config is a config whose nearest manifest is the root manifest, for
/// example `.prettierrc.json` at the root or in a folder without a manifest.
/// The tool reads only the nearest config above a file. A root config thus
/// does not apply to a workspace with a config of the same tool between the
/// workspace and the root config. A package keeps the shared credit when
/// another reference credits it in every manifest, or when each of its root
/// configs applies to every workspace.
pub(super) fn scope_root_config_dependencies<'p>(
    plugins: impl Iterator<Item = &'p dyn Plugin>,
    result: &mut AggregatedPluginResult,
    project_root: &Path,
    workspace_roots: &[&Path],
) {
    let nearest: Vec<&dyn Plugin> = plugins
        .filter(|plugin| uses_nearest_config_only(*plugin))
        .collect();
    if nearest.is_empty() || workspace_roots.is_empty() {
        return;
    }
    let mut scope = RootConfigScope {
        nearest: &nearest,
        project_root,
        workspace_roots,
        dir_configs: FxHashMap::default(),
    };
    let mut credits: FxHashMap<String, Option<FxHashSet<usize>>> = FxHashMap::default();
    for reference in result
        .dependency_references
        .iter()
        .filter(|reference| reference.manifest.is_none())
    {
        let applies = scope.workspaces_of(reference);
        let entry = credits
            .entry(reference.name.clone())
            .or_insert_with(|| Some(FxHashSet::default()));
        match (entry.as_mut(), applies) {
            (Some(credited), Some(applies)) => credited.extend(applies),
            _ => *entry = None,
        }
    }
    let scoped: FxHashMap<String, FxHashSet<usize>> = credits
        .into_iter()
        .filter_map(|(dep, credited)| Some((dep, credited?)))
        .filter(|(_, credited)| credited.len() < workspace_roots.len())
        .collect();
    if scoped.is_empty() {
        return;
    }
    let manifests_of = |credited: &FxHashSet<usize>| -> Vec<PathBuf> {
        std::iter::once(project_root.join("package.json"))
            .chain(
                workspace_roots
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| credited.contains(index))
                    .map(|(_, dir)| dir.join("package.json")),
            )
            .collect()
    };
    result
        .referenced_dependencies
        .retain(|dep| !scoped.contains_key(dep));
    for (dep, credited) in &scoped {
        result.package_referenced_dependencies.extend(
            manifests_of(credited)
                .into_iter()
                .map(|manifest| (manifest, dep.clone())),
        );
    }
    let references = std::mem::take(&mut result.dependency_references);
    for reference in references {
        let applies = (reference.manifest.is_none() && scoped.contains_key(&reference.name))
            .then(|| scope.workspaces_of(&reference))
            .flatten();
        match applies {
            Some(applies) => {
                result
                    .dependency_references
                    .extend(manifests_of(&applies).into_iter().map(|manifest| {
                        DependencyReference {
                            manifest: Some(manifest),
                            ..reference.clone()
                        }
                    }));
            }
            None => result.dependency_references.push(reference),
        }
    }
}

/// The state of [`scope_root_config_dependencies`]: the nearest-config
/// plugins, the workspaces, and a cache of the folders that hold a config.
struct RootConfigScope<'a, 'p> {
    nearest: &'a [&'p dyn Plugin],
    project_root: &'a Path,
    workspace_roots: &'a [&'a Path],
    dir_configs: FxHashMap<(&'static str, PathBuf), bool>,
}

impl RootConfigScope<'_, '_> {
    /// The indices of the workspaces that the root config of `reference`
    /// applies to. `None` when the reference credits every manifest, because
    /// no nearest-config plugin gave it from a root config file.
    fn workspaces_of(&mut self, reference: &DependencyReference) -> Option<FxHashSet<usize>> {
        let plugin = *self
            .nearest
            .iter()
            .find(|plugin| plugin.name() == reference.plugin)?;
        let config_dir = reference.config.as_deref()?.parent()?.to_path_buf();
        let mut applies = FxHashSet::default();
        for (index, workspace_root) in self.workspace_roots.iter().enumerate() {
            if self.config_applies(plugin, &config_dir, workspace_root) {
                applies.insert(index);
            }
        }
        Some(applies)
    }

    /// Whether the config in `config_dir` is the nearest config of `plugin`
    /// for `workspace_root`. The search starts at the workspace and stops at
    /// the nearest folder above the workspace that also holds the config, or
    /// that is above the config.
    fn config_applies(
        &mut self,
        plugin: &dyn Plugin,
        config_dir: &Path,
        workspace_root: &Path,
    ) -> bool {
        let Some(base) = config_dir
            .ancestors()
            .find(|dir| workspace_root.starts_with(dir))
        else {
            return true;
        };
        if !base.starts_with(self.project_root) {
            return true;
        }
        workspace_root
            .ancestors()
            .take_while(|dir| *dir != base)
            .all(|dir| !self.dir_has_config(plugin, dir))
    }

    fn dir_has_config(&mut self, plugin: &dyn Plugin, dir: &Path) -> bool {
        let project_root = self.project_root;
        *self
            .dir_configs
            .entry((plugin.name(), dir.to_path_buf()))
            .or_insert_with(|| has_own_config(plugin, dir, project_root))
    }
}

/// Whether `dir` holds a config file of `plugin` or a manifest with the
/// inline config key of `plugin`.
fn has_own_config(plugin: &dyn Plugin, dir: &Path, project_root: &Path) -> bool {
    let matchers = super::cached_plugin_config_matchers(plugin);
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
        || plugin.package_json_config_key().is_some_and(|key| {
            fallow_config::PackageJson::load_inside(project_root, &dir.join("package.json"))
                .is_ok_and(|pkg| pkg.inline_tool_config(key).is_some())
        })
}

/// Also credit the packages of a config that a script of the package at
/// `package_root` names, such as `prettier --config ../a/.prettierrc.json`,
/// in the manifest of that package and in each manifest above it. The script
/// runs the tool in the package with this config, so the config applies to
/// the package also when the config is in another folder. Call this before
/// [`scope_config_dependencies`] moves the shared credit.
pub(super) fn credit_script_config_package(
    plugin: &dyn Plugin,
    plugin_result: &mut PluginResult,
    package_root: &Path,
    project_root: &Path,
) {
    if !uses_nearest_config_only(plugin) {
        return;
    }
    let manifests = manifest_chain(package_root, project_root);
    let shared = plugin_result.referenced_dependencies.clone();
    for dep in shared {
        plugin_result.package_referenced_dependencies.extend(
            manifests
                .iter()
                .map(|manifest| (manifest.clone(), dep.clone())),
        );
    }
}

/// Also credit the packages that `plugin_result` names from index `from` on
/// in the nearest manifest above `config_path` and in each manifest above it.
/// A tool that reads a config file of another package, such as an ESLint
/// `extends` target, loads some of its packages from the folder of that file.
pub fn credit_config_package(
    plugin_result: &mut PluginResult,
    from: usize,
    config_path: &Path,
    project_root: &Path,
) {
    let config_path = normalize_lexically(config_path);
    let Some(package_dir) = nearest_package_dir(&config_path, project_root) else {
        return;
    };
    let manifests = manifest_chain(package_dir, project_root);
    let named: Vec<String> = plugin_result
        .referenced_dependencies
        .get(from..)
        .unwrap_or_default()
        .to_vec();
    for dep in named {
        plugin_result.package_referenced_dependencies.extend(
            manifests
                .iter()
                .map(|manifest| (manifest.clone(), dep.clone())),
        );
    }
}

/// The manifest of `package_dir` and each manifest above it, up to the
/// manifest of `project_root`. Empty for `project_root` itself and for a
/// folder outside it.
fn manifest_chain(package_dir: &Path, project_root: &Path) -> Vec<PathBuf> {
    if package_dir == project_root || !package_dir.starts_with(project_root) {
        return Vec::new();
    }
    package_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(project_root))
        .map(|dir| dir.join("package.json"))
        .collect()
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
    let manifests = manifest_chain(package_dir, project_root);
    if manifests.is_empty() {
        return;
    }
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
    use crate::plugins::{
        browserslist::BrowserslistPlugin, prettier::PrettierPlugin, vitest::VitestPlugin,
    };

    /// An aggregated result in which each `(plugin, config, dep)` root config
    /// reference credits `dep` in every manifest.
    fn root_credits(credits: &[(&str, &Path, &str)]) -> AggregatedPluginResult {
        let mut result = AggregatedPluginResult::default();
        for (plugin, config, dep) in credits {
            result.referenced_dependencies.push((*dep).to_string());
            result.dependency_references.push(DependencyReference {
                name: (*dep).to_string(),
                plugin: (*plugin).to_string(),
                config: Some(config.to_path_buf()),
                manifest: None,
            });
        }
        result
    }

    fn scope_root(result: &mut AggregatedPluginResult, root: &Path, workspaces: &[&Path]) {
        let plugins: [&dyn Plugin; 2] = [&PrettierPlugin, &BrowserslistPlugin];
        scope_root_config_dependencies(plugins.into_iter(), result, root, workspaces);
    }

    fn credited_manifests(result: &AggregatedPluginResult, root: &Path, dep: &str) -> Vec<String> {
        let mut manifests: Vec<String> = result
            .package_referenced_dependencies
            .iter()
            .filter(|(_, name)| name == dep)
            .map(|(manifest, _)| {
                manifest
                    .strip_prefix(root)
                    .unwrap_or(manifest)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        manifests.sort();
        manifests.dedup();
        manifests
    }

    #[test]
    fn root_config_skips_workspace_with_own_config() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        write_manifest(root);
        write_manifest(&root.join("packages/a"));
        write_manifest(&root.join("packages/b"));
        std::fs::write(root.join("packages/a/.prettierrc.json"), "{}").expect("write config");
        let mut result = root_credits(&[("prettier", &root.join(".prettierrc.json"), "plugin-x")]);

        scope_root(
            &mut result,
            root,
            &[&root.join("packages/a"), &root.join("packages/b")],
        );

        assert!(result.referenced_dependencies.is_empty());
        assert_eq!(
            credited_manifests(&result, root, "plugin-x"),
            vec!["package.json", "packages/b/package.json"]
        );
    }

    #[test]
    fn root_config_in_folder_without_manifest_applies_below_it() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        write_manifest(root);
        write_manifest(&root.join("packages/a"));
        let config = root.join("packages/prettier.config.cjs");
        std::fs::write(&config, "module.exports = {};").expect("write config");
        let mut result = root_credits(&[("prettier", &config, "plugin-x")]);

        scope_root(&mut result, root, &[&root.join("packages/a")]);

        assert_eq!(result.referenced_dependencies, vec!["plugin-x"]);
    }

    #[test]
    fn package_of_two_root_configs_scopes_each_reference() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        write_manifest(root);
        write_manifest(&root.join("packages/a"));
        write_manifest(&root.join("packages/b"));
        std::fs::write(root.join("packages/a/.prettierrc.json"), "{}").expect("write config");
        std::fs::write(root.join("packages/a/.browserslistrc"), "defaults").expect("write config");
        let mut result = root_credits(&[
            ("prettier", &root.join(".prettierrc.json"), "common"),
            ("browserslist", &root.join(".browserslistrc"), "common"),
        ]);

        scope_root(
            &mut result,
            root,
            &[&root.join("packages/a"), &root.join("packages/b")],
        );

        assert!(result.referenced_dependencies.is_empty());
        assert_eq!(
            credited_manifests(&result, root, "common"),
            vec!["package.json", "packages/b/package.json"]
        );
    }

    #[test]
    fn script_config_credits_the_package_that_runs_it() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        write_manifest(root);
        write_manifest(&root.join("packages/a"));
        let mut result = result_with("plugin-x");

        credit_script_config_package(&PrettierPlugin, &mut result, &root.join("packages/a"), root);

        assert_eq!(result.referenced_dependencies, vec!["plugin-x"]);
        assert!(
            result
                .package_referenced_dependencies
                .contains(&(root.join("packages/a/package.json"), "plugin-x".to_string()))
        );
    }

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
