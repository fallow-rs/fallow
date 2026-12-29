//! The base directory of the relative paths in a config file below the root of
//! a plugin run.

use std::path::Path;

use fallow_config::PackageJson;

use super::merge::{
    prefix_alias_replacement, prefix_scope, prefix_scoped_alias, prefix_wildcard_alias,
};
use super::{Plugin, PluginResult};
use crate::discover::project_read::is_probed_file;
use crate::plugins::config_parser::{ParsedConfigAst, path_to_config_string};
use crate::plugins::{entry_rule_glob, resolve_parent_relative_pattern};

/// The base directory of the relative paths in a config file.
///
/// A run also reads the configs of the packages below its root. Each plugin
/// declares the base, so the registry can pass the directory that the tool
/// uses as the `root` of the read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigBase {
    /// The plugin joins each path to a directory that it derives from the path
    /// of the config file. The registry passes the root of the run.
    ConfigFile,
    /// The tool reads the paths from its working directory, and a script starts
    /// the tool in its own package. The registry passes the package directory.
    WorkingDirectory,
}

/// Whether the registry gives `plugin` the package directory of `config_path`.
/// A config above `root` belongs to another package, so it keeps `root`. A
/// script of `root` that names the config starts the tool in `root`.
pub(super) fn resolves_from_working_directory(
    plugin: &dyn Plugin,
    config_path: &Path,
    root: &Path,
    pkg: &PackageJson,
) -> bool {
    plugin.config_base() == ConfigBase::WorkingDirectory
        && config_path.strip_prefix(root).is_ok_and(|relative| {
            relative.components().count() == 1
                || !names_config(pkg, &path_to_config_string(relative))
        })
}

/// Whether a script of `pkg` has the path `config` as an argument.
fn names_config(pkg: &PackageJson, config: &str) -> bool {
    pkg.scripts
        .iter()
        .flat_map(|scripts| scripts.values())
        .filter(|script| script.contains(config))
        .flat_map(|script| script.split([' ', '=', '"', '\'']))
        .any(|argument| argument.trim_start_matches("./") == config)
}

/// Read a config of a tool that starts in the package that owns the config.
/// The paths of the result are relative to `root`.
pub(super) fn resolve_from_working_directory(
    plugin: &dyn Plugin,
    ast: &ParsedConfigAst<'_, '_>,
    root: &Path,
    project_root: &Path,
) -> PluginResult {
    let Some(package_dir) = nested_package_dir(ast.path, root) else {
        return plugin
            .resolve_config_in_project(ast, root, project_root)
            .relative_to_working_directory();
    };
    let mut result = plugin
        .resolve_config_in_project(ast, package_dir, project_root)
        .relative_to_working_directory()
        .relative_to_root(package_dir, root);
    if !result.is_empty()
        && is_always_used(plugin, ast.path, package_dir)
        && let Ok(config) = ast.path.strip_prefix(root)
    {
        result
            .always_used_files
            .push(globset::escape(&path_to_config_string(config)));
    }
    result
}

/// Whether the static patterns of `plugin` name `config_path` in its package.
/// The registry matches these patterns at the root of the run only.
fn is_always_used(plugin: &dyn Plugin, config_path: &Path, package_dir: &Path) -> bool {
    config_path.strip_prefix(package_dir).is_ok_and(|relative| {
        plugin
            .always_used()
            .iter()
            .filter_map(|pattern| entry_rule_glob(pattern).ok())
            .any(|glob| glob.compile_matcher().is_match(relative))
    })
}

/// The files that mark the directory of a package or an Nx project.
const PACKAGE_MANIFESTS: &[&str] = &["package.json", "project.json"];

/// The directory of the package that owns `config_path`, or `None` when `root`
/// owns it.
pub(in crate::plugins) fn nested_package_dir<'a>(
    config_path: &'a Path,
    root: &Path,
) -> Option<&'a Path> {
    config_path
        .parent()?
        .ancestors()
        .take_while(|dir| *dir != root && dir.starts_with(root))
        .find(|dir| {
            PACKAGE_MANIFESTS
                .iter()
                .any(|manifest| is_probed_file(&dir.join(manifest)))
        })
}

/// `path`, which a tool reads from the package that owns `config_path`,
/// relative to `root`.
pub(in crate::plugins) fn path_in_package(path: &str, config_path: &Path, root: &Path) -> String {
    let package = nested_package_dir(config_path, root)
        .and_then(|dir| dir.strip_prefix(root).ok())
        .map_or_default(path_to_config_string);
    if package.is_empty() {
        path.to_owned()
    } else {
        format!("{package}/{path}")
    }
}

impl PluginResult {
    /// Mark each path as relative to the working directory of the tool. A
    /// leading `../` then names a sibling package, and a path that starts with
    /// the name of its own package still gets the prefix of that package.
    pub(super) fn relative_to_working_directory(mut self) -> Self {
        let exports = self
            .used_exports
            .iter_mut()
            .chain(&mut self.entry_export_credits)
            .map(|rule| &mut rule.path);
        for rule in self.entry_patterns.iter_mut().chain(exports) {
            rule.parent_relative = true;
            rule.package_relative = !rule.pattern.starts_with('/');
        }
        self
    }

    /// The result of a config in `package_dir` with each path relative to
    /// `root`. Package names and absolute paths stay unchanged.
    fn relative_to_root(mut self, package_dir: &Path, root: &Path) -> Self {
        let Ok(relative) = package_dir.strip_prefix(root) else {
            return self;
        };
        let prefix = path_to_config_string(relative);
        if prefix.is_empty() {
            return self;
        }
        // The defaults of the plugin describe the root and the other packages,
        // so a config of one package does not replace them.
        self.replace_entry_patterns = false;
        self.replace_used_export_rules = false;
        for rule in &mut self.entry_patterns {
            if let Ok(inside) = Path::new(&rule.pattern).strip_prefix(root) {
                rule.pattern = path_to_config_string(inside);
            } else {
                *rule = rule.prefixed(&prefix);
            }
            rule.package_relative = true;
        }
        for rule in self
            .used_exports
            .iter_mut()
            .chain(&mut self.entry_export_credits)
        {
            *rule = rule.prefixed(&prefix);
        }
        let glob_prefix = globset::escape(&prefix);
        for pattern in self
            .always_used_files
            .iter_mut()
            .chain(&mut self.fixture_patterns)
        {
            if pattern.starts_with("../") {
                *pattern = resolve_parent_relative_pattern(pattern, &glob_prefix);
            } else if !pattern.starts_with('/') {
                *pattern = format!("{glob_prefix}/{pattern}");
            }
        }
        for rule in &mut self.provided_dependencies {
            *rule = rule.prefixed(&prefix);
        }
        for source in &mut self.federation_sources {
            *source = source.prefixed(&prefix);
        }
        self.path_aliases.retain_mut(|(_, replacement)| {
            prefix_alias_replacement(replacement, &prefix)
                .map(|prefixed| *replacement = prefixed)
                .is_some()
        });
        self.scoped_path_aliases
            .retain_mut(|alias| prefix_scoped_alias(alias, &prefix));
        self.wildcard_aliases
            .retain_mut(|rule| prefix_wildcard_alias(rule, &prefix));
        for (scope, _) in &mut self.production_output_bundling {
            prefix_scope(scope, &prefix);
        }
        self
    }
}
