//! Alias replacement files that the resolver never reaches.
//!
//! Fallow applies a Vite, Vitest or webpack alias only as a resolver fallback,
//! so the plugins of these tools share this check.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use rustc_hash::{FxHashMap, FxHashSet};

use super::{PluginResult, ProvidedDependencyRule};

/// Source-file extensions an alias replacement may name. A mock alias always
/// points at a JS/TS file; directory targets (`@` -> `src`) have no extension
/// and are not seeded as entry points.
const ALIAS_SOURCE_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"];

/// True when `spec` is a bare npm package specifier (not a relative path, URL,
/// `data:`, or `@/` / `~/` / `#` style path alias key).
pub(super) fn is_bare_package_specifier(spec: &str) -> bool {
    crate::resolve::is_bare_specifier(spec)
        && crate::resolve::is_valid_package_name(spec)
        && !crate::resolve::is_path_alias(spec)
}

/// Split the exact marker off an alias key. Webpack writes `react$` for a key
/// that matches the import `react` and not `react/jsx-runtime`. The regex
/// `find` `/^react$/` of a Vite alias is read as the same key.
pub(super) fn split_exact_key(find: &str) -> (&str, bool) {
    find.strip_suffix('$')
        .map_or((find, false), |key| (key, true))
}

/// The prefix key and the directory of a wildcard alias, such as `@app/` and
/// `./src` for `"@app/*": "./src/*"`. `None` for every other alias.
pub(super) fn split_directory_wildcard<'a>(
    find: &'a str,
    replacement: &'a str,
) -> Option<(&'a str, &'a str)> {
    let prefix = find.strip_suffix('*')?;
    if prefix.len() < 2 || !prefix.ends_with('/') {
        return None;
    }
    Some((prefix, replacement.strip_suffix("/*")?))
}

/// Credit an alias that replaces one package with another, such as
/// `react: "preact/compat"`. Returns `false` for every other alias.
///
/// The bundler loads the replacement package, so the package is used, and the
/// resolver points the import at it. The code can import the original name
/// without a dependency on it, so the original package counts as provided. An
/// exact key provides no subpath of the original package.
pub(super) fn credit_package_alias(
    result: &mut PluginResult,
    find: &str,
    replacement: &str,
    config_path: &Path,
    root: &Path,
) -> bool {
    let alias_key = find;
    let (find, exact) = split_exact_key(alias_key);
    // A scope without a name, such as `@utils`, is a path alias.
    let is_package = |name: &str| {
        is_bare_package_specifier(name) && (!name.starts_with('@') || name.contains('/'))
    };
    if !is_package(find) || !is_package(replacement) {
        return false;
    }
    // A bare replacement such as `src/lib` can name a project path.
    let names_project_path = config_path.parent().into_iter().chain([root]).any(|dir| {
        let path = super::module_request::resolve_local_module(dir, replacement);
        crate::discover::project_read::probed_exists_if_cached(&path)
    });
    if names_project_path {
        return false;
    }
    result
        .referenced_dependencies
        .push(crate::resolve::extract_package_name(replacement));
    result
        .provided_dependencies
        .push(ProvidedDependencyRule::new(
            "**/*",
            [find.to_owned()],
            (!exact).then(|| format!("{find}/")),
        ));
    result.path_aliases.push((
        alias_key.to_owned(),
        crate::resolve::package_alias_replacement(replacement),
    ));
    true
}

/// Map the alias key `find` to the project path `normalized`.
///
/// The bundler applies the alias before it resolves an import, but fallow
/// applies it only as a fallback. A replacement file that the fallback never
/// reaches becomes an entry point, because nothing else in the graph imports
/// it.
pub(super) fn push_path_alias(
    result: &mut PluginResult,
    find: &str,
    normalized: String,
    config_path: &Path,
    root: &Path,
) {
    if credit_exact_package_alias(result, find, &normalized, config_path, root) {
        return;
    }
    let (key, _) = split_exact_key(find);
    if credit_unrouted_replacement(result, key, &normalized, config_path, root) {
        push_entry_file(result, &normalized);
    }
    result.path_aliases.push((find.to_owned(), normalized));
}

/// Credit an exact alias from a package of the project to a project path.
/// Returns `false` for every other alias.
///
/// The resolver applies a path alias only when the package does not resolve,
/// and the code of an installed package can be the only importer of the
/// replacement file. The alias therefore gives no path alias: the replacement
/// file is an entry point with used exports, and the exact import counts as
/// provided. A key that names no package of the project stays a path alias and
/// keeps the import edges.
pub(super) fn credit_exact_package_alias(
    result: &mut PluginResult,
    find: &str,
    normalized: &str,
    config_path: &Path,
    root: &Path,
) -> bool {
    let (key, exact) = split_exact_key(find);
    if !exact || !is_project_package(key, config_path) {
        return false;
    }
    let file = replacement_file(normalized, root);
    push_export_credit(result, &file);
    push_entry_file(result, &file);
    result
        .provided_dependencies
        .push(ProvidedDependencyRule::new(
            "**/*",
            [key.to_owned()],
            std::iter::empty::<String>(),
        ));
    true
}

