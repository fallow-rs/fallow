//! Files that a Nuxt module loads by convention from the directories of an app
//! and of its layers.
//!
//! Nuxt merges the config of each layer into the app. A layer can register a
//! module or set its options, and the module then reads the directories of the
//! app and of every layer.

use std::path::{Path, PathBuf};

use oxc_ast::ast::{ArrayExpressionElement, Expression, ObjectExpression, ObjectPropertyKind};

use super::super::nitro::manifests_above;
use super::super::{PathRule, UsedExportRule};
use super::layer_names::read_layer_config;
use super::{
    ENTRY_PATTERNS, NUXT_CONFIG_FILES, PluginResult, USED_EXPORTS_DEFAULT, USED_EXPORTS_SERVER_API,
    config_parser, default_nuxt_src_dir, extract_nuxt_modules, extract_nuxt_src_dir, hub,
    is_local_path, layers, mcp,
};

const DEFAULT_SERVER_DIR: &str = "server";

/// The config keys whose object Nuxt merges over the config in one environment.
const ENVIRONMENT_KEYS: &[&str] = &["$production", "$development", "$test"];

/// The absolute directories of one app or layer.
pub(super) struct LayerDirs {
    pub src_dir: PathBuf,
    /// Nuxt 3 has `server/` in the source directory, and Nuxt 4 has it in the
    /// root directory.
    pub server_dirs: Vec<PathBuf>,
}

/// The options that the configs of one app give to a module.
pub(super) struct ModuleOptions<T> {
    module: &'static str,
    config_key: &'static str,
    read: fn(&Expression<'_>) -> T,
    registered: bool,
    /// The options of the app, then those of its layers.
    options: Vec<T>,
    /// The options that apply in one environment only.
    environments: Vec<T>,
}

impl<T> ModuleOptions<T> {
    pub fn new(
        module: &'static str,
        config_key: &'static str,
        read: fn(&Expression<'_>) -> T,
    ) -> Self {
        Self {
            module,
            config_key,
            read,
            registered: false,
            options: Vec::new(),
            environments: Vec::new(),
        }
    }

    fn read_config(&mut self, ast: &config_parser::ParsedConfigAst<'_, '_>, root: &Path) {
        if !ast.source.contains(self.config_key) && !ast.source.contains(self.module) {
            return;
        }
        self.registered |= extract_nuxt_modules(ast)
            .iter()
            .any(|module| module == self.module);
        let mut can_be_unnamed = false;
        ast.visit_config_objects(|config, _| {
            // The inline options of a module win over its config key.
            self.options
                .extend(inline_options(config, self.module).map(self.read));
            let key = config_parser::find_property(config, self.config_key);
            can_be_unnamed |= key.is_some() && has_unnamed_module(config);
            self.options.extend(key.map(|key| (self.read)(&key.value)));
            for environment in environment_objects(config) {
                let key = config_parser::find_property(environment, self.config_key);
                self.environments
                    .extend(key.map(|key| (self.read)(&key.value)));
            }
        });
        if can_be_unnamed && !self.registered {
            let dir = ast.path.parent().unwrap_or(root);
            self.registered = manifests_above(dir, root)
                .any(|(_, manifest)| manifest.has_dependency(self.module));
        }
    }

    /// The options in the order of their priority: once for the config as it
    /// is, and once for each environment. Empty when no config registers the
    /// module.
    pub fn variants(&self) -> impl Iterator<Item = Vec<&T>> {
        let environments = self.environments.iter().map(Some);
        std::iter::once(None)
            .chain(environments)
            .filter(|_| self.registered)
            .map(|environment| environment.into_iter().chain(&self.options).collect())
    }
}

/// The options of each `[module, options]` entry in `modules`.
fn inline_options<'a>(
    config: &'a ObjectExpression<'a>,
    module: &'a str,
) -> impl Iterator<Item = &'a Expression<'a>> {
    config_parser::find_property(config, "modules")
        .and_then(|modules| config_parser::array_expression(&modules.value))
        .into_iter()
        .flat_map(|modules| &modules.elements)
        .filter_map(ArrayExpressionElement::as_expression)
        .filter_map(config_parser::array_expression)
        .filter_map(move |entry| {
            let mut parts = entry
                .elements
                .iter()
                .filter_map(ArrayExpressionElement::as_expression);
            let name = config_parser::expression_to_string(parts.next()?)?;
            parts.next().filter(|_| name == module)
        })
}

/// Whether `modules` has an entry without a static name, such as an imported
/// module.
fn has_unnamed_module(config: &ObjectExpression<'_>) -> bool {
    config_parser::property_expr(config, "modules")
        .and_then(config_parser::array_expression)
        .is_some_and(|modules| {
            modules.elements.iter().any(|entry| {
                let name = entry.as_expression().and_then(|entry| {
                    config_parser::array_expression(entry)
                        .map_or(Some(entry), |entry| entry.elements.first()?.as_expression())
                });
                name.and_then(config_parser::expression_to_string).is_none()
            })
        })
}

fn environment_objects<'a>(
    config: &'a ObjectExpression<'a>,
) -> impl Iterator<Item = &'a ObjectExpression<'a>> {
    let named = config_parser::property_object(config, "$env")
        .into_iter()
        .flat_map(|environments| &environments.properties)
        .filter_map(|property| match property {
            ObjectPropertyKind::ObjectProperty(property) => {
                config_parser::object_expression(&property.value)
            }
            ObjectPropertyKind::MethodProperty(_) | ObjectPropertyKind::SpreadProperty(_) => None,
        });
    ENVIRONMENT_KEYS
        .iter()
        .filter_map(|key| config_parser::property_object(config, key))
        .chain(named)
}

