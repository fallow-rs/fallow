//! Files that the `@nuxtjs/mcp-toolkit` module loads by convention.
//!
//! The module registers each definition file below `server/mcp/` of the app
//! and of its layers (issue #7212). The option `dir` moves the directory.
//! Version 1 can mount more servers, each with its own directory. Version 0
//! also has handler folders, and it builds the Vue components of MCP apps from
//! `mcp/` in the source directory.

use std::path::Path;

use oxc_ast::ast::{Expression, ObjectExpression, ObjectPropertyKind};

use super::super::nitro_mcp_toolkit::{SERVER_FILES, SHARED_DEFINITION_FILES, ToolkitVersion};
use super::module_files::{LayerDirs, ModuleOptions, add_files};
use super::{PluginResult, USED_EXPORTS_DEFAULT, config_parser};

const MCP_MODULE: &str = "@nuxtjs/mcp-toolkit";
const DEFAULT_DIR: &str = "mcp";
const DEFAULT_SERVER: &str = "default";

/// The files that only version 0 loads: a handler at the top level, and the
/// handler folders.
const HANDLER_FILES: &[&str] = &[
    "*.{ts,js,mts,mjs}",
    "handlers/*/index.{ts,js,mts,mjs}",
    "handlers/*/{tools,resources,prompts}/**/*.{ts,js,mts,mjs}",
];

/// The options that select files. A field is `None` when the config does not
/// have the option or when its value is not static.
#[derive(Default)]
pub(super) struct McpOptions {
    enabled: Option<bool>,
    dirs: Option<Vec<String>>,
    servers: Option<Vec<Server>>,
    apps_dir: Option<String>,
}

#[derive(Clone)]
struct Server {
    key: String,
    dirs: Option<Vec<String>>,
}

pub(super) fn options() -> ModuleOptions<McpOptions> {
    ModuleOptions::new(MCP_MODULE, "mcp", McpOptions::read)
}

impl McpOptions {
    fn read(options: &Expression<'_>) -> Self {
        let Some(options) = config_parser::object_expression(options) else {
            return Self::default();
        };
        Self {
            // A value that is not static can enable the module.
            enabled: config_parser::find_property(options, "enabled").map(|enabled| {
                !config_parser::is_disabled_expression(enabled.value.get_inner_expression())
            }),
            dirs: read_dirs(options),
            servers: config_parser::property_object(options, "servers")
                .filter(|servers| !config_parser::has_spread(servers))
                .map(read_servers),
            apps_dir: config_parser::property_string(options, "appsDir"),
        }
    }

    /// Merge the options of each config. An earlier config wins, and the
    /// servers of all configs stay.
    fn merge(variant: &[&Self]) -> Self {
        let mut merged = Self::default();
        for options in variant {
            merged.enabled = merged.enabled.or(options.enabled);
            merged.dirs = merged.dirs.or_else(|| options.dirs.clone());
            merged.apps_dir = merged.apps_dir.or_else(|| options.apps_dir.clone());
            for server in options.servers.iter().flatten() {
                let servers = merged.servers.get_or_insert_default();
                match servers.iter_mut().find(|known| known.key == server.key) {
                    Some(known) if known.dirs.is_none() => known.dirs.clone_from(&server.dirs),
                    Some(_) => {}
                    None => servers.push(server.clone()),
                }
            }
        }
        merged
    }

    /// The definition directories, relative to the server directory. A server
    /// without its own `dir` uses the `dir` of the module.
    fn definition_dirs(&self) -> Vec<String> {
        let Some(servers) = &self.servers else {
            return self
                .dirs
                .clone()
                .unwrap_or_else(|| vec![DEFAULT_DIR.to_string()]);
        };
        servers
            .iter()
            .flat_map(|server| {
                let dirs = server.dirs.as_ref().or(self.dirs.as_ref());
                dirs.cloned().unwrap_or_else(|| {
                    vec![if server.key == DEFAULT_SERVER {
                        DEFAULT_DIR.to_string()
                    } else {
                        format!("{DEFAULT_DIR}-{}", server.key)
                    }]
                })
            })
            .collect()
    }
}

fn read_dirs(options: &ObjectExpression<'_>) -> Option<Vec<String>> {
    let dir = config_parser::find_property(options, "dir")?;
    let dirs = config_parser::expression_to_string_or_array(&dir.value);
    (!dirs.is_empty()).then_some(dirs)
}

fn read_servers(servers: &ObjectExpression<'_>) -> Vec<Server> {
    servers
        .properties
        .iter()
        .filter_map(|property| {
            let ObjectPropertyKind::ObjectProperty(server) = property else {
                return None;
            };
            Some(Server {
                key: config_parser::property_key_to_string(&server.key)?,
                dirs: config_parser::object_expression(&server.value).and_then(read_dirs),
            })
        })
        .collect()
}

