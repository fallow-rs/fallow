//! Modules that a tool config names in a string: a local file or a package.

use std::path::{Path, PathBuf};

use super::PluginResult;
use super::config_parser::{self, ParsedConfigAst, is_inside_root};
use super::installed_packages::declared_dependencies;
use super::module_request::{is_local_module_specifier, push_local_module};
use crate::discover::project_read::{config_project_root, read_project_file};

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
    Some(read_source(&json, &path.with_extension("json"), read))
}

/// Read the config file `path` that another config or a manifest names.
/// Returns `None` for a file outside `root` or a file that does not load.
pub(super) fn read_named_config<R: Send>(
    path: &Path,
    root: &Path,
    read: impl for<'p, 'a> FnMut(&ParsedConfigAst<'p, 'a>) -> R + Send,
) -> Option<R> {
    if !is_inside_root(path, root) {
        return None;
    }
    let source = read_project_file(root, path)?;
    Some(read_source(&source, path, read))
}

fn read_source<R: Send>(
    source: &str,
    path: &Path,
    read: impl for<'p, 'a> FnMut(&ParsedConfigAst<'p, 'a>) -> R + Send,
) -> R {
    ParsedConfigAst::with(source, path, read)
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

/// The modules that the top-level `keys` name. A value is a string, a list, or
/// a list with `[name, options]` tuples. The strings of an object are options,
/// so an object names no module.
pub(super) fn named_modules(ast: &ParsedConfigAst<'_, '_>, keys: &[&str]) -> Vec<String> {
    read_data_config(ast, |ast| {
        keys.iter()
            .filter(|key| ast.object_keys(&[key]).is_empty())
            .flat_map(|key| ast.shallow_strings(key))
            .collect()
    })
}

/// Whether a colon in `raw` marks a scheme, such as `npm:`, and not the drive
/// of an absolute Windows path.
pub(super) fn has_scheme(raw: &str) -> bool {
    raw.contains(':') && !Path::new(raw).is_absolute()
}

/// `raw`, which is relative to the directory of `config_path`, relative to
/// `root`. A path in a sibling package keeps its leading `../` segments.
pub(super) fn path_from_root(
    raw: impl AsRef<Path>,
    config_path: &Path,
    root: &Path,
) -> Option<String> {
    let raw = raw.as_ref();
    if let Some(outside) = project_path_outside(raw, root) {
        return Some(outside);
    }
    if let Some(inside) = config_parser::normalize_config_path(raw, config_path, root) {
        return Some(inside);
    }
    let text = config_parser::path_to_config_string(raw);
    if text.starts_with('/') || raw.is_absolute() {
        return None;
    }
    config_parser::parent_relative_config_path(&text, config_path, root).or_else(|| {
        // The base directory itself can be outside `root`, so a path without
        // `../` segments can name a file of a sibling package.
        let directory = config_path.parent().filter(|dir| dir.is_absolute())?;
        config_parser::parent_relative_path(&directory.join(raw), root)
    })
}

/// An absolute `path` that is in the project but not below `root`, with leading
/// `../` segments. `None` for any other path.
pub(super) fn project_path_outside(path: &Path, root: &Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let path = config_parser::lexical_normalize(path);
    if path.starts_with(root) || !path.starts_with(config_project_root(root)) {
        return None;
    }
    config_parser::parent_relative_path(&path, root)
}

/// The directory `raw`, which is relative to the directory of `config_path`,
/// relative to `root`. A directory above `root` or in a sibling package keeps
/// its leading `../` segments.
pub(super) fn directory_from_root(raw: &Path, config_path: &Path, root: &Path) -> Option<PathBuf> {
    if let Some(inside) = config_parser::normalize_filesystem_alias_target(raw, config_path, root) {
        return Some(PathBuf::from(inside));
    }
    let base = config_path.parent().unwrap_or(root);
    let directory = config_parser::lexical_normalize(&base.join(raw));
    if !directory.starts_with(config_project_root(root)) {
        return None;
    }
    let mut climbs = PathBuf::new();
    for ancestor in root.ancestors() {
        if let Ok(rest) = directory.strip_prefix(ancestor) {
            return Some(climbs.join(rest));
        }
        climbs.push("..");
    }
    None
}

/// The directory of the config file, or `root` for a relative config path.
pub(super) fn config_dir<'a>(ast: &ParsedConfigAst<'a, '_>, root: &'a Path) -> &'a Path {
    ast.path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty() && (dir.is_absolute() || dir.starts_with(root)))
        .unwrap_or(root)
}

/// The directory of the config file when it is below `root`, or else `root`. A
/// package can use a config in a directory above it.
pub(super) fn tool_dir<'a>(ast: &ParsedConfigAst<'a, '_>, root: &'a Path) -> &'a Path {
    Some(config_dir(ast, root))
        .filter(|dir| dir.starts_with(root))
        .unwrap_or(root)
}

/// The package that the config file belongs to: the nearest directory at or
/// above it with a `package.json`, up to `root`. The root run also reads the
/// configs of nested packages, and a tool resolves names from its own package.
pub(super) fn package_dir<'a>(ast: &ParsedConfigAst<'a, '_>, root: &'a Path) -> &'a Path {
    config_dir(ast, root)
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| {
            crate::discover::project_read::is_probed_file_if_cached(&dir.join("package.json"))
        })
        .unwrap_or(root)
}

/// The packages that the package of the config file declares, and those of each
/// manifest above it up to the project root.
pub(super) fn reachable_dependencies(ast: &ParsedConfigAst<'_, '_>, root: &Path) -> Vec<String> {
    let project_root = config_project_root(root);
    package_dir(ast, root)
        .ancestors()
        .take_while(|dir| dir.starts_with(&project_root))
        .flat_map(|dir| declared_dependencies(dir, &project_root))
        .collect()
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

/// Credit packages and local script files invoked by one shell command string
/// executed in `cwd`.
pub(super) fn credit_shell_command(command: &str, cwd: &Path, result: &mut PluginResult) {
    let analysis = crate::scripts::analyze_command(command, cwd, &rustc_hash::FxHashMap::default());
    result
        .referenced_dependencies
        .extend(analysis.used_packages);
    for file in analysis.config_files.iter().chain(&analysis.entry_files) {
        let path = super::config_parser::lexical_normalize(&cwd.join(file));
        if !result.setup_files.contains(&path) {
            result.setup_files.push(path);
        }
    }
}

/// Node.js options whose value is a module that Node.js loads.
const NODE_MODULE_OPTIONS: &[&str] = &["r", "require", "import", "loader", "experimental-loader"];

/// The modules that Node.js options load. A value follows its option after a
/// `=`, or it is the next item, as in `["--import", "tsx"]`. The leading dashes
/// are optional.
pub(super) fn node_option_modules(options: &[String]) -> Vec<&str> {
    let mut modules = Vec::new();
    let mut options = options.iter();
    while let Some(option) = options.next() {
        let option = option.trim_start_matches('-');
        let (name, value) = option
            .split_once('=')
            .map_or((option, None), |(name, value)| (name, Some(value)));
        if NODE_MODULE_OPTIONS.contains(&name)
            && let Some(value) = value.or_else(|| options.next().map(String::as_str))
            && !value.trim().is_empty()
        {
            modules.push(value.trim());
        }
    }
    modules
}
