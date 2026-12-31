//! TypeScript plugin.
//!
//! Detects TypeScript projects and parses `tsconfig.json` for references,
//! extended configs, type packages, language service plugins, content mapper
//! packages, and array extends.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fallow_config::PackageJson;
use fallow_extract::JsText;
use rustc_hash::FxHashSet;

use super::config_modules::{config_dir, credit_module};
use super::config_parser;
use super::registry::{ConfigCandidateIndex, TsconfigJsxDir};
use super::{Plugin, PluginResult, RequiredDependency};

const ENABLERS: &[&str] = &["typescript"];
const CONFIG_PATTERNS: &[&str] = &["tsconfig.json", "tsconfig.*.json"];
const ALWAYS_USED: &[&str] = &["tsconfig.json", "tsconfig.*.json"];
const TOOLING_DEPENDENCIES: &[&str] = &["typescript", "ts-node", "tsx", "ts-loader"];

/// The top-level keys of a TypeScript config. A JSON file with another key,
/// such as `rules`, is the config of a different tool.
const TSCONFIG_KEYS: &[&str] = &[
    "$schema",
    "_version",
    "angularCompilerOptions",
    "buildOptions",
    "compileOnSave",
    // A key name, not a read of the options. tsconfig-reads: allow
    "compilerOptions",
    "contentMappers",
    "display",
    "exclude",
    "extends",
    "files",
    "include",
    "mdx",
    "references",
    "ts-node",
    "typeAcquisition",
    "vueCompilerOptions",
    "watchOptions",
];

/// Language service plugins that editor extensions ship and load by name. A
/// tsconfig entry for one of them often only configures the bundled copy, so
/// a missing manifest entry is not proof of a missing package.
const EDITOR_BUNDLED_PLUGINS: &[&str] = &[
    "@angular/language-service",
    "@astrojs/ts-plugin",
    "@mdx-js/typescript-plugin",
    "@styled/typescript-styled-plugin",
    "@vue/typescript-plugin",
    "ts-lit-plugin",
    "typescript-styled-plugin",
    "typescript-svelte-plugin",
];

/// Language service plugin names that another package also provides, with
/// those packages. `@effect/tsgo` loads the Effect plugin into the TypeScript
/// Go compiler under the `@effect/language-service` name.
const PLUGIN_PROVIDERS: &[(&str, &[&str])] = &[("@effect/language-service", &["@effect/tsgo"])];

pub struct TypeScriptPlugin;

impl Plugin for TypeScriptPlugin {
    fn name(&self) -> &'static str {
        "typescript"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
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

    /// Activate on a discovered `tsconfig.json` / `tsconfig.*.json`, not only on
    /// a declared `typescript` dependency.
    ///
    /// The plugin is the sole registrar of `compilerOptions.paths` into the
    /// project-wide alias table (`PluginResult.path_aliases`). A project that
    /// configures `paths` in a tsconfig but does not list `typescript` in its
    /// package.json (or keeps `paths` in a `tsconfig.app.json` the per-file
    /// nearest-`tsconfig.json` chain never reads) would otherwise leave those
    /// aliases unregistered, so an aliased import like
    /// `@acme/internal/common/request-context` falls through to npm-package
    /// classification and surfaces as a false `unlisted-dependency` finding
    /// (issue #1911). Mirrors the config-file activation used by `danger` /
    /// `k6` / `browser-extension`.
    fn is_enabled_with_files(
        &self,
        deps: &[String],
        root: &Path,
        discovered_files: &[PathBuf],
        candidate_index: Option<&ConfigCandidateIndex>,
    ) -> bool {
        self.is_enabled_with_deps(deps, root)
            || tsconfig_present(root, discovered_files, candidate_index)
    }

    /// Activate in a package that only keeps shared configs, such as a
    /// `node.json` that extends `@tsconfig/node22`.
    fn is_enabled_with_package_json(&self, pkg: &PackageJson, root: &Path) -> bool {
        !shared_config_dependencies(pkg, root).is_empty()
    }

    fn package_json_referenced_dependencies(&self, pkg: &PackageJson, root: &Path) -> Vec<String> {
        shared_config_dependencies(pkg, root)
    }

    fn script_config_binaries(&self) -> &'static [&'static str] {
        super::tsc_project_entries::COMPILER_BINARIES
    }

    fn resolves_root_script_config(&self) -> bool {
        true
    }

    /// Read a tsconfig that a `tsc -p`, `tsc -b`, or `tsc --noEmit` script
    /// names. The files that the project type-checks in place are entry points.
    fn resolve_script_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        self.resolve_script_config_with_emit(
            ast,
            root,
            project_root,
            crate::scripts::TscEmitOverride::None,
        )
    }

    fn resolve_script_config_with_emit(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
        project_root: &Path,
        emit_override: crate::scripts::TscEmitOverride,
    ) -> PluginResult {
        let config_path = ast.path;
        let source = ast.source;
        let mut result = self.resolve_config_in_project(ast, root, project_root);
        if let Some(merged) = fallow_config::MergedTsconfig::read_with_source(config_path, source) {
            super::tsc_project_entries::add_project_entries(
                &merged,
                root,
                emit_override,
                &mut result,
            );
        }
        result
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        self.resolve_config_in_project(ast, root, root)
    }
    fn resolve_config_in_project(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        let config_path = ast.path;
        let source = ast.source;
        let mut result = PluginResult::default();

        let is_json = config_path.extension().is_some_and(|ext| ext == "json");

        if let Some(extends) = ast.string(&["extends"]) {
            if extends.starts_with('.') || extends.starts_with('/') {
                result
                    .setup_files
                    .push(root.join(extends.trim_start_matches("./")));
            } else {
                let dep = crate::resolve::extract_package_name(&extends);
                result.referenced_dependencies.push(dep);
            }
        }

        let extends_arr = ast.string_array(&["extends"]);
        for ext in &extends_arr {
            if ext.starts_with('.') || ext.starts_with('/') {
                result
                    .setup_files
                    .push(root.join(ext.trim_start_matches("./")));
            } else {
                let dep = crate::resolve::extract_package_name(ext);
                result.referenced_dependencies.push(dep);
            }
        }

        let merged = read_merged_tsconfig_guarded(config_path, source, project_root);
        // TypeScript reads `types`, `jsx`, `jsxImportSource`, `importHelpers`,
        // and `paths` through the `extends` chain, so the plugin reads the
        // merged config.
        if let Some(merged) = &merged {
            parse_tsconfig_types(merged, &mut result);
            parse_tsconfig_jsx(merged, config_path, &mut result);
            parse_tsconfig_import_helpers(merged, &mut result);
            parse_tsconfig_paths(merged, root, &mut result);
            parse_tsconfig_ts_node(ast, merged, root, project_root, &mut result);
        }

        let plugin_site = TsconfigSite {
            config_path,
            source,
            wrapper_len: usize::from(is_json),
        };
        parse_tsconfig_plugins(ast, &plugin_site, &mut result);

        parse_tsconfig_content_mappers(ast, &mut result);

        let reference_paths = parse_tsconfig_references(ast, root, &mut result);
        record_tsconfig_references(
            config_path,
            &reference_paths,
            root,
            project_root,
            &mut result,
        );

        result
    }
}

