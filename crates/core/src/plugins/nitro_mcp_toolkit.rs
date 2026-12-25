//! nitro-mcp-toolkit plugin.
//!
//! The Nitro module of `nitro-mcp-toolkit` registers each definition file in
//! the directory that an `mcp({ dir })` call names, so no source file imports
//! them. The default is `server/mcp/`. `@nuxtjs/mcp-toolkit` uses the same
//! file names, and the Nuxt plugin reads its options.

use std::path::Path;

use oxc_ast::ast::ObjectExpression;

use super::nitro::manifests_above;
use super::package_major::range_max_major;
use super::{PathRule, Plugin, PluginResult, UsedExportRule, config_parser};

const PACKAGE: &str = "nitro-mcp-toolkit";

const ENABLERS: &[&str] = &[PACKAGE];

/// The exports of the package that make the Nitro module.
const MODULE_SPECIFIERS: &[&str] = &[
    "nitro-mcp-toolkit/module",
    "nitro-mcp-toolkit/module/nitro2",
];

const CONFIG_PATTERNS: &[&str] = &["nitro.config.{js,ts,mjs,cjs,mts,cts}"];

const DEFAULT_DIR: &str = "server/mcp";

/// The definition files of every version.
pub(super) const SHARED_DEFINITION_FILES: &[&str] =
    &["{tools,resources,prompts}/**/*.{ts,js,mts,mjs}"];

/// The files that version 1 adds: the server options, the protocol extensions
/// and the events.
pub(super) const SERVER_FILES: &[&str] = &[
    "{index,extensions,plugins}.{ts,js,mts,mjs}",
    "events/**/*.{ts,js,mts,mjs}",
];

/// The protocol extensions of version 0.
const PLUGIN_FILES: &[&str] = &["plugins.{ts,js,mts,mjs}"];

/// The files for a project whose config does not show the `mcp()` calls.
const DEFAULT_ENTRY_PATTERNS: &[&str] = &[
    "server/mcp/{tools,resources,prompts}/**/*.{ts,js,mts,mjs}",
    "server/mcp/{index,extensions,plugins}.{ts,js,mts,mjs}",
    "server/mcp/events/**/*.{ts,js,mts,mjs}",
];

const DEFAULT_EXPORT: &[&str] = &["default"];

/// The major version of a toolkit package. The two majors load different
/// files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolkitVersion {
    V0,
    V1,
    /// The range does not show the major, as with `workspace:*`.
    Unknown,
}

impl ToolkitVersion {
    /// The version that the nearest manifest from `dir` up to `root` declares.
    pub(super) fn declared(package: &str, dir: &Path, root: &Path) -> Self {
        let major = manifests_above(dir, root).find_map(|(_, manifest)| {
            Some(range_max_major(
                package,
                manifest.concrete_dependency_specs(package).next()?,
            ))
        });
        match major.flatten() {
            Some(0) => Self::V0,
            Some(_) => Self::V1,
            None => Self::Unknown,
        }
    }
}

pub struct NitroMcpToolkitPlugin;

impl Plugin for NitroMcpToolkitPlugin {
    fn name(&self) -> &'static str {
        PACKAGE
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        DEFAULT_ENTRY_PATTERNS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        DEFAULT_ENTRY_PATTERNS
            .iter()
            .map(|pattern| (*pattern, DEFAULT_EXPORT))
            .collect()
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        self.resolve_config_in_project(ast, root, root)
    }

    /// Nitro resolves `dir` against its root directory, which holds the
    /// config.
    fn resolve_config_in_project(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        let mut result = PluginResult::default();
        let mounts: Vec<Option<Vec<String>>> = MODULE_SPECIFIERS
            .iter()
            .filter_map(|specifier| {
                ast.read_each_plugin_call("modules", specifier, "default", |_, options| {
                    Some(mounted_dirs(options))
                })
            })
            .flatten()
            .collect();
        if mounts.is_empty() {
            return result;
        }
        let app_dir = ast.path.parent().unwrap_or(root);
        let mut files = SHARED_DEFINITION_FILES.to_vec();
        files.extend(
            match ToolkitVersion::declared(PACKAGE, app_dir, project_root) {
                ToolkitVersion::V0 => PLUGIN_FILES,
                ToolkitVersion::V1 | ToolkitVersion::Unknown => SERVER_FILES,
            },
        );
        // A call with unreadable options can use the default directory.
        let replaces_defaults = app_dir == root && mounts.iter().all(Option::is_some);
        result.replace_entry_patterns = replaces_defaults;
        result.replace_used_export_rules = replaces_defaults;
        for dir in mounts.iter().flatten().flatten() {
            let dir = config_parser::lexical_normalize(&app_dir.join(dir));
            let Ok(dir) = dir.strip_prefix(root) else {
                continue;
            };
            let dir = globset::escape(&config_parser::path_to_config_string(dir));
            for files in &files {
                let rule = PathRule::new(format!("{dir}/{files}"));
                result.used_exports.push(UsedExportRule {
                    path: rule.clone(),
                    exports: vec!["default".to_string()],
                });
                result.entry_patterns.push(rule);
            }
        }
        result
    }
}

/// The definition directories of one `mcp()` call, or `None` when the options
/// are not static.
fn mounted_dirs(options: Option<&ObjectExpression<'_>>) -> Option<Vec<String>> {
    let default = || vec![DEFAULT_DIR.to_string()];
    let Some(options) = options else {
        return Some(default());
    };
    if config_parser::has_spread(options) {
        return None;
    }
    let Some(dir) = config_parser::find_property(options, "dir") else {
        return Some(default());
    };
    let dirs = config_parser::expression_to_string_or_array(&dir.value);
    (!dirs.is_empty()).then_some(dirs)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn resolve(modules: &str) -> (Vec<String>, bool) {
        let source = format!(
            "import mcp from 'nitro-mcp-toolkit/module';\n\
             export default defineConfig({{ modules: [{modules}] }});\n"
        );
        let result = NitroMcpToolkitPlugin.resolve_fixture(
            Path::new("/project/nitro.config.ts"),
            &source,
            Path::new("/project"),
        );
        let dirs = result
            .entry_patterns
            .iter()
            .filter_map(|rule| rule.pattern.strip_suffix(SHARED_DEFINITION_FILES[0]))
            .map(|dir| dir.trim_end_matches('/').to_string())
            .collect();
        (dirs, result.replace_entry_patterns)
    }

    #[test]
    fn each_mcp_call_selects_a_definition_directory() {
        let dirs = |dirs: &[&str]| dirs.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            resolve("mcp(), mcp({ route: '/admin', dir: 'server/mcp-admin' })"),
            (dirs(&["server/mcp", "server/mcp-admin"]), true)
        );
        assert_eq!(
            resolve("mcp({ dir: './custom' })"),
            (dirs(&["custom"]), true)
        );
        // The default patterns stay for a directory that is not static.
        assert_eq!(resolve("mcp({ dir: process.env.MCP })"), (vec![], false));
        assert_eq!(resolve("other()"), (vec![], false));
    }
}
