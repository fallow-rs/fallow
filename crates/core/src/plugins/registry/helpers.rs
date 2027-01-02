//! Helper functions for plugin registry orchestration.
//!
//! Contains pattern aggregation, external plugin processing, config file discovery,
//! config result merging, and plugin detection logic.

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::{ExternalPluginDef, PackageJson, PluginDetection, UsedClassMemberRule};

use crate::discover::SOURCE_EXTENSIONS;

use super::super::{PathRule, Plugin, PluginResult, PluginUsedExportRule, UsedExportRule};
use super::{
    AggregatedPluginResult, ConfigMatchers, PluginRegexValidationError,
    PluginRegexValidationErrorInput, VirtualModuleMatch, VirtualModuleProviderRule,
};

/// The effect of `replace_entry_patterns` when a config gives no entry pattern.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::plugins) enum EmptyEntryPatterns {
    /// The reader can have missed a dynamic value, so the static defaults stay.
    #[default]
    KeepDefaults,
    /// The config states that the tool loads no file by convention.
    RemoveDefaults,
}

impl PluginResult {
    /// An ignored config can credit packages, but must not introduce entry
    /// points, aliases, diagnostics or rules for the files outside its folder.
    pub(super) fn for_discovered_config(
        self,
        path: &Path,
        index: Option<&ConfigCandidateIndex>,
    ) -> Self {
        if index.is_some_and(|index| index.credit_only.contains(path)) {
            Self {
                referenced_dependencies: self.referenced_dependencies,
                package_referenced_dependencies: self.package_referenced_dependencies,
                required_dependencies: self.required_dependencies,
                ..Self::default()
            }
        } else {
            self
        }
    }

    /// Whether this result contributes nothing, so the registry can skip it.
    /// Diagnostics and bundling verdicts count as non-empty so they are kept.
    #[must_use]
    pub(in crate::plugins) const fn is_empty(&self) -> bool {
        self.config_diagnostics.is_empty()
            && self.production_output_bundling.is_empty()
            && self.has_no_credits()
            && self.has_no_paths()
    }

    /// Whether the result adds no entry, export or dependency credit.
    const fn has_no_credits(&self) -> bool {
        self.entry_patterns.is_empty()
            && matches!(self.empty_entry_patterns, EmptyEntryPatterns::KeepDefaults)
            && self.used_exports.is_empty()
            && self.entry_export_credits.is_empty()
            && self.used_class_members.is_empty()
            && self.referenced_dependencies.is_empty()
            && self.package_referenced_dependencies.is_empty()
            && self.required_dependencies.is_empty()
            && self.provided_dependencies.is_empty()
            && self.jsx_import_sources.is_empty()
            && self.jsx_package_credits.is_empty()
    }

    /// Whether the result adds no file, folder or path mapping.
    const fn has_no_paths(&self) -> bool {
        self.always_used_files.is_empty()
            && self.path_aliases.is_empty()
            && self.scoped_path_aliases.is_empty()
            && self.wildcard_aliases.is_empty()
            && self.setup_files.is_empty()
            && self.mocha_files.is_none()
            && self.marked_files.is_empty()
            && self.test_alias_files.is_empty()
            && self.fixture_patterns.is_empty()
            && self.scss_include_paths.is_empty()
            && self.style_load_paths.is_empty()
            && self.static_dir_mappings.is_empty()
            && self.framework_static_dir_mappings.is_empty()
            && self.federation_sources.is_empty()
            && self.tsconfig_jsx_dirs.is_empty()
            && self.tsconfig_references.is_empty()
            && self.web_server_app_dirs.is_empty()
    }
}

/// True when a config pattern names a source-extension config file living
/// directly in some directory (no path separator, no leading dot, all expanded
/// extensions are in `SOURCE_EXTENSIONS`).
///
/// Such patterns describe files that are already in the discovered file set, so
/// Phase 3a's in-memory matchers can find them after a `**/` prefix is added.
/// Callers use this to skip the corresponding filesystem fallback walk in
/// `discover_config_files`, which is the dominant cost on large monorepos.
#[must_use]
pub fn is_source_ext_root_pattern(pat: &str) -> bool {
    if pat.is_empty() || pat.contains('/') {
        return false;
    }
    for expanded in expand_brace_pattern(pat) {
        if expanded.starts_with('.') {
            return false;
        }
        let Some(ext) = std::path::Path::new(&expanded).extension() else {
            return false;
        };
        let Some(ext_str) = ext.to_str() else {
            return false;
        };
        if !SOURCE_EXTENSIONS.contains(&ext_str) {
            return false;
        }
    }
    true
}

/// Prepare a config pattern for `globset::Glob`.
#[must_use]
pub fn prepare_config_pattern(pat: &str) -> Cow<'_, str> {
    if is_source_ext_root_pattern(pat) {
        Cow::Owned(format!("**/{pat}"))
    } else {
        Cow::Borrowed(pat)
    }
}

/// Credit the `default` export of each config file that `patterns` match.
///
/// The tool loads its config file and reads the default export, so the export
/// counts as used under `includeEntryExports`. The patterns get the same
/// `**/` prefix that config discovery adds, so a config file in a nested
/// directory gets the credit too.
fn push_config_default_exports<'a>(
    pname: &str,
    patterns: impl Iterator<Item = &'a str>,
    result: &mut AggregatedPluginResult,
) {
    for pat in patterns {
        result.config_export_credits.push(PluginUsedExportRule::new(
            pname,
            UsedExportRule::new(prepare_config_pattern(pat), ["default"]),
        ));
    }
}

/// Collect static patterns from a single plugin into the aggregated result.
pub fn process_static_patterns(
    plugin: &dyn Plugin,
    root: &Path,
    result: &mut AggregatedPluginResult,
) {
    let pname = plugin.name().to_string();
    result.active_plugins.push(pname.clone());
    result
        .active_plugin_scopes
        .push((pname.clone(), String::new()));
    result
        .entry_point_roles
        .insert(pname.clone(), plugin.entry_point_role());

    collect_static_plugin_rules(plugin, &pname, result);
    collect_static_plugin_metadata(plugin, root, result);
}

/// Collect a plugin's entry/used-export/class-member/config/always-used rules
/// into the aggregate, all scoped under `pname`.
fn collect_static_plugin_rules(
    plugin: &dyn Plugin,
    pname: &str,
    result: &mut AggregatedPluginResult,
) {
    for mut rule in plugin.entry_pattern_rules() {
        rule.default_name = Some(rule.pattern.clone());
        result.entry_patterns.push((rule, pname.to_string()));
    }
    for pat in plugin.config_patterns() {
        result.config_patterns.push((*pat).to_string());
    }
    let opt_out = plugin.config_default_export_opt_out();
    push_config_default_exports(
        pname,
        plugin
            .config_patterns()
            .iter()
            .copied()
            .filter(|pat| !opt_out.contains(pat)),
        result,
    );
    for (pat, exports) in plugin.config_file_exports() {
        result.config_export_credits.push(PluginUsedExportRule::new(
            pname,
            UsedExportRule::from_static(pat, exports),
        ));
    }
    for pat in plugin.always_used() {
        result
            .always_used
            .push(((*pat).to_string(), pname.to_string()));
    }
    for pat in plugin.project_root_always_used() {
        result
            .project_root_always_used
            .push(((*pat).to_string(), pname.to_string()));
    }
    for rule in plugin.used_export_rules() {
        result
            .used_exports
            .push(PluginUsedExportRule::new(pname.to_string(), rule));
    }
    for member in plugin.used_class_members() {
        result
            .used_class_members
            .push(UsedClassMemberRule::from(*member));
    }
    for rule in plugin.used_class_member_rules() {
        result.used_class_members.push(rule);
    }
    result
        .framework_class_member_contracts
        .extend(plugin.framework_class_member_contracts());
    for pat in plugin.fixture_glob_patterns() {
        result.fixture_patterns.push((
            (*pat).to_string(),
            pname.to_string(),
            Some((*pat).to_string()),
        ));
    }
}