/// The dependencies of `pkg` that a shared config next to its `package.json`
/// names. The file name of a shared config, such as `node.json`, does not
/// have to start with `tsconfig`, so the shape of the file identifies it.
fn shared_config_dependencies(pkg: &PackageJson, root: &Path) -> Vec<String> {
    let declared = pkg.all_dependency_names();
    if declared.is_empty() {
        return Vec::new();
    }
    let Some(entries) = crate::discover::project_read::read_project_dir(root, root) else {
        return Vec::new();
    };
    let mut dependencies: Vec<String> = entries
        .flatten()
        .filter_map(|entry| read_shared_config_candidate(root, &entry))
        .flat_map(|source| shared_tsconfig_packages(&source))
        .filter(|package| declared.contains(package))
        .collect();
    dependencies.sort_unstable();
    dependencies.dedup();
    dependencies
}

/// Read a candidate shared TypeScript config next to `package.json`.
///
/// Entries that exist on disk but cannot be read (directories, non-regular
/// files, oversized files, and broken or escaping symlinks) are skipped before
/// calling `read_project_file`, so they do not record a missing-path probe
/// that would cancel saving the plugin cache.
fn read_shared_config_candidate(root: &Path, entry: &std::fs::DirEntry) -> Option<String> {
    let path = entry.path();
    if !is_shared_config_candidate(&path) {
        return None;
    }
    let meta = entry.metadata().ok()?;
    if meta.file_type().is_symlink() {
        if !crate::discover::project_read::is_inside_scope(root, &path)
            || !std::fs::metadata(&path).is_ok_and(|target_meta| {
                target_meta.is_file()
                    && target_meta.len() <= fallow_io::read_guard::DEFAULT_MAX_READ_BYTES
            })
        {
            crate::discover::project_read::record_traced_symlink(&path);
            return None;
        }
    } else if !meta.is_file() || meta.len() > fallow_io::read_guard::DEFAULT_MAX_READ_BYTES {
        return None;
    }
    crate::discover::project_read::read_project_file(root, &path)
}

/// Whether `path` is a JSON file that no other rule of this plugin reads.
pub fn is_shared_config_candidate(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "json")
        && path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| {
                !matches!(
                    name,
                    "package.json" | "package-lock.json" | "npm-shrinkwrap.json"
                ) && !name.starts_with("tsconfig.")
            })
}

/// Whether `source` has the shape of a shared TypeScript config that names at
/// least one package.
pub fn has_shared_tsconfig_packages(source: &str) -> bool {
    !shared_tsconfig_packages(source).is_empty()
}

/// The packages that the TypeScript config `source` names in `extends`,
/// `types`, `jsxImportSource`, `plugins` and `ts-node`. Empty for the config
/// of another tool: a TypeScript config has only [`TSCONFIG_KEYS`], and it sets
/// `compilerOptions` or `ts-node`, or extends a package or file named
/// `tsconfig`.
fn shared_tsconfig_packages(source: &str) -> Vec<String> {
    // Key names, not reads of the options. tsconfig-reads: allow
    if !["\"extends\"", "\"compilerOptions\"", "\"ts-node\""]
        .iter()
        .any(|key| source.contains(key))
    {
        return Vec::new();
    }
    let Ok(serde_json::Value::Object(config)) =
        fallow_config::jsonc::parse_to_value(source.trim_start_matches('\u{FEFF}'))
    else {
        return Vec::new();
    };
    if !config
        .keys()
        .all(|key| TSCONFIG_KEYS.contains(&key.as_str()))
    {
        return Vec::new();
    }
    let extends = match config.get("extends") {
        Some(serde_json::Value::String(target)) => vec![target.as_str()],
        targets => json_strings(targets).collect(),
    };
    // Each shared config next to a `package.json` gets its own pass, so the
    // options of a parent config do not count here. tsconfig-reads: allow
    let options = config.get("compilerOptions");
    let ts_node = config.get("ts-node");
    if options.is_none()
        && ts_node.is_none()
        && !extends.iter().any(|target| target.contains("tsconfig"))
    {
        return Vec::new();
    }
    let option = |name: &str| options.and_then(|options| options.get(name));
    let plugins = option("plugins")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|plugin| plugin.get("name")?.as_str());
    let jsx_import_source = option("jsxImportSource").and_then(serde_json::Value::as_str);
    let import_helpers = option("importHelpers").and_then(serde_json::Value::as_bool);
    let helpers = ts_node.and_then(|options| {
        ts_node_helpers_package(|name| options.get(name), import_helpers == Some(true))
    });
    extends
        .into_iter()
        .chain(plugins)
        .chain(jsx_import_source)
        .chain(ts_node.into_iter().flat_map(ts_node_modules))
        .chain(helpers)
        .filter(|target| !target.starts_with(['.', '/']))
        .map(crate::resolve::extract_package_name)
        .chain(json_strings(option("types")).flat_map(type_packages))
        .collect()
}

fn json_strings(value: Option<&serde_json::Value>) -> impl Iterator<Item = &str> {
    value
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
}

/// Read `config_path` and its `extends` chain with every parent guarded to
/// `project_root`'s read scope.
fn read_merged_tsconfig_guarded(
    config_path: &Path,
    source: &str,
    project_root: &Path,
) -> Option<fallow_config::MergedTsconfig> {
    let parsed_leaf = fallow_config::jsonc::parse_to_value::<serde_json::Value>(
        source.trim_start_matches('\u{FEFF}'),
    )
    .ok()
    .map(std::sync::Arc::new)?;
    let normalized_leaf = config_parser::lexical_normalize(config_path);
    let load = |path: &Path| {
        if config_parser::lexical_normalize(path) == normalized_leaf {
            return Some(std::sync::Arc::clone(&parsed_leaf));
        }
        let content = crate::discover::project_read::read_project_file(project_root, path)?;
        fallow_config::jsonc::parse_to_value::<serde_json::Value>(
            content.trim_start_matches('\u{FEFF}'),
        )
        .ok()
        .map(std::sync::Arc::new)
    };
    fallow_config::MergedTsconfig::read_with_loader(config_path, &load)
}

/// Credit the packages of the merged `compilerOptions.types`, with the
/// `@types/` package of each unscoped name.
fn parse_tsconfig_types(merged: &fallow_config::MergedTsconfig, result: &mut PluginResult) {
    let Some(types) = merged
        .compiler_option("types")
        .and_then(fallow_config::TsconfigValue::strings)
    else {
        return;
    };
    result
        .referenced_dependencies
        .extend(types.into_iter().flat_map(type_packages));
}

