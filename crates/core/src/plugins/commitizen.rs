//! Commitizen plugin.
//!
//! Detects Commitizen projects and marks config files as always used. Credits
//! the adapter that `path` names, in a config file or in `config.commitizen`
//! of the manifest.

use std::path::{Path, PathBuf};

use fallow_config::PackageJson;

use super::config_parser::ParsedConfigAst;
use super::module_request::push_local_module;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["commitizen"];

const CONFIG_PATTERNS: &[&str] = &[".czrc", ".cz.json"];

const TOOLING_DEPENDENCIES: &[&str] = &["commitizen", "cz-conventional-changelog"];

pub struct CommitizenPlugin;

impl Plugin for CommitizenPlugin {
    fn name(&self) -> &'static str {
        "commitizen"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        // Commitizen reads the manifest only when no config file exists.
        if CONFIG_PATTERNS
            .iter()
            .any(|name| crate::discover::project_read::is_probed_file_if_cached(&root.join(name)))
        {
            return result;
        }
        if let Some(adapter) = pkg
            .inline_tool_config("config")
            .and_then(|config| config.get("commitizen")?.get("path")?.as_str())
        {
            credit_adapter(&mut result, root, adapter);
        }
        result
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        if let Some(adapter) = ast.string(&["path"]) {
            credit_adapter(&mut result, root, &adapter);
        }
        result
    }
}

/// Credit the adapter that `path` names. A value with a directory part is a
/// file path from the root of the repository, unless it starts with a scope.
/// `commitizen init` writes `./node_modules/<package>`.
fn credit_adapter(result: &mut PluginResult, root: &Path, adapter: &str) {
    let path = adapter.trim_start_matches("./");
    let package = path.strip_prefix("node_modules/").or_else(|| {
        (adapter.starts_with('@') || !adapter.contains(['/', '\\'])).then_some(adapter)
    });
    match package {
        Some(package) => result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(package)),
        None => push_local_module(result, &repository_root(root), adapter),
    }
}

/// The nearest folder at or above `package_dir` with a `.git` entry, or else
/// the project root.
fn repository_root(package_dir: &Path) -> PathBuf {
    package_dir
        .ancestors()
        .find(|dir| crate::discover::project_read::probed_exists_if_cached(&dir.join(".git")))
        .map_or_else(
            || crate::discover::project_read::config_project_root(package_dir),
            Path::to_path_buf,
        )
}