/// The file that a replacement without an extension or with a directory name
/// loads, relative to the root in the same form as `normalized`.
fn replacement_file(normalized: &str, root: &Path) -> String {
    let base = super::config_parser::lexical_normalize(&root.join(normalized));
    let file = super::module_request::resolve_local_module(root, normalized);
    let suffix = file
        .to_str()
        .zip(base.to_str())
        .and_then(|(file, base)| file.strip_prefix(base))
        .unwrap_or_default();
    format!("{normalized}{}", suffix.replace('\\', "/"))
}

fn push_entry_file(result: &mut PluginResult, normalized: &str) {
    let pattern = globset::escape(normalized);
    if normalized.starts_with("../") {
        result.push_parent_relative_entry_pattern(pattern);
    } else {
        result.push_entry_pattern(pattern);
    }
}

fn push_export_credit(result: &mut PluginResult, normalized: &str) {
    let pattern = globset::escape(normalized);
    if normalized.starts_with("../") {
        result.push_parent_relative_entry_export_credit(pattern, ["*"]);
    } else {
        result.push_entry_export_credit(pattern, ["*"]);
    }
}

/// True when a normalized alias replacement names a local source file (by
/// extension), as opposed to a directory.
pub(super) fn alias_target_is_source_file(normalized: &str) -> bool {
    Path::new(normalized)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ALIAS_SOURCE_EXTENSIONS.contains(&ext))
}

/// True when an alias key is a relative or absolute file specifier, such as
/// `./clock.js`. An import with such a specifier resolves to a file on disk, so
/// the path-alias fallback of the resolver never routes it to the replacement.
fn is_path_specifier(find: &str) -> bool {
    find.starts_with("./") || find.starts_with("../") || find.starts_with('/')
}

/// Credit every export of an alias replacement file when the resolver never
/// routes an import to it. The import of the original target is then the only
/// consumer, so no import names the exports of the replacement file.
///
/// The resolver applies a plugin alias only as a fallback, which misses two
/// cases:
/// - A relative or absolute key, such as `./clock.js`, resolves to the
///   original file (issue #3963).
/// - A bare key for an installed package, such as `pkg` with `node_modules/pkg`
///   present, resolves to the real package.
/// - A key that tsconfig `paths` or `baseUrl` maps to another existing file,
///   such as `src/clock` with the `paths` pattern `src/*`, resolves to that
///   file (issue #4035).
///
/// A bare key for a missing package and a path-alias key (`~/lib`, `@lib`)
/// that tsconfig does not map reach the replacement file through the
/// resolver, so their exports keep precise tracking. A scope-only key such as
/// `@lib` counts as a bare key, but no installed package has that name.
///
/// Returns whether the replacement got the credit, so a caller with no other
/// seed for the replacement file can also make it an entry point.
pub(super) fn credit_unrouted_replacement(
    result: &mut PluginResult,
    find: &str,
    normalized: &str,
    config_path: &Path,
    root: &Path,
) -> bool {
    if !alias_target_is_source_file(normalized) {
        return false;
    }
    let replacement = super::config_parser::lexical_normalize(&root.join(normalized));
    let unrouted = is_path_specifier(find)
        || (is_bare_package_specifier(find) && is_installed_package(find, config_path))
        || tsconfig_maps_elsewhere(find, &replacement, config_path);
    if unrouted {
        push_export_credit(result, normalized);
    }
    unrouted
}

/// True when `specifier` names a package that the project declares or has
/// installed, seen from the config directory.
fn is_project_package(specifier: &str, config_path: &Path) -> bool {
    is_bare_package_specifier(specifier)
        && (is_installed_package(specifier, config_path)
            || is_declared_package(specifier, config_path))
}

/// True when a `package.json` between the config directory and the project
/// root declares the package of `specifier`.
fn is_declared_package(specifier: &str, config_path: &Path) -> bool {
    let Some(config_dir) = config_path.parent() else {
        return false;
    };
    let project_root = crate::discover::project_read::config_project_root(config_dir);
    let package = crate::resolve::extract_package_name(specifier);
    config_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(&project_root))
        .filter_map(|dir| {
            crate::discover::project_read::read_project_file(
                &project_root,
                &dir.join("package.json"),
            )
        })
        .filter_map(|source| fallow_config::PackageJson::parse(&source).ok())
        .any(|manifest| manifest.has_dependency(&package))
}

