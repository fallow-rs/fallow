//! Webpack bundler plugin.
//!
//! Detects Webpack projects and marks conventional entry points and config files.
//! Parses webpack config to extract entry points, plugin dependencies, loader
//! packages from module.rules, and external dependencies.

use std::path::{Component, Path, PathBuf};

use oxc_ast::ast::{BindingPattern, Expression, ImportDeclarationSpecifier, Program, Statement};

use super::config_modules::directory_from_root;
use super::config_parser;
use super::module_request::{is_local_module_specifier, resolve_local_module};
use super::webpack_config_imports::{Link, config_imports};
use super::{Plugin, PluginResult};
use crate::discover::project_read::read_project_file;

#[path = "webpack_provide_plugin.rs"]
pub(super) mod provide_plugin;

/// Webpack config files. A project that keeps one config per target commonly
/// puts them in a config directory with the target in the name, such as
/// `config/webpack.client.js`. The same directory often holds helper modules,
/// such as `config/webpack.paths.js`, so a file there counts as a config only
/// when [`exports_webpack_config`] accepts it. `webpack-cli` also searches the
/// `.webpack` directory.
const CONFIG_PATTERNS: &[&str] = &[
    "webpack.config.{ts,js,mjs,cjs,mts,cts}",
    "webpack.*.config.{ts,js,mjs,cjs,mts,cts}",
    "config/webpack.*.{ts,js,mjs,cjs,mts,cts}",
    "build/webpack.*.{ts,js,mjs,cjs,mts,cts}",
    "webpack/webpack.*.{ts,js,mjs,cjs,mts,cts}",
    ".webpack/webpack.config.{ts,js,mjs,cjs,mts,cts}",
    ".webpack/webpackfile.{ts,js,mjs,cjs,mts,cts}",
];

/// The configs that need no check of their exports.
const ALWAYS_USED: &[&str] = &[
    "webpack.config.{ts,js,mjs,cjs,mts,cts}",
    "webpack.*.config.{ts,js,mjs,cjs,mts,cts}",
    ".webpack/webpack.config.{ts,js,mjs,cjs,mts,cts}",
    ".webpack/webpackfile.{ts,js,mjs,cjs,mts,cts}",
];

/// Directories that hold webpack configs one level below the package root.
const CONFIG_DIRECTORIES: &[&str] = &["config", "build", "webpack", ".webpack"];

/// Top-level keys of a webpack configuration object. A helper module exports
/// none of them.
const CONFIG_KEYS: &[&str] = &[
    "amd",
    "bail",
    "cache",
    "context",
    "devServer",
    "devtool",
    "entry",
    "experiments",
    "externals",
    "externalsPresets",
    "externalsType",
    "ignoreWarnings",
    "infrastructureLogging",
    "loader",
    "mode",
    "module",
    "node",
    "optimization",
    "output",
    "parallelism",
    "performance",
    "plugins",
    "profile",
    "recordsPath",
    "resolve",
    "resolveLoader",
    "snapshot",
    "stats",
    "target",
    "watch",
    "watchOptions",
];

define_plugin!(
    struct WebpackPlugin => "webpack",
    enablers: &["webpack"],
    entry_patterns: &["src/index.{ts,tsx,js,jsx}"],
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: &[
        "webpack",
        "webpack-cli",
        "webpack-dev-server",
        "html-webpack-plugin",
    ],
    script_config_binaries: &["webpack", "webpack-cli", "webpack-dev-server"],
    config_base: super::registry::ConfigBase::WorkingDirectory,
    resolve_config(ast, root) {
        read_discovered_config(ast, root, root)
    },
    resolve_config_in_project(ast, root, project_root) {
        read_discovered_config(ast, root, project_root)
    },
    resolve_script_config(ast, root, project_root) {
        // The script proves that webpack loads the file, so neither the name
        // nor the directory matters. The script runs in the package root.
        read_config_tree(ast, root, project_root, Some(PathBuf::new()))
    },
);

/// Read a config that the name and the directory of the file identify.
fn read_discovered_config(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    project_root: &Path,
) -> PluginResult {
    let config_path = ast.path;
    let package_dir = config_directory_package(config_path, root);
    let check_export = package_dir.is_some() && is_directory_config_name(config_path);
    if !check_export && package_dir.is_some() && is_in_output_directory(config_path) {
        return PluginResult::default();
    }
    if check_export && !ast.query(exports_webpack_config).unwrap_or(false) {
        return PluginResult::default();
    }
    let package_dir = package_dir.or_else(|| {
        let directory = config_path.strip_prefix(root).ok()?.parent()?;
        Some(directory.to_path_buf())
    });
    let mut result = read_config_tree(ast, root, project_root, package_dir);
    if check_export {
        credit_directory_config(&mut result, config_path, root);
    }
    result
}

fn read_config_tree(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    project_root: &Path,
    package_dir: Option<PathBuf>,
) -> PluginResult {
    ast.query(|ast| {
        let mut result = PluginResult::default();
        ConfigTree {
            root,
            project_root,
            package_dir,
            seen: Vec::new(),
        }
        .read(&mut result, ast, &Context::WorkingDirectory);
        result
    })
    .unwrap_or_default()
}

/// The limit for the files that one config is built from.
const MAX_TREE_FILES: usize = 32;

/// One file of a configuration that several files build.
struct TreeFile {
    path: PathBuf,
    source: String,
    /// The `context` that each config object of the file sets.
    contexts: Vec<Context>,
}

impl TreeFile {
    fn query<T: Send>(
        &self,
        mut read: impl FnMut(&config_parser::ParsedConfigAst<'_, '_>) -> T + Send,
    ) -> Option<T> {
        config_parser::ParsedConfigAst::with(&self.source, &self.path, |ast| ast.query(&mut read))
    }
}

/// The base directory of the relative entries of a config.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Context {
    /// No file sets `context`, so webpack uses its working directory.
    WorkingDirectory,
    /// The value is not static, or two files set different values.
    Unknown,
    /// A directory relative to the project root.
    Directory(PathBuf),
}

impl Context {
    fn declared(base: config_parser::DeclaredBase, config: ConfigFile<'_>) -> Self {
        match base {
            config_parser::DeclaredBase::Missing => Self::WorkingDirectory,
            config_parser::DeclaredBase::Unread => Self::Unknown,
            config_parser::DeclaredBase::Path(path) => {
                directory_from_root(&path, config.path, config.root)
                    .map_or(Self::Unknown, Self::Directory)
            }
        }
    }

    /// The one value that `contexts` agree on.
    fn shared<'a>(contexts: impl Iterator<Item = &'a Self>) -> Self {
        let mut declared = contexts.filter(|context| **context != Self::WorkingDirectory);
        let Some(first) = declared.next() else {
            return Self::WorkingDirectory;
        };
        if declared.all(|context| context == first) {
            first.clone()
        } else {
            Self::Unknown
        }
    }
}

/// Reads a config that webpack loads, and the local files that it is built
/// from. The webpack production guide merges `webpack.common.js` into
/// `webpack.prod.js`: the name of such a file does not show that webpack loads
/// it, but the merge does.
struct ConfigTree<'a> {
    /// The package root, which is the working directory of webpack.
    root: &'a Path,
    /// The root of the whole project, which can hold a shared config.
    project_root: &'a Path,
    /// The directory that Module Federation targets resolve against without a
    /// `context`, relative to `root`.
    package_dir: Option<PathBuf>,
    seen: Vec<PathBuf>,
}