/// The packages that a `types` entry can name: the package itself, and the
/// `@types/` package of an unscoped name.
fn type_packages(entry: &str) -> impl Iterator<Item = String> + use<> {
    let base = crate::resolve::extract_package_name(entry);
    let definitions = (!base.starts_with('@')).then(|| format!("@types/{base}"));
    definitions.into_iter().chain([base])
}

/// Read the merged JSX settings of a tsconfig: credit a `jsxImportSource`
/// package, and record the runtime that the tsconfig selects for its
/// directory.
fn parse_tsconfig_jsx(
    merged: &fallow_config::MergedTsconfig,
    config_path: &Path,
    result: &mut PluginResult,
) {
    let jsx_import_source = merged.compiler_option_str("jsxImportSource");
    let has_jsx_import_source = jsx_import_source.is_some();
    if let Some(jsx_source) = jsx_import_source {
        result.referenced_dependencies.push(jsx_source.to_owned());
    }
    let automatic_react = match merged.compiler_option_str("jsx") {
        // The automatic runtime imports `react/jsx-runtime` when no
        // `jsxImportSource` names another package. The analysis credits the
        // package only when it finds a file with JSX.
        Some(mode) if AUTOMATIC_JSX_MODES.contains(&mode) => !has_jsx_import_source,
        // Vite reads these tsconfig settings for TypeScript files when the
        // Vite config sets no JSX import source.
        Some("preserve" | "react" | "react-native") => false,
        _ if has_jsx_import_source => false,
        _ => return,
    };
    let Some(dir) = config_path.parent() else {
        return;
    };
    let entry = TsconfigJsxDir {
        dir: dir.to_path_buf(),
        config_path: config_path.to_path_buf(),
        automatic_react,
    };
    if !result.tsconfig_jsx_dirs.contains(&entry) {
        result.tsconfig_jsx_dirs.push(entry);
    }
}

/// Register the merged `compilerOptions.paths` as project path aliases. The
/// first target of each pattern resolves against `baseUrl`, or against the
/// config that sets `paths`.
fn parse_tsconfig_paths(
    merged: &fallow_config::MergedTsconfig,
    root: &Path,
    result: &mut PluginResult,
) {
    let Some(paths) = merged.paths() else {
        return;
    };
    // `normalize_tsconfig_path_alias` reads a relative target against the
    // folder of its config path, here the project root.
    let root_config = root.join("tsconfig.json");
    let root_config = root_config.as_path();
    for (find, targets) in paths.patterns {
        let Some(target) = targets
            .as_array()
            .and_then(|targets| targets.iter().find_map(serde_json::Value::as_str))
        else {
            continue;
        };
        // The alias table holds project-relative targets, so a target
        // outside `root` gives no alias.
        let Some(replacement) = merged
            .resolve_path(target, &paths.base_dir)
            .and_then(|replacement| replacement.strip_prefix(root).ok().map(Path::to_path_buf))
        else {
            continue;
        };
        let Some(alias) = normalize_tsconfig_path_alias(find, &replacement, root_config, root)
        else {
            continue;
        };
        result.path_aliases.push(alias);
    }
}

/// The tsconfig `jsx` modes that select the automatic JSX runtime.
const AUTOMATIC_JSX_MODES: &[&str] = &["react-jsx", "react-jsxdev"];

/// Whether a `tsconfig.json` / `tsconfig.*.json` is present under `root`.
///
/// tsconfig files are non-source config candidates, so they never appear in the
/// activation call's `discovered_files`; outside production mode the discovery
/// walk's config index carries them (nested anywhere under `root`), and in
/// production (`candidate_index` is `None`) bounded probes cover the root and
/// unique source ancestors, matching the config search roots used after
/// activation without introducing a recursive filesystem walk.
fn tsconfig_present(
    root: &Path,
    discovered_files: &[PathBuf],
    candidate_index: Option<&ConfigCandidateIndex>,
) -> bool {
    match candidate_index {
        Some(index) => {
            index.any_descendant_contains(root, OsStr::new("tsconfig.json"))
                || tsconfig_variant_matcher()
                    .is_some_and(|matcher| index.any_descendant_matches(root, matcher))
        }
        None => source_ancestor_has_tsconfig(root, discovered_files),
    }
}

/// Cached matcher for the wildcard config filename (`tsconfig.app.json`,
/// `tsconfig.base.json`). Excludes the exact `tsconfig.json`, handled separately.
/// The pattern is a compile-time constant, so `None` is unreachable in practice.
fn tsconfig_variant_matcher() -> Option<&'static fallow_config::PathMatcher> {
    static MATCHER: OnceLock<Option<fallow_config::PathMatcher>> = OnceLock::new();
    MATCHER
        .get_or_init(|| {
            globset::Glob::new("tsconfig.*.json")
                .ok()
                .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
        })
        .as_ref()
}

/// Production-mode fallback over the root and unique directories containing or
/// containing ancestors of discovered source files.
fn source_ancestor_has_tsconfig(root: &Path, discovered_files: &[PathBuf]) -> bool {
    source_ancestor_has_tsconfig_with(root, discovered_files, directory_has_tsconfig)
}

fn source_ancestor_has_tsconfig_with(
    root: &Path,
    discovered_files: &[PathBuf],
    mut has_tsconfig: impl FnMut(&Path) -> bool,
) -> bool {
    if has_tsconfig(root) {
        return true;
    }

    let mut probed = FxHashSet::default();
    probed.insert(root.to_path_buf());
    for file in discovered_files {
        let Some(parent) = file.parent() else {
            continue;
        };
        for ancestor in parent.ancestors().take_while(|dir| dir.starts_with(root)) {
            if probed.insert(ancestor.to_path_buf()) && has_tsconfig(ancestor) {
                return true;
            }
        }
    }
    false
}

fn directory_has_tsconfig(directory: &Path) -> bool {
    crate::discover::project_read::record_traced_dir(directory);
    if crate::discover::project_read::is_probed_file(&directory.join("tsconfig.json")) {
        return true;
    }
    let Some(matcher) = tsconfig_variant_matcher() else {
        return false;
    };
    crate::discover::project_read::with_listed_dir_entries(directory, |entries| {
        entries
            .iter()
            .any(|entry| matcher.is_match(Path::new(entry.name.as_ref())))
    })
    .unwrap_or_else(|| {
        std::fs::read_dir(directory).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| matcher.is_match(Path::new(&entry.file_name())))
        })
    })
}

fn normalize_tsconfig_path_alias(
    find: &str,
    replacement: &Path,
    config_path: &Path,
    root: &Path,
) -> Option<(String, String)> {
    let normalized_find = find.strip_suffix('*').unwrap_or(find).to_string();
    if normalized_find.is_empty() {
        return None;
    }
    let replacement = config_parser::path_to_config_string(replacement);
    let normalized_replacement = replacement
        .strip_suffix("/*")
        .or_else(|| replacement.strip_suffix('*'))
        .unwrap_or(&replacement);
    let normalized_replacement =
        config_parser::normalize_config_path(normalized_replacement, config_path, root)?;

    Some((normalized_find, normalized_replacement))
}

