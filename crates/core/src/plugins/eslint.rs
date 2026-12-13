//! `ESLint` plugin.
//!
//! Detects `ESLint` projects and marks config files as always used.
//! Parses `ESLint` config to extract plugin/config imports as referenced dependencies.
//! Also covers Prettier and lint-staged config files.

use std::path::{Path, PathBuf};

use super::config_parser;
use super::extends_walk::{ExtendsWalk, workspace_package_dir, workspace_package_file};
use super::{Plugin, PluginResult};

pub struct EslintPlugin;

const ENABLERS: &[&str] = &["eslint", "@eslint/js"];

const CONFIG_PATTERNS: &[&str] = &[
    "eslint.config.{js,mjs,cjs,ts,mts,cts}",
    ".eslintrc",
    ".eslintrc.{js,cjs,mjs,json,yaml,yml}",
];

const ALWAYS_USED: &[&str] = &[
    "eslint.config.{js,mjs,cjs,ts,mts,cts}",
    ".eslintrc",
    ".eslintrc.{js,cjs,mjs,json,yaml,yml}",
    ".prettierrc.{js,cjs,mjs,json,yaml,yml}",
    "prettier.config.{js,mjs,cjs,ts}",
    ".lintstagedrc.{js,cjs,mjs,json}",
    "lint-staged.config.{js,mjs,cjs}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["eslint"];

const ESLINT_CONFIG_EXPORTS: &[&str] = &["default"];

/// ESLint config filenames to check for file-based activation.
/// In monorepos, `eslint` is typically only in the root package.json, but
/// workspace packages still have their own ESLint config files.
const ESLINT_CONFIG_FILES: &[&str] = &[
    "eslint.config.js",
    "eslint.config.mjs",
    "eslint.config.cjs",
    "eslint.config.ts",
    "eslint.config.mts",
    "eslint.config.cts",
    ".eslintrc",
    ".eslintrc.js",
    ".eslintrc.cjs",
    ".eslintrc.json",
    ".eslintrc.yml",
    ".eslintrc.yaml",
];

impl Plugin for EslintPlugin {
    fn name(&self) -> &'static str {
        "eslint"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    /// Activate when `eslint` is in deps OR when an ESLint config file exists.
    /// In monorepos, `eslint` is usually only in the root package.json, but
    /// workspace packages have their own config files and ESLint-related devDeps.
    fn is_enabled_with_deps(&self, deps: &[String], root: &Path) -> bool {
        let enablers = self.enablers();
        if enablers.iter().any(|e| deps.iter().any(|d| d == e)) {
            return true;
        }
        ESLINT_CONFIG_FILES
            .iter()
            .any(|f| crate::discover::project_read::probed_exists(&root.join(f)))
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn package_json_config_key(&self) -> Option<&'static str> {
        Some("eslintConfig")
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        vec![(
            "eslint.config.{js,mjs,cjs,ts,mts,cts}",
            ESLINT_CONFIG_EXPORTS,
        )]
    }

    fn resolve_config(&self, config_path: &Path, source: &str, root: &Path) -> PluginResult {
        self.resolve_config_in_project(config_path, source, root, root)
    }

    fn resolve_config_in_project(
        &self,
        config_path: &Path,
        source: &str,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        let mut result = PluginResult::default();
        let mut walk = ExtendsWalk::new(project_root);
        extract_eslint_config(config_path, source, root, &mut result, &mut walk, 0);
        result
    }
}

/// Maximum depth for following relative-path `extends` chains.
/// ESLint configs in the wild rarely chain more than 2-3 levels deep;
/// 8 is a generous ceiling that also caps pathological cases.
const MAX_EXTENDS_DEPTH: usize = 8;

/// Extract referenced dependencies from a single ESLint config file.
///
/// Recurses into relative-path `extends` entries (`./config/base.js`,
/// `../shared/eslintrc.json`) so chained-file plugins/parsers/extends
/// are credited as used. Cycle protection via canonicalized-path set;
/// depth bounded by [`MAX_EXTENDS_DEPTH`].
fn extract_eslint_config(
    config_path: &Path,
    source: &str,
    root: &Path,
    result: &mut PluginResult,
    walk: &mut ExtendsWalk<'_>,
    depth: usize,
) {
    if depth >= MAX_EXTENDS_DEPTH {
        return;
    }
    let key = std::fs::canonicalize(config_path).unwrap_or_else(|_| config_path.to_path_buf());
    if !walk.visited.insert(key) {
        return;
    }

    let (parse_source, parse_path_buf) = match legacy_data_format(config_path) {
        Some(LegacyDataFormat::Json) => (
            config_parser::wrap_json_as_expression(source),
            config_path.with_extension("js"),
        ),
        Some(format @ (LegacyDataFormat::Yaml | LegacyDataFormat::CommentedYaml)) => {
            let source = match format {
                LegacyDataFormat::CommentedYaml => strip_js_comments(source),
                _ => source.to_owned(),
            };
            let Some(json) = yaml_config_as_json(&source) else {
                return;
            };
            (
                config_parser::wrap_json_as_expression(&json),
                config_path.with_extension("js"),
            )
        }
        None => (source.to_string(), config_path.to_path_buf()),
    };
    let parse_path: &Path = &parse_path_buf;

    add_eslint_import_dependencies(root, walk.project_root(), result, &parse_source, parse_path);
    add_eslint_top_level_config(&mut EslintConfigInput {
        result,
        parse_source: &parse_source,
        parse_path,
        config_path,
        root,
        walk,
        depth,
    });
    add_eslint_override_config(&mut EslintConfigInput {
        result,
        parse_source: &parse_source,
        parse_path,
        config_path,
        root,
        walk,
        depth,
    });
    add_eslint_resolver_dependencies(result, &parse_source, parse_path);
}

/// The data format of a legacy `.eslintrc` config.
enum LegacyDataFormat {
    Json,
    Yaml,
    /// YAML after the removal of `//` and `/* */` comments. ESLint reads a
    /// `.eslintrc` file without an extension in this format, so the file can
    /// hold JSON with comments or YAML.
    CommentedYaml,
}

/// The data format of `config_path`, or `None` for a script config.
fn legacy_data_format(config_path: &Path) -> Option<LegacyDataFormat> {
    match config_path.extension().and_then(|ext| ext.to_str()) {
        Some("json") => Some(LegacyDataFormat::Json),
        Some("yml" | "yaml") => Some(LegacyDataFormat::Yaml),
        None if config_path
            .file_name()
            .is_some_and(|name| name == ".eslintrc") =>
        {
            Some(LegacyDataFormat::CommentedYaml)
        }
        _ => None,
    }
}

/// Remove `//` and `/* */` comments outside double-quoted strings, as the
/// `strip-json-comments` package that ESLint uses does.
fn strip_js_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut in_string = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if ch == '\\' {
                out.extend(chars.next());
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match (ch, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(ch);
            }
            ('/', Some('/')) => while chars.next_if(|next| *next != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut previous = '\0';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
            }
            _ => out.push(ch),
        }
    }
    out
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

fn add_eslint_import_dependencies(
    root: &Path,
    project_root: &Path,
    result: &mut PluginResult,
    parse_source: &str,
    parse_path: &Path,
) {
    let imports = config_parser::extract_imports(parse_source, parse_path);
    for imp in &imports {
        let dep = crate::resolve::extract_package_name(imp);
        result.referenced_dependencies.push(dep);
    }

    for imp in &imports {
        let pkg_name = crate::resolve::extract_package_name(imp);
        if let Some((entry_source, entry_path)) =
            read_package_entry_for_specifier(root, project_root, imp, &pkg_name)
        {
            let nested = config_parser::extract_imports(&entry_source, &entry_path);
            for nested_imp in &nested {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(nested_imp));
            }
        }

        if is_eslint_preset(&pkg_name) {
            credit_preset_plugin_dependencies(root, project_root, &pkg_name, result);
        }
    }
}