pub(super) fn add_entries(
    result: &mut PluginResult,
    options: &ModuleOptions<McpOptions>,
    layers: &[LayerDirs],
    app_dir: &Path,
    root: &Path,
) {
    for variant in options.variants() {
        let options = McpOptions::merge(&variant);
        if options.enabled == Some(false) {
            continue;
        }
        let version = if options.servers.is_some() {
            ToolkitVersion::V1
        } else {
            ToolkitVersion::declared(MCP_MODULE, app_dir, root)
        };
        let mut files = SHARED_DEFINITION_FILES.to_vec();
        if version != ToolkitVersion::V0 {
            files.extend(SERVER_FILES);
        }
        if version != ToolkitVersion::V1 {
            files.extend(HANDLER_FILES);
        }
        for dir in options.definition_dirs() {
            for server_dir in layers.iter().flat_map(|layer| &layer.server_dirs) {
                for files in &files {
                    let dir = server_dir.join(&dir);
                    add_files(result, root, &dir, files, &[], USED_EXPORTS_DEFAULT);
                }
            }
        }
        if version != ToolkitVersion::V1 {
            let apps_dir = options.apps_dir.as_deref().unwrap_or(DEFAULT_DIR);
            for layer in layers {
                let dir = layer.src_dir.join(apps_dir);
                add_files(result, root, &dir, "**/*.vue", &[], USED_EXPORTS_DEFAULT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::NuxtPlugin;
    use crate::plugins::Plugin;

    const DEFINITIONS: &str = "{tools,resources,prompts}/**/*.{ts,js,mts,mjs}";

    /// The entry patterns of an app in `app/` that declares `range` of the
    /// toolkit.
    fn entries(range: &str, config: &str) -> Vec<String> {
        let temp = tempfile::tempdir().expect("project");
        std::fs::create_dir_all(temp.path().join("app")).expect("source directory");
        std::fs::create_dir_all(temp.path().join("layers/base")).expect("layer directory");
        std::fs::write(
            temp.path().join("layers/base/nuxt.config.ts"),
            "export default defineNuxtConfig({ mcp: { appsDir: 'widgets' } });\n",
        )
        .expect("layer config");
        std::fs::write(
            temp.path().join("package.json"),
            format!(r#"{{ "dependencies": {{ "@nuxtjs/mcp-toolkit": "{range}" }} }}"#),
        )
        .expect("manifest");
        let source = format!("export default defineNuxtConfig({{ {config} }});\n");
        NuxtPlugin
            .resolve_fixture(&temp.path().join("nuxt.config.ts"), &source, temp.path())
            .entry_patterns
            .into_iter()
            .map(|rule| rule.pattern)
            .collect()
    }

    /// The directories, relative to the project, that hold definitions.
    fn definition_dirs(config: &str) -> Vec<String> {
        entries("1.0.0", config)
            .iter()
            .filter_map(|pattern| pattern.strip_suffix(DEFINITIONS))
            .filter(|dir| !dir.starts_with("app/") && !dir.starts_with("layers/"))
            .map(|dir| dir.trim_end_matches('/').to_string())
            .collect()
    }

    #[test]
    fn the_options_select_the_definition_directories() {
        const MODULE: &str = "modules: ['@nuxtjs/mcp-toolkit']";
        for (config, expected) in [
            (MODULE.to_string(), &["server/mcp"][..]),
            (
                "modules: [['@nuxtjs/mcp-toolkit', { dir: 'ai' }]], mcp: { dir: 'other' }"
                    .to_string(),
                &["server/ai"],
            ),
            (format!("{MODULE}, serverDir: 'backend'"), &["backend/mcp"]),
            (
                format!(
                    "{MODULE}, mcp: {{ servers: {{ default: {{}}, admin: {{ dir: 'internal' }}, billing: {{}} }} }}"
                ),
                &["server/mcp", "server/internal", "server/mcp-billing"],
            ),
            (
                format!("{MODULE}, mcp: {{ servers: {{ admin: {{ dir: 'internal' }} }} }}"),
                &["server/internal"],
            ),
            (format!("{MODULE}, mcp: {{ enabled: false }}"), &[]),
            ("mcp: { dir: 'ai' }".to_string(), &[]),
        ] {
            assert_eq!(definition_dirs(&config), expected, "{config}");
        }
    }

    /// Version 1 has no handler folders and no MCP apps. The options of a
    /// layer apply to the app.
    #[test]
    fn the_declared_version_selects_the_files() {
        let has = |range: &str, pattern: &str| {
            entries(range, "modules: ['@nuxtjs/mcp-toolkit']").contains(&pattern.to_string())
        };
        for (pattern, stable, next) in [
            ("server/mcp/*.{ts,js,mts,mjs}", true, false),
            ("server/mcp/handlers/*/index.{ts,js,mts,mjs}", true, false),
            ("app/widgets/**/*.vue", true, false),
            ("server/mcp/events/**/*.{ts,js,mts,mjs}", false, true),
        ] {
            assert_eq!(has("^0.24.6", pattern), stable, "{pattern}");
            assert_eq!(has("1.0.0-beta.16", pattern), next, "{pattern}");
            assert!(has("workspace:*", pattern), "{pattern}");
        }
    }
}