/// Add the files that the modules of the app load, and the convention files
/// of a server directory that `serverDir` moves.
pub(super) fn add_module_files(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let app_dir = ast.path.parent().unwrap_or(root);
    let mut mcp = mcp::options();
    let mut hub = hub::options();
    mcp.read_config(ast, root);
    hub.read_config(ast, root);
    let app = LayerDirs::read(ast, app_dir, root, None);
    if ast.string(&["serverDir"]).is_some() {
        add_server_files(result, &app.server_dirs, root);
    }

    let mut layers = vec![app];
    for dir in layer_roots(ast, app_dir) {
        read_dir_config(&dir, root, |ast| {
            mcp.read_config(ast, root);
            hub.read_config(ast, root);
            let layer = LayerDirs::read(ast, &dir, root, layers.first().map(|app| (app_dir, app)));
            layers.push(layer);
        });
    }
    for dir in package_layer_roots(ast, app_dir) {
        read_dir_config(&dir, root, |ast| {
            mcp.read_config(ast, root);
            hub.read_config(ast, root);
        });
    }

    mcp::add_entries(result, &mcp, &layers, app_dir, root);
    hub::add_entries(result, &hub, &layers, root);
}

/// Read the first config file in `dir`.
fn read_dir_config(
    dir: &Path,
    root: &Path,
    mut read: impl FnMut(&config_parser::ParsedConfigAst<'_, '_>) + Send,
) {
    NUXT_CONFIG_FILES
        .iter()
        .find_map(|file| read_layer_config(root, &dir.join(file), &mut read));
}

fn layer_roots(ast: &config_parser::ParsedConfigAst<'_, '_>, app_dir: &Path) -> Vec<PathBuf> {
    if ast.source.contains("extends")
        || crate::discover::project_read::is_probed_dir_if_cached(&app_dir.join("layers"))
    {
        layers::all_layer_roots(app_dir)
    } else {
        Vec::new()
    }
}

/// The installed copy of each package that `extends` names.
fn package_layer_roots(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    app_dir: &Path,
) -> Vec<PathBuf> {
    ast.string_array(&["extends"])
        .iter()
        .filter(|entry| !is_local_path(entry) && !entry.contains(':'))
        .filter_map(|entry| installed_package_dir(entry, app_dir))
        .collect()
}