struct EslintConfigInput<'a, 'w> {
    result: &'a mut PluginResult,
    parse_source: &'a str,
    parse_path: &'a Path,
    config_path: &'a Path,
    root: &'a Path,
    walk: &'a mut ExtendsWalk<'w>,
    depth: usize,
}

fn add_eslint_top_level_config(input: &mut EslintConfigInput<'_, '_>) {
    let plugins = config_parser::extract_config_shallow_strings(
        input.parse_source,
        input.parse_path,
        "plugins",
    );
    for plugin in &plugins {
        input
            .result
            .referenced_dependencies
            .push(resolve_eslint_plugin_name(plugin));
    }

    let extends = config_parser::extract_config_shallow_strings(
        input.parse_source,
        input.parse_path,
        "extends",
    );
    for ext in &extends {
        process_extends_entry(
            ext,
            input.config_path,
            input.root,
            input.result,
            input.walk,
            input.depth,
        );
    }

    if let Some(parser) =
        config_parser::extract_config_string(input.parse_source, input.parse_path, &["parser"])
    {
        let dep = crate::resolve::extract_package_name(&parser);
        input.result.referenced_dependencies.push(dep);
    }

    let plugin_keys = config_parser::extract_config_object_keys(
        input.parse_source,
        input.parse_path,
        &["plugins"],
    );
    for key in &plugin_keys {
        input
            .result
            .referenced_dependencies
            .push(resolve_eslint_plugin_name(key));
    }
}

fn add_eslint_override_config(input: &mut EslintConfigInput<'_, '_>) {
    let override_parsers = config_parser::extract_config_array_nested_string_or_array(
        input.parse_source,
        input.parse_path,
        &["overrides"],
        &["parser"],
    );
    for parser in &override_parsers {
        input
            .result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(parser));
    }
    let override_plugins = config_parser::extract_config_array_nested_string_or_array(
        input.parse_source,
        input.parse_path,
        &["overrides"],
        &["plugins"],
    );
    for plugin in &override_plugins {
        input
            .result
            .referenced_dependencies
            .push(resolve_eslint_plugin_name(plugin));
    }
    let override_extends = config_parser::extract_config_array_nested_string_or_array(
        input.parse_source,
        input.parse_path,
        &["overrides"],
        &["extends"],
    );
    for ext in &override_extends {
        process_extends_entry(
            ext,
            input.config_path,
            input.root,
            input.result,
            input.walk,
            input.depth,
        );
    }
}

fn add_eslint_resolver_dependencies(
    result: &mut PluginResult,
    parse_source: &str,
    parse_path: &Path,
) {
    let resolver_path = &["settings", "import/resolver"];
    let resolver_keys =
        config_parser::extract_config_object_keys(parse_source, parse_path, resolver_path);
    for key in &resolver_keys {
        if let Some(dep) = resolve_eslint_resolver_name(key) {
            result.referenced_dependencies.push(dep);
        }
    }
    if let Some(resolver) =
        config_parser::extract_config_string(parse_source, parse_path, resolver_path)
        && let Some(dep) = resolve_eslint_resolver_name(&resolver)
    {
        result.referenced_dependencies.push(dep);
    }
    let resolver_strings =
        config_parser::extract_config_string_array(parse_source, parse_path, resolver_path);
    for resolver in &resolver_strings {
        if let Some(dep) = resolve_eslint_resolver_name(resolver) {
            result.referenced_dependencies.push(dep);
        }
    }
}

/// Process a single `extends` entry: package-name resolution OR file-chain recursion.
///
/// Path-like entries (`./foo`, `../foo`, `/foo`) point at sibling config files.
/// Resolve relative to the current config's parent directory and recurse so the
/// chained file's plugins/parsers/extends are also credited.
fn process_extends_entry(
    name: &str,
    config_path: &Path,
    root: &Path,
    result: &mut PluginResult,
    walk: &mut ExtendsWalk<'_>,
    depth: usize,
) {
    let parent = config_path.parent().unwrap_or(config_path);
    if !is_path_like_extends(name) {
        if let Some(dep) = resolve_eslint_extends_name(name) {
            if let Some(shared) = workspace_shared_config_file(parent, name, &dep, root, walk) {
                follow_chained_config(&shared, root, result, walk, depth);
            }
            result.referenced_dependencies.push(dep);
        }
        return;
    }
    let target = parent.join(name);
    let candidates: Vec<PathBuf> = if target.extension().is_some() {
        vec![target]
    } else {
        ["js", "cjs", "mjs", "json"]
            .iter()
            .map(|ext| target.with_extension(ext))
            .collect()
    };
    for candidate in candidates {
        if follow_chained_config(&candidate, root, result, walk, depth) {
            return;
        }
    }
}

/// Mark a chained config file as used and credit what it references.
/// Returns `false` when the file cannot be read.
fn follow_chained_config(
    path: &Path,
    root: &Path,
    result: &mut PluginResult,
    walk: &mut ExtendsWalk<'_>,
    depth: usize,
) -> bool {
    let Some(chained_source) =
        crate::discover::project_read::read_project_file(walk.project_root(), path)
    else {
        return false;
    };
    push_setup_file_once(result, path.to_path_buf());
    let named_before = result.referenced_dependencies.len();
    extract_eslint_config(path, &chained_source, root, result, walk, depth + 1);
    // ESLint loads the parser and the `extends` entries of the chained file
    // from its folder, and the plugins from the folder of the entry config.
    // The packages thus count for the package of each file.
    crate::plugins::registry::credit_config_package(
        result,
        named_before,
        path,
        walk.project_root(),
    );
    true
}

/// Find the file that a package `extends` entry loads when the package is a
/// workspace package of the project. The package is linked into
/// `node_modules`, or, in a project without an install, found by its name.
///
/// A shareable config from a registry package lives under `node_modules`, so
/// it is not a project file and gets no file credit.
fn workspace_shared_config_file(
    config_dir: &Path,
    extends_name: &str,
    pkg_name: &str,
    root: &Path,
    walk: &mut ExtendsWalk<'_>,
) -> Option<PathBuf> {
    let full_name = normalize_eslint_config_name(extends_name);
    let pkg_dir = workspace_package_dir(config_dir, pkg_name, walk)?;
    let subpath = full_name.get(pkg_name.len()..).unwrap_or_default();
    workspace_package_file(&pkg_dir, subpath, root, walk.project_root())
}

/// True when an `extends` entry references a sibling file rather than a package.
fn is_path_like_extends(name: &str) -> bool {
    name.starts_with("./") || name.starts_with("../") || name.starts_with('/')
}

pub(super) fn push_setup_file_once(result: &mut PluginResult, path: PathBuf) {
    if !result.setup_files.iter().any(|existing| existing == &path) {
        result.setup_files.push(path);
    }
}

/// Maximum directory depth the node_modules walk is allowed to climb.
/// Real monorepos rarely exceed 4-5 levels (apps/foo, packages/foo/sub); 8 is a
/// generous ceiling that also bounds pathological inputs (e.g. an absolute path
/// rooted near `/`) so the walk cannot traverse the entire filesystem.
const MAX_NODE_MODULES_WALK_DEPTH: usize = 8;