/// True when the package of `specifier` is installed in a `node_modules`
/// directory at or above the config directory. A package that only a nested
/// workspace package installs is not found, so its replacement keeps the
/// current behavior.
fn is_installed_package(specifier: &str, config_path: &Path) -> bool {
    let Some(config_dir) = config_path.parent() else {
        return false;
    };
    let pkg_name = crate::resolve::extract_package_name(specifier);
    super::eslint::find_package_dir(config_dir, &pkg_name).is_some()
}

/// Maximum number of directories to walk up from a start directory to find a
/// `tsconfig.json`.
const MAX_TSCONFIG_WALK_DEPTH: usize = 12;

/// The tsconfig options that decide where a non-relative specifier resolves.
#[derive(Default)]
struct TsconfigModuleOptions {
    /// The `compilerOptions.paths` object and the folders that its targets
    /// resolve against, in lookup order.
    paths: Option<(serde_json::Map<String, serde_json::Value>, Vec<PathBuf>)>,
    /// The `compilerOptions.baseUrl` value, resolved against its tsconfig.
    base_url: Option<PathBuf>,
}

/// Cached tsconfig lookups scoped to one active `ListingScope` epoch and
/// `fallow_config::scope_generation`.
#[derive(Default)]
struct TsconfigLookupCache {
    epoch: (u64, u64, u64),
    references: FxHashMap<PathBuf, FxHashMap<PathBuf, Arc<[PathBuf]>>>,
    options: FxHashMap<PathBuf, FxHashMap<PathBuf, Arc<TsconfigModuleOptions>>>,
}

static TSCONFIG_LOOKUP_CACHE: OnceLock<RwLock<TsconfigLookupCache>> = OnceLock::new();

/// Clear cached tsconfig lookups from `dropped_epoch` or earlier when the
/// last [`crate::discover::project_read::ListingScope`] closes.
pub fn clear_tsconfig_cache(dropped_epoch: u64) {
    if let Some(cache) = TSCONFIG_LOOKUP_CACHE.get()
        && let Ok(mut guard) = cache.write()
        && guard.epoch.0 <= dropped_epoch
    {
        guard.references.clear();
        guard.options.clear();
    }
}

fn active_cache_epoch() -> Option<(u64, u64, u64)> {
    let listing_epoch = crate::discover::project_read::active_listing_epoch()?;
    Some((
        listing_epoch,
        fallow_config::scope_generation(),
        crate::discover::project_read::active_trace_generation(),
    ))
}

fn cached_referenced_tsconfigs(root: &Path, tsconfig: &Path) -> Arc<[PathBuf]> {
    let Some(epoch) = active_cache_epoch() else {
        return Arc::from(referenced_tsconfigs(root, tsconfig));
    };
    let cache = TSCONFIG_LOOKUP_CACHE.get_or_init(RwLock::default);
    if let Ok(guard) = cache.read()
        && guard.epoch == epoch
        && let Some(hit) = guard
            .references
            .get(tsconfig)
            .and_then(|by_root| by_root.get(root))
    {
        return Arc::clone(hit);
    }
    let refs: Arc<[PathBuf]> = Arc::from(referenced_tsconfigs(root, tsconfig));
    if let Ok(mut guard) = cache.write()
        && active_cache_epoch() == Some(epoch)
    {
        if guard.epoch != epoch {
            guard.references.clear();
            guard.options.clear();
            guard.epoch = epoch;
        }
        guard
            .references
            .entry(tsconfig.to_path_buf())
            .or_default()
            .entry(root.to_path_buf())
            .or_insert_with(|| Arc::clone(&refs));
    }
    refs
}

fn cached_tsconfig_module_options(root: &Path, tsconfig: &Path) -> Arc<TsconfigModuleOptions> {
    let Some(epoch) = active_cache_epoch() else {
        return Arc::new(read_tsconfig_module_options(root, tsconfig));
    };
    let cache = TSCONFIG_LOOKUP_CACHE.get_or_init(RwLock::default);
    if let Ok(guard) = cache.read()
        && guard.epoch == epoch
        && let Some(hit) = guard
            .options
            .get(tsconfig)
            .and_then(|by_root| by_root.get(root))
    {
        return Arc::clone(hit);
    }
    let options = Arc::new(read_tsconfig_module_options(root, tsconfig));
    if let Ok(mut guard) = cache.write()
        && active_cache_epoch() == Some(epoch)
    {
        if guard.epoch != epoch {
            guard.references.clear();
            guard.options.clear();
            guard.epoch = epoch;
        }
        guard
            .options
            .entry(tsconfig.to_path_buf())
            .or_default()
            .entry(root.to_path_buf())
            .or_insert_with(|| Arc::clone(&options));
    }
    options
}