/// Collect a plugin's dependency/virtual-module/alias/auto-import metadata into
/// the aggregate.
fn collect_static_plugin_metadata(
    plugin: &dyn Plugin,
    root: &Path,
    result: &mut AggregatedPluginResult,
) {
    for dep in plugin.tooling_dependencies() {
        result.tooling_dependencies.push((*dep).to_string());
    }
    for prefix in plugin.virtual_module_prefixes() {
        result.virtual_module_prefixes.push((*prefix).to_string());
    }
    for suffix in plugin.virtual_package_suffixes() {
        result.virtual_package_suffixes.push((*suffix).to_string());
    }
    for pattern in plugin.generated_import_patterns() {
        result
            .generated_import_patterns
            .push((*pattern).to_string());
    }
    for prefix in plugin.generated_type_import_prefixes() {
        result
            .generated_type_import_prefixes
            .push((*prefix).to_string());
    }
    if let Some(package) = plugin.virtual_module_package() {
        result.virtual_module_providers.extend(
            plugin
                .virtual_module_prefixes()
                .iter()
                .map(|prefix| VirtualModuleProviderRule {
                    plugin: plugin.name().to_string(),
                    scope: String::new(),
                    matcher: VirtualModuleMatch::Prefix((*prefix).to_string()),
                    package: package.to_string(),
                })
                .chain(plugin.generated_import_patterns().iter().map(|pattern| {
                    VirtualModuleProviderRule {
                        plugin: plugin.name().to_string(),
                        scope: String::new(),
                        matcher: VirtualModuleMatch::Generated((*pattern).to_string()),
                        package: package.to_string(),
                    }
                })),
        );
    }
    for (prefix, replacement) in plugin.path_aliases(root) {
        result.path_aliases.push((prefix.to_string(), replacement));
    }
    result
        .scoped_path_aliases
        .extend(plugin.scoped_path_aliases(root));
    result
        .framework_static_dir_mappings
        .extend(plugin.static_dir_mappings(root));
    result
        .auto_imports
        .extend(plugin.auto_imports(root).into_iter().map(|mut rule| {
            if rule.scope.is_empty() {
                rule.scope.push(root.to_path_buf());
            }
            rule
        }));
    result
        .provided_dependencies
        .extend(plugin.provided_dependencies());
}

/// Resolve package.json metadata hooks for active plugins. `pkg` is the
/// manifest of `root`, a package inside `project_root`.
pub fn process_package_json_metadata(
    active: &[&dyn Plugin],
    pkg: &PackageJson,
    (root, project_root): (&Path, &Path),
    result: &mut AggregatedPluginResult,
    regex_errors: &mut Vec<PluginRegexValidationError>,
) {
    for plugin in active {
        let package_referenced = plugin.package_json_referenced_dependencies(pkg, root);
        if !package_referenced.is_empty() {
            let pkg_path = root.join("package.json");
            result
                .dependency_references
                .extend(
                    package_referenced
                        .iter()
                        .map(|dep| super::super::DependencyReference {
                            name: dep.clone(),
                            plugin: plugin.name().to_owned(),
                            config: Some(pkg_path.clone()),
                            manifest: Some(pkg_path.clone()),
                        }),
                );
            result.package_referenced_dependencies.extend(
                package_referenced
                    .into_iter()
                    .map(|dep| (pkg_path.clone(), dep)),
            );
        }
        let mut plugin_result =
            crate::discover::project_read::with_project_root(project_root, || {
                plugin.resolve_package_json(pkg, root)
            });
        if plugin_result.is_empty() {
            continue;
        }
        super::config_scope::scope_config_dependencies(
            *plugin,
            &mut plugin_result,
            &root.join("package.json"),
            project_root,
        );
        tracing::debug!(
            plugin = plugin.name(),
            deps = plugin_result.referenced_dependencies.len(),
            "resolved package.json metadata"
        );
        let known = result.dependency_references.len();
        let process = process_config_result(plugin.name(), plugin_result, result, None);
        // The metadata config is the package.json, so the trace names it.
        for reference in &mut result.dependency_references[known..] {
            reference
                .config
                .get_or_insert_with(|| root.join("package.json"));
        }
        if let Err(mut errors) = process {
            regex_errors.append(&mut errors);
        }
    }
}

/// Determine whether an external plugin activates against the given project.
///
/// Shared between `process_external_plugins` and the collision-warning
/// helper in `registry::mod` so both paths agree on activation semantics.
pub fn is_external_plugin_active(
    ext: &ExternalPluginDef,
    all_deps: &[String],
    root: &Path,
    discovered_files: &[PathBuf],
) -> bool {
    if !ext.has_activation_condition() {
        return false;
    }
    if let Some(detection) = &ext.detection {
        let all_dep_refs: Vec<&str> = all_deps.iter().map(String::as_str).collect();
        return check_plugin_detection(detection, &all_dep_refs, root, discovered_files);
    }
    ext.enablers.iter().any(|enabler| {
        if enabler.ends_with('/') {
            all_deps.iter().any(|d| d.starts_with(enabler))
        } else {
            all_deps.iter().any(|d| d == enabler)
        }
    })
}

/// Collect rules from active bundled and external definitions.
pub fn process_external_plugins<'a>(
    definitions: impl Iterator<Item = (&'a ExternalPluginDef, super::PluginOrigin)>,
    all_deps: &[String],
    root: &Path,
    discovered_files: &[PathBuf],
    ignored_workspaces: Option<(&Path, &fallow_config::BoundIgnoreWorkspacesSnapshot)>,
    result: &mut AggregatedPluginResult,
) {
    for (ext, origin) in definitions {
        let is_active = is_external_plugin_active(ext, all_deps, root, discovered_files);
        if is_active {
            if origin == super::PluginOrigin::Bundled {
                result
                    .active_plugin_scopes
                    .push((ext.name.clone(), String::new()));
            }
            if !(ext.is_copy && result.active_plugins.contains(&ext.name)) {
                result.active_plugins.push(ext.name.clone());
            }
            result
                .entry_point_roles
                .insert(ext.name.clone(), ext.effective_entry_point_role());
            result.entry_patterns.extend(
                ext.entry_points
                    .iter()
                    .map(|p| (PathRule::new(p.clone()), ext.name.clone())),
            );
            if !ext.manifest_entries.is_empty() {
                result.entry_patterns.extend(
                    crate::plugins::manifest_entries::evaluate_manifest_entries(
                        ext,
                        root,
                        ignored_workspaces,
                    )
                    .into_iter()
                    .map(|rule| (rule, ext.name.clone())),
                );
            }
            result.config_patterns.extend(ext.config_patterns.clone());
            push_config_default_exports(
                &ext.name,
                ext.config_patterns
                    .iter()
                    .filter(|pat| !ext.config_default_export_opt_out.contains(pat))
                    .map(String::as_str),
                result,
            );
            result.always_used.extend(
                ext.config_patterns
                    .iter()
                    .chain(ext.always_used.iter())
                    .map(|p| (p.clone(), ext.name.clone())),
            );
            result
                .tooling_dependencies
                .extend(ext.tooling_dependencies.clone());
            for ue in &ext.used_exports {
                result.used_exports.push(PluginUsedExportRule::new(
                    ext.name.clone(),
                    UsedExportRule::new(ue.pattern.clone(), ue.exports.clone()),
                ));
            }
            result
                .used_class_members
                .extend(ext.used_class_members.iter().cloned());
        }
    }
}