impl ConfigTree<'_> {
    /// Read `ast` and the files that become part of its configuration. `outer`
    /// is the context of the array element that holds this configuration.
    fn read(
        &mut self,
        result: &mut PluginResult,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        outer: &Context,
    ) {
        self.seen.push(ast.path.to_path_buf());
        let own_contexts = self.contexts(ast);
        let mut parts = Vec::new();
        let mut elements = Vec::new();
        self.collect(ast, &mut parts, &mut elements);

        let inherited =
            Context::shared(parts.iter().flat_map(|file| &file.contexts).chain([outer]));
        self.read_file(result, ast, &inherited, ContextWinner::OwnFile);
        for (index, file) in parts.iter().enumerate() {
            let others = parts
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .flat_map(|(_, other)| &other.contexts);
            let inherited = Context::shared(own_contexts.iter().chain(others).chain([outer]));
            result.setup_files.push(file.path.clone());
            file.query(|ast| self.read_file(result, ast, &inherited, ContextWinner::LastMerged));
        }
        for (file, outer) in elements {
            result.setup_files.push(file.path.clone());
            file.query(|ast| self.read(result, ast, &outer));
        }
    }

    /// Collect the files that are part of the configuration of `ast`, and the
    /// files that belong to the elements of an exported array.
    fn collect(
        &mut self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        parts: &mut Vec<TreeFile>,
        elements: &mut Vec<(TreeFile, Context)>,
    ) {
        let Some(dir) = ast.path.parent() else {
            return;
        };
        for (specifier, link) in config_imports(ast) {
            if !is_local_module_specifier(&specifier) || self.seen.len() >= MAX_TREE_FILES {
                continue;
            }
            let path = resolve_local_module(dir, &specifier);
            if self.seen.contains(&path) {
                continue;
            }
            let Some(source) = read_project_file(self.project_root, &path) else {
                continue;
            };
            self.seen.push(path.clone());
            let mut file = TreeFile {
                path,
                source,
                contexts: Vec::new(),
            };
            match link {
                Link::Merged => {
                    // The place of the file in the list does not matter,
                    // because the contexts of all files count.
                    let contexts = file.query(|ast| {
                        self.collect(ast, parts, elements);
                        self.contexts(ast)
                    });
                    file.contexts = contexts.unwrap_or_default();
                    parts.push(file);
                }
                Link::Element => elements.push((file, Context::WorkingDirectory)),
                // The element can set a `context` next to this file.
                Link::PartOfElement => {
                    let outer = if self
                        .contexts(ast)
                        .iter()
                        .all(|context| *context == Context::WorkingDirectory)
                    {
                        Context::WorkingDirectory
                    } else {
                        Context::Unknown
                    };
                    elements.push((file, outer));
                }
            }
        }
    }

    fn contexts(&self, ast: &config_parser::ParsedConfigAst<'_, '_>) -> Vec<Context> {
        let config = ConfigFile {
            path: ast.path,
            root: self.root,
        };
        ast.each_config_entries(&["entry"], "context")
            .into_iter()
            .map(|(_, base)| Context::declared(base, config))
            .collect()
    }

    /// Credit the entries, plugins, loaders and aliases of one file.
    fn read_file(
        &self,
        result: &mut PluginResult,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        inherited: &Context,
        winner: ContextWinner,
    ) {
        let root = self.root;
        for import in ast.imports() {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(&import));
        }

        let context = apply_config_entries(
            result,
            ConfigFile {
                path: ast.path,
                root,
            },
            ast.each_config_entries(&["entry"], "context"),
            inherited,
            winner,
        );

        super::module_federation::apply_bundler_options(
            result,
            ast,
            root,
            super::module_federation::FederationBase {
                context: context.as_deref(),
                package_dir: self.package_dir.as_deref(),
            },
            "webpack",
        );

        push_path_aliases(result, ast, root, &["resolve", "alias"]);

        let requires = ast.each_config_require_strings("plugins");
        let externals = ast.each_config_shallow_strings("externals");
        for dep in requires.into_iter().chain(externals) {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(&dep));
        }

        add_webpack_loaders(ast, result);
        provide_plugin::add_provided_modules(result, ast, root);
    }
}

/// Which `context` applies when a file and another file of the same
/// configuration set different values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContextWinner {
    /// The value of the file itself.
    OwnFile,
    /// The value of the file that the merge reads last. The order is not read,
    /// so the relative entries get no credit.
    LastMerged,
}

/// Extract loader package names from webpack `module.rules` config, in each
/// config of a multi-config export.
///
/// Handles common patterns:
/// - `{ loader: 'ts-loader' }`
/// - `{ use: ['style-loader', 'css-loader'] }`
/// - `{ use: [{ loader: 'css-loader', options: {} }] }`
/// - `{ oneOf: [...rules] }`
pub(super) fn add_webpack_loaders(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    result: &mut PluginResult,
) {
    let mut loaders = Vec::new();
    ast.read(|program| {
        for config in config_parser::find_config_objects(program) {
            if let Some(rules) = config_parser::get_nested_expression(config, &["module", "rules"])
            {
                super::webpack_rules::collect_rules(rules, &mut loaders);
            }
        }
        Some(())
    });
    for loader in &loaders {
        super::webpack_rules::credit_loader_package(result, loader);
    }
}

/// A config file and the project root it sits under.
#[derive(Clone, Copy)]
pub(super) struct ConfigFile<'a> {
    pub path: &'a Path,
    pub root: &'a Path,
}

/// Register the entries of a webpack-compatible config, resolved against the
/// base directory option the config declares.
///
/// Webpack and rspack name the base directory `context`, and rsbuild names it
/// `root`. A relative entry resolves against it, not against the config file.
/// In a multi-config export, each config resolves its entries against its own
/// base directory.
///
/// Returns the project-relative base directory that all configs share, so the
/// Module Federation reader can resolve `exposes` targets the same way. The
/// Federation reader reads the plugin calls of the whole file and does not
/// know which config holds a call. When the configs declare different base
/// directories, this returns `None`, and the reader resolves `exposes`
/// against the config directory.
pub(super) fn apply_entries(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    config: ConfigFile<'_>,
    entry_key: &[&str],
    base_key: &str,
) -> Option<PathBuf> {
    let entries = ast.each_config_entries(entry_key, base_key);
    apply_config_entries(
        result,
        config,
        entries,
        &Context::WorkingDirectory,
        ContextWinner::OwnFile,
    )
}

/// Register the entries of each config object of one file. `inherited` is the
/// base directory that the other files of the same configuration set.
fn apply_config_entries(
    result: &mut PluginResult,
    config: ConfigFile<'_>,
    configs: Vec<(Vec<String>, config_parser::DeclaredBase)>,
    inherited: &Context,
    winner: ContextWinner,
) -> Option<PathBuf> {
    let ConfigFile { path, root } = config;
    let mut bases = Vec::new();
    for (mut entries, declared) in configs {
        let own = Context::declared(declared, config);
        let base = match (&own, inherited) {
            (Context::WorkingDirectory, inherited) => inherited,
            (own, Context::WorkingDirectory) => own,
            (own, inherited) if own == inherited || winner == ContextWinner::OwnFile => own,
            _ => &Context::Unknown,
        };
        let base = match base {
            Context::Directory(base) => Some(base.clone()),
            Context::WorkingDirectory => None,
            Context::Unknown => {
                // An unread `context` of the file itself most often names the
                // package root. Another file gives no such hint.
                if own != Context::Unknown {
                    entries.retain(|entry| !is_relative_request(entry));
                }
                None
            }
        };
        result.extend_entry_patterns_or_dependencies(entries, |entry| {
            normalize_context_entry(&entry, base.as_deref(), path, root)
        });
        bases.push(base);
    }
    shared_base(bases)
}