/// The tsconfig file as written, to place a finding on a value of the parsed
/// source. A JSON tsconfig is parsed inside a wrapper of `wrapper_len` bytes.
struct TsconfigSite<'a> {
    config_path: &'a Path,
    source: &'a str,
    wrapper_len: usize,
}

/// Extract `compilerOptions.plugins[].name` from a tsconfig as referenced
/// dependencies.
///
/// TypeScript loads each plugin package by name, so a bare name is also a
/// required dependency. A path names a local plugin file, not a package.
fn parse_tsconfig_plugins(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    site: &TsconfigSite<'_>,
    result: &mut PluginResult,
) {
    use oxc_ast::ast::Expression;

    let Some(program) = ast.literal() else {
        return;
    };
    let Some(obj) = config_parser::find_config_object(program) else {
        return;
    };

    // A finding points to a span of this file, so the reader walks the
    // syntax tree of this file. A parent config that matches the config
    // patterns gets its own pass. tsconfig-reads: allow
    let Some(compiler_opts) = find_object_property_object(obj, "compilerOptions") else {
        return;
    };

    let plugins_arr = compiler_opts.properties.iter().find_map(|prop| {
        use oxc_ast::ast::ObjectPropertyKind;
        if let ObjectPropertyKind::ObjectProperty(p) = prop
            && object_property_key_is(&p.key, "plugins")
            && let Expression::ArrayExpression(arr) = &p.value
        {
            return Some(arr);
        }
        None
    });
    let Some(plugins_arr) = plugins_arr else {
        return;
    };

    for el in &plugins_arr.elements {
        if let Some(Expression::ObjectExpression(plugin_obj)) = el.as_expression() {
            collect_tsconfig_plugin_name(plugin_obj, site, result);
        }
    }
}

/// True when an object-property key is the static identifier or string literal `name`.
fn object_property_key_is(key: &oxc_ast::ast::PropertyKey, name: &str) -> bool {
    use oxc_ast::ast::PropertyKey;
    match key {
        PropertyKey::StaticIdentifier(id) => id.name == name,
        PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => s.value == name,
        _ => false,
    }
}

/// Find a named object-valued property inside `obj`.
fn find_object_property_object<'a>(
    obj: &'a oxc_ast::ast::ObjectExpression<'a>,
    name: &str,
) -> Option<&'a oxc_ast::ast::ObjectExpression<'a>> {
    use oxc_ast::ast::{Expression, ObjectPropertyKind};
    obj.properties.iter().find_map(|prop| {
        if let ObjectPropertyKind::ObjectProperty(p) = prop
            && object_property_key_is(&p.key, name)
            && let Expression::ObjectExpression(inner) = &p.value
        {
            return Some(&**inner);
        }
        None
    })
}

/// Push the `name` field of a single tsconfig plugin object as a referenced dependency.
fn collect_tsconfig_plugin_name(
    plugin_obj: &oxc_ast::ast::ObjectExpression,
    site: &TsconfigSite<'_>,
    result: &mut PluginResult,
) {
    use oxc_ast::ast::{Expression, ObjectPropertyKind};
    for prop in &plugin_obj.properties {
        if let ObjectPropertyKind::ObjectProperty(p) = prop
            && object_property_key_is(&p.key, "name")
            && let Expression::StringLiteral(s) = &p.value
        {
            let name = s.value.text();
            let dep = crate::resolve::extract_package_name(&name);
            if config_parser::is_package_specifier(&name)
                && !name.starts_with('.')
                && !EDITOR_BUNDLED_PLUGINS.contains(&dep.as_str())
            {
                let offset = (s.span.start as usize).saturating_sub(site.wrapper_len);
                let providers = PLUGIN_PROVIDERS
                    .iter()
                    .find_map(|(plugin, providers)| (*plugin == dep).then_some(*providers))
                    .unwrap_or_default();
                result.required_dependencies.push(
                    RequiredDependency::at_offset(
                        dep.clone(),
                        site.config_path,
                        site.source,
                        offset,
                        true,
                    )
                    .with_providers(providers),
                );
            }
            result.referenced_dependencies.push(dep);
        }
    }
}

/// Extract `contentMappers[].package` from a tsconfig as referenced dependencies.
///
/// TypeScript 7.1 loads each named package to map non-TypeScript files (for
/// example `.vue`) into the program. Relative and absolute paths name local
/// files, not packages, so they credit no dependency.
fn parse_tsconfig_content_mappers(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    result: &mut PluginResult,
) {
    use oxc_ast::ast::{Expression, ObjectPropertyKind};

    let Some(program) = ast.literal() else {
        return;
    };
    let Some(obj) = config_parser::find_config_object(program) else {
        return;
    };

    let mappers = obj.properties.iter().find_map(|prop| {
        if let ObjectPropertyKind::ObjectProperty(p) = prop
            && object_property_key_is(&p.key, "contentMappers")
            && let Expression::ArrayExpression(arr) = &p.value
        {
            return Some(arr);
        }
        None
    });
    let Some(mappers) = mappers else {
        return;
    };

    for el in &mappers.elements {
        let Some(Expression::ObjectExpression(mapper)) = el.as_expression() else {
            continue;
        };
        for prop in &mapper.properties {
            if let ObjectPropertyKind::ObjectProperty(p) = prop
                && object_property_key_is(&p.key, "package")
                && let Expression::StringLiteral(s) = &p.value
            {
                let specifier = s.value.text();
                if specifier.is_empty() || specifier.starts_with('.') || specifier.starts_with('/')
                {
                    continue;
                }
                let dep = crate::resolve::extract_package_name(&specifier);
                result.referenced_dependencies.push(dep);
            }
        }
    }
}

/// Credit the modules that the `ts-node` options of a config and of the
/// configs that it extends name. `ts-node` resolves each module from the
/// config that names it. An installed config names modules of its own package,
/// but its other options still apply to the project.
fn parse_tsconfig_ts_node(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    merged: &fallow_config::MergedTsconfig,
    root: &Path,
    project_root: &Path,
    result: &mut PluginResult,
) {
    let mut merged_options = serde_json::Map::new();
    let mut read = |source: &str, dir: Option<&Path>| {
        if !source.contains("\"ts-node\"") {
            return;
        }
        let Ok(serde_json::Value::Object(mut config)) =
            fallow_config::jsonc::parse_to_value(source.trim_start_matches('\u{FEFF}'))
        else {
            return;
        };
        let Some(options) = config.remove("ts-node") else {
            return;
        };
        if let Some(dir) = dir {
            for module in ts_node_modules(&options) {
                credit_module(result, dir, module);
            }
        }
        // `ts-node` replaces each option as a whole, also `compilerOptions`.
        if let serde_json::Value::Object(options) = options {
            for (name, value) in options {
                merged_options.entry(name).or_insert(value);
            }
        }
    };
    read(ast.source, Some(config_dir(ast, root)));
    // The nearest config wins, and the list starts at the farthest one.
    for path in merged.extended_configs().iter().rev() {
        let is_installed = path.iter().any(|part| part == "node_modules");
        if let Some(source) = crate::discover::project_read::read_project_file(project_root, path) {
            read(&source, path.parent().filter(|_| !is_installed));
        }
    }
    if merged_options.is_empty() {
        return;
    }
    let import_helpers = merged.compiler_option_bool("importHelpers") == Some(true);
    result.referenced_dependencies.extend(
        ts_node_helpers_package(|name| merged_options.get(name), import_helpers)
            .map(ToOwned::to_owned),
    );
}