/// Resolve a non-relative alias target (such as `@/mocks/handlers.production`)
/// through the nearest `tsconfig.json` or `jsconfig.json` (and its `references`)
/// to an existing local runtime source file inside the project read scope.
pub(super) fn resolve_tsconfig_target(
    specifier: &str,
    config_path: &Path,
    root: &Path,
) -> Option<PathBuf> {
    let config_dir = resolved_config_dir(config_path, root);
    let project_root = crate::discover::project_read::config_project_root(&config_dir);
    let tsconfig = nearest_ts_or_jsconfig(&config_dir)?;
    let references = cached_referenced_tsconfigs(&project_root, &tsconfig);
    for candidate in std::iter::once(&tsconfig).chain(references.iter()) {
        let options = cached_tsconfig_module_options(&project_root, candidate);
        if let Some(target) = tsconfig_target(specifier, &options) {
            let normalized = super::config_parser::lexical_normalize(&target);
            if !is_non_runtime_tsconfig_target(&normalized)
                && target_stays_inside_project(&project_root, &normalized)
            {
                return Some(normalized);
            }
        }
    }
    None
}

/// Resolve a wildcard alias target (such as `@/stubs/*`) through the nearest
/// `tsconfig.json` or `jsconfig.json` (and its `references`). Returns every
/// candidate `(normalized_prefix, trailing_slash, suffix)` in lookup order.
pub(super) fn resolve_tsconfig_wildcard_targets(
    target: &str,
    config_path: &Path,
    root: &Path,
) -> Vec<(PathBuf, bool, String)> {
    let Some((raw_prefix, raw_suffix)) = target.split_once('*') else {
        return Vec::new();
    };
    if raw_suffix.contains('*') {
        return Vec::new();
    }
    let config_dir = resolved_config_dir(config_path, root);
    let project_root = crate::discover::project_read::config_project_root(&config_dir);
    let Some(tsconfig) = nearest_ts_or_jsconfig(&config_dir) else {
        return Vec::new();
    };
    let references = cached_referenced_tsconfigs(&project_root, &tsconfig);
    for candidate in std::iter::once(&tsconfig).chain(references.iter()) {
        let options = cached_tsconfig_module_options(&project_root, candidate);
        let resolved =
            tsconfig_wildcard_targets(&project_root, target, raw_prefix, raw_suffix, &options);
        if !resolved.is_empty() {
            return resolved;
        }
    }
    Vec::new()
}

fn target_stays_inside_project(project_root: &Path, target: &Path) -> bool {
    let Ok(canonical_root) = std::fs::canonicalize(project_root) else {
        return target.starts_with(project_root);
    };
    std::fs::canonicalize(target).map_or_else(
        |_| target.starts_with(project_root),
        |canonical_target| canonical_target.starts_with(&canonical_root),
    )
}

fn resolved_config_dir(config_path: &Path, root: &Path) -> PathBuf {
    if config_path.is_absolute() {
        config_path.parent().unwrap_or(root).to_path_buf()
    } else {
        match config_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => root.join(parent),
            _ => root.to_path_buf(),
        }
    }
}

fn nearest_ts_or_jsconfig(dir: &Path) -> Option<PathBuf> {
    fallow_io::audit_snapshot::lookup_ancestors(dir)
        .take(MAX_TSCONFIG_WALK_DEPTH)
        .find_map(|ancestor| {
            ["tsconfig.json", "jsconfig.json"]
                .into_iter()
                .map(|name| ancestor.join(name))
                .find(|candidate| crate::discover::project_read::is_probed_file(candidate))
        })
}