/// Find a package directory by walking up from `start` through ancestor directories,
/// checking `node_modules/<pkg_name>` at each level. Bounded by
/// [`MAX_NODE_MODULES_WALK_DEPTH`] so the walk cannot escape into the host filesystem.
///
/// Mirrors Node.js module resolution and handles monorepos where dependencies are
/// hoisted to the monorepo root rather than installed per-workspace.
pub(super) fn find_package_dir(start: &Path, pkg_name: &str) -> Option<PathBuf> {
    for dir in
        fallow_types::audit_snapshot::lookup_ancestors(start).take(MAX_NODE_MODULES_WALK_DEPTH)
    {
        let node_modules = dir.join("node_modules");
        // The directories above a workspace package are the same for each
        // package, so the listing of each one answers most of these probes.
        if crate::discover::project_read::is_listed_absent(&node_modules) {
            continue;
        }
        let candidate = node_modules.join(pkg_name);
        if candidate.join("package.json").exists() {
            return Some(candidate);
        }
    }
    None
}

/// Read a package's entry point source from node_modules, walking up the directory
/// tree to find it (handles hoisted deps in monorepos).
///
/// When `specifier` contains a subpath (e.g., `@scope/pkg/next`), resolves that
/// subpath via the package's `exports` map. Without exports, it probes extensions.
/// Returns `None` if the package is not found, the subpath cannot be resolved,
/// or the entry file is unreadable. Each read is a project read in the read
/// scope of `project_root`, so a package directory that links out of it is
/// not read.
fn read_package_entry_for_specifier(
    workspace_dir: &Path,
    project_root: &Path,
    specifier: &str,
    pkg_name: &str,
) -> Option<(String, PathBuf)> {
    let pkg_dir = find_package_dir(workspace_dir, pkg_name)?;
    let pkg_json_str = crate::discover::project_read::read_project_file(
        project_root,
        &pkg_dir.join("package.json"),
    )?;
    let pkg_json: serde_json::Value = serde_json::from_str(&pkg_json_str).ok()?;

    let subpath_key = if specifier.len() > pkg_name.len() {
        let raw = &specifier[pkg_name.len()..]; // e.g., "/next"
        format!(".{raw}") // e.g., "./next"
    } else {
        ".".to_string()
    };

    let entry_rel = resolve_package_entry(&pkg_json, &subpath_key, &pkg_dir)?;
    let entry_path = pkg_dir.join(entry_rel);
    let source = crate::discover::project_read::read_project_file(project_root, &entry_path)?;
    Some((source, entry_path))
}

/// True when `name` is an ESLint *preset*: an aggregator config package that
/// pulls in a fan of plugins, as opposed to a single plugin or parser.
///
/// - `eslint-config-airbnb`, `eslint-config-standard` -> true
/// - `@antfu/eslint-config`, `@vue/eslint-config-typescript`, `@sveltejs/eslint-config` -> true
/// - `eslint-plugin-react`, `@typescript-eslint/parser` -> false
fn is_eslint_preset(name: &str) -> bool {
    name.starts_with("eslint-config-") || name.contains("/eslint-config")
}

/// True when `name` is an ESLint-ecosystem package (plugin, shareable config,
/// parser, or import resolver) that a preset legitimately pulls in transitively.
///
/// Filters a preset's declared dependencies so only its eslint plugins / configs /
/// parsers are credited, never general-purpose runtime deps like `globals` or
/// `ansis` (crediting those could mask a genuinely-unused dep the user declared
/// for their own reasons).
fn is_eslint_ecosystem_dependency(name: &str) -> bool {
    name.starts_with("eslint-plugin-")
        || name.starts_with("eslint-config-")
        || name.starts_with("eslint-import-resolver-")
        || name.contains("/eslint-plugin")
        || name.contains("/eslint-config")
        || name.ends_with("-eslint-parser")
        || name.ends_with("/parser")
}

/// Read and parse a package's `package.json` from node_modules, walking up the
/// directory tree to find it (handles hoisted deps in monorepos).
fn read_package_json(
    workspace_dir: &Path,
    project_root: &Path,
    pkg_name: &str,
) -> Option<serde_json::Value> {
    let pkg_dir = find_package_dir(workspace_dir, pkg_name)?;
    let pkg_json_str = crate::discover::project_read::read_project_file(
        project_root,
        &pkg_dir.join("package.json"),
    )?;
    serde_json::from_str(&pkg_json_str).ok()
}

/// Credit the ESLint plugins / configs / parsers a meta-preset pulls in.
///
/// Reads the preset's own `package.json` and credits every eslint-ecosystem entry
/// in its `dependencies` / `peerDependencies` / `optionalDependencies`. Presets
/// declare their framework plugins (react, vue, svelte, ...) as (optional) peer
/// dependencies the host project installs, which is exactly the transitively-pulled
/// set that would otherwise surface as `unused-(dev-)dependency`. See issue #754.
fn credit_preset_plugin_dependencies(
    root: &Path,
    project_root: &Path,
    pkg_name: &str,
    result: &mut PluginResult,
) {
    let Some(pkg_json) = read_package_json(root, project_root, pkg_name) else {
        return;
    };
    for field in ["dependencies", "peerDependencies", "optionalDependencies"] {
        let Some(map) = pkg_json.get(field).and_then(|v| v.as_object()) else {
            continue;
        };
        for dep_name in map.keys() {
            if is_eslint_ecosystem_dependency(dep_name) {
                result.referenced_dependencies.push(dep_name.clone());
            }
        }
    }
}

/// Resolve a package entry path from its `package.json` for the given subpath key.
///
/// Subpath key is `"."` for the main entry or `"./subpath"` for named subpaths.
/// An exports map owns the package's public entries, including blocked subpaths.
/// Packages without exports retain their legacy main entry and extension probes.
pub(super) fn resolve_package_entry(
    pkg_json: &serde_json::Value,
    subpath_key: &str,
    pkg_dir: &Path,
) -> Option<String> {
    if let Some(exports) = pkg_json.get("exports").filter(|exports| !exports.is_null()) {
        return resolve_exports_subpath(exports, subpath_key);
    }

    if subpath_key == "." {
        if let Some(v) = pkg_json.get("module").and_then(|v| v.as_str()) {
            return Some(v.to_string());
        }
        if let Some(v) = pkg_json.get("main").and_then(|v| v.as_str()) {
            return Some(v.to_string());
        }
        return Some("index.js".to_string());
    }

    let bare = subpath_key.strip_prefix("./").unwrap_or(subpath_key);
    if std::path::Path::new(bare).extension().is_some() {
        return Some(bare.to_string());
    }
    let file_candidates = ["js", "mjs", "cjs"].map(|ext| format!("{bare}.{ext}"));
    let index_candidates = ["js", "mjs", "cjs"].map(|ext| format!("{bare}/index.{ext}"));
    file_candidates
        .into_iter()
        .chain(index_candidates)
        .find(|candidate| pkg_dir.join(candidate).is_file())
}

/// Resolve a subpath key against a package's `exports` field value.
///
/// Supports string and conditional entries, exact subpaths, and export patterns.
fn resolve_exports_subpath(exports: &serde_json::Value, subpath_key: &str) -> Option<String> {
    if subpath_key == "." {
        return resolve_condition_object(exports.get(".").unwrap_or(exports));
    }
    if let Some(entry) = exports.get(subpath_key) {
        return resolve_condition_object(entry);
    }

    let (_, _, entry, captured) = exports
        .as_object()?
        .iter()
        .filter_map(|(pattern, entry)| {
            let (prefix, suffix) = pattern.split_once('*')?;
            if !prefix.starts_with("./") || suffix.contains('*') {
                return None;
            }
            let captured = subpath_key.strip_prefix(prefix)?.strip_suffix(suffix)?;
            if captured.is_empty()
                || captured.contains('\\')
                || captured.split('/').any(|part| {
                    matches!(part, "." | "..") || part.eq_ignore_ascii_case("node_modules")
                })
            {
                return None;
            }
            Some((prefix.len(), suffix.len(), entry, captured))
        })
        .max_by_key(|(prefix, suffix, _, _)| (*prefix, *suffix))?;
    resolve_condition_object(entry).map(|target| target.replace('*', captured))
}