/// The one base directory of all configs, or `None` when the configs declare
/// different base directories.
fn shared_base(bases: Vec<Option<PathBuf>>) -> Option<PathBuf> {
    let mut bases = bases.into_iter();
    let first = bases.next()??;
    bases
        .all(|base| base.as_ref() == Some(&first))
        .then_some(first)
}

/// The project-relative package directory of a config that sits in a config
/// directory, such as `apps/web` for `apps/web/config/webpack.client.js`.
///
/// Webpack resolves `exposes` targets against its working directory when a
/// config sets no `context`, and a script runs a config in a config directory
/// from the package root.
fn config_directory_package(config_path: &Path, root: &Path) -> Option<PathBuf> {
    let relative = config_path.strip_prefix(root).ok()?;
    let directory = relative.parent()?;
    let name = directory.file_name()?.to_str()?;
    if !CONFIG_DIRECTORIES.contains(&name) {
        return None;
    }
    directory.parent().map(Path::to_path_buf)
}

/// Register the `resolve.alias` entries of each config as path aliases.
///
/// A trailing `$` marks an exact-match key, such as `react$`. The key does not
/// match a subpath, such as `react/jsx-runtime`. A wildcard key, such as
/// `@app/*`, matches each path below the directory. Rspack and Rsbuild read the
/// same format, Rsbuild also at `source.alias`.
pub(super) fn push_path_aliases(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    alias_path: &[&str],
) {
    let config_path = ast.path;
    for (find, replacement, is_bare) in ast.each_config_path_aliases(alias_path) {
        let replacement_str = config_parser::path_to_config_string(&replacement);
        if is_bare
            && super::alias_replacement::credit_package_alias(
                result,
                &find,
                &replacement_str,
                config_path,
                root,
            )
        {
            continue;
        }
        let wildcard = super::alias_replacement::split_directory_wildcard(&find, &replacement_str);
        let target = wildcard.map_or(replacement_str.as_str(), |(_, directory)| directory);
        let Some(normalized) = directory_from_root(Path::new(target), config_path, root)
            .map(|directory| config_parser::path_to_config_string(&directory))
            .or_else(|| config_parser::parent_relative_config_path(target, config_path, root))
        else {
            continue;
        };
        if let Some((prefix, _)) = wildcard {
            result.path_aliases.push((prefix.to_owned(), normalized));
        } else {
            super::alias_replacement::push_path_alias(result, &find, normalized, config_path, root);
        }
    }
}

/// Credit a config that its export identifies.
///
/// A root config name is a config, except in `build/`: that directory holds
/// build output, so a `webpack.config.js` there can be compiled or stale. A
/// `webpack.<target>` name is a config only when [`exports_webpack_config`]
/// accepts it. `always_used` covers root names only, so the accepted file is
/// credited here, at any depth.
fn credit_directory_config(result: &mut PluginResult, config_path: &Path, root: &Path) {
    if let Ok(relative) = config_path.strip_prefix(root) {
        result
            .always_used_files
            .push(globset::escape(&config_parser::path_to_config_string(
                relative,
            )));
    }
}

/// The config directory that also holds build output.
const OUTPUT_DIRECTORY: &str = "build";

fn is_in_output_directory(config_path: &Path) -> bool {
    config_path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == OUTPUT_DIRECTORY)
}

/// Whether a file name has the config directory form `webpack.<target>.<ext>`
/// rather than a root config name, which is always a config.
fn is_directory_config_name(config_path: &Path) -> bool {
    config_path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.starts_with("webpack.")
                && !name.starts_with("webpack.config.")
                && !name.contains(".config.")
        })
}

/// Whether a module exports a webpack configuration: an object with at least
/// one webpack config key (also from a function that returns one or an array
/// of them), an array of configurations, or a `webpack-merge` call such as
/// `merge(common, { ... })`.
fn exports_webpack_config(ast: &config_parser::ParsedConfigAst<'_, '_>) -> bool {
    ast.read(|program| {
        let declares_key = config_parser::find_config_objects(program)
            .into_iter()
            .any(|object| {
                CONFIG_KEYS
                    .iter()
                    .any(|key| config_parser::property_expr(object, key).is_some())
            });
        if declares_key {
            return Some(true);
        }
        let exported = config_parser::find_module_export_expression(program)?;
        Some(match exported {
            Expression::ArrayExpression(_) => true,
            Expression::CallExpression(call) => {
                is_merge_callee(&call.callee, &webpack_merge_bindings(program))
            }
            _ => false,
        })
    })
    .unwrap_or(false)
}

/// The `webpack-merge` functions that combine configurations.
const MERGE_FUNCTIONS: &[&str] = &["merge", "mergeWithCustomize", "mergeWithRules"];

/// The package that exports [`MERGE_FUNCTIONS`].
const WEBPACK_MERGE: &str = "webpack-merge";

/// Whether a callee is a `webpack-merge` function: `merge(...)`, a curried
/// `mergeWithCustomize({ ... })(...)`, a member of the imported package such
/// as `webpackMerge.merge(...)`, or the default import called directly.
pub(super) fn is_merge_callee(callee: &Expression<'_>, package_bindings: &[String]) -> bool {
    match callee {
        Expression::Identifier(identifier) => {
            let name = identifier.name.as_str();
            MERGE_FUNCTIONS.contains(&name)
                || package_bindings.iter().any(|binding| binding == name)
        }
        Expression::StaticMemberExpression(member) => {
            MERGE_FUNCTIONS.contains(&member.property.name.as_str())
                && matches!(&member.object, Expression::Identifier(object)
                    if package_bindings.iter().any(|binding| binding == object.name.as_str()))
        }
        Expression::CallExpression(call) => is_merge_callee(&call.callee, package_bindings),
        _ => false,
    }
}