fn is_non_runtime_tsconfig_target(path: &Path) -> bool {
    if path.components().any(|c| c.as_os_str() == "node_modules") {
        return true;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts")
}

fn tsconfig_wildcard_targets(
    project_root: &Path,
    target: &str,
    raw_prefix: &str,
    raw_suffix: &str,
    options: &TsconfigModuleOptions,
) -> Vec<(PathBuf, bool, String)> {
    let mut results = Vec::new();
    if let Some((paths, bases)) = options.paths.as_ref()
        && let Some((targets, capture)) = best_wildcard_paths_match(paths, target)
    {
        for base in bases {
            for pattern in targets.iter().filter_map(serde_json::Value::as_str) {
                if let Some(candidate) =
                    resolve_paths_wildcard_candidate(project_root, base, pattern, capture)
                    && !results.contains(&candidate)
                {
                    results.push(candidate);
                }
            }
        }
    }
    if results.is_empty()
        && let Some(base_url) = options.base_url.as_ref()
    {
        let normalized = super::config_parser::lexical_normalize(&base_url.join(raw_prefix));
        if !is_non_runtime_tsconfig_target(&normalized)
            && crate::discover::project_read::is_probed_dir(&normalized)
            && target_stays_inside_project(project_root, &normalized)
        {
            results.push((normalized, raw_prefix.ends_with('/'), raw_suffix.to_owned()));
        }
    }
    results
}

/// Match a wildcard specifier (such as `"@/stubs/*"`) against tsconfig `paths`.
/// When `paths` contains an exact entry for `"@/stubs/*"`, preserve `*` instead
/// of replacing it with an empty capture.
fn best_wildcard_paths_match<'a>(
    paths: &'a serde_json::Map<String, serde_json::Value>,
    target: &'a str,
) -> Option<(&'a [serde_json::Value], Option<&'a str>)> {
    if let Some(targets) = paths.get(target).and_then(serde_json::Value::as_array) {
        return Some((targets, None));
    }
    let (targets, capture) = best_paths_match(paths, target)?;
    Some((targets, Some(capture)))
}

fn resolve_paths_wildcard_candidate(
    project_root: &Path,
    base: &Path,
    pattern: &str,
    capture: Option<&str>,
) -> Option<(PathBuf, bool, String)> {
    let substituted = match capture {
        Some(capture) => pattern.replacen('*', capture, 1),
        None => pattern.to_owned(),
    };
    let (sub_prefix, sub_suffix) = substituted.split_once('*')?;
    if sub_suffix.contains('*') {
        return None;
    }
    let normalized = super::config_parser::lexical_normalize(&base.join(sub_prefix));
    (!is_non_runtime_tsconfig_target(&normalized)
        && target_stays_inside_project(project_root, &normalized))
    .then(|| (normalized, sub_prefix.ends_with('/'), sub_suffix.to_owned()))
}

/// True when a tsconfig maps `find` to an existing file that is not
/// `replacement`. The resolver applies tsconfig `paths` and `baseUrl` before
/// the alias fallback, so the import then never reaches the replacement file.
///
/// The importers of `find` are not known here. The check reads the nearest
/// `tsconfig.json` at or above the replacement directory and at or above the
/// config directory, and the tsconfig files that each one lists in
/// `references`. A root config of a monorepo often has no tsconfig of its own,
/// and a solution-style tsconfig keeps `paths` in a referenced file.
fn tsconfig_maps_elsewhere(find: &str, replacement: &Path, config_path: &Path) -> bool {
    let root = crate::discover::project_read::config_project_root(
        config_path.parent().unwrap_or(config_path),
    );
    let mut seen: FxHashSet<PathBuf> = FxHashSet::default();
    for dir in [replacement.parent(), config_path.parent()]
        .into_iter()
        .flatten()
    {
        let Some(tsconfig) = nearest_tsconfig(dir) else {
            continue;
        };
        let references = cached_referenced_tsconfigs(&root, &tsconfig);
        for candidate in std::iter::once(&tsconfig).chain(references.iter()) {
            if !seen.insert(candidate.clone()) {
                continue;
            }
            let options = cached_tsconfig_module_options(&root, candidate);
            if tsconfig_target(find, &options)
                .is_some_and(|target| !same_file(&target, replacement))
            {
                return true;
            }
        }
    }
    false
}

/// The nearest `tsconfig.json` at or above `dir`.
fn nearest_tsconfig(dir: &Path) -> Option<PathBuf> {
    fallow_io::audit_snapshot::lookup_ancestors(dir)
        .take(MAX_TSCONFIG_WALK_DEPTH)
        .map(|ancestor| ancestor.join("tsconfig.json"))
        .find(|candidate| crate::discover::project_read::is_probed_file(candidate))
}

/// The tsconfig files that the `references` array of `tsconfig` names. A
/// reference to a directory names the `tsconfig.json` in that directory.
fn referenced_tsconfigs(root: &Path, tsconfig: &Path) -> Vec<PathBuf> {
    let Some(json) = read_jsonc(root, tsconfig) else {
        return Vec::new();
    };
    let dir = tsconfig.parent().unwrap_or(tsconfig);
    json.get("references")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|reference| reference.get("path")?.as_str())
        .map(|path| {
            let path = dir.join(path);
            if crate::discover::project_read::is_probed_dir(&path) {
                path.join("tsconfig.json")
            } else {
                path
            }
        })
        .filter(|path| crate::discover::project_read::is_probed_file(path))
        .collect()
}