/// Condition keys tried in order when an export target is a condition object.
const EXPORT_CONDITIONS: [&str; 4] = ["import", "node", "default", "require"];

/// Resolve an export target to a file path string.
///
/// Strings resolve to themselves. Arrays resolve to their first resolvable
/// element. Condition objects recurse into the supported conditions, so nested
/// shapes such as `{"import": {"types": ..., "default": ...}}` resolve. An
/// explicit `null` target stays blocked.
fn resolve_condition_object(value: &serde_json::Value) -> Option<String> {
    match resolve_export_target(value) {
        ExportTarget::Path(target) => Some(target),
        ExportTarget::Blocked | ExportTarget::Unmatched => None,
    }
}

/// Outcome of one export target, following Node's resolution rules.
enum ExportTarget {
    /// The target resolves to this path.
    Path(String),
    /// A matched condition is `null`, so the subpath is blocked.
    Blocked,
    /// No supported condition matched, so the caller tries the next candidate.
    Unmatched,
}

/// Resolve one export target to an [`ExportTarget`].
fn resolve_export_target(value: &serde_json::Value) -> ExportTarget {
    match value {
        serde_json::Value::Null => ExportTarget::Blocked,
        serde_json::Value::String(target) => ExportTarget::Path(target.clone()),
        serde_json::Value::Array(targets) => targets
            .iter()
            .find_map(|target| match resolve_export_target(target) {
                ExportTarget::Path(path) => Some(ExportTarget::Path(path)),
                ExportTarget::Blocked | ExportTarget::Unmatched => None,
            })
            .unwrap_or(ExportTarget::Unmatched),
        serde_json::Value::Object(conditions) => EXPORT_CONDITIONS
            .iter()
            .filter_map(|key| conditions.get(*key))
            .find_map(|target| match resolve_export_target(target) {
                ExportTarget::Unmatched => None,
                resolved => Some(resolved),
            })
            .unwrap_or(ExportTarget::Unmatched),
        _ => ExportTarget::Unmatched,
    }
}

#[cfg(test)]
fn read_package_entry(root: &Path, pkg_name: &str) -> Option<(String, PathBuf)> {
    read_package_entry_for_specifier(root, root, pkg_name, pkg_name)
}

/// Resolve `ESLint` plugin short name to full package name.
///
/// - `"react"` → `"eslint-plugin-react"`
/// - `"@typescript-eslint"` → `"@typescript-eslint/eslint-plugin"`
/// - `"eslint-plugin-react"` → `"eslint-plugin-react"` (already full)
fn resolve_eslint_plugin_name(name: &str) -> String {
    crate::resolve::extract_package_name(&normalize_eslint_package_name(name, "eslint-plugin"))
}

/// Resolve `ESLint` extends name to a package dependency.
///
/// Follows the shareable-config naming rules of `ESLint`, then drops any
/// subpath, so the result is always the package name:
///
/// - `"airbnb"` → `"eslint-config-airbnb"`
/// - `"airbnb/hooks"` → `"eslint-config-airbnb"`
/// - `"eslint-config-custom/back/typescript"` → `"eslint-config-custom"`
/// - `"@scope"` → `"@scope/eslint-config"`
/// - `"@scope/eslint-config/base"` → `"@scope/eslint-config"`
/// - `"@scope/strict"` → `"@scope/eslint-config-strict"`
/// - `"plugin:react/recommended"` → `"eslint-plugin-react"`
/// - `"plugin:@scope/name/recommended"` → `"@scope/eslint-plugin-name"`
/// - `"eslint:recommended"` → `None` (built-in)
fn resolve_eslint_extends_name(name: &str) -> Option<String> {
    if name.starts_with("eslint:") {
        return None;
    }
    if let Some(rest) = name.strip_prefix("plugin:") {
        // The config name follows the last slash: `plugin:@scope/name/config`.
        let plugin_name = rest.rsplit_once('/').map_or(rest, |(plugin, _)| plugin);
        return Some(resolve_eslint_plugin_name(plugin_name));
    }
    let full_name = normalize_eslint_config_name(name);
    Some(crate::resolve::extract_package_name(&full_name))
}

const ESLINT_CONFIG_PREFIX: &str = "eslint-config";

/// Apply the `ESLint` shareable-config prefix rules to an `extends` name.
/// The subpath after the package name stays in place.
fn normalize_eslint_config_name(name: &str) -> String {
    normalize_eslint_package_name(name, ESLINT_CONFIG_PREFIX)
}

/// The package name that ESLint loads for the short name `name`, with the
/// package prefix `prefix` (`eslint-plugin` or `eslint-config`). This follows
/// the `normalizePackageName` rule of ESLint:
///
/// - `"react"` → `"eslint-plugin-react"`
/// - `"@scope"`, `"@scope/"` and `"@scope/eslint-plugin"` →
///   `"@scope/eslint-plugin"`
/// - `"@scope/name"` → `"@scope/eslint-plugin-name"`
/// - `"@scope/eslint-plugin-name"` stays as it is
/// - a backslash counts as a slash
fn normalize_eslint_package_name(name: &str, prefix: &str) -> String {
    let name = name.replace('\\', "/");
    let has_prefix = |package: &str| {
        package
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with('-'))
    };
    let Some(scoped) = name.strip_prefix('@') else {
        if name
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.starts_with('-'))
        {
            return name;
        }
        return format!("{prefix}-{name}");
    };
    let (scope, rest) = scoped.split_once('/').unwrap_or((scoped, ""));
    if rest.is_empty() || rest == prefix {
        return format!("@{scope}/{prefix}");
    }
    if has_prefix(rest.split('/').next().unwrap_or(rest)) {
        return name;
    }
    format!("@{scope}/{prefix}-{rest}")
}