/// In-memory directory listing of config-candidate files (and discovered source
/// files), keyed by absolute directory, used to resolve plugin config patterns
/// without re-walking the filesystem.
///
/// The walk respects `.gitignore` and the hidden-directory allowlist.
/// A config excluded by `ignorePatterns` can still credit dependencies.
pub struct ConfigCandidateIndex {
    credit_only: FxHashSet<PathBuf>,
    dirs: FxHashMap<PathBuf, FxHashSet<OsString>>,
    /// The keys of `dirs` in `Path` order, built on the first descendant query.
    /// `Path` orders by component, so the folders at or below a root form one
    /// range in this list. A query for a workspace root then compares only the
    /// folders of that workspace, not every folder of the project.
    sorted_dirs: std::sync::OnceLock<Vec<PathBuf>>,
}

impl ConfigCandidateIndex {
    /// Source-extension patterns such as `webpack.config.js` are matched
    /// only against the plugin file list. Keep ignored source configs there
    /// too. Non-source configs stay in the index so ignoring one cannot
    /// turn its directory into a new config search root.
    pub(crate) fn for_project(
        config: &fallow_config::ResolvedConfig,
        plugin_files: &mut Vec<PathBuf>,
        candidates: &[PathBuf],
    ) -> Self {
        let mut index = Self::build(plugin_files.iter().chain(candidates).map(PathBuf::as_path));
        if config.user_ignore_pattern_count > 0 {
            for path in candidates {
                if path
                    .strip_prefix(&config.root)
                    .is_ok_and(|rel| config.ignore_patterns.is_match(rel))
                {
                    index.credit_only.insert(path.clone());
                    if crate::discover::has_source_extension(path) {
                        plugin_files.push(path.clone());
                    }
                }
            }
        }
        index
    }

    /// Build the index from absolute source and config paths.
    #[must_use]
    pub(crate) fn build<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Self {
        let mut dirs: FxHashMap<PathBuf, FxHashSet<OsString>> = FxHashMap::default();
        for path in paths {
            if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                dirs.entry(parent.to_path_buf())
                    .or_default()
                    .insert(name.to_os_string());
            }
        }
        Self {
            credit_only: FxHashSet::default(),
            dirs,
            sorted_dirs: std::sync::OnceLock::new(),
        }
    }

    /// The folders at or below `root`, with the file names of each.
    fn dirs_under<'a>(
        &'a self,
        root: &'a Path,
    ) -> impl Iterator<Item = (&'a Path, &'a FxHashSet<OsString>)> + 'a {
        let sorted = self.sorted_dirs.get_or_init(|| {
            let mut sorted: Vec<PathBuf> = self.dirs.keys().cloned().collect();
            sorted.sort_unstable_by(|a, b| fallow_types::cmp_paths(a, b));
            sorted
        });
        let start = sorted.partition_point(|dir| dir.as_path() < root);
        sorted[start..]
            .iter()
            .take_while(move |dir| {
                count_dir_check();
                fallow_types::strip_path_prefix(dir, root).is_some()
            })
            .filter_map(|dir| Some((dir.as_path(), self.dirs.get(dir)?)))
    }

    /// Whether the discovery walk collected the file at `path`.
    #[must_use]
    pub(crate) fn contains_file(&self, path: &Path) -> bool {
        match (path.parent(), path.file_name()) {
            (Some(dir), Some(name)) => self.dir_contains(dir, name),
            _ => false,
        }
    }

    /// Whether the directory `dir` contains a file named `name`, per the files
    /// the discovery walk collected. Used by file-based plugin activation to
    /// avoid a per-directory filesystem `read` probe.
    #[must_use]
    pub(crate) fn dir_contains(&self, dir: &Path, name: &OsStr) -> bool {
        self.dirs.get(dir).is_some_and(|names| names.contains(name))
    }

    /// Whether any directory at or below `root` contains a file named `name`,
    /// per the files the discovery walk collected. Lets a plugin activate from
    /// a sentinel file nested anywhere under `root` (e.g. a `.env.schema` in a
    /// workspace subdirectory) without a recursive filesystem walk.
    #[must_use]
    pub(crate) fn any_descendant_contains(&self, root: &Path, name: &OsStr) -> bool {
        self.descendant_dirs_with(root, name).next().is_some()
    }

    /// The directories at or below `root` that contain a file named `name`,
    /// per the files the discovery walk collected. Lets a plugin read each
    /// candidate config before it activates.
    pub(crate) fn descendant_dirs_with<'a>(
        &'a self,
        root: &'a Path,
        name: &'a OsStr,
    ) -> impl Iterator<Item = &'a Path> + 'a {
        self.dirs_under(root)
            .filter(move |(_, names)| names.contains(name))
            .map(|(dir, _)| dir)
    }

    /// Whether any directory at or below `root` contains a file whose name
    /// matches `matcher`, per the files the discovery walk collected. The glob
    /// analogue of [`Self::any_descendant_contains`], used to activate a plugin
    /// from a wildcard config filename (e.g. `tsconfig.*.json`) nested anywhere
    /// under `root` without a recursive filesystem walk.
    #[must_use]
    pub(crate) fn any_descendant_matches(
        &self,
        root: &Path,
        matcher: &fallow_config::PathMatcher,
    ) -> bool {
        self.dirs_under(root)
            .any(|(_, names)| names.iter().any(|name| matcher.is_match(Path::new(name))))
    }

    /// The file names that the discovery walk collected in the directory `dir`.
    pub(super) fn names_in_dir(&self, dir: &Path) -> Option<&FxHashSet<OsString>> {
        self.dirs.get(dir)
    }

    pub(super) fn glob_matches_in_dir(
        &self,
        dir: &Path,
        matcher: &fallow_config::PathMatcher,
    ) -> Vec<PathBuf> {
        self.dirs
            .get(dir)
            .map_or_else(Vec::new, |names| glob_matches_in_names(dir, names, matcher))
    }
}

/// The paths in `dir` of the `names` that match `matcher`.
fn glob_matches_in_names(
    dir: &Path,
    names: &FxHashSet<OsString>,
    matcher: &fallow_config::PathMatcher,
) -> Vec<PathBuf> {
    names
        .iter()
        .filter(|name| matcher.is_match(Path::new(name)))
        .map(|name| dir.join(name))
        .collect()
}

