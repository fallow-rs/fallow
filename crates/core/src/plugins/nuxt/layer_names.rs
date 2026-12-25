//! The names that address Nuxt layers in `#layers/<name>/` imports.

use std::path::Path;

use super::{LAYER_CONFIG_FILES, PluginResult, config_parser};

/// Nuxt treats the project root as a layer too: when the root `nuxt.config`
/// sets `$meta.name`, `#layers/<name>/` resolves to the project root.
pub(super) fn add_root_layer_alias(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) {
    let Some(name) = ast
        .string(&["$meta", "name"])
        .filter(|name| is_valid_layer_name(name))
    else {
        return;
    };
    result.push_checked_path_alias(format!("#layers/{name}/"), String::new());
}

/// Facts that Nuxt reads from the config files of one layer.
#[derive(Default)]
pub(super) struct LayerConfig {
    pub name: Option<String>,
    pub content: bool,
}

impl LayerConfig {
    pub fn read(root: &Path, dir: &Path) -> Self {
        let mut layer = Self::default();
        for file in LAYER_CONFIG_FILES {
            let path = dir.join(file);
            read_layer_config(root, &path, |ast| {
                layer.name = layer.name.take().or_else(|| ast.string(&["$meta", "name"]));
                layer.content |= super::extract_nuxt_modules(ast).iter().any(|module| {
                    crate::resolve::extract_package_name(module) == super::CONTENT_MODULE
                });
            });
        }
        layer
    }

    /// Nuxt uses the folder name as a default only for an auto-registered layer.
    pub fn alias(self, layer: &str, auto_registered: bool) -> Option<String> {
        self.name
            .or_else(|| {
                if !auto_registered {
                    return None;
                }
                Path::new(layer).file_name()?.to_str().map(str::to_string)
            })
            .filter(|name| is_valid_layer_name(name))
    }
}

/// Read the config file of a layer. `None` when the file does not exist.
pub(super) fn read_layer_config<T: Send>(
    root: &Path,
    path: &Path,
    read: impl FnMut(&config_parser::ParsedConfigAst<'_, '_>) -> T + Send,
) -> Option<T> {
    let source = crate::discover::project_read::read_project_file(root, path)?;
    Some(config_parser::ParsedConfigAst::with(&source, path, read))
}

fn is_valid_layer_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\'])
}