/// The modules that `ts-node` options name: the `require` list, the
/// `compiler` and the `transpiler`, which can be a `[name, options]` pair.
fn ts_node_modules(options: &serde_json::Value) -> impl Iterator<Item = &str> {
    json_strings(options.get("require"))
        .chain(options.get("compiler").and_then(serde_json::Value::as_str))
        .chain(options.get("transpiler").and_then(ts_node_transpiler))
}

fn ts_node_transpiler(transpiler: &serde_json::Value) -> Option<&str> {
    transpiler.get(0).unwrap_or(transpiler).as_str()
}

/// The package that the output of `ts-node` imports its helpers from.
/// `option` reads an option of the `ts-node` section. `import_helpers` is the
/// value of the config, which the section can override.
fn ts_node_helpers_package<'a>(
    option: impl Fn(&str) -> Option<&'a serde_json::Value>,
    import_helpers: bool,
) -> Option<&'static str> {
    // The options of the `ts-node` section, not of the config. tsconfig-reads: allow
    let own_import_helpers = option("compilerOptions")
        .and_then(|options| options.get("importHelpers"))
        .and_then(serde_json::Value::as_bool);
    if !own_import_helpers.unwrap_or(import_helpers) {
        return None;
    }
    // A `transpiler` runs also when `swc` is `false`.
    let runs_swc = match option("transpiler").and_then(ts_node_transpiler) {
        Some(transpiler) => transpiler.starts_with("ts-node/transpilers/swc"),
        None => option("swc").and_then(serde_json::Value::as_bool) == Some(true),
    };
    Some(if runs_swc { "@swc/helpers" } else { "tslib" })
}

/// Credit `tslib` when the merged `compilerOptions.importHelpers` is `true`.
/// TypeScript emits helper imports from `tslib` without any source import.
fn parse_tsconfig_import_helpers(
    merged: &fallow_config::MergedTsconfig,
    result: &mut PluginResult,
) {
    if merged.compiler_option_bool("importHelpers") == Some(true) {
        result.referenced_dependencies.push("tslib".to_owned());
    }
}

/// Resolve a `references[].path` entry against `base_dir`, normalizing
/// separators and appending `tsconfig.json` when the target is a directory path.
pub(super) fn resolve_reference_tsconfig(base_dir: &Path, ref_path: &str) -> PathBuf {
    let normalized_ref = config_parser::path_from_config_string(ref_path);
    let target = config_parser::lexical_normalize(&base_dir.join(normalized_ref));
    if target.extension().is_some_and(|ext| ext == "json") {
        target
    } else {
        target.join("tsconfig.json")
    }
}

/// Extract raw `references[].path` entries from a parsed tsconfig JSON value.
pub(super) fn extract_reference_paths_from_value(value: &serde_json::Value) -> Vec<String> {
    value
        .get("references")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("path")?.as_str().map(ToOwned::to_owned))
        .collect()
}

/// Record in-root `references[].path` tsconfig files on `result` so the
/// post-plugin tsconfig pass can inspect custom-named leaves and preserve
/// explicitly referenced configs from base-config pruning.
fn record_tsconfig_references(
    config_path: &Path,
    reference_paths: &[String],
    root: &Path,
    project_root: &Path,
    result: &mut PluginResult,
) {
    if reference_paths.is_empty() {
        return;
    }
    let base_dir = config_path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(root);
    for ref_path in reference_paths {
        let target = resolve_reference_tsconfig(base_dir, ref_path);
        if config_parser::is_inside_root(&target, project_root)
            && !result.tsconfig_references.contains(&target)
        {
            result.tsconfig_references.push(target);
        }
    }
}

/// Extract `references[].path` from a tsconfig, add them as setup files, and
/// return the raw path strings.
/// Extract `references[].path` from a tsconfig and add them as setup files.
fn parse_tsconfig_references(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    result: &mut PluginResult,
) -> Vec<String> {
    let mut paths = Vec::new();
    use oxc_ast::ast::{Expression, ObjectPropertyKind};

    let Some(obj) = ast.literal().and_then(config_parser::find_config_object) else {
        return paths;
    };
    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else {
            continue;
        };
        let Expression::ArrayExpression(arr) = &p.value else {
            continue;
        };
        if !object_property_key_is(&p.key, "references") {
            continue;
        }
        for element in &arr.elements {
            let Some(Expression::ObjectExpression(reference)) = element.as_expression() else {
                continue;
            };
            for property in &reference.properties {
                if let ObjectPropertyKind::ObjectProperty(path) = property
                    && object_property_key_is(&path.key, "path")
                    && let Expression::StringLiteral(value) = &path.value
                {
                    paths.push(value.value.text().into_owned());
                    result
                        .setup_files
                        .push(reference_target(root, &value.value.text()));
                }
            }
        }
    }
    paths
}