/// Local names bound to the whole `webpack-merge` module: a default or
/// namespace import, or `const name = require("webpack-merge")`.
pub(super) fn webpack_merge_bindings(program: &Program<'_>) -> Vec<String> {
    let mut bindings = Vec::new();
    for statement in &program.body {
        match statement {
            Statement::ImportDeclaration(import) if import.source.value == WEBPACK_MERGE => {
                for specifier in import.specifiers.iter().flatten() {
                    match specifier {
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                            bindings.push(default.local.name.to_string());
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) => {
                            bindings.push(namespace.local.name.to_string());
                        }
                        ImportDeclarationSpecifier::ImportSpecifier(_) => {}
                    }
                }
            }
            Statement::VariableDeclaration(declaration) => {
                for declarator in &declaration.declarations {
                    if let BindingPattern::BindingIdentifier(identifier) = &declarator.id
                        && let Some(Expression::CallExpression(call)) = &declarator.init
                        && config_parser::is_require_call(call)
                        && config_parser::get_require_source(call).as_deref() == Some(WEBPACK_MERGE)
                    {
                        bindings.push(identifier.name.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    bindings
}

fn normalize_context_entry(
    entry: &str,
    context: Option<&Path>,
    config_path: &Path,
    root: &Path,
) -> String {
    let entry_path = config_parser::path_from_config_string(entry);
    if entry.starts_with('/') || entry_path.is_absolute() {
        return config_parser::normalize_filesystem_config_path(entry, config_path, root)
            .unwrap_or_else(|| entry.to_string());
    }
    match context {
        Some(context) if is_relative_request(entry) => {
            normalize_project_relative_join(context, &entry_path)
        }
        _ => entry.to_string(),
    }
}

fn is_relative_request(entry: &str) -> bool {
    ["./", "../", ".\\", "..\\"]
        .iter()
        .any(|prefix| entry.starts_with(prefix))
}

/// `child` joined to `base`. A base above the package keeps the leading `../`
/// segments that the join does not resolve.
fn normalize_project_relative_join(base: &Path, child: &Path) -> String {
    let mut joined = PathBuf::new();
    for component in base.join(child).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if joined.file_name().is_some() => {
                joined.pop();
            }
            component => joined.push(component),
        }
    }
    config_parser::path_to_config_string(&joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_config_entry_string() {
        let source = r#"module.exports = { entry: "./src/app.js" };"#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(result.entry_patterns, vec!["src/app.js"]);
    }

    #[test]
    fn resolve_config_entry_descriptor() {
        let source = r#"
            module.exports = {
                entry: {
                    app: { import: "./src/app.js", filename: "pages/app.js" },
                    admin: { import: ["./src/admin-polyfill.js", "./src/admin.js"] },
                    shared: ["react", "react-dom"],
                },
            };
        "#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(
            result.entry_patterns,
            vec!["src/app.js", "src/admin-polyfill.js", "src/admin.js"]
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"react".to_string()));
        assert!(deps.contains(&"react-dom".to_string()));
    }

    #[test]
    fn resolve_config_entry_module_request_keeps_its_resource_query_out_of_the_package() {
        let source = r#"
            module.exports = {
                entry: [
                    "webpack-hot-middleware/client?reload=true",
                    "react-hot-loader/patch",
                    "./src/index.ts",
                ],
            };
        "#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(result.entry_patterns, vec!["src/index.ts"]);
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"webpack-hot-middleware".to_string()));
        assert!(deps.contains(&"react-hot-loader".to_string()));
    }

    #[test]
    fn resolve_config_keeps_glob_shaped_entries_as_patterns() {
        let source = r#"
            module.exports = {
                entry: [
                    "src/glob-like/**",
                    "src/pages/*.entry.ts",
                    "src/{a,b}/main",
                    "src/pag?.ts",
                    "src/pag?/main",
                ],
            };
        "#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(
            result.entry_patterns,
            vec![
                "src/glob-like/**",
                "src/pages/*.entry.ts",
                "src/{a,b}/main",
                "src/pag?.ts",
                "src/pag?/main",
            ]
        );
        assert!(result.referenced_dependencies.is_empty());
    }

    #[test]
    fn resolve_config_keeps_relative_and_absolute_entries_as_patterns() {
        let source = r#"
            module.exports = {
                entry: ["./src/relative.js", "src/bare.js", "/src/absolute.js"],
            };
        "#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(
            result.entry_patterns,
            vec!["src/relative.js", "src/bare.js", "/src/absolute.js"]
        );
        assert!(result.referenced_dependencies.is_empty());
    }

    /// Issue #2806: webpack reads a leading `/` as a filesystem path, so an
    /// alias or a context entry outside the project is not read as a project
    /// path.
    #[test]
    fn resolve_config_reads_a_leading_slash_as_a_filesystem_path() {
        let root = std::env::temp_dir().join("fallow-2806-webpack");
        let project = config_parser::path_to_config_string(&root);
        let source = format!(
            r#"
            module.exports = {{
                context: "{project}/app",
                entry: ["./main.ts", "/src/absolute.js", "{project}/app/admin.ts"],
                resolve: {{
                    alias: {{
                        "@outside": "/src/absolute",
                        "@inside": "{project}/src/inside",
                    }},
                }},
            }};
        "#
        );
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(&root.join("webpack.config.js"), &source, &root);

        assert_eq!(
            result.path_aliases,
            vec![("@inside".to_string(), "src/inside".to_string())]
        );
        assert_eq!(
            result.entry_patterns,
            vec!["app/main.ts", "/src/absolute.js", "app/admin.ts"]
        );
    }

    #[test]
    fn resolve_config_context_roots_relative_entries() {
        let source = r#"
            const path = require("path");

            module.exports = {
                context: path.resolve(__dirname, "app"),
                entry: {
                    main: { import: "./main.ts" },
                    admin: ["./admin-polyfill.ts", "./admin.ts"],
                    shared: ["react", "react-dom"],
                },
            };
        "#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(
            result.entry_patterns,
            vec!["app/main.ts", "app/admin-polyfill.ts", "app/admin.ts"]
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"react".to_string()));
        assert!(deps.contains(&"react-dom".to_string()));
    }

    #[test]
    fn resolve_config_context_normalizes_mixed_separator_entries() {
        let source = r#"
            module.exports = {
                context: "./app/features",
                entry: {
                    main: ".\\dashboard\\main.ts",
                    shared: "../shared/index.ts",
                },
            };
        "#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(
            result.entry_patterns,
            vec!["app/features/dashboard/main.ts", "app/shared/index.ts"]
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .all(|entry| !entry.contains('\\')),
            "entry patterns should use forward slashes: {:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn resolve_config_loaders() {
        let source = r"
            module.exports = {
                module: {
                    rules: [
                        { test: /\.tsx?$/, loader: 'ts-loader' },
                        { test: /\.css$/, use: ['style-loader', 'css-loader'] },
                        { test: /\.scss$/, use: [
                            'style-loader',
                            { loader: 'css-loader', options: { modules: true } },
                            'sass-loader'
                        ]}
                    ]
                }
            };
        ";
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"ts-loader".to_string()));
        assert!(deps.contains(&"style-loader".to_string()));
        assert!(deps.contains(&"css-loader".to_string()));
        assert!(deps.contains(&"sass-loader".to_string()));
    }

    #[test]
    fn resolve_config_one_of_loaders() {
        let source = r"
            module.exports = {
                module: {
                    rules: [
                        { oneOf: [
                            { test: /\.svg$/, loader: 'svg-loader' },
                            { test: /\.png$/, use: 'file-loader' }
                        ]}
                    ]
                }
            };
        ";
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"svg-loader".to_string()));
        assert!(deps.contains(&"file-loader".to_string()));
    }

    #[test]
    fn resolve_config_externals() {
        let source = r#"module.exports = { externals: ["react", "react-dom"] };"#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"react".to_string()));
        assert!(deps.contains(&"react-dom".to_string()));
    }

    #[test]
    fn resolve_config_extracts_cjs_path_aliases() {
        let source = r"
            const path = require('path');

            module.exports = {
                resolve: {
                    alias: {
                        '@components': path.resolve(__dirname, 'src/components'),
                        '@utils': path.join(__dirname, 'src/utils'),
                        '@app/*': path.resolve(__dirname, 'src/app/*'),
                        '@root': path.resolve(__dirname),
                    },
                },
            };
        ";
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![
                ("@components".to_string(), "src/components".to_string()),
                ("@utils".to_string(), "src/utils".to_string()),
                ("@app/".to_string(), "src/app".to_string()),
                ("@root".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn resolve_config_seeds_replacements_of_unrouted_alias_keys() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let pkg = root.join("node_modules/pkg");
        std::fs::create_dir_all(&pkg).expect("create package dir");
        std::fs::write(pkg.join("package.json"), r#"{ "name": "pkg" }"#).expect("write manifest");
        let source = r#"
            const path = require("path");
            module.exports = {
                resolve: {
                    alias: {
                        "./src/clock.js": path.resolve(__dirname, "mocks/clock.js"),
                        pkg: path.resolve(__dirname, "mocks/pkg.js"),
                        pkg$: path.resolve(__dirname, "mocks/[exact].js"),
                        missing: path.resolve(__dirname, "mocks/missing.js"),
                        "@lib": path.resolve(__dirname, "src/lib/index.js"),
                        "@": path.resolve(__dirname, "src"),
                    },
                },
            };
        "#;
        let result = WebpackPlugin.resolve_fixture(&root.join("webpack.config.js"), source, root);

        assert_eq!(
            result.entry_export_credits,
            vec![
                crate::plugins::UsedExportRule::new("mocks/clock.js", ["*"]),
                crate::plugins::UsedExportRule::new("mocks/pkg.js", ["*"]),
                crate::plugins::UsedExportRule::new("mocks/[[]exact[]].js", ["*"]),
            ]
        );
        assert_eq!(
            result.entry_patterns,
            vec!["mocks/clock.js", "mocks/pkg.js", "mocks/[[]exact[]].js"]
        );
    }

    #[test]
    fn exact_package_alias_provides_no_subpath() {
        for (key, provides_subpath) in [("react", true), ("react$", false)] {
            let result = WebpackPlugin.resolve_fixture(
                std::path::Path::new("/project/webpack.config.js"),
                &format!(
                    r#"module.exports = {{ resolve: {{ alias: {{ "{key}": "preact/compat" }} }} }};"#
                ),
                std::path::Path::new("/project"),
            );
            assert_eq!(result.provided_dependencies.len(), 1, "{key}");
            let rule = &result.provided_dependencies[0];
            assert!(rule.covers_specifier("react"), "{key}");
            assert_eq!(
                rule.covers_specifier("react/jsx-runtime"),
                provides_subpath,
                "{key}"
            );
        }
    }

    #[test]
    fn resolve_config_extracts_esm_string_aliases() {
        let source = r#"
            export default {
                resolve: {
                    alias: {
                        "@components": "./src/components",
                        "@utils": "src/utils",
                    },
                },
            };
        "#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.mjs"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![
                ("@components".to_string(), "src/components".to_string()),
                ("@utils".to_string(), "src/utils".to_string()),
            ]
        );
    }

    #[test]
    fn resolve_config_reads_inline_module_federation_options() {
        let source = r#"
            const { ModuleFederationPlugin } = require("webpack").container;

            module.exports = {
                plugins: [
                    new ModuleFederationPlugin({
                        name: "host",
                        exposes: { "./Button": "./src/Button.tsx" },
                        remotes: { checkout: "checkout@https://example.test/remoteEntry.js" },
                    }),
                ],
            };
        "#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(result.entry_patterns, vec!["src/Button.tsx"]);
        assert_eq!(result.provided_dependencies.len(), 1);
        assert!(result.provided_dependencies[0].covers_specifier("checkout/Button"));
    }

    #[test]
    fn resolve_config_context_roots_exposed_federation_targets() {
        let source = r#"
            const path = require("path");

            module.exports = {
                context: path.resolve(__dirname, "app"),
                plugins: [
                    new ModuleFederationPlugin({
                        exposes: { "./B": "./src/B.tsx" },
                    }),
                ],
            };
        "#;
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(result.entry_patterns, vec!["app/src/B.tsx"]);
    }

    /// A config whose inlined values nest much deeper than the source does.
    /// Two top-level constants name each other at the leaf, so the first pass
    /// stacks their copies. Two callback locals do the same and also name the
    /// constants, so the second pass stacks copies of values that already
    /// hold copies of the first pass.
    fn deep_inline_source(open: &str, close: &str, depth: usize) -> String {
        let deep = |leaf: &str| format!("{}{leaf}{}", open.repeat(depth), close.repeat(depth));
        format!(
            "const A = {a};\nconst B = {b};\nmodule.exports = () => {{\n\
             const l1 = {l1};\nconst l2 = {l2};\n\
             return {{ entry: \"./src/a.ts\", resolve: {{ alias: l1 }}, plugins: [l1, l2],\n\
             externals: l2, module: {{ rules: [l1] }}, other: [l1, l2, A, B] }};\n}};\n",
            a = deep("B"),
            b = deep("A"),
            l1 = deep("[l2, A]"),
            l2 = deep("[l1, B]"),
        )
    }

    /// The shape of [`deep_inline_source`] with one constant and one local
    /// that each name themselves, which gives the deepest AST per source byte.
    fn self_inline_source(open: &str, close: &str, depth: usize) -> String {
        let deep = |leaf: &str| format!("{}{leaf}{}", open.repeat(depth), close.repeat(depth));
        format!(
            "const A = {a};\nmodule.exports = () => {{\nconst l = {l};\n\
             return {{ entry: \"./src/a.ts\", resolve: {{ alias: l }}, plugins: [l],\n\
             externals: l, module: {{ rules: [l] }}, other: [l, A] }};\n}};\n",
            a = deep("A"),
            l = deep("[l, A]"),
        )
    }

    #[test]
    fn deep_inlined_values_stay_within_the_parse_stack() {
        // Each parse runs on a stack that `parse_bounded` sizes from the source
        // length and the source bracket depth. The inline passes can make the
        // AST deeper than the source. This test fails with a stack overflow
        // when the walks over the inlined AST need more stack than that.
        // A probe measured about 1.1 AST levels per source byte for the
        // self-naming array shape, against about 0.12 levels per byte for the
        // source alone.
        for (open, close) in [("[", "]"), ("{a:", "}"), ("{a:[", "]}")] {
            for source in [
                deep_inline_source(open, close, 480),
                self_inline_source(open, close, 480),
            ] {
                let result = WebpackPlugin.resolve_fixture(
                    std::path::Path::new("/project/webpack.config.js"),
                    &source,
                    std::path::Path::new("/project"),
                );
                assert!(
                    result
                        .entry_patterns
                        .iter()
                        .any(|rule| rule.pattern == "src/a.ts"),
                    "{source}"
                );
            }
        }
    }

    fn credits_admin_entry(source: &str) -> bool {
        WebpackPlugin
            .resolve_fixture(
                std::path::Path::new("/project/webpack.config.js"),
                source,
                std::path::Path::new("/project"),
            )
            .entry_patterns
            .iter()
            .any(|rule| rule.pattern == "src/admin.ts")
    }

    #[test]
    fn entry_constant_that_a_read_only_or_exported_call_gets_still_resolves() {
        let cases = [
            // A `webpack-merge` call only reads its arguments.
            r#"const { merge } = require("webpack-merge"); const common = require("./webpack.common.js");
               const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               module.exports = merge(common, { mode: "production", entry });"#,
            r#"import { merge } from "webpack-merge"; import common from "./webpack.common.js";
               const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               export default merge(common, { entry });"#,
            // A named import of the `path` module only reads its arguments.
            r#"const { resolve } = require("path"); const HtmlWebpackPlugin = require("html-webpack-plugin");
               const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               module.exports = { entry, plugins: [new HtmlWebpackPlugin({ template: resolve(__dirname, entry.main) })] };"#,
            r#"import { join } from "node:path";
               const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               export default { entry, output: { path: join(__dirname, entry.main) } };"#,
            // The exported config call gives the config to webpack.
            r#"const SpeedMeasurePlugin = require("speed-measure-webpack-plugin"); const smp = new SpeedMeasurePlugin();
               const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               module.exports = smp.wrap({ entry });"#,
            r#"module.exports = (env) => {
                 const config = { entry: { main: "./src/main.ts", admin: "./src/admin.ts" } };
                 if (env.analyze) return withAnalyzer(config);
                 return config;
               };"#,
            // The local pass: the returned `merge` call.
            r#"const { merge } = require("webpack-merge"); const common = require("./webpack.common.js");
               module.exports = (env) => {
                 const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
                 return merge(common, { mode: env.production ? "production" : "development", entry });
               };"#,
        ];
        for source in cases {
            assert!(credits_admin_entry(source), "{source}");
        }
    }

    #[test]
    fn entry_constant_that_a_local_function_changes_does_not_resolve() {
        let cases = [
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               function configure(e) { e.admin = "./src/other.ts"; }
               configure(entry);
               module.exports = { entry };"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry };
               function retarget(cfg) { cfg.entry.admin = "./src/other.ts"; }
               retarget(config);
               module.exports = config;"#,
        ];
        for source in cases {
            assert!(!credits_admin_entry(source), "{source}");
        }
    }

    #[test]
    fn entry_constant_that_an_imported_or_unknown_call_gets_still_resolves() {
        let cases = [
            // An imported helper (fixture u9).
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const addAnalyzer = require("./analyzer.js");
               const config = { mode: "production", entry, plugins: [] };
               if (process.env.ANALYZE) addAnalyzer(config);
               module.exports = config;"#,
            r#"const { merge } = require("lodash");
               const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               merge(entry, { admin: "./src/other.ts" });
               module.exports = { entry };"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const configure = (e) => addPages(e);
               configure(entry);
               module.exports = { entry };"#,
        ];
        for source in cases {
            assert!(credits_admin_entry(source), "{source}");
        }
    }

    #[test]
    fn entry_constant_that_an_alias_or_a_local_function_changes_under_another_key_still_resolves() {
        let cases = [
            // fixture u4
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry, plugins: [] };
               const plugins = config.plugins;
               if (process.env.X) plugins.push(1);
               module.exports = config;"#,
            // fixture u5
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry, plugins: [] };
               const { plugins } = config;
               if (process.env.X) plugins.push(1);
               module.exports = config;"#,
            // fixture u6
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry };
               const c2 = config;
               c2.devtool = "source-map";
               module.exports = config;"#,
            // fixture u8
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry, plugins: [] };
               function addAnalyzer(cfg) { cfg.plugins.push(1); }
               if (process.env.ANALYZE) addAnalyzer(config);
               module.exports = config;"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const holder = { a: { entry, list: [] } };
               holder.a.list.push(1);
               holder.a.mode = "x";
               holder.b = 1;
               module.exports = { entry };"#,
        ];
        for source in cases {
            assert!(credits_admin_entry(source), "{source}");
        }
    }

    #[test]
    fn entry_constant_in_a_config_that_changes_other_keys_still_resolves() {
        let cases = [
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry, plugins: [] };
               if (process.env.ANALYZE) { config.devtool = "source-map"; }
               module.exports = config;"#,
            r#"const webpack = require("webpack");
               const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry, plugins: [] };
               if (process.env.NODE_ENV === "production") { config.plugins.push(new webpack.ProgressPlugin()); }
               module.exports = config;"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry: entry, output: { path: "dist" } };
               config.output.filename = "[name].js";
               delete config.mode;
               module.exports = config;"#,
        ];
        for source in cases {
            assert!(credits_admin_entry(source), "{source}");
        }
    }

    #[test]
    fn entry_constant_that_a_holder_changes_through_its_key_does_not_resolve() {
        let cases = [
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry };
               config.entry.admin = "./src/other.ts";
               module.exports = config;"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry };
               config[key].admin = "./src/other.ts";
               module.exports = config;"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry };
               Object.assign(config.entry, { admin: "./src/other.ts" });
               module.exports = config;"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry };
               const c2 = config;
               c2.entry.admin = "./src/other.ts";
               module.exports = config;"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry };
               const { entry: e } = config;
               e.admin = "./src/other.ts";
               module.exports = config;"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const holder = { a: { entry } };
               holder.a.entry.admin = "./src/other.ts";
               module.exports = { entry };"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const list = [entry];
               list[0].admin = "./src/other.ts";
               module.exports = { entry };"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { ...{ entry } };
               config.entry.admin = "./src/other.ts";
               module.exports = { entry };"#,
        ];
        for source in cases {
            assert!(!credits_admin_entry(source), "{source}");
        }
    }

    #[test]
    fn local_function_whose_parameter_shares_a_name_still_reads_its_argument() {
        // The parameter `config` of `htmlPages` is not the top-level `config`.
        let source = r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
            function htmlPages(config) { return Object.keys(config).map(() => null); }
            const config = { mode: "production", entry, plugins: htmlPages(entry) };
            if (process.env.ANALYZE) { config.devtool = "source-map"; }
            module.exports = config;"#;
        assert!(credits_admin_entry(source));
    }

    #[test]
    fn local_function_that_changes_its_parameter_through_a_call_counts_as_a_change() {
        let cases = [
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               function outer(x) { inner(x); }
               function inner(y) { y.admin = "./src/other.ts"; }
               outer(entry);
               module.exports = { entry };"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const walk = function (e, n) { if (n > 0) return walk(e, n - 1); e.admin = "./src/other.ts"; };
               walk(entry, 2);
               module.exports = { entry };"#,
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               function configure(e) { const alias = e; alias.admin = "./src/other.ts"; }
               configure(entry);
               module.exports = { entry };"#,
        ];
        for source in cases {
            assert!(!credits_admin_entry(source), "{source}");
        }
    }

    #[test]
    fn entry_that_a_spread_copy_recursion_or_destructuring_default_does_not_change_still_resolves()
    {
        let cases = [
            // fixture s2: the copy sets its own `plugins`.
            r#"const common = { entry: { main: "./src/main.ts", admin: "./src/admin.ts" } };
               const prod = { ...common, mode: "production", plugins: [] };
               if (process.env.ANALYZE) prod.plugins.push(1);
               module.exports = prod;"#,
            // fixture r1
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry, optimization: { next: null } };
               function mark(o) { o.seen = true; if (o.next) mark(o.next); }
               mark(config.optimization);
               module.exports = config;"#,
            // fixture r2
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry, next: null };
               function mark(o) { o.seen = true; if (o.next) mark(o.next); }
               mark(config);
               module.exports = config;"#,
            // fixture d1: a default value is only read.
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry };
               let mode;
               ({ mode = config.mode } = {});
               module.exports = config;"#,
        ];
        for source in cases {
            assert!(credits_admin_entry(source), "{source}");
        }
    }

    #[test]
    fn entry_that_a_spread_copy_or_a_destructuring_target_changes_does_not_resolve() {
        let cases = [
            // The copy shares `entry` with `common`.
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const common = { entry };
               const prod = { ...common, plugins: [] };
               prod.entry.admin = "./src/other.ts";
               module.exports = { entry };"#,
            // A member target of a destructuring assignment is a write.
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry };
               ({ admin: config.entry.admin } = { admin: "./src/other.ts" });
               module.exports = config;"#,
        ];
        for source in cases {
            assert!(!credits_admin_entry(source), "{source}");
        }
    }

    #[test]
    fn recursive_helpers_over_more_than_one_key_end_fast() {
        let shared: String = (0..20)
            .map(|i| format!("const S{i} = {{ singleton: true }};\n"))
            .collect::<Vec<_>>()
            .concat();
        let shared_keys = (0..20)
            .map(|i| format!("p{i}: S{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let cases = [
            // fixture b6: the ejected webpack or craco rules helper.
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = {
                 mode: "production",
                 entry,
                 module: { rules: [{ oneOf: [{ test: /\.css$/, use: ["style-loader", "css-loader"] }] }] },
               };
               function excludeNodeModules(rules) {
                 for (const rule of rules) {
                   if (rule.oneOf) excludeNodeModules(rule.oneOf);
                   if (rule.rules) excludeNodeModules(rule.rules);
                   rule.exclude = /node_modules/;
                 }
               }
               excludeNodeModules(config.module.rules);
               module.exports = config;"#
                .to_string(),
            // fixture b1: a recursion over three keys.
            r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
               const config = { mode: "production", entry, tree: {} };
               function mark(o) { o.seen = true; if (o.l) mark(o.l); if (o.r) mark(o.r); if (o.m) mark(o.m); }
               mark(config.tree);
               module.exports = config;"#
                .to_string(),
            // fixture b5: the same recursion, with many stable lookups.
            format!(
                "const entry = {{ main: \"./src/main.ts\", admin: \"./src/admin.ts\" }};\n\
                 const config = {{ mode: \"production\", entry, tree: {{}} }};\n\
                 function mark(o) {{ o.seen = true; if (o.l) mark(o.l); if (o.r) mark(o.r); if (o.m) mark(o.m); }}\n\
                 mark(config.tree);\n{shared}\
                 const {{ ModuleFederationPlugin }} = require('webpack').container;\n\
                 config.plugins = [new ModuleFederationPlugin({{ name: 'a', exposes: {{ './A': './src/main.ts' }}, shared: {{ {shared_keys} }} }})];\n\
                 module.exports = config;\n"
            ),
        ];
        for source in cases {
            let start = std::time::Instant::now();
            assert!(credits_admin_entry(&source), "{source}");
            let elapsed = start.elapsed();
            assert!(
                elapsed < std::time::Duration::from_millis(500),
                "took {elapsed:?}: {source}"
            );
        }
    }

    #[test]
    fn change_through_two_holders_past_the_chain_cut_reads_the_old_value() {
        // A known limit of the chain cut in `config_parser_value_changes.rs`:
        // the write goes through `holder` (keys `a.b.c`) and then `x` (keys
        // `d.e.f`). The cut keeps five keys, so `x` does not find `f` and
        // fallow reads the old value of `entry`. This can hide an unused file
        // (`src/admin.ts` is credited), which `main` does as well.
        let source = r#"const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
            const x = { d: { e: { f: entry } } };
            const holder = { a: { b: { c: x } } };
            holder.a.b.c.d.e.f.admin = "./src/other.ts";
            module.exports = { entry };"#;
        assert!(credits_admin_entry(source));
    }

    #[test]
    fn local_binding_that_shadows_a_top_level_function_does_not_use_its_body() {
        // The top-level `setEntry` changes its parameter, but the call names
        // the local binding from `require`, which fallow cannot see.
        let source = r#"function setEntry(e) { e.admin = "./src/other.ts"; }
            module.exports = () => {
              const { setEntry } = require("./helpers.js");
              const entry = { main: "./src/main.ts", admin: "./src/admin.ts" };
              setEntry(entry);
              return { entry };
            };"#;
        assert!(credits_admin_entry(source));
    }

    #[test]
    fn entry_constant_that_a_local_function_only_reads_still_resolves() {
        let source = r#"const entries = { main: "./src/main.ts", admin: "./src/admin.ts" };
            function htmlPages(e) { return Object.keys(e).map(() => null); }
            module.exports = { entry: entries, plugins: htmlPages(entries) };"#;
        assert!(credits_admin_entry(source));
    }

    fn federation_exposes_of(source: &str) -> Vec<String> {
        let result = WebpackPlugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        result
            .entry_patterns
            .into_iter()
            .map(|rule| rule.pattern)
            .filter(|pattern| pattern.contains("x.ts"))
            .collect()
    }

    #[test]
    fn multi_config_with_different_contexts_roots_exposes_at_the_config_directory() {
        // The plugin call sits in the second config, which sets no `context`.
        // The `context` of the first config must not move the exposed file.
        let source = r#"
            const path = require("path");
            const { ModuleFederationPlugin } = require("webpack").container;
            module.exports = [
                { context: path.resolve(__dirname, "client"), entry: "./main.ts" },
                { entry: "./src/server.ts",
                  plugins: [new ModuleFederationPlugin({ name: "app", exposes: { "./X": "./src/x.ts" } })] },
            ];
        "#;
        assert_eq!(federation_exposes_of(source), vec!["src/x.ts"]);
    }

    #[test]
    fn multi_config_with_one_shared_context_roots_exposes_at_that_context() {
        let source = r#"
            const path = require("path");
            module.exports = [
                { context: path.resolve(__dirname, "app"), entry: "./main.ts" },
                { context: path.resolve(__dirname, "app"), entry: "./server.ts",
                  plugins: [new ModuleFederationPlugin({ name: "app", exposes: { "./X": "./src/x.ts" } })] },
            ];
        "#;
        assert_eq!(federation_exposes_of(source), vec!["app/src/x.ts"]);
    }

    #[test]
    fn extensionless_entry_covers_the_file_and_the_directory_index() {
        let plugin = WebpackPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            r#"module.exports = { entry: { lib: "./lib/", app: "./src/app" } };"#,
            std::path::Path::new("/project"),
        );
        let exts = super::super::REQUEST_EXTENSIONS;
        assert_eq!(
            result.entry_patterns,
            vec![
                "lib/".to_string(),
                format!("lib.{exts}"),
                format!("lib/index.{exts}"),
                "src/app".to_string(),
                format!("src/app.{exts}"),
                format!("src/app/index.{exts}"),
            ]
        );
    }

    #[test]
    fn a_config_under_the_config_directory_is_a_webpack_config() {
        let matchers: Vec<globset::GlobMatcher> = CONFIG_PATTERNS
            .iter()
            .map(|pattern| {
                globset::Glob::new(pattern)
                    .expect("config pattern compiles")
                    .compile_matcher()
            })
            .collect();
        for path in [
            "config/webpack.client.js",
            "config/webpack.server.ts",
            "build/webpack.prod.js",
            "webpack/webpack.dev.js",
        ] {
            assert!(
                matchers.iter().any(|matcher| matcher.is_match(path)),
                "{path} is a webpack config"
            );
        }
        assert!(
            !matchers
                .iter()
                .any(|matcher| matcher.is_match("config/webpack-helpers.js")),
            "a file without the `webpack.` prefix is not a config"
        );
    }

    fn source_exports_config(source: &str, path: &Path) -> bool {
        config_parser::ParsedConfigAst::with(source, path, exports_webpack_config)
    }

    #[test]
    fn a_config_directory_file_counts_only_when_it_exports_a_webpack_config() {
        let path = std::path::Path::new("config/webpack.client.js");
        for source in [
            r#"module.exports = { mode: "production" };"#,
            r#"module.exports = (env) => ({ entry: "./src/index.ts" });"#,
            r"module.exports = [client, server];",
            r#"module.exports = merge(common, require("./webpack.parts"));"#,
            r"export default { plugins: [] };",
            r"module.exports = mergeWithCustomize({ customizeArray })(common, prod);",
            r"module.exports = mergeWithRules({ module: {} })(common, prod);",
            r#"
            const webpackMerge = require("webpack-merge");
            module.exports = webpackMerge.merge(common, prod);
            "#,
            r#"
            import webpackMerge from "webpack-merge";
            export default webpackMerge(common, prod);
            "#,
        ] {
            assert!(source_exports_config(source, path), "source: {source}");
        }
        for source in [
            r#"module.exports = { src: path.resolve(__dirname, "../src") };"#,
            r"exports.devServer = () => ({ devServer: { hot: true } });",
            r"module.exports = { loadCss, loadImages };",
            r#"module.exports = { name: "shared-settings" };"#,
            r"module.exports = mergeOptions(defaults, overrides);",
            r"module.exports = helpers.merge(defaults, overrides);",
        ] {
            assert!(!source_exports_config(source, path), "source: {source}");
        }
    }

    #[test]
    fn a_helper_in_a_config_directory_contributes_nothing() {
        let result = WebpackPlugin.resolve_fixture(
            std::path::Path::new("/project/config/webpack.paths.js"),
            r#"module.exports = { src: "./src/client.ts" };"#,
            std::path::Path::new("/project"),
        );
        assert!(result.always_used_files.is_empty());
        assert!(result.entry_patterns.is_empty());

        let result = WebpackPlugin.resolve_fixture(
            std::path::Path::new("/project/config/webpack.client.js"),
            r#"module.exports = { entry: "./src/client.ts" };"#,
            std::path::Path::new("/project"),
        );
        assert_eq!(result.always_used_files, vec!["config/webpack.client.js"]);
        assert_eq!(result.entry_patterns, vec!["src/client.ts"]);
    }

    /// The shape of a browser extension build: a function with local configs
    /// that spread a shared local, and a returned array of two configs. The
    /// source is about as large as the real config that this shape comes from.
    const FUNCTION_MULTI_CONFIG: &str = r#"
        const path = require("path");
        const webpack = require("webpack");
        const TerserPlugin = require("terser-webpack-plugin");

        module.exports = (env, argv) => {
            const mode = argv.mode || "development";
            const plugins = [
                new webpack.IgnorePlugin({
                    checkResource(resource) {
                        return /wordlists/.test(resource);
                    },
                }),
                new webpack.ProvidePlugin({ process: "process/browser" }),
                new webpack.DefinePlugin({ "process.env.NODE_ENV": JSON.stringify(mode) }),
            ];
            const common = {
                mode,
                devtool: mode === "development" ? "inline-source-map" : false,
                module: {
                    rules: [{ test: /\.tsx?$/, use: "ts-loader", exclude: /node_modules/ }],
                },
                performance: {
                    hints: mode === "production" ? "warning" : false,
                    maxAssetSize: 2000000,
                    maxEntrypointSize: 2000000,
                },
                optimization: {
                    minimize: mode === "production",
                    usedExports: true,
                    minimizer: [
                        new TerserPlugin({
                            terserOptions: {
                                compress: { drop_console: mode === "production", unused: true },
                                format: { comments: false },
                            },
                            extractComments: false,
                        }),
                    ],
                },
                resolve: {
                    alias: { linkedom: path.resolve(__dirname, "src/shims/linkedom.ts") },
                    extensions: [".tsx", ".ts", ".js"],
                    fallback: { process: false, canvas: false },
                },
                plugins,
                output: { filename: "js/[name].js", path: path.resolve(__dirname, "dist") },
            };
            const bgConfig = {
                ...common,
                entry: { background: path.resolve(__dirname, "./src/worker/background.ts") },
                target: "webworker",
                resolve: {
                    ...common.resolve,
                    fallback: {
                        ...common.resolve.fallback,
                        fs: false,
                        net: false,
                        tls: false,
                        path: false,
                        stream: false,
                        crypto: false,
                    },
                },
            };
            const webConfig = {
                ...common,
                entry: {
                    page_0: path.resolve(__dirname, "./src/pages/page_0.ts"),
                    page_1: path.resolve(__dirname, "./src/pages/page_1.ts"),
                    page_2: path.resolve(__dirname, "./src/pages/page_2.ts"),
                    page_3: path.resolve(__dirname, "./src/pages/page_3.ts"),
                    page_4: path.resolve(__dirname, "./src/pages/page_4.ts"),
                    page_5: path.resolve(__dirname, "./src/pages/page_5.ts"),
                    page_6: path.resolve(__dirname, "./src/pages/page_6.ts"),
                    page_7: path.resolve(__dirname, "./src/pages/page_7.ts"),
                    page_8: path.resolve(__dirname, "./src/pages/page_8.ts"),
                    page_9: path.resolve(__dirname, "./src/pages/page_9.ts"),
                    page_10: path.resolve(__dirname, "./src/pages/page_10.ts"),
                    page_11: path.resolve(__dirname, "./src/pages/page_11.ts"),
                    page_12: path.resolve(__dirname, "./src/pages/page_12.ts"),
                    page_13: path.resolve(__dirname, "./src/pages/page_13.ts"),
                    page_14: path.resolve(__dirname, "./src/pages/page_14.ts"),
                    page_15: path.resolve(__dirname, "./src/pages/page_15.ts"),
                    page_16: path.resolve(__dirname, "./src/pages/page_16.ts"),
                    page_17: path.resolve(__dirname, "./src/pages/page_17.ts"),
                    page_18: path.resolve(__dirname, "./src/pages/page_18.ts"),
                },
                target: "web",
            };
            return [bgConfig, webConfig];
        };
    "#;

    #[test]
    fn resolve_config_reads_each_config_of_a_function_multi_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let pkg = root.join("node_modules/linkedom");
        std::fs::create_dir_all(&pkg).expect("create package dir");
        std::fs::write(pkg.join("package.json"), r#"{ "name": "linkedom" }"#)
            .expect("write manifest");
        let result = WebpackPlugin.resolve_fixture(
            &root.join("webpack.config.js"),
            FUNCTION_MULTI_CONFIG,
            root,
        );

        let mut expected = vec!["src/worker/background.ts".to_string()];
        expected.extend((0..19).map(|i| format!("src/pages/page_{i}.ts")));
        expected.push("src/shims/linkedom.ts".to_string());
        assert_eq!(result.entry_patterns, expected);
        assert_eq!(
            result.path_aliases,
            vec![("linkedom".to_string(), "src/shims/linkedom.ts".to_string())]
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-loader".to_string())
        );
    }

    #[test]
    fn resolve_config_resolves_each_config_against_its_own_context() {
        let source = r#"
            const path = require("path");
            module.exports = [
                { context: path.resolve(__dirname, "client"), entry: "./main.ts" },
                { context: path.resolve(__dirname, "server"), entry: "./main.ts" },
                { entry: "./src/tool.ts" },
            ];
        "#;
        let result = WebpackPlugin.resolve_fixture(
            std::path::Path::new("/project/webpack.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(
            result.entry_patterns,
            vec!["client/main.ts", "server/main.ts", "src/tool.ts"]
        );
    }

    #[test]
    fn config_directory_file_that_returns_an_array_of_configs_is_a_config() {
        let source = r#"
            module.exports = (env) => {
                const shared = { mode: "production" };
                return [{ ...shared, target: "web" }, { ...shared, target: "node" }];
            };
        "#;
        assert!(source_exports_config(
            source,
            std::path::Path::new("config/webpack.targets.js")
        ));
        assert!(!source_exports_config(
            "module.exports = () => [{ src: \"a\" }];",
            std::path::Path::new("config/webpack.paths.js")
        ));
    }

    #[test]
    fn resolve_config_keeps_parent_relative_alias_entry_and_export_credit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("apps/web");
        let pkg = dir.path().join("node_modules/pkg");
        std::fs::create_dir_all(&root).expect("create workspace dir");
        std::fs::create_dir_all(&pkg).expect("create package dir");
        std::fs::write(pkg.join("package.json"), r#"{ "name": "pkg" }"#).expect("write manifest");
        let source = r#"
            const path = require("path");
            module.exports = {
                resolve: {
                    alias: {
                        "@shared": path.resolve(__dirname, "../../shared"),
                        pkg: path.resolve(__dirname, "../../shared/shim.js"),
                    },
                },
            };
        "#;
        let result = WebpackPlugin.resolve_fixture(&root.join("webpack.config.js"), source, &root);

        assert_eq!(
            result.path_aliases,
            vec![
                ("@shared".to_string(), "../../shared".to_string()),
                ("pkg".to_string(), "../../shared/shim.js".to_string()),
            ]
        );
        assert_eq!(result.entry_patterns.len(), 1);
        assert_eq!(result.entry_patterns[0].pattern, "../../shared/shim.js");
        assert!(result.entry_patterns[0].parent_relative);
        assert_eq!(result.entry_export_credits.len(), 1);
        assert_eq!(
            result.entry_export_credits[0].path.pattern,
            "../../shared/shim.js"
        );
        assert!(result.entry_export_credits[0].path.parent_relative);
    }
}