/// Read the merged `paths` and `baseUrl` of a tsconfig and its `extends`
/// chain within the read scope of `root`.
fn read_tsconfig_module_options(root: &Path, tsconfig: &Path) -> TsconfigModuleOptions {
    let load = |path: &Path| read_jsonc(root, path).map(Arc::new);
    let Some(merged) = fallow_config::MergedTsconfig::read_with_loader(tsconfig, &load) else {
        return TsconfigModuleOptions::default();
    };
    TsconfigModuleOptions {
        paths: merged.paths().map(|paths| {
            let bases = paths.base_dirs().map(Path::to_path_buf).collect();
            (paths.patterns.clone(), bases)
        }),
        base_url: merged.path_option("baseUrl"),
    }
}

/// Read a JSONC project file, such as a tsconfig, in the read scope of
/// `root`.
fn read_jsonc(root: &Path, path: &Path) -> Option<serde_json::Value> {
    let content = crate::discover::project_read::read_project_file(root, path)?;
    fallow_config::jsonc::parse_to_value(content.trim_start_matches('\u{FEFF}')).ok()
}

/// The existing file that tsconfig `paths` or `baseUrl` maps `specifier` to.
/// When no `paths` target exists, tsc tries `baseUrl` next.
fn tsconfig_target(specifier: &str, options: &TsconfigModuleOptions) -> Option<PathBuf> {
    let from_paths = options.paths.as_ref().and_then(|(paths, bases)| {
        let (targets, capture) = best_paths_match(paths, specifier)?;
        // Every target against `baseUrl` first, as TypeScript 5 resolves
        // them, then every target against the `paths` config folder.
        bases.iter().find_map(|base| {
            targets
                .iter()
                .filter_map(serde_json::Value::as_str)
                .find_map(|target| probe_source_file(&base.join(target.replacen('*', capture, 1))))
        })
    });
    from_paths.or_else(|| {
        options
            .base_url
            .as_ref()
            .and_then(|base_url| probe_source_file(&base_url.join(specifier)))
    })
}

/// The targets and the wildcard capture of the `paths` pattern that matches
/// `specifier`. An exact pattern wins, then the wildcard pattern with the
/// longest prefix, as in tsc.
fn best_paths_match<'a>(
    paths: &'a serde_json::Map<String, serde_json::Value>,
    specifier: &'a str,
) -> Option<(&'a [serde_json::Value], &'a str)> {
    if let Some(targets) = paths.get(specifier).and_then(serde_json::Value::as_array) {
        return Some((targets, ""));
    }
    paths
        .iter()
        .filter_map(|(pattern, targets)| {
            let (prefix, suffix) = pattern.split_once('*')?;
            let capture = specifier.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some((prefix.len(), targets.as_array()?.as_slice(), capture))
        })
        .max_by_key(|(prefix_len, _, _)| *prefix_len)
        .map(|(_, targets, capture)| (targets, capture))
}

/// The first existing source file for a module path: the path itself, the
/// path with a source extension, or an index file in the path directory.
fn probe_source_file(path: &Path) -> Option<PathBuf> {
    if crate::discover::project_read::is_probed_file(path) {
        return Some(path.to_path_buf());
    }
    let with_extension = ALIAS_SOURCE_EXTENSIONS.iter().map(|ext| {
        let mut file = path.as_os_str().to_owned();
        file.push(".");
        file.push(ext);
        PathBuf::from(file)
    });
    let index = ALIAS_SOURCE_EXTENSIONS
        .iter()
        .map(|ext| path.join(format!("index.{ext}")));
    with_extension
        .chain(index)
        .find(|file| crate::discover::project_read::is_probed_file(file))
}