/// A project reference names a config file or the folder that contains it.
fn reference_target(root: &Path, path: &str) -> std::path::PathBuf {
    let target = root.join(path.trim_start_matches("./"));
    if target.extension().is_some_and(|ext| ext == "json") {
        target
    } else {
        target.join("tsconfig.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activates_from_declared_typescript_dependency() {
        let plugin = TypeScriptPlugin;
        let deps = vec!["typescript".to_string()];

        assert!(plugin.is_enabled_with_deps(&deps, Path::new("/project")));
        assert!(plugin.is_enabled_with_files(&deps, Path::new("/project"), &[], None));
    }

    #[test]
    fn activates_from_nested_tsconfig_variant_via_index() {
        // A `tsconfig.app.json` (the issue #1911 shape) is a config candidate,
        // not a source file, so it reaches the plugin through the discovery
        // index rather than `discovered_files`. Activation must fire even with
        // no `typescript` dependency, so the plugin's `compilerOptions.paths`
        // are registered project-wide.
        let plugin = TypeScriptPlugin;
        let tsconfig = PathBuf::from("/repo/apps/web/tsconfig.app.json");
        let index = ConfigCandidateIndex::build(std::iter::once(tsconfig.as_path()));

        assert!(plugin.is_enabled_with_files(&[], Path::new("/repo"), &[], Some(&index)));
        // Scoping: a tsconfig under a different root does not activate this root.
        assert!(!plugin.is_enabled_with_files(&[], Path::new("/other"), &[], Some(&index)));
    }

    #[test]
    fn activates_from_root_tsconfig_json_via_index() {
        let plugin = TypeScriptPlugin;
        let tsconfig = PathBuf::from("/repo/tsconfig.json");
        let index = ConfigCandidateIndex::build(std::iter::once(tsconfig.as_path()));

        assert!(plugin.is_enabled_with_files(&[], Path::new("/repo"), &[], Some(&index)));
    }

    #[test]
    fn does_not_activate_without_tsconfig_or_dependency() {
        let plugin = TypeScriptPlugin;
        let unrelated = PathBuf::from("/repo/src/index.ts");
        let index = ConfigCandidateIndex::build(std::iter::once(unrelated.as_path()));

        assert!(!plugin.is_enabled_with_files(&[], Path::new("/repo"), &[], Some(&index)));
    }

    #[test]
    fn similarly_named_files_do_not_activate_wildcard_matcher() {
        let plugin = TypeScriptPlugin;
        // A `mytsconfig.app.json` / `tsconfig.app.jsonc` must not match the
        // `tsconfig.*.json` wildcard.
        for name in ["/repo/mytsconfig.app.json", "/repo/tsconfig.app.jsonc"] {
            let path = PathBuf::from(name);
            let index = ConfigCandidateIndex::build(std::iter::once(path.as_path()));
            assert!(
                !plugin.is_enabled_with_files(&[], Path::new("/repo"), &[], Some(&index)),
                "{name} should not activate the plugin"
            );
        }
    }

    #[test]
    fn activates_from_root_tsconfig_variant_filesystem_probe() {
        // Production mode passes `candidate_index: None`; a root-level tsconfig
        // variant is found via the bounded filesystem probe.
        let plugin = TypeScriptPlugin;
        let tmp = tempfile::tempdir().expect("temp dir");
        std::fs::write(tmp.path().join("tsconfig.base.json"), "{}").expect("write tsconfig");

        assert!(plugin.is_enabled_with_files(&[], tmp.path(), &[], None));
    }

    #[test]
    fn activates_from_nested_tsconfig_variant_via_production_source_ancestor() {
        let plugin = TypeScriptPlugin;
        let tmp = tempfile::tempdir().expect("temp dir");
        let app = tmp.path().join("apps/web");
        std::fs::create_dir_all(app.join("src")).expect("create source directory");
        std::fs::write(app.join("tsconfig.app.json"), "{}").expect("write tsconfig");
        let source = app.join("src/main.ts");
        std::fs::write(&source, "export {};").expect("write source");

        assert!(plugin.is_enabled_with_files(&[], tmp.path(), &[source], None));
    }

    #[test]
    fn production_source_ancestor_probe_stays_bounded_to_root() {
        let plugin = TypeScriptPlugin;
        let tmp = tempfile::tempdir().expect("temp dir");
        let project = tmp.path().join("project");
        let sibling = tmp.path().join("sibling");
        std::fs::create_dir_all(project.join("src")).expect("create project source directory");
        std::fs::create_dir_all(&sibling).expect("create sibling directory");
        std::fs::write(sibling.join("tsconfig.app.json"), "{}").expect("write tsconfig");
        let source = project.join("src/main.ts");
        std::fs::write(&source, "export {};").expect("write source");

        assert!(!plugin.is_enabled_with_files(&[], &project, &[source], None));
    }

    #[test]
    fn production_source_ancestor_probe_checks_root_first_and_stops() {
        let root = PathBuf::from("repo");
        let source = root.join("apps/web/src/main.ts");
        let mut probed = Vec::new();

        assert!(source_ancestor_has_tsconfig_with(
            &root,
            &[source],
            |directory| {
                probed.push(directory.to_path_buf());
                directory == root
            }
        ));
        assert_eq!(probed, vec![root]);
    }

    #[test]
    fn production_source_ancestor_probe_checks_unique_ancestors_immediately() {
        let root = PathBuf::from("repo");
        let files = [
            root.join("apps/web/src/main.ts"),
            root.join("apps/web/src/other.ts"),
            root.join("apps/web/tests/main.ts"),
        ];
        let mut probed = Vec::new();

        assert!(!source_ancestor_has_tsconfig_with(
            &root,
            &files,
            |directory| {
                probed.push(directory.to_path_buf());
                false
            }
        ));
        assert_eq!(
            probed,
            vec![
                root.clone(),
                root.join("apps/web/src"),
                root.join("apps/web"),
                root.join("apps"),
                root.join("apps/web/tests"),
            ]
        );
    }

    #[test]
    fn resolve_config_extends_package_with_trailing_line_comment() {
        let source = "{\"extends\": \"@tsconfig/node18/tsconfig.json\"}\n// no final newline";
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@tsconfig/node18".to_string())
        );
    }

    #[test]
    fn resolve_config_extends_relative_path() {
        let source = r#"{"extends": "./tsconfig.base.json"}"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(result.referenced_dependencies.is_empty());
        assert!(
            result
                .setup_files
                .contains(&std::path::PathBuf::from("/project/tsconfig.base.json"))
        );
    }

    #[test]
    fn resolve_config_extends_array() {
        let source = r#"{"extends": ["./tsconfig.base.json", "@tsconfig/node18/tsconfig.json"]}"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .setup_files
                .contains(&std::path::PathBuf::from("/project/tsconfig.base.json"))
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@tsconfig/node18".to_string())
        );
    }

    #[test]
    fn resolve_config_compiler_options_types() {
        let source = r#"{"compilerOptions": {"types": ["node", "jest"]}}"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@types/node".to_string()));
        assert!(deps.contains(&"node".to_string()));
        assert!(deps.contains(&"@types/jest".to_string()));
        assert!(deps.contains(&"jest".to_string()));
    }

    fn resolve_project_tsconfig(root: &Path) -> PluginResult {
        let config_path = root.join("tsconfig.json");
        let source = std::fs::read_to_string(&config_path).expect("read tsconfig");
        TypeScriptPlugin.resolve_fixture(&config_path, &source, root)
    }

    #[test]
    fn jsx_setting_from_extends_records_the_automatic_runtime() {
        // Issue #4980: `jsx` comes only from the config that tsconfig.json
        // extends.
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("base.json"),
            r#"{"compilerOptions":{"jsx":"react-jsx"}}"#,
        )
        .expect("write base");
        std::fs::write(root.join("tsconfig.json"), r#"{"extends":"./base.json"}"#)
            .expect("write tsconfig");
        let result = resolve_project_tsconfig(root);
        assert_eq!(
            result.tsconfig_jsx_dirs,
            vec![TsconfigJsxDir {
                dir: root.to_path_buf(),
                config_path: root.join("tsconfig.json"),
                automatic_react: true,
            }]
        );
    }

    #[test]
    fn paths_target_at_or_outside_the_root_gives_no_alias() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        std::fs::create_dir_all(root.join("packages/app")).expect("package folder");
        std::fs::write(
            root.join("packages/app/tsconfig.json"),
            r#"{"compilerOptions":{"paths":{"@/*":["./*"],"@shared/*":["../../../shared/*"],"@lib/*":["./lib/*"]}}}"#,
        )
        .expect("write tsconfig");
        let config_path = root.join("packages/app/tsconfig.json");
        let source = std::fs::read_to_string(&config_path).expect("read tsconfig");
        let result =
            TypeScriptPlugin.resolve_fixture(&config_path, &source, &root.join("packages/app"));
        assert_eq!(
            result.path_aliases,
            vec![("@lib/".to_string(), "lib".to_string())]
        );
    }

    #[test]
    fn every_extends_shape_gives_the_jsx_setting_and_paths() {
        for shape in fallow_config::TsconfigExtendsShape::ALL {
            let dir = tempfile::tempdir().expect("temp dir");
            let root = dir.path();
            shape.write(root);
            let result = resolve_project_tsconfig(root);
            assert_eq!(
                result.tsconfig_jsx_dirs,
                vec![TsconfigJsxDir {
                    dir: root.to_path_buf(),
                    config_path: root.join("tsconfig.json"),
                    automatic_react: true,
                }],
                "{}: jsx",
                shape.name()
            );
            assert_eq!(
                result.path_aliases,
                vec![("@app/".to_string(), "src".to_string())],
                "{}: paths",
                shape.name()
            );
        }
    }

    #[test]
    fn resolve_config_jsx_import_source() {
        let source = r#"{"compilerOptions": {"jsxImportSource": "react"}}"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"react".to_string())
        );
    }

    #[test]
    fn resolve_config_extracts_path_aliases_from_paths() {
        let source = r#"{
            "compilerOptions": {
                "paths": {
                    "@/*": ["./src/*"],
                    "@shared/*": ["./shared/*", "./fallback/*"]
                }
            }
        }"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/tsconfig.app.json"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![
                ("@/".to_string(), "src".to_string()),
                ("@shared/".to_string(), "shared".to_string())
            ]
        );
    }

    #[test]
    fn resolve_config_drops_wildcard_only_path_alias() {
        let source = r#"{
            "compilerOptions": {
                "paths": {
                    "*": ["./src/*"],
                    "@/*": ["./src/*"]
                }
            }
        }"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![("@/".to_string(), "src".to_string())],
        );
    }

    #[test]
    fn resolve_config_compiler_options_plugins() {
        let source =
            r#"{"compilerOptions": {"plugins": [{"name": "typescript-plugin-css-modules"}]}}"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"typescript-plugin-css-modules".to_string())
        );
    }

    #[test]
    fn resolve_config_ts_node_options_credit_modules() {
        let root = &std::env::temp_dir().join("fallow-ts-node-options");
        let resolve = |compiler_options: &str, options: &str| {
            TypeScriptPlugin.resolve_fixture(
                &root.join("config/tsconfig.json"),
                &format!(r#"{{ "compilerOptions": {compiler_options}, "ts-node": {options} }}"#),
                root,
            )
        };
        let result = resolve(
            "{}",
            r#"{
                "require": ["tsconfig-paths/register", "@scope/hooks", "./hook.js"],
                "compiler": "ts-patch/compiler",
                "transpiler": ["custom-transpiler", { "a": "option" }],
                "scopeDir": "not-a-package",
            }"#,
        );
        assert_eq!(
            result.referenced_dependencies,
            [
                "tsconfig-paths",
                "@scope/hooks",
                "ts-patch",
                "custom-transpiler"
            ]
        );
        assert_eq!(result.setup_files, [root.join("config/hook.js")]);

        let helpers = r#"{ "importHelpers": true }"#;
        for (compiler_options, options, expected) in [
            (helpers, r#"{ "swc": true }"#, "@swc/helpers"),
            (
                helpers,
                r#"{ "transpiler": "ts-node/transpilers/swc" }"#,
                "ts-node,@swc/helpers",
            ),
            (
                "{}",
                r#"{ "swc": true, "compilerOptions": { "importHelpers": true } }"#,
                "@swc/helpers",
            ),
            (
                "{}",
                r#"{ "compilerOptions": { "importHelpers": true } }"#,
                "tslib",
            ),
            (
                helpers,
                r#"{ "swc": true, "compilerOptions": { "importHelpers": false } }"#,
                "",
            ),
            ("{}", r#"{ "swc": true }"#, ""),
            (
                helpers,
                r#"{ "swc": false, "transpiler": "ts-node/transpilers/swc" }"#,
                "ts-node,@swc/helpers",
            ),
        ] {
            let mut packages = resolve(compiler_options, options).referenced_dependencies;
            // Another reader credits `tslib` for the `compilerOptions` of the config.
            packages.retain(|name| name != "tslib" || compiler_options == "{}");
            assert_eq!(packages.join(","), expected, "{compiler_options} {options}");
        }
    }

    /// The file name of a base config does not have to match the config
    /// patterns of the plugin.
    #[test]
    fn ts_node_options_of_extended_and_shared_configs_credit_modules() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        for (folder, module) in [("config", "tsconfig-paths"), ("node_modules/base", "other")] {
            std::fs::create_dir_all(root.join(folder)).expect("create folder");
            std::fs::write(
                root.join(folder).join("base.json"),
                format!(r#"{{ "ts-node": {{ "require": ["{module}/register", "./hook.js"] }} }}"#),
            )
            .expect("write config");
        }
        let result = TypeScriptPlugin.resolve_fixture(
            &root.join("tsconfig.json"),
            r#"{ "extends": ["./config/base.json", "./node_modules/base/base.json"] }"#,
            &root,
        );
        assert_eq!(result.referenced_dependencies, ["tsconfig-paths"]);
        assert!(result.setup_files.contains(&root.join("config/hook.js")));

        for (name, extends, helpers) in [("far", "", false), ("near", "./far.json", true)] {
            std::fs::write(
                root.join(name).with_extension("json"),
                format!(
                    r#"{{ "extends": "{extends}", "ts-node": {{ "swc": true, "compilerOptions": {{ "importHelpers": {helpers} }} }} }}"#
                ),
            )
            .expect("write config");
        }
        std::fs::write(
            root.join("node_modules/base/swc.json"),
            r#"{ "ts-node": { "transpiler": "ts-node/transpilers/swc", "compilerOptions": { "importHelpers": true } } }"#,
        )
        .expect("write config");
        for (extends, own, helpers) in [
            ("./near.json", "{}", "@swc/helpers"),
            ("./near.json", r#"{ "swc": false }"#, "tslib"),
            ("./near.json", r#"{ "compilerOptions": {} }"#, ""),
            ("./node_modules/base/swc.json", "{}", "@swc/helpers"),
            (
                "./node_modules/base/swc.json",
                r#"{ "swc": false }"#,
                "@swc/helpers",
            ),
        ] {
            let result = TypeScriptPlugin.resolve_fixture(
                &root.join("tsconfig.json"),
                &format!(r#"{{ "extends": "{extends}", "ts-node": {own} }}"#),
                &root,
            );
            let packages = result.referenced_dependencies.join(",");
            assert_eq!(packages, helpers, "{extends} {own}");
        }

        assert_eq!(
            shared_tsconfig_packages(
                r#"{"ts-node": {"require": ["tsconfig-paths/register", "./hook.js"]}}"#
            ),
            ["tsconfig-paths"]
        );
    }

    #[test]
    fn resolve_config_content_mappers_credits_packages() {
        let source = r#"{
            "compilerOptions": {"strict": true},
            "contentMappers": [
                {"package": "@vue/content-mapper", "extensions": [".vue"]},
                {"package": "svelte-content-mapper/register", "extensions": [".svelte"]},
                {"package": "./local/mapper.js", "extensions": [".foo"]}
            ]
        }"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(
            result.referenced_dependencies,
            vec![
                "@vue/content-mapper".to_string(),
                "svelte-content-mapper".to_string(),
            ]
        );
    }

    #[test]
    fn resolve_config_null_content_mappers_credits_nothing() {
        let source = r#"{"contentMappers": null}"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(result.referenced_dependencies.is_empty());
    }

    #[test]
    fn resolve_config_references_accept_direct_tsconfig_files() {
        let source = r#"{
            "references": [
                {"path": "./tsconfig.app.json"},
                {"path": "./packages/ui"}
            ]
        }"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );

        assert!(
            result
                .setup_files
                .contains(&std::path::PathBuf::from("/project/tsconfig.app.json"))
        );
        assert!(result.setup_files.contains(&std::path::PathBuf::from(
            "/project/packages/ui/tsconfig.json"
        )));
    }

    #[test]
    fn resolve_config_with_comments_and_trailing_commas() {
        let source = r#"{
            // Base config for all packages
            "extends": "@tsconfig/strictest",
            "compilerOptions": {
                "types": ["node"],
            },
        }"#;
        let plugin = TypeScriptPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("tsconfig.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@tsconfig/strictest".to_string())
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@types/node".to_string())
        );
    }

    #[test]
    fn resolve_config_import_helpers_credits_tslib_only_when_true() {
        let plugin = TypeScriptPlugin;
        let enabled = plugin.resolve_fixture(
            Path::new("tsconfig.json"),
            r#"{"compilerOptions": {"importHelpers": true}}"#,
            Path::new("/project"),
        );
        assert!(
            enabled
                .referenced_dependencies
                .contains(&"tslib".to_string()),
            "importHelpers: true must credit tslib (issue #6630)"
        );

        for source in [
            r#"{"compilerOptions": {"importHelpers": false}}"#,
            r#"{"compilerOptions": {"strict": true}}"#,
            r#"{"compilerOptions": {"importHelpers": "true"}}"#,
        ] {
            let result =
                plugin.resolve_fixture(Path::new("tsconfig.json"), source, Path::new("/project"));
            assert!(
                !result
                    .referenced_dependencies
                    .contains(&"tslib".to_string()),
                "must not credit tslib for {source}: {:?}",
                result.referenced_dependencies
            );
        }
    }

    #[test]
    fn import_helpers_inherited_through_extends_and_respects_false_override() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("base.json"),
            r#"{"compilerOptions": {"importHelpers": true}}"#,
        )
        .expect("write base");
        std::fs::write(root.join("tsconfig.json"), r#"{"extends": "./base.json"}"#)
            .expect("write tsconfig");

        let inherited = resolve_project_tsconfig(root);
        assert!(
            inherited
                .referenced_dependencies
                .contains(&"tslib".to_string()),
            "inherited importHelpers: true must credit tslib"
        );

        std::fs::write(
            root.join("tsconfig.json"),
            r#"{"extends": "./base.json", "compilerOptions": {"importHelpers": false}}"#,
        )
        .expect("write overridden tsconfig");

        let overridden = resolve_project_tsconfig(root);
        assert!(
            !overridden
                .referenced_dependencies
                .contains(&"tslib".to_string()),
            "child importHelpers: false must override parent importHelpers: true"
        );
    }

    #[test]
    fn solution_tsconfig_records_in_root_references_only_and_normalizes_separators() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(project.join("configs")).expect("create configs dir");
        std::fs::create_dir_all(&outside).expect("create outside dir");
        std::fs::write(
            project.join("configs/app.json"),
            r#"{"compilerOptions": {"importHelpers": true}}"#,
        )
        .expect("write referenced config");
        std::fs::write(
            outside.join("escape.json"),
            r#"{"compilerOptions": {"importHelpers": true}}"#,
        )
        .expect("write outside config");
        std::fs::write(
            project.join("tsconfig.json"),
            r#"{"files": [], "references": [{"path": ".\\configs\\app.json"}, {"path": "../outside/escape.json"}]}"#,
        )
        .expect("write solution tsconfig");

        let result = resolve_project_tsconfig(&project);
        assert_eq!(
            result.tsconfig_references,
            vec![project.join("configs/app.json")]
        );
        assert!(
            !result
                .referenced_dependencies
                .contains(&"tslib".to_string()),
            "solution tsconfig itself must not take ownership of a referenced config's tslib credit"
        );
    }

    #[test]
    fn import_helpers_does_not_read_extends_parent_outside_project_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = dir.path().join("project");
        std::fs::create_dir_all(&project).expect("create project dir");
        std::fs::write(
            dir.path().join("outside.json"),
            r#"{"compilerOptions": {"importHelpers": true}}"#,
        )
        .expect("write outside parent");
        std::fs::write(
            project.join("tsconfig.json"),
            r#"{"extends": "../outside.json"}"#,
        )
        .expect("write tsconfig");

        let result = resolve_project_tsconfig(&project);
        assert!(
            !result
                .referenced_dependencies
                .contains(&"tslib".to_string()),
            "parent outside project root must not be read"
        );
    }

    #[test]
    fn shared_config_candidate_skips_lockfiles_and_accepts_content_mappers_and_mdx() {
        assert!(!is_shared_config_candidate(Path::new("package.json")));
        assert!(!is_shared_config_candidate(Path::new("package-lock.json")));
        assert!(!is_shared_config_candidate(Path::new(
            "npm-shrinkwrap.json"
        )));
        assert!(!is_shared_config_candidate(Path::new("tsconfig.json")));
        assert!(!is_shared_config_candidate(Path::new("tsconfig.base.json")));
        assert!(is_shared_config_candidate(Path::new("node.json")));

        assert_eq!(
            shared_tsconfig_packages(
                r#"{"extends":"@tsconfig/node22/tsconfig.json","contentMappers":[],"mdx":{"checkMdx":true}}"#
            ),
            vec!["@tsconfig/node22".to_string()]
        );
    }
}