/// The nearest `node_modules/<name>` above `app_dir`, as in Node resolution.
pub(super) fn installed_package_dir(entry: &str, app_dir: &Path) -> Option<PathBuf> {
    let name = crate::resolve::extract_package_name(entry);
    app_dir
        .ancestors()
        .map(|dir| dir.join("node_modules").join(&name))
        .find(|dir| crate::discover::project_read::is_probed_dir_if_cached(dir))
}

impl LayerDirs {
    /// The aliases in a config path start at the directories of the app that
    /// uses the layer.
    fn read(
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        dir: &Path,
        root: &Path,
        app: Option<(&Path, &Self)>,
    ) -> Self {
        let src_dir = extract_nuxt_src_dir(ast, root)
            .map_or_else(|| dir.join(default_nuxt_src_dir(dir)), |src| root.join(src));
        let server_dir = ast
            .string(&["serverDir"])
            .unwrap_or_else(|| DEFAULT_SERVER_DIR.to_string());
        let (alias_root, alias_src) = app.map_or((dir, src_dir.as_path()), |(root, app)| {
            (root, app.src_dir.as_path())
        });
        let aliased = [
            ("~~/", alias_root),
            ("@@/", alias_root),
            ("~/", alias_src),
            ("@/", alias_src),
        ]
        .into_iter()
        .find_map(|(alias, base)| Some(base.join(server_dir.strip_prefix(alias)?)));
        let mut server_dirs = aliased.map_or_else(
            || vec![dir.join(&server_dir), src_dir.join(&server_dir)],
            |dir| vec![dir],
        );
        server_dirs.dedup();
        Self {
            src_dir,
            server_dirs,
        }
    }
}

/// Add the files that Nitro scans in the server directories.
fn add_server_files(result: &mut PluginResult, server_dirs: &[PathBuf], root: &Path) {
    for dir in server_dirs {
        for files in ENTRY_PATTERNS
            .iter()
            .filter_map(|pattern| pattern.strip_prefix("server/"))
        {
            let exports = if files.starts_with("api/") {
                USED_EXPORTS_SERVER_API
            } else if files.starts_with("utils/") {
                &[]
            } else {
                USED_EXPORTS_DEFAULT
            };
            add_files(result, root, dir, files, &[], exports);
        }
    }
}

/// Make the files in `dir` that match `files` entry points, and credit
/// `exports` of each one.
pub(super) fn add_files(
    result: &mut PluginResult,
    root: &Path,
    dir: &Path,
    files: &str,
    excluded: &[String],
    exports: &[&str],
) {
    let dir = config_parser::lexical_normalize(dir);
    let (base, parent_relative) = match dir.strip_prefix(root) {
        Ok(relative) => (config_parser::path_to_config_string(relative), false),
        Err(_) => match config_parser::parent_relative_path(&dir, root) {
            Some(relative) => (relative, true),
            None => return,
        },
    };
    let base = globset::escape(&base);
    let in_dir = |files: &str| {
        if base.is_empty() {
            files.to_string()
        } else {
            format!("{base}/{files}")
        }
    };
    let mut rule = PathRule::new(in_dir(files))
        .with_excluded_globs(excluded.iter().map(|files| in_dir(files)));
    rule.parent_relative = parent_relative;
    if result.entry_patterns.contains(&rule) {
        return;
    }
    if !exports.is_empty() {
        result.used_exports.push(UsedExportRule {
            path: rule.clone(),
            exports: exports.iter().map(ToString::to_string).collect(),
        });
    }
    result.entry_patterns.push(rule);
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::add_server_files;
    use crate::plugins::PluginResult;

    #[test]
    fn server_dir_keeps_utils_without_restricting_exports_to_default() {
        let root = Path::new("/proj");
        let mut result = PluginResult::default();
        add_server_files(&mut result, &[PathBuf::from("/proj/server")], root);

        assert!(
            result
                .entry_patterns
                .iter()
                .any(|rule| rule.pattern == "server/utils/**/*.{ts,js}")
        );
        assert!(
            !result
                .used_exports
                .iter()
                .any(|rule| rule.path.pattern == "server/utils/**/*.{ts,js}")
        );
    }
}
