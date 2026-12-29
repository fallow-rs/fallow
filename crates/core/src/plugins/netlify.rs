//! Netlify loads the build plugins that `netlify.toml` names.

use std::path::{Path, PathBuf};

use super::config_parser::{ParsedConfigAst, config_string_package_name};
use super::{Plugin, PluginResult};

const CONFIG: &str = "netlify.toml";

pub struct NetlifyPlugin;

impl Plugin for NetlifyPlugin {
    fn name(&self) -> &'static str {
        "netlify"
    }

    fn is_enabled_with_files(
        &self,
        _deps: &[String],
        root: &Path,
        _files: &[PathBuf],
        index: Option<&super::registry::ConfigCandidateIndex>,
    ) -> bool {
        let path = root.join(CONFIG);
        index.map_or_else(
            || crate::discover::project_read::is_project_file(root, &path),
            |index| index.contains_file(&path),
        )
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        &[CONFIG]
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, _root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let Ok(config) = fallow_config::toml_input::from_str::<toml::Table>(ast.source) else {
            return result;
        };
        let plugins = config.get("plugins").and_then(toml::Value::as_array);
        for plugin in plugins.into_iter().flatten() {
            if let Some(name) = plugin.get("package").and_then(toml::Value::as_str)
                && let Some(package) = config_string_package_name(name)
                && package == name
            {
                result.referenced_dependencies.push(package);
            }
        }
        result
    }
}