/// Resolve ESLint import resolver name to a package dependency.
///
/// - `"typescript"` → `"eslint-import-resolver-typescript"`
/// - `"node"` → `None` (built-in to eslint-plugin-import)
/// - `"eslint-import-resolver-typescript"` → `"eslint-import-resolver-typescript"` (already full)
fn resolve_eslint_resolver_name(name: &str) -> Option<String> {
    if matches!(name, "node" | "webpack") {
        None
    } else if name.starts_with("eslint-import-resolver-") {
        Some(name.to_string())
    } else {
        Some(format!("eslint-import-resolver-{name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_already_full_name() {
        assert_eq!(
            resolve_eslint_plugin_name("eslint-plugin-react"),
            "eslint-plugin-react"
        );
    }

    #[test]
    fn plugin_scoped_with_subpath() {
        assert_eq!(
            resolve_eslint_plugin_name("@scope/some-plugin"),
            "@scope/eslint-plugin-some-plugin"
        );
    }

    #[test]
    fn extends_plugin_scoped() {
        assert_eq!(
            resolve_eslint_extends_name("plugin:@typescript-eslint/recommended"),
            Some("@typescript-eslint/eslint-plugin".to_string())
        );
    }

    #[test]
    fn extends_already_full_config_name() {
        assert_eq!(
            resolve_eslint_extends_name("eslint-config-prettier"),
            Some("eslint-config-prettier".to_string())
        );
    }

    #[test]
    fn extends_scoped_package() {
        assert_eq!(
            resolve_eslint_extends_name("@vue/eslint-config-typescript"),
            Some("@vue/eslint-config-typescript".to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn workspace_shared_config_uses_main_and_skips_registry_packages() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("node_modules/checkout");
        let shared = root.join("packages/eslint-config-shared");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(
            shared.join("package.json"),
            r#"{"name":"eslint-config-shared","main":"index.cjs","module":"index.mjs"}"#,
        )
        .unwrap();
        std::fs::write(shared.join("index.cjs"), "module.exports = {};").unwrap();
        std::fs::write(shared.join("index.mjs"), "export default {};").unwrap();
        let registry = root.join("node_modules/eslint-config-registry");
        std::fs::create_dir_all(&registry).unwrap();
        std::fs::write(
            registry.join("package.json"),
            r#"{"name":"eslint-config-registry","main":"index.js"}"#,
        )
        .unwrap();
        std::fs::write(registry.join("index.js"), "module.exports = {};").unwrap();
        std::os::unix::fs::symlink(
            "../packages/eslint-config-shared",
            root.join("node_modules/eslint-config-shared"),
        )
        .unwrap();

        let found = workspace_shared_config_file(
            &root,
            "shared",
            "eslint-config-shared",
            &root,
            &mut ExtendsWalk::new(&root),
        );
        assert_eq!(
            found.as_deref(),
            Some(
                root.join("packages/eslint-config-shared/index.cjs")
                    .as_path()
            )
        );
        assert_eq!(
            workspace_shared_config_file(
                &root,
                "registry",
                "eslint-config-registry",
                &root,
                &mut ExtendsWalk::new(&root),
            ),
            None
        );
    }

    #[test]
    fn extends_subpath_resolves_to_the_package() {
        let cases = [
            (
                "eslint-config-custom/back/typescript",
                "eslint-config-custom",
            ),
            ("airbnb/hooks", "eslint-config-airbnb"),
            ("@scope", "@scope/eslint-config"),
            ("@scope/eslint-config", "@scope/eslint-config"),
            ("@scope/eslint-config/back", "@scope/eslint-config"),
            (
                "@scope/eslint-config-strict/react",
                "@scope/eslint-config-strict",
            ),
            ("@vue/prettier", "@vue/eslint-config-prettier"),
            ("@vue/prettier/recommended", "@vue/eslint-config-prettier"),
        ];
        for (extends, package) in cases {
            assert_eq!(
                resolve_eslint_extends_name(extends).as_deref(),
                Some(package),
                "extends entry {extends}"
            );
        }
    }

    fn legacy_data_config_deps(file: &str, source: &str) -> Vec<String> {
        EslintPlugin
            .resolve_config(
                std::path::Path::new(file),
                source,
                std::path::Path::new("/project"),
            )
            .referenced_dependencies
    }

    #[test]
    fn scoped_plugin_names_follow_eslint_naming() {
        for (name, expected) in [
            ("@scope", "@scope/eslint-plugin"),
            ("@scope/name", "@scope/eslint-plugin-name"),
            ("@scope/eslint-plugin", "@scope/eslint-plugin"),
            ("@scope/eslint-plugin-name", "@scope/eslint-plugin-name"),
            ("@scope/", "@scope/eslint-plugin"),
            (
                "@scope/eslint-pluginish",
                "@scope/eslint-plugin-eslint-pluginish",
            ),
            ("@scope\\name", "@scope/eslint-plugin-name"),
        ] {
            assert_eq!(resolve_eslint_plugin_name(name), expected, "plugin {name}");
        }
        for (extends, expected) in [
            ("plugin:@scope/recommended", "@scope/eslint-plugin"),
            (
                "plugin:@scope/name/recommended",
                "@scope/eslint-plugin-name",
            ),
            ("plugin:react/recommended", "eslint-plugin-react"),
        ] {
            assert_eq!(
                resolve_eslint_extends_name(extends).as_deref(),
                Some(expected),
                "extends {extends}"
            );
        }
    }

    #[test]
    fn resolve_config_legacy_eslintrc_data_formats() {
        let json = r#"{
            // A comment, as ESLint allows in JSON configs.
            "parser": "@typescript-eslint/parser",
            "extends": ["plugin:@tanstack/query/recommended"]
        }"#;
        let yaml = "parser: '@typescript-eslint/parser'\nextends:\n  - plugin:@tanstack/query/recommended\n";
        for (file, source) in [
            (".eslintrc", json),
            (".eslintrc", yaml),
            (".eslintrc.yml", yaml),
            (".eslintrc.yaml", yaml),
            (
                ".eslintrc",
                "// A leading comment.\n{\"parser\": \"@typescript-eslint/parser\", \"extends\": [\"plugin:@tanstack/query/recommended\"]}",
            ),
            (
                ".eslintrc",
                "{parser: '@typescript-eslint/parser', extends: [plugin:@tanstack/query/recommended]}",
            ),
        ] {
            let deps = legacy_data_config_deps(file, source);
            for expected in ["@typescript-eslint/parser", "@tanstack/eslint-plugin-query"] {
                assert!(
                    deps.iter().any(|dep| dep == expected),
                    "{file} names {expected}, got {deps:?}"
                );
            }
        }
    }

    #[test]
    fn extends_file_of_another_package_credits_that_package() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        for dir in ["", "packages/a", "packages/b"] {
            std::fs::create_dir_all(root.join(dir)).expect("create dir");
            std::fs::write(root.join(dir).join("package.json"), "{}").expect("write manifest");
        }
        std::fs::write(
            root.join("packages/b/base.json"),
            r#"{"parser": "eslint-parser-custom"}"#,
        )
        .expect("write base");
        let config = root.join("packages/a/.eslintrc.json");
        let source = r#"{"extends": "../b/base.json"}"#;

        let result = EslintPlugin.resolve_config(&config, source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"eslint-parser-custom".to_string())
        );
        assert!(result.package_referenced_dependencies.contains(&(
            root.join("packages/b/package.json"),
            "eslint-parser-custom".to_string()
        )));
    }

    #[test]
    fn resolve_config_legacy_eslintrc() {
        let source = r#"
            module.exports = {
                parser: "@typescript-eslint/parser",
                plugins: ["react", "@typescript-eslint"],
                extends: ["airbnb", "plugin:react/recommended", "eslint:recommended"]
            };
        "#;
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new(".eslintrc.js"),
            source,
            std::path::Path::new("/project"),
        );

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@typescript-eslint/parser".to_string()));
        assert!(deps.contains(&"eslint-plugin-react".to_string()));
        assert!(deps.contains(&"@typescript-eslint/eslint-plugin".to_string()));
        assert!(deps.contains(&"eslint-config-airbnb".to_string()));
        assert!(!deps.iter().any(|d| d.contains("eslint:recommended")));
    }

    #[test]
    fn resolve_config_flat_config_imports() {
        let source = r"
            import react from 'eslint-plugin-react';
            import tseslint from 'typescript-eslint';
            export default [{}];
        ";
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new("eslint.config.js"),
            source,
            std::path::Path::new("/project"),
        );

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"eslint-plugin-react".to_string()));
        assert!(deps.contains(&"typescript-eslint".to_string()));
    }

    #[test]
    fn shared_config_following_discovers_peer_deps() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let pkg_dir = root.join("node_modules/@mock/eslint-config");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            r#"{"name": "@mock/eslint-config", "main": "index.js"}"#,
        )
        .unwrap();
        std::fs::write(
            pkg_dir.join("index.js"),
            r"
                import js from '@eslint/js';
                import ts from 'typescript-eslint';
                import svelte from 'eslint-plugin-svelte';
                export default [js.configs.recommended, ...ts.configs.recommended];
            ",
        )
        .unwrap();

        let source = r"
            import config from '@mock/eslint-config';
            export default [...config];
        ";
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(std::path::Path::new("eslint.config.js"), source, root);

        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"@mock/eslint-config".to_string()),
            "should find direct import"
        );
        assert!(
            deps.contains(&"@eslint/js".to_string()),
            "should find @eslint/js from shared config"
        );
        assert!(
            deps.contains(&"typescript-eslint".to_string()),
            "should find typescript-eslint from shared config"
        );
        assert!(
            deps.contains(&"eslint-plugin-svelte".to_string()),
            "should find eslint-plugin-svelte from shared config"
        );
    }

    #[test]
    fn is_eslint_preset_recognizes_aggregator_configs() {
        assert!(super::is_eslint_preset("eslint-config-airbnb"));
        assert!(super::is_eslint_preset("eslint-config-standard"));
        assert!(super::is_eslint_preset("@antfu/eslint-config"));
        assert!(super::is_eslint_preset("@vue/eslint-config-typescript"));
        assert!(super::is_eslint_preset("@sveltejs/eslint-config"));
        assert!(!super::is_eslint_preset("eslint-plugin-react"));
        assert!(!super::is_eslint_preset("@typescript-eslint/parser"));
        assert!(!super::is_eslint_preset("@typescript-eslint/eslint-plugin"));
        assert!(!super::is_eslint_preset("eslint"));
    }

    #[test]
    fn is_eslint_ecosystem_dependency_filters_to_eslint_packages() {
        assert!(super::is_eslint_ecosystem_dependency(
            "eslint-plugin-format"
        ));
        assert!(super::is_eslint_ecosystem_dependency(
            "@eslint-react/eslint-plugin"
        ));
        assert!(super::is_eslint_ecosystem_dependency(
            "@stylistic/eslint-plugin"
        ));
        assert!(super::is_eslint_ecosystem_dependency(
            "eslint-config-flat-gitignore"
        ));
        assert!(super::is_eslint_ecosystem_dependency(
            "@typescript-eslint/parser"
        ));
        assert!(super::is_eslint_ecosystem_dependency("vue-eslint-parser"));
        assert!(super::is_eslint_ecosystem_dependency(
            "eslint-import-resolver-typescript"
        ));
        assert!(!super::is_eslint_ecosystem_dependency("globals"));
        assert!(!super::is_eslint_ecosystem_dependency("ansis"));
        assert!(!super::is_eslint_ecosystem_dependency("cac"));
        assert!(!super::is_eslint_ecosystem_dependency("eslint"));
    }

    #[test]
    fn meta_preset_credits_declared_eslint_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let pkg_dir = root.join("node_modules/@antfu/eslint-config");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            r#"{
                "name": "@antfu/eslint-config",
                "main": "index.js",
                "dependencies": {
                    "@typescript-eslint/parser": "*",
                    "eslint-plugin-unicorn": "*",
                    "ansis": "*"
                },
                "peerDependencies": {
                    "eslint": "*",
                    "@eslint-react/eslint-plugin": "*",
                    "eslint-plugin-format": "*",
                    "eslint-plugin-react-refresh": "*"
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            pkg_dir.join("index.js"),
            "export default function antfu() {}",
        )
        .unwrap();

        let source = r"
            import antfu from '@antfu/eslint-config';
            export default antfu({ formatters: true }).append({ rules: {} });
        ";
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(std::path::Path::new("eslint.config.js"), source, root);
        let deps = &result.referenced_dependencies;

        assert!(deps.contains(&"@eslint-react/eslint-plugin".to_string()));
        assert!(deps.contains(&"eslint-plugin-format".to_string()));
        assert!(deps.contains(&"eslint-plugin-react-refresh".to_string()));
        assert!(deps.contains(&"@typescript-eslint/parser".to_string()));
        assert!(deps.contains(&"eslint-plugin-unicorn".to_string()));
        assert!(!deps.contains(&"ansis".to_string()));
    }

    #[test]
    fn plain_plugin_import_does_not_follow_preset_deps() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let pkg_dir = root.join("node_modules/eslint-plugin-import");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            r#"{
                "name": "eslint-plugin-import",
                "main": "index.js",
                "dependencies": { "eslint-plugin-unrelated": "*" }
            }"#,
        )
        .unwrap();
        std::fs::write(pkg_dir.join("index.js"), "export default {};").unwrap();

        let source = r"
            import importPlugin from 'eslint-plugin-import';
            export default [{ plugins: { import: importPlugin } }];
        ";
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(std::path::Path::new("eslint.config.js"), source, root);
        let deps = &result.referenced_dependencies;

        assert!(deps.contains(&"eslint-plugin-import".to_string()));
        assert!(!deps.contains(&"eslint-plugin-unrelated".to_string()));
    }

    #[test]
    fn shared_config_missing_node_modules_graceful() {
        let source = r"
            import config from 'some-nonexistent-config';
            export default [...config];
        ";
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new("eslint.config.js"),
            source,
            std::path::Path::new("/nonexistent"),
        );

        assert!(
            result
                .referenced_dependencies
                .contains(&"some-nonexistent-config".to_string())
        );
    }

    #[test]
    fn find_package_dir_returns_none_when_walk_finds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("apps/foo/src");
        std::fs::create_dir_all(&deep).unwrap();
        assert!(super::find_package_dir(&deep, "missing-pkg").is_none());
    }

    /// A committed `node_modules` link to a directory outside the project
    /// root is not read.
    #[test]
    #[cfg(unix)]
    fn read_package_entry_skips_a_package_dir_that_links_out_of_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("package.json"),
            r#"{"name": "linked-pkg", "main": "index.js"}"#,
        )
        .unwrap();
        std::fs::write(outside.join("index.js"), "import x from 'eslint-plugin-x';").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("node_modules/linked-pkg")).unwrap();

        assert!(super::read_package_entry(&root, "linked-pkg").is_none());
        assert!(super::read_package_json(&root, &root, "linked-pkg").is_none());
    }

    #[test]
    fn read_package_entry_exports_field() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let pkg_dir = root.join("node_modules/modern-pkg");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            r#"{"name": "modern-pkg", "exports": { ".": { "import": "./dist/index.mjs" } }}"#,
        )
        .unwrap();
        std::fs::create_dir_all(pkg_dir.join("dist")).unwrap();
        std::fs::write(
            pkg_dir.join("dist/index.mjs"),
            "import foo from 'some-dep'; export default foo;",
        )
        .unwrap();

        let (source, path) = super::read_package_entry(root, "modern-pkg").unwrap();
        assert!(source.contains("some-dep"));
        assert!(path.ends_with("dist/index.mjs"));
    }

    /// Regression test: apps/foo/eslint.config.mjs imports @scope/eslint-config,
    /// which itself imports eslint-plugin-react. Both packages list eslint-plugin-react
    /// in devDependencies. Fallow must NOT flag eslint-plugin-react as unused-devdep.
    ///
    /// The shared config lives at packages/eslint-config in the monorepo root, but
    /// its node_modules symlink is hoisted to monorepo-root/node_modules. The workspace
    /// package's eslint.config.mjs is analysed with root=apps/foo, so read_package_entry
    /// must walk up to the monorepo root to find the package.
    #[test]
    fn flat_config_workspace_package_dep_chain_traced() {
        let dir = tempfile::tempdir().unwrap();
        let monorepo_root = dir.path();
        // The hoisted package is inside the Git work tree of the app root.
        std::fs::create_dir(monorepo_root.join(".git")).unwrap();

        let shared_pkg_dir = monorepo_root.join("node_modules/@scope/eslint-config");
        std::fs::create_dir_all(&shared_pkg_dir).unwrap();
        std::fs::write(
            shared_pkg_dir.join("package.json"),
            r#"{"name": "@scope/eslint-config", "main": "index.js"}"#,
        )
        .unwrap();
        std::fs::write(
            shared_pkg_dir.join("index.js"),
            r"
                import reactPlugin from 'eslint-plugin-react';
                import storybook from 'eslint-plugin-storybook';
                export default [{ plugins: { react: reactPlugin } }];
            ",
        )
        .unwrap();

        let app_dir = monorepo_root.join("apps/foo");
        std::fs::create_dir_all(&app_dir).unwrap();
        let eslint_config_path = app_dir.join("eslint.config.mjs");
        let source = r"
            import sharedConfig from '@scope/eslint-config';
            export default [...sharedConfig];
        ";
        std::fs::write(&eslint_config_path, source).unwrap();

        let plugin = EslintPlugin;
        let result = plugin.resolve_config(&eslint_config_path, source, &app_dir);

        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"@scope/eslint-config".to_string()),
            "direct workspace package import must be listed as used: {deps:?}"
        );
        assert!(
            deps.contains(&"eslint-plugin-react".to_string()),
            "transitive dep from workspace config package must not be flagged unused: {deps:?}"
        );
        assert!(
            deps.contains(&"eslint-plugin-storybook".to_string()),
            "second transitive dep from workspace config package must not be flagged unused: {deps:?}"
        );
    }

    /// When the import uses a subpath (e.g. `@scope/eslint-config/next`),
    /// the /next file's imports must be discovered, not the package's main entry.
    #[test]
    fn flat_config_workspace_package_subpath_dep_chain_traced() {
        let dir = tempfile::tempdir().unwrap();
        let monorepo_root = dir.path();
        // The hoisted package is inside the Git work tree of the app root.
        std::fs::create_dir(monorepo_root.join(".git")).unwrap();

        let shared_pkg_dir = monorepo_root.join("node_modules/@scope/eslint-config");
        std::fs::create_dir_all(&shared_pkg_dir).unwrap();
        std::fs::write(
            shared_pkg_dir.join("package.json"),
            r#"{"name": "@scope/eslint-config", "main": "index.js"}"#,
        )
        .unwrap();
        std::fs::write(shared_pkg_dir.join("index.js"), r"export default [];").unwrap();
        std::fs::write(
            shared_pkg_dir.join("next.js"),
            r"
                import nextConfig from 'eslint-config-next';
                import reactPlugin from 'eslint-plugin-react';
                export default [{ plugins: { react: reactPlugin }, ...nextConfig }];
            ",
        )
        .unwrap();

        let app_dir = monorepo_root.join("apps/foo");
        std::fs::create_dir_all(&app_dir).unwrap();
        let eslint_config_path = app_dir.join("eslint.config.mjs");
        let source = r"
            import nextConfig from '@scope/eslint-config/next';
            export default [...nextConfig];
        ";
        std::fs::write(&eslint_config_path, source).unwrap();

        let plugin = EslintPlugin;
        let result = plugin.resolve_config(&eslint_config_path, source, &app_dir);

        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"@scope/eslint-config".to_string()),
            "scoped package name must be listed: {deps:?}"
        );
        assert!(
            deps.contains(&"eslint-plugin-react".to_string()),
            "transitive dep via subpath import must be traced: {deps:?}"
        );
        assert!(
            deps.contains(&"eslint-config-next".to_string()),
            "transitive dep via subpath import must be traced: {deps:?}"
        );
    }

    #[test]
    fn nested_export_conditions_credit_entry_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("node_modules/@repo/lint");
        std::fs::create_dir_all(package.join("dist/configs")).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{
                "name": "@repo/lint",
                "main": "./dist/index.cjs",
                "exports": {
                    ".": {
                        "import": {
                            "types": "./dist/index.d.mts",
                            "default": "./dist/index.mjs"
                        }
                    },
                    "./*": [
                        { "import": { "types": "./dist/configs/*.d.mts", "default": "./dist/configs/*.mjs" } },
                        "./dist/configs/*.cjs"
                    ],
                    "./blocked": { "import": null, "default": "./dist/configs/blocked.mjs" }
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            package.join("dist/index.cjs"),
            "module.exports = require('eslint-plugin-unused-main');",
        )
        .unwrap();
        std::fs::write(
            package.join("dist/index.mjs"),
            "import react from 'eslint-plugin-react'; export default react;",
        )
        .unwrap();
        std::fs::write(
            package.join("dist/configs/vue.mjs"),
            "import vue from 'eslint-plugin-vue'; export default vue;",
        )
        .unwrap();
        std::fs::write(
            package.join("dist/configs/blocked.mjs"),
            "import svelte from 'eslint-plugin-svelte'; export default svelte;",
        )
        .unwrap();
        let mut failures = Vec::new();
        for (specifier, dependency) in [
            ("@repo/lint", Some("eslint-plugin-react")),
            ("@repo/lint/vue", Some("eslint-plugin-vue")),
            ("@repo/lint/blocked", None),
        ] {
            let source = format!("import config from '{specifier}'; export default config;");
            let result = EslintPlugin.resolve_config(
                &dir.path().join("eslint.config.mjs"),
                &source,
                dir.path(),
            );
            let mut actual = result.referenced_dependencies;
            actual.sort();
            actual.dedup();
            let mut expected = vec!["@repo/lint".to_string()];
            expected.extend(dependency.map(str::to_string));
            if actual != expected {
                failures.push(format!(
                    "{specifier}: expected {expected:?}, got {actual:?}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn null_exports_preserve_legacy_package_entries() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("node_modules/@repo/lint");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@repo/lint","exports":null,"main":"./index.mjs"}"#,
        )
        .unwrap();
        std::fs::write(
            package.join("index.mjs"),
            "import react from 'eslint-plugin-react'; export default react;",
        )
        .unwrap();
        std::fs::write(
            package.join("feature.mjs"),
            "import vue from 'eslint-plugin-vue'; export default vue;",
        )
        .unwrap();
        let mut failures = Vec::new();
        for (specifier, dependency) in [
            ("@repo/lint", "eslint-plugin-react"),
            ("@repo/lint/feature", "eslint-plugin-vue"),
        ] {
            let source = format!("import config from '{specifier}'; export default config;");
            let result = EslintPlugin.resolve_config(
                &dir.path().join("eslint.config.mjs"),
                &source,
                dir.path(),
            );
            let mut actual = result.referenced_dependencies;
            actual.sort();
            actual.dedup();
            let expected = vec!["@repo/lint".to_string(), dependency.to_string()];
            if actual != expected {
                failures.push(format!(
                    "{specifier}: expected {expected:?}, got {actual:?}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn workspace_export_patterns_select_only_the_referenced_config() {
        let fixture = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../tests/fixtures/eslint-workspace-export-patterns");
        let dir = tempfile::tempdir().unwrap();
        // The hoisted package is inside the Git work tree of the app root.
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let package = dir.path().join("node_modules/@repo/lint");
        let mut pending = vec![fixture.join("packages/shared")];
        while let Some(source) = pending.pop() {
            for entry in std::fs::read_dir(&source).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    pending.push(entry.path());
                } else {
                    let source = entry.path();
                    let relative = source
                        .strip_prefix(fixture.join("packages/shared"))
                        .unwrap();
                    let target = package.join(relative);
                    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                    std::fs::copy(source, target).unwrap();
                }
            }
        }
        let app = dir.path().join("apps/app");
        std::fs::create_dir_all(&app).unwrap();
        let cases: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(fixture.join("cases.json")).unwrap())
                .unwrap();
        let mut failures = Vec::new();
        for case in cases.as_array().unwrap() {
            let specifier = case["specifier"].as_str().unwrap();
            let source = format!("import config from '{specifier}'; export default config;");
            let result = EslintPlugin.resolve_config(&app.join("eslint.config.mjs"), &source, &app);
            let mut expected = vec!["@repo/lint".to_string()];
            if let Some(dependency) = case["dependency"].as_str() {
                expected.push(dependency.to_string());
            }
            let mut actual = result.referenced_dependencies;
            expected.sort();
            actual.sort();
            actual.dedup();
            if actual != expected {
                failures.push(format!(
                    "{specifier}: expected {expected:?}, got {actual:?}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn resolver_webpack_builtin() {
        assert_eq!(resolve_eslint_resolver_name("webpack"), None);
    }

    #[test]
    fn resolver_already_full_name() {
        assert_eq!(
            resolve_eslint_resolver_name("eslint-import-resolver-typescript"),
            Some("eslint-import-resolver-typescript".to_string())
        );
    }

    #[test]
    fn resolve_config_resolver_object_keys() {
        let source = r#"
            module.exports = {
                settings: {
                    "import/resolver": {
                        typescript: { project: "./tsconfig.json" },
                        node: { extensions: [".js", ".ts"] }
                    }
                }
            };
        "#;
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new(".eslintrc.js"),
            source,
            std::path::Path::new("/project"),
        );

        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"eslint-import-resolver-typescript".to_string()),
            "should resolve typescript resolver"
        );
        assert!(
            !deps.iter().any(|d| d == "eslint-import-resolver-node"),
            "node resolver is built-in"
        );
    }

    #[test]
    fn resolve_config_resolver_string() {
        let source = r#"
            module.exports = {
                settings: {
                    "import/resolver": "typescript"
                }
            };
        "#;
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new(".eslintrc.js"),
            source,
            std::path::Path::new("/project"),
        );

        assert!(
            result
                .referenced_dependencies
                .contains(&"eslint-import-resolver-typescript".to_string())
        );
    }

    #[test]
    fn resolve_config_resolver_flat_config() {
        let source = r#"
            import { defineConfig } from 'eslint/config';
            export default defineConfig({
                settings: {
                    "import/resolver": {
                        typescript: { alwaysTryTypes: true }
                    }
                }
            });
        "#;
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new("eslint.config.mjs"),
            source,
            std::path::Path::new("/project"),
        );

        assert!(
            result
                .referenced_dependencies
                .contains(&"eslint-import-resolver-typescript".to_string())
        );
    }

    #[test]
    fn resolve_config_overrides_parser_json() {
        let source = r#"{
            "root": true,
            "overrides": [{ "files": ["*.ts"], "parser": "@typescript-eslint/parser" }]
        }"#;
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new(".eslintrc.json"),
            source,
            std::path::Path::new("/project"),
        );

        assert!(
            result
                .referenced_dependencies
                .contains(&"@typescript-eslint/parser".to_string()),
            "expected parser inside overrides to be detected, got: {:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    fn resolve_config_overrides_plugins_and_extends_js() {
        let source = r#"
            module.exports = {
                overrides: [
                    {
                        files: ["*.ts"],
                        plugins: ["react", "@typescript-eslint"],
                        extends: ["plugin:react/recommended", "airbnb"]
                    }
                ]
            };
        "#;
        let plugin = EslintPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new(".eslintrc.js"),
            source,
            std::path::Path::new("/project"),
        );

        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"eslint-plugin-react".to_string()),
            "plugins inside overrides should resolve to eslint-plugin-*"
        );
        assert!(
            deps.contains(&"@typescript-eslint/eslint-plugin".to_string()),
            "scoped plugins inside overrides should resolve to @scope/eslint-plugin"
        );
        assert!(
            deps.contains(&"eslint-config-airbnb".to_string()),
            "extends inside overrides should resolve to eslint-config-*"
        );
    }

    #[test]
    fn resolve_config_relative_extends_to_js_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(
            root.join("config/eslintrc.base.js"),
            r"
                module.exports = {
                    extends: ['prettier'],
                    overrides: [
                        { files: ['*.ts'], parser: '@typescript-eslint/parser', rules: {} }
                    ]
                };
            ",
        )
        .unwrap();

        let root_config = root.join(".eslintrc.json");
        let source = r#"{ "root": true, "extends": ["./config/eslintrc.base.js"] }"#;
        std::fs::write(&root_config, source).unwrap();

        let plugin = EslintPlugin;
        let result = plugin.resolve_config(&root_config, source, root);

        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"eslint-config-prettier".to_string()),
            "chained extends should be followed: {deps:?}"
        );
        assert!(
            deps.contains(&"@typescript-eslint/parser".to_string()),
            "parser in chained file's overrides should be detected: {deps:?}"
        );
        assert!(
            result.setup_files.iter().any(|path| path.ends_with(
                std::path::Path::new("config").join("eslintrc.base.js")
            )),
            "chained config file should be treated as used: {:?}",
            result.setup_files
        );
    }

    #[test]
    fn resolve_config_relative_extends_to_json_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(
            root.join("config/base.json"),
            r#"{ "extends": ["airbnb"], "parser": "@typescript-eslint/parser" }"#,
        )
        .unwrap();

        let root_config = root.join(".eslintrc.json");
        let source = r#"{ "extends": ["./config/base.json"] }"#;
        std::fs::write(&root_config, source).unwrap();

        let plugin = EslintPlugin;
        let result = plugin.resolve_config(&root_config, source, root);

        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"eslint-config-airbnb".to_string()),
            "chained JSON extends should be followed: {deps:?}"
        );
        assert!(
            deps.contains(&"@typescript-eslint/parser".to_string()),
            "parser in chained JSON file should be detected: {deps:?}"
        );
    }

    #[test]
    fn resolve_config_relative_extends_extensionless_resolves_to_cjs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(
            root.join("config/base.cjs"),
            r"module.exports = { extends: ['airbnb'] };",
        )
        .unwrap();

        let root_config = root.join(".eslintrc.json");
        let source = r#"{ "extends": ["./config/base"] }"#;
        std::fs::write(&root_config, source).unwrap();

        let plugin = EslintPlugin;
        let result = plugin.resolve_config(&root_config, source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"eslint-config-airbnb".to_string()),
            "extension-less chained extends should resolve to .cjs: {:?}",
            result.referenced_dependencies
        );
        assert!(
            result
                .setup_files
                .iter()
                .any(|path| path.ends_with(std::path::Path::new("config").join("base.cjs"))),
            "resolved extension-less config should be treated as used: {:?}",
            result.setup_files
        );
    }

    #[test]
    fn resolve_config_relative_extends_cycle_protected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let a = root.join("a.js");
        let b = root.join("b.js");
        std::fs::write(&a, r"module.exports = { extends: ['./b.js', 'airbnb'] };").unwrap();
        std::fs::write(&b, r"module.exports = { extends: ['./a.js', 'prettier'] };").unwrap();

        let plugin = EslintPlugin;
        let result = plugin.resolve_config(&a, &std::fs::read_to_string(&a).unwrap(), root);

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"eslint-config-airbnb".to_string()));
        assert!(deps.contains(&"eslint-config-prettier".to_string()));
    }

    #[test]
    fn resolve_config_relative_extends_missing_target_graceful() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let root_config = root.join(".eslintrc.json");
        let source = r#"{ "extends": ["./nope/missing.js", "airbnb"] }"#;
        std::fs::write(&root_config, source).unwrap();

        let plugin = EslintPlugin;
        let result = plugin.resolve_config(&root_config, source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"eslint-config-airbnb".to_string())
        );
    }
}
