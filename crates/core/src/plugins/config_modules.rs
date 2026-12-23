//! Modules that a tool config names in a string: a local file or a package.

use std::path::Path;

use super::PluginResult;
use super::config_parser::ParsedConfigAst;
use super::module_request::{is_local_module_specifier, push_local_module};

/// Read the config of `ast`. A YAML config is converted to JSON first, so one
/// reader serves every data format. A config without an extension, such as
/// `.nycrc`, is YAML unless it starts with `{`. An invalid YAML source gives
/// the default value.
pub(super) fn read_data_config<R: Default + Send>(
    ast: &ParsedConfigAst<'_, '_>,
    mut read: impl for<'p, 'a> FnMut(&ParsedConfigAst<'p, 'a>) -> R + Send,
) -> R {
    let is_yaml = match ast.path.extension() {
        Some(extension) => extension == "yml" || extension == "yaml",
        None => !ast.source.trim_start().starts_with('{'),
    };
    if !is_yaml {
        return read(ast);
    }
    read_yaml_config(ast.source, ast.path, read).unwrap_or_default()
}

/// Read the YAML text `source` of the config file `path` through its JSON
/// form. Returns `None` for a source that is not valid YAML.
pub(super) fn read_yaml_config<R: Send>(
    source: &str,
    path: &Path,
    read: impl for<'p, 'a> FnMut(&ParsedConfigAst<'p, 'a>) -> R + Send,
) -> Option<R> {
    let json = yaml_config_as_json(source)?;
    Some(ParsedConfigAst::with(
        &json,
        &path.with_extension("json"),
        read,
    ))
}

/// Convert a YAML config to JSON text, so the JSON path of the config
/// extraction reads it. Returns `None` for a source that is not valid YAML.
fn yaml_config_as_json(source: &str) -> Option<String> {
    let document = fallow_config::yaml::parse(source).ok()?;
    Some(yaml_node_as_json(document.root()).to_string())
}

fn yaml_node_as_json(node: fallow_config::yaml::YamlNode<'_>) -> serde_json::Value {
    if let Some(mapping) = node.as_mapping() {
        return serde_json::Value::Object(
            mapping
                .iter()
                .filter_map(|(key, value)| {
                    Some((key.scalar_text()?.to_owned(), yaml_node_as_json(value)))
                })
                .collect(),
        );
    }
    if let Some(sequence) = node.as_sequence() {
        return serde_json::Value::Array(sequence.map(yaml_node_as_json).collect());
    }
    if let Some(flag) = node.as_bool() {
        return serde_json::Value::Bool(flag);
    }
    node.scalar_text().map_or(serde_json::Value::Null, |text| {
        serde_json::Value::String(text.to_owned())
    })
}

/// The directory of the config file, or `root` for a relative config path.
pub(super) fn config_dir<'a>(ast: &ParsedConfigAst<'a, '_>, root: &'a Path) -> &'a Path {
    ast.path
        .parent()
        .filter(|dir| dir.is_absolute())
        .unwrap_or(root)
}

/// Credit a module that a tool loads from `dir`: the local file that a path
/// names, or else the package.
pub(super) fn credit_module(result: &mut PluginResult, dir: &Path, module: &str) {
    if is_local_module_specifier(module) {
        push_local_module(result, dir, module);
    } else {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(module));
    }
}