/// True when two paths name the same file on disk.
fn same_file(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tsconfig that links out of the project is not read for its
    /// `references`.
    #[test]
    #[cfg(unix)]
    fn a_tsconfig_that_links_out_of_the_project_is_not_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("create root");
        std::fs::create_dir_all(&outside).expect("create outside");
        std::fs::write(
            outside.join("tsconfig.json"),
            r#"{"references":[{"path":"./app"}]}"#,
        )
        .expect("write");
        std::os::unix::fs::symlink(outside.join("tsconfig.json"), root.join("tsconfig.json"))
            .expect("link");
        std::fs::create_dir_all(root.join("app")).expect("create app");
        std::fs::write(root.join("app/tsconfig.json"), "{}").expect("write");
        assert!(referenced_tsconfigs(&root, &root.join("tsconfig.json")).is_empty());
        assert!(
            crate::discover::project_read::with_project_root(&root, || {
                resolve_tsconfig_target("@/x", &root.join("next.config.ts"), &root)
            })
            .is_none()
        );
    }

    #[test]
    fn exact_wildcard_paths_entry_preserves_star_and_returns_all_fallbacks() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        write(
            &root.join("tsconfig.json"),
            r#"{ "compilerOptions": { "paths": { "@/stubs/*": ["./src/missing/*", "./src/stubs/*"] } } }"#,
        );
        let targets =
            resolve_tsconfig_wildcard_targets("@/stubs/*", &root.join("next.config.ts"), root);
        assert_eq!(
            targets,
            vec![
                (root.join("src/missing"), true, String::new()),
                (root.join("src/stubs"), true, String::new()),
            ]
        );
    }

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(path, contents).expect("write file");
    }

    fn credits(find: &str, root: &Path) -> Vec<crate::plugins::UsedExportRule> {
        let mut result = PluginResult::default();
        credit_unrouted_replacement(
            &mut result,
            find,
            "test/stubs/clock.ts",
            &root.join("vitest.config.ts"),
            root,
        );
        result.entry_export_credits
    }

    fn project(tsconfig: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        write(&dir.path().join("tsconfig.json"), tsconfig);
        write(&dir.path().join("src/clock.ts"), "export const now = 1;\n");
        write(
            &dir.path().join("test/stubs/clock.ts"),
            "export const now = 0;\n",
        );
        dir
    }

    #[test]
    fn tsconfig_paths_key_credits_every_replacement_export() {
        let dir = project(r#"{ "compilerOptions": { "paths": { "src/*": ["./src/*"] } } }"#);
        assert_eq!(credits("src/clock", dir.path()).len(), 1);
    }

    #[test]
    fn tsconfig_paths_from_relative_extends_credit_replacement_exports() {
        let dir = project(r#"{ "extends": "./tsconfig.base" }"#);
        write(
            &dir.path().join("tsconfig.base.json"),
            r#"{
                // JSONC comment
                "compilerOptions": { "paths": { "~/*": ["./src/*"] } },
            }"#,
        );
        assert_eq!(credits("~/clock", dir.path()).len(), 1);
    }

    #[test]
    fn tsconfig_paths_from_array_extends_credit_replacement_exports() {
        let dir = project(r#"{ "extends": ["./tsconfig.other.json", "./tsconfig.base.json"] }"#);
        write(
            &dir.path().join("tsconfig.other.json"),
            r#"{ "compilerOptions": {} }"#,
        );
        write(
            &dir.path().join("tsconfig.base.json"),
            r#"{ "compilerOptions": { "paths": { "src/*": ["./src/*"] } } }"#,
        );
        assert_eq!(credits("src/clock", dir.path()).len(), 1);
    }

    #[test]
    fn later_array_extends_entry_overrides_earlier_entry() {
        let dir = project(r#"{ "extends": ["./tsconfig.first.json", "./tsconfig.last.json"] }"#);
        write(
            &dir.path().join("tsconfig.first.json"),
            r#"{ "compilerOptions": { "paths": { "~/*": ["./src/*"] } } }"#,
        );
        write(
            &dir.path().join("tsconfig.last.json"),
            r#"{ "compilerOptions": { "paths": { "~/*": ["./test/stubs/*"] } } }"#,
        );
        assert!(credits("~/clock", dir.path()).is_empty());
    }

    #[test]
    fn every_extends_shape_gives_paths_and_base_url() {
        for shape in fallow_config::TsconfigExtendsShape::ALL {
            let dir = tempfile::tempdir().expect("temp dir");
            shape.write(dir.path());
            write(&dir.path().join("src/clock.ts"), "export const now = 1;\n");
            write(
                &dir.path().join("test/stubs/clock.ts"),
                "export const now = 0;\n",
            );
            assert_eq!(
                credits("@app/clock", dir.path()).len(),
                1,
                "{}: paths",
                shape.name()
            );
            assert_eq!(
                credits("src/clock", dir.path()).len(),
                1,
                "{}: baseUrl",
                shape.name()
            );
        }
    }

    #[test]
    fn every_paths_target_tries_base_url_before_the_paths_config_folder() {
        // TypeScript 5 tries all targets against `baseUrl` first, so the
        // later target `b.ts` at the root wins over `app/a.ts`.
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        write(
            &root.join("base.json"),
            r#"{"compilerOptions":{"baseUrl":"."}}"#,
        );
        write(
            &root.join("app/tsconfig.json"),
            r#"{"extends":"../base.json","compilerOptions":{"paths":{"@x":["./a.ts","./b.ts"]}}}"#,
        );
        write(&root.join("b.ts"), "export const b = 1;\n");
        write(&root.join("app/a.ts"), "export const a = 1;\n");
        let options = read_tsconfig_module_options(root, &root.join("app/tsconfig.json"));
        assert_eq!(
            tsconfig_target("@x", &options).map(|target| same_file(&target, &root.join("b.ts"))),
            Some(true)
        );
    }

    #[test]
    fn tsconfig_base_url_key_credits_every_replacement_export() {
        let dir = project(r#"{ "compilerOptions": { "baseUrl": "." } }"#);
        assert_eq!(credits("src/clock", dir.path()).len(), 1);
    }

    #[test]
    fn tsconfig_mapping_to_the_replacement_keeps_precise_tracking() {
        let dir = project(
            r#"{ "compilerOptions": { "paths": { "clock": ["./test/stubs/clock.ts"] } } }"#,
        );
        assert!(credits("clock", dir.path()).is_empty());
    }

    #[test]
    fn tsconfig_mapping_to_a_missing_file_keeps_precise_tracking() {
        let dir = project(r#"{ "compilerOptions": { "paths": { "src/*": ["./lib/*"] } } }"#);
        assert!(credits("src/clock", dir.path()).is_empty());
    }

    #[test]
    fn unmapped_key_keeps_precise_tracking() {
        let dir = project(r#"{ "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#);
        assert!(credits("src/clock", dir.path()).is_empty());
    }

    #[test]
    fn referenced_tsconfig_near_the_replacement_credits_replacement_exports() {
        let dir = tempfile::tempdir().expect("temp dir");
        let app = dir.path().join("app");
        write(
            &app.join("tsconfig.json"),
            r#"{ "files": [], "references": [{ "path": "./tsconfig.app.json" }] }"#,
        );
        write(
            &app.join("tsconfig.app.json"),
            r#"{ "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#,
        );
        write(&app.join("src/i18n/i18n.ts"), "export const t = 1;\n");
        write(&app.join("src/test/stubs/i18n.ts"), "export const t = 0;\n");
        let mut result = PluginResult::default();
        credit_unrouted_replacement(
            &mut result,
            "@/i18n/i18n",
            "app/src/test/stubs/i18n.ts",
            &dir.path().join("vitest.config.ts"),
            dir.path(),
        );
        assert_eq!(result.entry_export_credits.len(), 1);
    }

    #[test]
    fn longest_prefix_paths_pattern_wins() {
        let dir = project(
            r#"{ "compilerOptions": { "paths": { "*": ["./src/*"], "src/*": ["./test/stubs/*"] } } }"#,
        );
        assert!(credits("src/clock", dir.path()).is_empty());
    }

    #[test]
    fn listing_scope_caches_tsconfig_lookups_until_the_next_scope() {
        let dir = project(
            r#"{ "compilerOptions": { "paths": { "src/*": ["./src/*"] } }, "references": [{ "path": "./tsconfig.app.json" }] }"#,
        );
        let tsconfig = dir.path().join("tsconfig.json");
        let app_tsconfig = dir.path().join("tsconfig.app.json");
        write(&app_tsconfig, "{}");
        let _scope = crate::discover::project_read::ListingScope::open();
        let mut verified_cache_hit = false;
        for _ in 0..8 {
            let epoch_before = active_cache_epoch();
            let first_opts = cached_tsconfig_module_options(dir.path(), &tsconfig);
            let second_opts = cached_tsconfig_module_options(dir.path(), &tsconfig);
            let first_refs = cached_referenced_tsconfigs(dir.path(), &tsconfig);
            let second_refs = cached_referenced_tsconfigs(dir.path(), &tsconfig);
            assert!(tsconfig_target("src/clock", &second_opts).is_some());
            assert_eq!(second_refs.as_ref(), std::slice::from_ref(&app_tsconfig));
            if active_cache_epoch() == epoch_before {
                assert!(
                    Arc::ptr_eq(&first_opts, &second_opts),
                    "calls inside one ListingScope epoch must share parsed tsconfig options"
                );
                assert!(
                    Arc::ptr_eq(&first_refs, &second_refs),
                    "calls inside one ListingScope epoch must share tsconfig references"
                );
                verified_cache_hit = true;
                break;
            }
        }
        assert!(
            verified_cache_hit,
            "epoch did not stabilize across bounded retries"
        );
        write(
            &tsconfig,
            r#"{ "compilerOptions": { "paths": { "lib/*": ["./src/*"] } } }"#,
        );
        // The first scope stays open, as when another analysis of the process
        // holds one. The new scope must still read the changed file.
        let _next_scope = crate::discover::project_read::ListingScope::open();
        assert!(credits("src/clock", dir.path()).is_empty());
        assert_eq!(credits("lib/clock", dir.path()).len(), 1);
        assert!(cached_referenced_tsconfigs(dir.path(), &tsconfig).is_empty());
    }
}