#[cfg(test)]
std::thread_local! {
    static DIR_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count one folder that a descendant query of [`ConfigCandidateIndex`]
/// compares with its root, for tests that bound the work of a query.
#[cfg_attr(not(test), inline(always))]
fn count_dir_check() {
    #[cfg(test)]
    DIR_CHECKS.with(|checks| checks.set(checks.get() + 1));
}

/// Discover config files that Phase 3a did not already match in the discovered
/// source set.
///
/// This intentionally probes only known search roots instead of recursively
/// globbing the whole repository tree. Large monorepos often contain enormous
/// `node_modules` directories, and a full `**/project.json` walk becomes
/// pathological there. Callers should therefore pass a focused root list such
/// as the repo root, workspace roots, and ancestors of discovered source files.
///
/// When `candidate_index` is `Some` (the non-production fast path), patterns are
/// resolved against the in-memory directory index the discovery walk already
/// built, avoiding one filesystem stat per `(plugin, root, pattern)`. When it is
/// `None` (production mode), the filesystem is probed directly.
///
/// When `production_mode` is `false`, source-extension root-anchored patterns
/// (e.g., `webpack.config.{ts,js,mjs,cjs}`) are skipped because Phase 3a's
/// `**/`-prefixed matcher already finds them in the discovered source file
/// set. In production mode, the file walker excludes `*.config.*` and dotfile
/// configs, so the FS walk is still required to keep the discovery correct.
///
/// `resolved_configs` holds the exact `(path, plugin_name)` pairs that Phase 3a
/// already checked, so Phase 3b skips only those files and still discovers
/// sibling configs of the same plugin at other search roots.
pub fn discover_config_files<'a>(
    config_matchers: &[(&'a dyn Plugin, ConfigMatchers)],
    resolved_configs: &FxHashSet<(&Path, &str)>,
    roots: &[&Path],
    production_mode: bool,
    candidate_index: Option<&ConfigCandidateIndex>,
) -> Vec<(PathBuf, &'a dyn Plugin)> {
    use rayon::prelude::*;
    if roots.is_empty() {
        return Vec::new();
    }
    struct ExpandedPluginPatterns<'p, 'i> {
        plugin: &'p dyn Plugin,
        patterns: Vec<(Option<&'i ConfigCandidateIndex>, CompiledConfigPattern)>,
    }
    // Filter, brace-expand, and pre-compile each plugin's patterns once
    // instead of repeating glob compilation for every workspace root.
    let expanded_by_plugin: Vec<ExpandedPluginPatterns<'a, '_>> = config_matchers
        .iter()
        .filter_map(|(plugin, _)| {
            if plugin.discovered_configs_only() {
                return None;
            }
            let mut patterns = Vec::new();
            for pat in plugin.config_patterns() {
                if !production_mode && is_source_ext_root_pattern(pat) {
                    continue;
                }
                for alt in expand_brace_pattern(pat) {
                    // The index omits some directories, such as `build` and `.config`.
                    let index = candidate_index.filter(|_| !pattern_needs_filesystem(&alt));
                    patterns.push((index, compile_config_pattern(&alt)));
                }
            }
            (!patterns.is_empty()).then_some(ExpandedPluginPatterns {
                plugin: *plugin,
                patterns,
            })
        })
        .collect();

    // Most patterns name a file directly in the root. Look up the names of each
    // root once, because the lookup hashes the full path of the root.
    let roots: Vec<ConfigSearchRoot<'_>> = roots
        .iter()
        .map(|root| ConfigSearchRoot::new(root, candidate_index))
        .collect();
    let mut pending = Vec::new();
    for entry in &expanded_by_plugin {
        for root in &roots {
            for pattern in &entry.patterns {
                pending.push((entry.plugin, root, pattern));
            }
        }
    }

    let hits: Vec<(PathBuf, &'a dyn Plugin)> = pending
        .par_iter()
        .flat_map_iter(|&(plugin, root, (index, compiled))| {
            let paths = match index {
                Some(index) => match_compiled_pattern_in_index(root, compiled, index),
                None => match_compiled_pattern_on_disk(root, compiled),
            };
            paths
                .into_iter()
                .filter(move |path| !resolved_configs.contains(&(path.as_path(), plugin.name())))
                .map(move |path| (path, plugin))
        })
        .collect();

    let mut seen: FxHashSet<(PathBuf, &'a str)> = FxHashSet::default();
    let mut config_files: Vec<(PathBuf, &'a dyn Plugin)> = Vec::with_capacity(hits.len());
    for (path, plugin) in hits {
        if seen.insert((path.clone(), plugin.name())) {
            config_files.push((path, plugin));
        }
    }
    config_files
}

fn pattern_has_glob(pattern: &str) -> bool {
    pattern.contains('*') || pattern.contains('?') || pattern.contains('[')
}

/// True when `pattern` has a directory component (any component before the
/// basename) that the discovery walk does not index: a hidden directory NOT on
/// the walk's traversal allowlist, or a directory that a built-in ignore
/// pattern excludes, such as `build`. The in-memory candidate index cannot
/// contain files under them, so the filesystem probe is required to keep those
/// configs (e.g. `.config/prisma.ts`, `build/webpack.prod.js`) discoverable.
pub(super) fn pattern_needs_filesystem(pattern: &str) -> bool {
    let mut components = pattern.split('/').peekable();
    let mut needs_fs = false;
    while let Some(component) = components.next() {
        if components.peek().is_none() {
            break; // the basename is not a directory component
        }
        if component.starts_with('.')
            && component != "."
            && component != ".."
            && !crate::discover::is_allowed_hidden_dir(OsStr::new(component))
        {
            needs_fs = true;
            break;
        }
        if is_default_ignored_directory(component) {
            needs_fs = true;
            break;
        }
    }
    needs_fs
}

/// Whether a built-in ignore pattern of the form `**/<name>/**` excludes a
/// directory of this name from source discovery.
fn is_default_ignored_directory(name: &str) -> bool {
    fallow_config::DEFAULT_IGNORE_PATTERNS
        .iter()
        .any(|pattern| {
            pattern
                .strip_prefix("**/")
                .and_then(|rest| rest.strip_suffix("/**"))
                .is_some_and(|directory| directory == name)
        })
}

enum CompiledConfigPattern {
    ExactRoot(String),
    ExactNested(String),
    DirGlob {
        parent: Option<String>,
        matcher: fallow_config::PathMatcher,
    },
    Empty,
}

fn compile_config_pattern(mut pattern: &str) -> CompiledConfigPattern {
    while pattern_has_glob(pattern) {
        let Some(stripped) = pattern.strip_prefix("**/") else {
            break;
        };
        pattern = stripped;
    }

    if !pattern_has_glob(pattern) {
        return if pattern.contains('/') {
            CompiledConfigPattern::ExactNested(pattern.to_owned())
        } else {
            CompiledConfigPattern::ExactRoot(pattern.to_owned())
        };
    }

    let (parent, file_pattern) = match pattern.rsplit_once('/') {
        Some((parent, file_pattern)) if !pattern_has_glob(parent) => {
            (Some(parent.to_owned()), file_pattern)
        }
        Some(_) => return CompiledConfigPattern::Empty,
        None => (None, pattern),
    };

    let compiled = globset::Glob::new(file_pattern).ok();
    let Some(matcher) = compiled.and_then(|g| fallow_config::try_compile_matcher(&g).ok()) else {
        return CompiledConfigPattern::Empty;
    };
    CompiledConfigPattern::DirGlob { parent, matcher }
}

/// A directory that config discovery searches.
struct ConfigSearchRoot<'a> {
    path: &'a Path,
    /// The file names that the candidate index holds directly in `path`.
    names: Option<&'a FxHashSet<OsString>>,
    /// All wildcard patterns at this root share one directory scope check.
    can_list: OnceLock<bool>,
}

impl<'a> ConfigSearchRoot<'a> {
    fn new(path: &'a Path, index: Option<&'a ConfigCandidateIndex>) -> Self {
        Self {
            path,
            names: index.and_then(|index| index.names_in_dir(path)),
            can_list: OnceLock::new(),
        }
    }
}

fn match_compiled_pattern_in_index(
    root: &ConfigSearchRoot<'_>,
    compiled: &CompiledConfigPattern,
    index: &ConfigCandidateIndex,
) -> Vec<PathBuf> {
    match compiled {
        CompiledConfigPattern::ExactRoot(file_name) => {
            if root
                .names
                .is_some_and(|names| names.contains(OsStr::new(file_name)))
            {
                vec![root.path.join(file_name)]
            } else {
                Vec::new()
            }
        }
        CompiledConfigPattern::ExactNested(rel) => {
            let path = root.path.join(rel);
            match (path.parent(), path.file_name()) {
                (Some(dir), Some(name)) if index.dir_contains(dir, name) => vec![path],
                _ => Vec::new(),
            }
        }
        CompiledConfigPattern::DirGlob { parent, matcher } => match parent {
            Some(parent) => index.glob_matches_in_dir(&root.path.join(parent), matcher),
            None => root.names.map_or_else(Vec::new, |names| {
                glob_matches_in_names(root.path, names, matcher)
            }),
        },
        CompiledConfigPattern::Empty => Vec::new(),
    }
}

#[cfg(test)]
fn match_pattern_in_index(
    root: &Path,
    pattern: &str,
    index: &ConfigCandidateIndex,
) -> Vec<PathBuf> {
    let compiled = compile_config_pattern(pattern);
    let root = ConfigSearchRoot::new(root, Some(index));
    match_compiled_pattern_in_index(&root, &compiled, index)
}

#[cfg(test)]
fn discover_pattern_matches(root: &Path, pattern: &str) -> Vec<PathBuf> {
    match_compiled_pattern_on_disk(
        &ConfigSearchRoot::new(root, None),
        &compile_config_pattern(pattern),
    )
}

fn match_compiled_pattern_on_disk(
    root: &ConfigSearchRoot<'_>,
    compiled: &CompiledConfigPattern,
) -> Vec<PathBuf> {
    match compiled {
        CompiledConfigPattern::ExactRoot(name) | CompiledConfigPattern::ExactNested(name) => {
            let path = root.path.join(name);
            if crate::discover::project_read::is_project_file(root.path, &path) {
                vec![path]
            } else {
                Vec::new()
            }
        }
        CompiledConfigPattern::DirGlob { parent, matcher } => {
            scan_dir_for_pattern(root, parent.as_deref(), matcher)
        }
        CompiledConfigPattern::Empty => Vec::new(),
    }
}

fn scan_dir_for_pattern(
    root: &ConfigSearchRoot<'_>,
    parent: Option<&str>,
    matcher: &fallow_config::PathMatcher,
) -> Vec<PathBuf> {
    use crate::discover::project_read::{
        is_inside_scope, is_project_file, read_project_dir, with_listed_dir_entries,
    };

    // A shared listing can cross search roots. Check the directory before
    // the first lookup, even when another root already read its names.
    let nested = parent.map(|name| root.path.join(name));
    let dir = nested.as_deref().unwrap_or(root.path);
    let can_list = || {
        crate::discover::project_read::is_probed_dir_if_cached(dir)
            && is_inside_scope(root.path, dir)
    };
    let allowed = if nested.is_some() {
        can_list()
    } else {
        *root.can_list.get_or_init(can_list)
    };
    if !allowed {
        return Vec::new();
    }

    let match_name = |name: &OsStr| {
        if !matcher.is_match(Path::new(name)) {
            return None;
        }
        let path = dir.join(name);
        is_project_file(root.path, &path).then_some(path)
    };
    if let Some(paths) = with_listed_dir_entries(dir, |entries| {
        entries
            .iter()
            .filter_map(|entry| match_name(OsStr::new(entry.name.as_ref())))
            .collect()
    }) {
        return paths;
    }
    let Some(entries) = read_project_dir(root.path, dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| match_name(&entry.file_name()))
        .collect()
}

/// The `{a,b}` expansions of `pattern` that a disk probe may join to a
/// root. An expansion that is absolute or has a `..` segment is dropped, so
/// no probe of a config pattern reads outside the root that it joins.
pub(super) fn expand_brace_pattern(pattern: &str) -> Vec<String> {
    let mut expanded = expand_brace_groups(pattern);
    expanded.retain(|text| {
        fallow_config::glob_validation::validate_user_path(text, "configPatterns").is_ok()
    });
    expanded
}

fn expand_brace_groups(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_string()];
    };
    let Some(close_rel) = pattern[open + 1..].find('}') else {
        return vec![pattern.to_string()];
    };
    let close = open + 1 + close_rel;

    let prefix = &pattern[..open];
    let suffix = &pattern[close + 1..];
    let inner = &pattern[open + 1..close];
    let mut expanded = Vec::new();
    for option in inner.split(',') {
        for tail in expand_brace_groups(suffix) {
            expanded.push(format!("{prefix}{option}{tail}"));
        }
    }
    expanded
}

/// Validate the user-supplied exclude regexes attached to a `PathRule`.
///
/// The originating plugin and source config file are surfaced so users can
/// locate every typo in one config-load error.
fn collect_path_rule_regex_errors(
    rule: &crate::plugins::PathRule,
    plugin_name: &str,
    config_path: Option<&Path>,
    rule_kind: &'static str,
    errors: &mut Vec<PluginRegexValidationError>,
) {
    for pattern in &rule.exclude_regexes {
        if let Err(source) = fallow_config::compile_config_regex(pattern) {
            errors.push(PluginRegexValidationError::new(
                PluginRegexValidationErrorInput {
                    plugin_name,
                    config_path,
                    rule_kind,
                    field: "exclude_regexes",
                    rule_pattern: &rule.pattern,
                    regex_pattern: pattern,
                    source: &source,
                },
            ));
        }
    }
    for pattern in &rule.exclude_segment_regexes {
        if let Err(source) = fallow_config::compile_config_regex(pattern) {
            errors.push(PluginRegexValidationError::new(
                PluginRegexValidationErrorInput {
                    plugin_name,
                    config_path,
                    rule_kind,
                    field: "exclude_segment_regexes",
                    rule_pattern: &rule.pattern,
                    regex_pattern: pattern,
                    source: &source,
                },
            ));
        }
    }
}

/// Merge a `PluginResult` from config parsing into the aggregated result.
///
/// `config_path` is the source config file the plugin parsed (when known).
/// It is only used to enrich config-load errors so users can find their typo.
/// Tests and inline package.json fallbacks may pass `None`.
pub fn process_config_result(
    plugin_name: &str,
    plugin_result: PluginResult,
    result: &mut AggregatedPluginResult,
    config_path: Option<&Path>,
) -> Result<(), Vec<PluginRegexValidationError>> {
    let mut regex_errors = Vec::new();

    for rule in &plugin_result.entry_patterns {
        collect_path_rule_regex_errors(
            rule,
            plugin_name,
            config_path,
            "entry_patterns[]",
            &mut regex_errors,
        );
    }
    for rule in &plugin_result.used_exports {
        collect_path_rule_regex_errors(
            &rule.path,
            plugin_name,
            config_path,
            "used_exports[].path",
            &mut regex_errors,
        );
    }
    if !regex_errors.is_empty() {
        return Err(regex_errors);
    }
    if let Some(path) = config_path {
        result.resolved_config_files.insert(path.to_path_buf());
    }
    push_dependency_references(plugin_name, &plugin_result, result, config_path);
    merge_plugin_result_fields(plugin_name, plugin_result, result);
    Ok(())
}

/// Record the plugin and the config behind each name that one config result
/// credits, so the trace names them. A package-scoped name keeps its manifest.
fn push_dependency_references(
    plugin_name: &str,
    plugin_result: &PluginResult,
    result: &mut AggregatedPluginResult,
    config_path: Option<&Path>,
) {
    let reference = |name: &String, manifest: Option<&PathBuf>| super::super::DependencyReference {
        name: name.clone(),
        plugin: plugin_name.to_owned(),
        config: config_path.map(Path::to_path_buf),
        manifest: manifest.cloned(),
    };
    result.dependency_references.extend(
        plugin_result
            .referenced_dependencies
            .iter()
            .map(|name| reference(name, None))
            .chain(
                plugin_result
                    .package_referenced_dependencies
                    .iter()
                    .map(|(manifest, name)| reference(name, Some(manifest))),
            ),
    );
}

/// Merge the entry patterns of one config result, with the replace and
/// accumulate semantics of the plugin.
fn merge_entry_patterns(
    pname: &str,
    plugin_result: &mut PluginResult,
    result: &mut AggregatedPluginResult,
) {
    if let Some(files) = plugin_result.mocha_files.take() {
        result.mocha_files.push(*files);
    }
    if plugin_result.replace_entry_patterns
        && (!plugin_result.entry_patterns.is_empty()
            || plugin_result.empty_entry_patterns == EmptyEntryPatterns::RemoveDefaults)
    {
        let first_replacement = result.replaced_entry_plugins.insert(pname.to_string());
        if !plugin_result.accumulate_config_entry_patterns {
            result.entry_patterns.retain(|(_, name)| name != pname);
        } else if first_replacement {
            // An earlier config of the plugin that did not replace (a Vitest
            // config below the root) keeps its patterns. Only the static
            // defaults go.
            let config_patterns = &result.config_entry_patterns;
            result.entry_patterns.retain(|(rule, name)| {
                name != pname || config_patterns.contains(&(name.clone(), rule.pattern.clone()))
            });
        }
    }
    if plugin_result.accumulate_config_entry_patterns {
        result.config_entry_patterns.extend(
            plugin_result
                .entry_patterns
                .iter()
                .map(|rule| (pname.to_string(), rule.pattern.clone())),
        );
    }
    result.entry_patterns.extend(
        std::mem::take(&mut plugin_result.entry_patterns)
            .into_iter()
            .map(|rule| (rule, pname.to_string())),
    );
}

/// Merge the used-export rules of one config result. A plugin that sets
/// `accumulate_config_entry_patterns` keeps the rules of its earlier configs,
/// as it does for entry patterns.
fn merge_used_export_rules(
    pname: &str,
    plugin_result: &mut PluginResult,
    result: &mut AggregatedPluginResult,
) {
    let accumulate = plugin_result.accumulate_config_entry_patterns;
    if plugin_result.replace_used_export_rules && !plugin_result.used_exports.is_empty() {
        let first_replacement = result
            .replaced_used_export_plugins
            .insert(pname.to_string());
        if !accumulate {
            result.used_exports.retain(|rule| rule.plugin_name != pname);
        } else if first_replacement {
            let config_patterns = &result.config_used_export_patterns;
            result.used_exports.retain(|rule| {
                rule.plugin_name != pname
                    || config_patterns
                        .contains(&(rule.plugin_name.clone(), rule.rule.path.pattern.clone()))
            });
        }
    }
    if accumulate {
        result.config_used_export_patterns.extend(
            plugin_result
                .used_exports
                .iter()
                .map(|rule| (pname.to_string(), rule.path.pattern.clone())),
        );
    }
    result.used_exports.extend(
        std::mem::take(&mut plugin_result.used_exports)
            .into_iter()
            .map(|rule| PluginUsedExportRule::new(pname.to_string(), rule)),
    );
}

/// Merge the path aliases of one plugin result. An alias replaces an earlier
/// alias with the same prefix, and it also decides whether that prefix is
/// checked.
fn merge_path_aliases(
    path_aliases: Vec<(String, String)>,
    checked_alias_prefixes: Vec<String>,
    result: &mut AggregatedPluginResult,
) {
    if !path_aliases.is_empty() {
        // The config can repeat a prefix, and its last entry has effect.
        let mut replaced: FxHashSet<String> = FxHashSet::default();
        let mut aliases: Vec<(String, String)> = path_aliases
            .into_iter()
            .rev()
            .filter(|(prefix, _)| replaced.insert(prefix.clone()))
            .collect();
        aliases.reverse();
        result
            .path_aliases
            .retain(|(prefix, _)| !replaced.contains(prefix));
        result
            .scoped_path_aliases
            .retain(|existing| !replaced.contains(&existing.prefix));
        result
            .checked_alias_prefixes
            .retain(|checked| !replaced.contains(&checked.prefix));
        result.path_aliases.extend(aliases);
    }
    result
        .checked_alias_prefixes
        .extend(
            checked_alias_prefixes
                .into_iter()
                .map(|prefix| super::CheckedAliasPrefix {
                    scope: String::new(),
                    prefix,
                }),
        );
}

/// Each value of a plugin with the name of the plugin.
fn with_plugin<T>(values: Vec<T>, pname: &str) -> impl Iterator<Item = (T, String)> {
    values
        .into_iter()
        .map(move |value| (value, pname.to_string()))
}

/// Merge a validated `PluginResult`'s payload fields into the aggregate, applying
/// the per-plugin `replace_*` semantics for entry patterns, used-export rules,
/// and path aliases.
fn merge_plugin_result_fields(
    pname: &str,
    mut plugin_result: PluginResult,
    result: &mut AggregatedPluginResult,
) {
    merge_entry_patterns(pname, &mut plugin_result, result);
    merge_used_export_rules(pname, &mut plugin_result, result);
    result.config_export_credits.extend(
        plugin_result
            .entry_export_credits
            .into_iter()
            .map(|rule| PluginUsedExportRule::new(pname.to_string(), rule)),
    );
    result
        .used_class_members
        .extend(plugin_result.used_class_members);
    result
        .referenced_dependencies
        .extend(plugin_result.referenced_dependencies);
    result
        .package_referenced_dependencies
        .extend(plugin_result.package_referenced_dependencies);
    super::push_missing(
        &mut result.required_dependencies,
        plugin_result.required_dependencies,
    );
    result
        .discovered_always_used
        .extend(with_plugin(plugin_result.always_used_files, pname));
    merge_path_aliases(
        plugin_result.path_aliases,
        plugin_result.checked_alias_prefixes,
        result,
    );
    result
        .wildcard_aliases
        .extend(plugin_result.wildcard_aliases);
    super::push_missing(
        &mut result.scoped_path_aliases,
        plugin_result.scoped_path_aliases,
    );
    result
        .setup_files
        .extend(with_plugin(plugin_result.setup_files, pname));
    result
        .marked_files
        .extend(with_plugin(plugin_result.marked_files, pname));
    result
        .test_alias_files
        .extend(with_plugin(plugin_result.test_alias_files, pname));
    result.fixture_patterns.extend(
        plugin_result
            .fixture_patterns
            .into_iter()
            .map(|p| (p, pname.to_string(), None)),
    );
    result
        .scss_include_paths
        .extend(plugin_result.scss_include_paths);
    super::push_missing(&mut result.style_load_paths, plugin_result.style_load_paths);
    result
        .static_dir_mappings
        .extend(plugin_result.static_dir_mappings);
    result
        .framework_static_dir_mappings
        .extend(plugin_result.framework_static_dir_mappings);
    result
        .provided_dependencies
        .extend(plugin_result.provided_dependencies);
    result
        .federation_sources
        .extend(plugin_result.federation_sources);
    for rule in plugin_result.jsx_import_sources {
        if !result.jsx_import_sources.contains(&rule) {
            result.jsx_import_sources.push(rule);
        }
    }
    for rule in plugin_result.jsx_package_credits {
        if !result.jsx_package_credits.contains(&rule) {
            result.jsx_package_credits.push(rule);
        }
    }
    super::push_missing(
        &mut result.web_server_app_dirs,
        plugin_result.web_server_app_dirs,
    );
    super::push_missing(
        &mut result.tsconfig_jsx_dirs,
        plugin_result.tsconfig_jsx_dirs,
    );
    super::push_missing(
        &mut result.tsconfig_references,
        plugin_result.tsconfig_references,
    );
    for diagnostic in plugin_result.config_diagnostics {
        if !result.config_diagnostics.contains(&diagnostic) {
            result.config_diagnostics.push(diagnostic);
        }
    }
    for (scope, bundling) in plugin_result.production_output_bundling {
        let entry = (scope, pname.to_string(), bundling);
        if !result.production_output_bundling.contains(&entry) {
            result.production_output_bundling.push(entry);
        }
    }
}

/// The files of `relative_files` that are a config file of `plugin`.
pub fn config_files_of<'a>(
    plugin: &'a dyn Plugin,
    config_matchers: &'a [(&dyn Plugin, ConfigMatchers)],
    relative_files: &'a [(PathBuf, String)],
) -> impl Iterator<Item = &'a Path> {
    config_matchers
        .iter()
        .filter(|(p, _)| !p.config_patterns().is_empty() && p.name() == plugin.name())
        .flat_map(move |(_, matchers)| {
            relative_files
                .iter()
                .filter(move |(_, rel)| matchers.iter().any(|m| m.is_match(rel.as_str())))
                .map(|(path, _)| path.as_path())
        })
}

/// Check if a `PluginDetection` condition is satisfied.
pub fn check_plugin_detection(
    detection: &PluginDetection,
    all_deps: &[&str],
    root: &Path,
    discovered_files: &[PathBuf],
) -> bool {
    match detection {
        PluginDetection::Dependency { package } => all_deps.iter().any(|d| *d == package),
        PluginDetection::FileExists { pattern } => {
            let compiled = fallow_config::compile_path_glob(pattern).ok();
            if let Some(matcher) =
                compiled.and_then(|g| fallow_config::try_compile_matcher(&g).ok())
            {
                for file in discovered_files {
                    let relative = file.strip_prefix(root).unwrap_or(file);
                    if matcher.is_match(relative) {
                        return true;
                    }
                }
            }
            // A pattern that can lead above the root never matches.
            // A match through a link that leaves the read scope does not
            // count.
            !fallow_config::glob_validation::escapes_project_root(pattern)
                && crate::discover::project_read::expand_traced_disk_glob(root, pattern)
                    .is_some_and(|paths| {
                        paths
                            .into_iter()
                            .any(|path| crate::discover::project_read::is_inside_scope(root, &path))
                    })
        }
        PluginDetection::All { conditions } => conditions
            .iter()
            .all(|c| check_plugin_detection(c, all_deps, root, discovered_files)),
        PluginDetection::Any { conditions } => conditions
            .iter()
            .any(|c| check_plugin_detection(c, all_deps, root, discovered_files)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brace_expansions_that_leave_the_root_are_dropped() {
        assert_eq!(expand_brace_pattern("{..,x}/a.json"), vec!["x/a.json"]);
        assert_eq!(expand_brace_pattern("{/abs/name,b}"), vec!["b"]);
        assert!(expand_brace_pattern("../a.json").is_empty());
        assert_eq!(
            expand_brace_pattern("{vite,vitest}.config.ts"),
            vec!["vite.config.ts", "vitest.config.ts"]
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn config_file_probes_stay_inside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(dir.path().join("outside.json"), "{}").unwrap();
        let hits: Vec<PathBuf> = expand_brace_pattern("{..,x}/outside.json")
            .iter()
            .flat_map(|pattern| discover_pattern_matches(&root, pattern))
            .collect();
        assert!(hits.is_empty(), "{hits:?}");
    }

    #[test]
    #[cfg(unix)]
    fn file_exists_detection_skips_a_match_through_a_link_out_of_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(outside.join("found.txt"), "").expect("write");
        std::os::unix::fs::symlink(&outside, root.join("linked")).expect("link");
        let detection = PluginDetection::FileExists {
            pattern: "linked/f*".to_owned(),
        };
        assert!(!check_plugin_detection(&detection, &[], &root, &[]));
    }

    /// A package root inside a Git work tree may link a shared config of the
    /// work tree, and the link counts for detection.
    #[test]
    #[cfg(unix)]
    fn file_exists_detection_follows_a_link_into_the_work_tree() {
        let dir = tempfile::tempdir().expect("temp dir");
        let top = dir.path().join("repo");
        let root = top.join("packages/app");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir(top.join(".git")).expect("mkdir");
        std::fs::write(top.join("jest.base.js"), "").expect("write");
        std::os::unix::fs::symlink("../../jest.base.js", root.join("jest.config.js"))
            .expect("link");
        let detection = PluginDetection::FileExists {
            pattern: "jest.config.*".to_owned(),
        };
        assert!(check_plugin_detection(&detection, &[], &root, &[]));
    }

    #[test]
    fn file_exists_detection_never_matches_above_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::write(dir.path().join("found.txt"), "").expect("write");
        let detection = PluginDetection::FileExists {
            pattern: "../f*".to_owned(),
        };
        assert!(!check_plugin_detection(&detection, &[], &root, &[]));
    }

    #[test]
    fn pattern_needs_filesystem_only_for_non_allowlisted_hidden_dirs() {
        // `.config` is a hidden directory not on the walk's allowlist, so a
        // config under it is never in the in-memory index and must be probed.
        assert!(pattern_needs_filesystem(".config/prisma.ts"));
        // Plain, nested-non-hidden, dotfile-basename, `**/`, and allowlisted
        // hidden-dir (`.storybook`) patterns all resolve from the index.
        assert!(!pattern_needs_filesystem("tsconfig.json"));
        assert!(!pattern_needs_filesystem("prisma/schema.prisma"));
        assert!(!pattern_needs_filesystem(".eslintrc.json"));
        assert!(!pattern_needs_filesystem("**/project.json"));
        assert!(!pattern_needs_filesystem(".storybook/main.ts"));
        assert!(!pattern_needs_filesystem("a/b/c.json"));
        // A directory that a built-in ignore pattern excludes is not indexed.
        assert!(pattern_needs_filesystem("build/webpack.prod.js"));
        assert!(!pattern_needs_filesystem("config/webpack.prod.js"));
    }

    #[test]
    fn config_candidate_index_matches_plain_nested_and_glob_shapes() {
        let root = Path::new("/project");
        let index = ConfigCandidateIndex::build([
            Path::new("/project/tsconfig.json"),
            Path::new("/project/packages/a/tsconfig.json"),
            Path::new("/project/prisma/schema.prisma"),
            Path::new("/project/src/main.ts"),
        ]);

        // Plain basename resolved at the project root and at a nested root.
        assert_eq!(
            match_pattern_in_index(root, "tsconfig.json", &index),
            vec![PathBuf::from("/project/tsconfig.json")]
        );
        assert_eq!(
            match_pattern_in_index(Path::new("/project/packages/a"), "tsconfig.json", &index),
            vec![PathBuf::from("/project/packages/a/tsconfig.json")]
        );
        // Nested non-glob, `**/` strip, and a basename glob.
        assert_eq!(
            match_pattern_in_index(root, "prisma/schema.prisma", &index),
            vec![PathBuf::from("/project/prisma/schema.prisma")]
        );
        assert_eq!(
            match_pattern_in_index(root, "**/tsconfig.json", &index),
            vec![PathBuf::from("/project/tsconfig.json")]
        );
        assert_eq!(
            match_pattern_in_index(Path::new("/project/prisma"), "*.prisma", &index),
            vec![PathBuf::from("/project/prisma/schema.prisma")]
        );
        // A pattern present in no indexed directory yields nothing.
        assert!(match_pattern_in_index(root, "missing.json", &index).is_empty());
    }

    #[test]
    fn descendant_queries_visit_only_folders_under_the_root() {
        let mut paths: Vec<PathBuf> = (0..200)
            .map(|i| PathBuf::from(format!("/project/packages/p{i}/src/index.ts")))
            .collect();
        paths.push(PathBuf::from("/project/packages/p7/mkdocs.yml"));
        paths.push(PathBuf::from("/project/packages/p9/tsconfig.app.json"));
        paths.push(PathBuf::from("/project/packages/p1-docs/mkdocs.yml"));
        let index = ConfigCandidateIndex::build(paths.iter().map(PathBuf::as_path));
        let matcher = fallow_config::try_compile_matcher(
            &globset::Glob::new("tsconfig.*.json").expect("valid glob"),
        )
        .expect("test glob compiles");

        let p7 = Path::new("/project/packages/p7");
        let p8 = Path::new("/project/packages/p8");
        let p9 = Path::new("/project/packages/p9");
        let before = DIR_CHECKS.with(std::cell::Cell::get);
        assert!(index.any_descendant_contains(p7, OsStr::new("mkdocs.yml")));
        assert!(!index.any_descendant_contains(p8, OsStr::new("mkdocs.yml")));
        assert!(index.any_descendant_matches(p9, &matcher));
        assert!(!index.any_descendant_matches(p7, &matcher));
        let checks = DIR_CHECKS.with(std::cell::Cell::get) - before;
        assert!(
            checks <= 12,
            "four workspace queries compared {checks} folders; each workspace has two"
        );

        assert!(index.any_descendant_contains(Path::new("/project"), OsStr::new("mkdocs.yml")));
        assert!(!index.any_descendant_contains(Path::new("/project"), OsStr::new("missing.yml")));
        assert!(index.any_descendant_matches(Path::new("/project"), &matcher));
        // A sibling whose name starts with the root name is not below the root.
        let p1 = Path::new("/project/packages/p1");
        assert!(index.any_descendant_contains(p1, OsStr::new("index.ts")));
        assert!(!index.any_descendant_contains(p1, OsStr::new("mkdocs.yml")));
    }

    #[test]
    fn descendant_queries_match_a_scan_of_all_folders() {
        let paths: Vec<PathBuf> = [
            "/project/mkdocs.yml",
            "/project/a/src/index.ts",
            "/project/a b/mkdocs.yml",
            "/project/a-b/tsconfig.app.json",
            "/project/a.b/.env.schema",
            "/project/a/b/c/tsconfig.base.json",
            "/project/ab/mkdocs.yml",
            "/project/a1/.env.schema",
            "/project/a10/src/index.ts",
            "/other/mkdocs.yml",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let index = ConfigCandidateIndex::build(paths.iter().map(PathBuf::as_path));
        let matcher = fallow_config::try_compile_matcher(
            &globset::Glob::new("tsconfig.*.json").expect("valid glob"),
        )
        .expect("test glob compiles");
        let scan = |root: &Path, hit: &dyn Fn(&OsStr) -> bool| {
            paths.iter().any(|path| {
                path.parent().is_some_and(|dir| dir.starts_with(root))
                    && path.file_name().is_some_and(hit)
            })
        };
        let names = ["mkdocs.yml", ".env.schema", "index.ts", "missing"];
        for root in [
            "/",
            "/project",
            "/project/",
            "/project/./a",
            "/project/a",
            "/project/a/",
            "/project/a b",
            "/project/a-b",
            "/project/a.b",
            "/project/a1",
            "/project/a/b",
            "/project/absent",
            "/proj",
            "project",
            "",
            "/other",
        ] {
            let root = Path::new(root);
            for name in names {
                assert_eq!(
                    index.any_descendant_contains(root, OsStr::new(name)),
                    scan(root, &|file| file == name),
                    "contains {name} under {}",
                    root.display()
                );
            }
            assert_eq!(
                index.any_descendant_matches(root, &matcher),
                scan(root, &|file| matcher.is_match(Path::new(file))),
                "matches under {}",
                root.display()
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn glob_probe_reuses_the_listing_and_checks_each_file() {
        use crate::discover::project_read::{ListingScope, guarded_dir_reads_for_test};

        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("project");
        std::fs::create_dir_all(root.join("webpack.dir")).unwrap();
        let config = root.join("webpack.prod.js");
        std::fs::write(&config, "").unwrap();
        let outside = base.path().join("outside.js");
        std::fs::write(&outside, "").unwrap();
        std::os::unix::fs::symlink(outside, root.join("webpack.link.js")).unwrap();

        let _scope = ListingScope::enter();
        let before = guarded_dir_reads_for_test();
        assert_eq!(discover_pattern_matches(&root, "**/webpack.*"), [config]);
        assert_eq!(guarded_dir_reads_for_test(), before);
    }

    #[test]
    fn glob_probe_skips_the_scope_check_for_a_missing_directory() {
        let base = tempfile::tempdir().expect("create temp dir");
        let root = base.path().join("project");
        std::fs::create_dir_all(root.join("src")).expect("create project dirs");

        let before = crate::discover::project_read::guarded_dir_reads_for_test();
        assert!(discover_pattern_matches(&root.join("src"), ".config/*.ts").is_empty());
        assert_eq!(
            crate::discover::project_read::guarded_dir_reads_for_test(),
            before,
            "a probe of a missing directory listed the directory"
        );

        std::fs::create_dir_all(root.join("src/.config")).expect("create config dir");
        std::fs::write(root.join("src/.config/tool.ts"), "").expect("write config");
        assert_eq!(
            discover_pattern_matches(&root.join("src"), ".config/*.ts"),
            vec![root.join("src/.config/tool.ts")]
        );
    }

    #[test]
    fn file_exists_detection_never_matches_outside_root() {
        let base = tempfile::tempdir().expect("create temp dir");
        let root = base.path().join("project");
        std::fs::create_dir_all(root.join(".config")).expect("create project dirs");
        std::fs::write(base.path().join("outside-marker.json"), "{}").expect("write marker");

        // `.*` names hidden directories. The `glob` crate also lets it match
        // `..`, so this pattern found the marker in the parent directory.
        for pattern in [".*/outside-marker.json", "..*/outside-marker.json"] {
            let detection = PluginDetection::FileExists {
                pattern: pattern.to_string(),
            };
            assert!(
                !check_plugin_detection(&detection, &[], &root, &[]),
                "{pattern} matched a file outside the project root"
            );
        }

        std::fs::write(root.join(".config").join("outside-marker.json"), "{}")
            .expect("write marker inside root");
        let detection = PluginDetection::FileExists {
            pattern: ".*/outside-marker.json".to_string(),
        };
        assert!(check_plugin_detection(&detection, &[], &root, &[]));
    }

    #[test]
    fn file_exists_detection_works_under_a_root_with_glob_characters() {
        let base = tempfile::tempdir().expect("create temp dir");
        let root = base.path().join("app [1]");
        std::fs::create_dir_all(root.join(".config")).expect("create project dirs");
        std::fs::write(root.join(".config").join("tool.json"), "{}").expect("write config");

        let detection = PluginDetection::FileExists {
            pattern: ".config/*.json".to_string(),
        };
        assert!(check_plugin_detection(&detection, &[], &root, &[]));
    }
}
