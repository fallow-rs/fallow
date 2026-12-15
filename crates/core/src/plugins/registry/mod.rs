//! Plugin registry: discovers active plugins, collects patterns, parses configs.

use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use fallow_config::{
    AutoImportRule, EntryPointRole, ExternalPluginDef, JsxImportSourceRule, PackageJson,
    UsedClassMemberRule,
};

use crate::{discover::project_read, scripts};

use super::{PathRule, Plugin, PluginResult, PluginUsedExportRule, ProvidedDependencyRule};

pub(crate) mod builtin;
mod config_scope;
mod helpers;
mod merge;
mod plugin_diagnostics;
mod tooling_evidence;
mod virtual_module;

pub(crate) use config_scope::{credit_config_package, scope_tsconfig_import_helpers};
#[cfg(test)]
use plugin_diagnostics::PluginDiagnostic;
use plugin_diagnostics::{
    detect_enabler_typos, detect_pattern_collisions, emit_plugin_diagnostics,
};
pub(crate) use tooling_evidence::find_config_file;
pub(crate) use virtual_module::module_specifiers;
pub use virtual_module::{VirtualModuleMatch, VirtualModuleProviderRule};

/// Names of every built-in framework plugin, in registry order.
///
/// Derived live from the plugin registry so capability introspection
/// (`fallow schema`) can list plugins without a hand-maintained mirror.
#[must_use]
pub fn builtin_plugin_names() -> Vec<&'static str> {
    builtin::create_builtin_plugins()
        .iter()
        .map(|plugin| plugin.name())
        .collect()
}

/// Config file globs that any built-in framework plugin can read, sorted and
/// without duplicates. A pattern is relative to the directory the plugin
/// searches, so a caller that matches root-relative paths also tries it
/// under `**/`.
#[must_use]
pub fn builtin_config_patterns() -> Vec<&'static str> {
    let mut patterns: Vec<&'static str> = builtin::create_builtin_plugins()
        .iter()
        .flat_map(|plugin| plugin.config_patterns().iter().copied())
        .collect();
    patterns.sort_unstable();
    patterns.dedup();
    patterns
}

/// The config file globs of the named built-in plugins, sorted and without
/// duplicates. A name that is not a built-in plugin adds no glob. A pattern
/// is relative to the directory the plugin searches.
#[must_use]
pub fn builtin_config_patterns_of(plugin_names: &[String]) -> Vec<&'static str> {
    let mut patterns: Vec<&'static str> = builtin::create_builtin_plugins()
        .iter()
        .filter(|plugin| plugin_names.iter().any(|name| name == plugin.name()))
        .flat_map(|plugin| plugin.config_patterns().iter().copied())
        .collect();
    patterns.sort_unstable();
    patterns.dedup();
    patterns
}

/// How the named built-in plugin finds its config files: the globs that it
/// reads by file name, and the binaries whose `--config` / `-c` package script
/// argument names a config of the plugin. `None` when no built-in plugin has
/// this name.
#[must_use]
pub fn builtin_config_lookup(
    plugin_name: &str,
) -> Option<(&'static [&'static str], &'static [&'static str])> {
    builtin::create_builtin_plugins()
        .iter()
        .find(|plugin| plugin.name() == plugin_name)
        .map(|plugin| (plugin.config_patterns(), plugin.script_config_binaries()))
}

/// The always-used globs of the active built-in plugins, sorted and without
/// duplicates. Some plugins list their config file here instead of in
/// `config_patterns`, for example `.vitepress/config.ts`.
#[must_use]
pub fn builtin_always_used_patterns_of(plugin_names: &[String]) -> Vec<&'static str> {
    let mut patterns: Vec<&'static str> = builtin::create_builtin_plugins()
        .iter()
        .filter(|plugin| plugin_names.iter().any(|name| name == plugin.name()))
        .flat_map(|plugin| plugin.always_used().iter().copied())
        .collect();
    patterns.sort_unstable();
    patterns.dedup();
    patterns
}

pub use helpers::ConfigCandidateIndex;
pub use helpers::is_external_plugin_active;
use helpers::{
    check_has_config_file, discover_config_files, prepare_config_pattern, process_config_result,
    process_external_plugins, process_package_json_metadata, process_static_patterns,
};

fn must_parse_workspace_config_when_root_active(plugin_name: &str) -> bool {
    matches!(
        plugin_name,
        "eslint" | "docusaurus" | "jest" | "nextjs" | "storybook" | "tanstack-router" | "vitest"
    )
}

fn compile_config_matchers<'a>(
    active: &[&'a dyn Plugin],
) -> Vec<(&'a dyn Plugin, Vec<fallow_config::PathMatcher>)> {
    active
        .iter()
        .filter(|plugin| !plugin.config_patterns().is_empty())
        .map(|plugin| (*plugin, cached_plugin_config_matchers(*plugin)))
        .collect()
}

fn compile_plugin_config_matchers(plugin: &dyn Plugin) -> Vec<fallow_config::PathMatcher> {
    plugin
        .config_patterns()
        .iter()
        .filter_map(|pattern| {
            let prepared = prepare_config_pattern(pattern);
            globset::Glob::new(&prepared)
                .ok()
                .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
        })
        .collect()
}

struct CachedPluginConfigMatchers {
    patterns: &'static [&'static str],
    matchers: Vec<fallow_config::PathMatcher>,
}

#[derive(Default)]
struct PluginConfigMatcherCache {
    by_name: RwLock<FxHashMap<&'static str, Vec<CachedPluginConfigMatchers>>>,
}

impl PluginConfigMatcherCache {
    fn get_or_compile(&self, plugin: &dyn Plugin) -> Vec<fallow_config::PathMatcher> {
        let patterns = plugin.config_patterns();
        let cached = self
            .by_name
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(plugin.name())
            .and_then(|variants| {
                variants
                    .iter()
                    .find(|entry| entry.patterns == patterns)
                    .map(|entry| entry.matchers.clone())
            });
        if let Some(matchers) = cached {
            return matchers;
        }

        let matchers = compile_plugin_config_matchers(plugin);
        {
            let mut by_name = self
                .by_name
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let variants = by_name.entry(plugin.name()).or_default();
            if let Some(entry) = variants.iter().find(|entry| entry.patterns == patterns) {
                return entry.matchers.clone();
            }
            variants.push(CachedPluginConfigMatchers {
                patterns,
                matchers: matchers.clone(),
            });
            drop(by_name);
        }
        matchers
    }
}

fn cached_plugin_config_matchers(plugin: &dyn Plugin) -> Vec<fallow_config::PathMatcher> {
    static MATCHERS: OnceLock<PluginConfigMatcherCache> = OnceLock::new();
    MATCHERS
        .get_or_init(PluginConfigMatcherCache::default)
        .get_or_compile(plugin)
}

/// Emit one info-level line naming every active plugin.
fn log_active_plugins(active: &[&dyn Plugin]) {
    tracing::info!(
        plugins = active
            .iter()
            .map(|p| p.name())
            .collect::<Vec<_>>()
            .join(", "),
        "active plugins"
    );
}

/// Compute `(absolute, root-relative)` file pairs, but only when at least one
/// active plugin needs config matching or a package.json config key. Returns an
/// empty vec otherwise to skip the per-file path work.
fn compute_relative_files(
    config_matchers: &[(&dyn Plugin, Vec<fallow_config::PathMatcher>)],
    active: &[&dyn Plugin],
    discovered_files: &[PathBuf],
    root: &Path,
) -> Vec<(PathBuf, String)> {
    let needs_relative_files =
        !config_matchers.is_empty() || active.iter().any(|p| p.package_json_config_key().is_some());
    if !needs_relative_files {
        return Vec::new();
    }
    // The root run calls this on a thread outside the pool while the parse
    // runs on the pool. A parallel map would wait for the parse to end, and
    // the work needs well under a millisecond.
    discovered_files
        .iter()
        .map(|f| {
            let rel = f
                .strip_prefix(root)
                .unwrap_or(f)
                .to_string_lossy()
                .into_owned();
            (f.clone(), rel)
        })
        .collect()
}

/// Registry of all available plugins (built-in + external).
pub struct PluginRegistry {
    plugins: Vec<Box<dyn Plugin>>,
    external_plugins: Vec<ExternalPluginDef>,
    ignored_workspaces: Option<(PathBuf, fallow_config::BoundIgnoreWorkspacesSnapshot)>,
}

/// Facts of the root project run that every workspace plugin run reads.
pub(crate) struct RootPluginContext<'a> {
    /// Plugins that are active for the root project.
    pub(crate) active_plugins: FxHashSet<&'a str>,
    /// Dependency names of the root `package.json`.
    pub(crate) dependencies: Vec<String>,
}

impl<'a> RootPluginContext<'a> {
    pub(crate) fn new(root_pkg: Option<&PackageJson>, active_plugins: &'a [String]) -> Self {
        Self {
            active_plugins: active_plugins.iter().map(String::as_str).collect(),
            dependencies: root_pkg.map_or_else(Vec::new, PackageJson::all_dependency_names),
        }
    }
}

/// Inputs for the workspace-fast plugin path.
pub(crate) struct WorkspacePluginRunInput<'a> {
    pub(crate) pkg: &'a PackageJson,
    pub(crate) root: &'a Path,
    pub(crate) project_root: &'a Path,
    /// Dependency names of the root `package.json`. A package manager hoists
    /// them, so a workspace script can call their binaries without its own
    /// declaration.
    pub(crate) root_dependencies: &'a [String],
    pub(crate) precompiled_config_matchers:
        &'a [(&'a dyn Plugin, Vec<fallow_config::PathMatcher>)],
    pub(crate) relative_files: &'a [(PathBuf, String)],
    pub(crate) skip_config_plugins: &'a FxHashSet<&'a str>,
    pub(crate) production_mode: bool,
    pub(crate) candidate_index: Option<&'a ConfigCandidateIndex>,
}

struct PluginRunContext<'a> {
    all_deps: Vec<String>,
    active: Vec<&'a dyn Plugin>,
}

/// Inputs governing which built-in plugins activate for a project.
struct PluginActivationInput<'a> {
    pkg: &'a PackageJson,
    root: &'a Path,
    discovered_files: &'a [PathBuf],
    all_deps: &'a [String],
    script_packages: &'a FxHashSet<String>,
    candidate_index: Option<&'a ConfigCandidateIndex>,
}

/// Invalid user-authored regex extracted from a plugin config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRegexValidationError {
    plugin_name: String,
    config_path: Option<PathBuf>,
    rule_kind: &'static str,
    field: &'static str,
    rule_pattern: String,
    regex_pattern: String,
    source: String,
}

impl PluginRegexValidationError {
    fn new(input: PluginRegexValidationErrorInput<'_>) -> Self {
        Self {
            plugin_name: input.plugin_name.to_owned(),
            config_path: input.config_path.map(Path::to_path_buf),
            rule_kind: input.rule_kind,
            field: input.field,
            rule_pattern: input.rule_pattern.to_owned(),
            regex_pattern: input.regex_pattern.to_owned(),
            source: fallow_config::config_regex_error_reason(input.source),
        }
    }
}

#[derive(Clone, Copy)]
struct PluginRegexValidationErrorInput<'a> {
    plugin_name: &'a str,
    config_path: Option<&'a Path>,
    rule_kind: &'static str,
    field: &'static str,
    rule_pattern: &'a str,
    regex_pattern: &'a str,
    source: &'a regex::Error,
}

impl fmt::Display for PluginRegexValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let location = self
            .config_path
            .as_ref()
            .map(|path| format!(" in {}", path.display()))
            .unwrap_or_default();
        write!(
            f,
            "plugin '{}'{}: regex '{}' in {}.{} for path rule '{}' {}",
            self.plugin_name,
            location,
            self.regex_pattern,
            self.rule_kind,
            self.field,
            self.rule_pattern,
            self.source
        )
    }
}

#[must_use]
pub(crate) fn format_plugin_regex_errors(errors: &[PluginRegexValidationError]) -> String {
    let joined = errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n  - ");
    format!(
        "invalid plugin regex configuration:\n  - {joined}\n\nRewrite the plugin config with Rust-compatible regex syntax, or remove unsupported constructs such as JavaScript lookahead and lookbehind."
    )
}

/// The tooling dependencies of one active plugin, plus the evidence that the
/// project uses the plugin.
///
/// The unused devDependency check credits `dependencies` only when the plugin
/// found a config of its own (`own_config`), or when a package.json script, a
/// CI workflow or a git hook invokes one of `references`. An active plugin
/// alone is no evidence: a declared package activates it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginToolingDependencies {
    /// The plugin name.
    pub plugin: String,
    /// The tooling dependencies the plugin declares.
    pub dependencies: Vec<String>,
    /// The package names whose script, CI or hook invocation shows that the
    /// project runs the plugin's tool: its tooling dependencies and its exact
    /// enablers.
    pub references: Vec<String>,
    /// The config file the plugin found, or the package.json that holds its
    /// config. Absolute path.
    pub own_config: Option<PathBuf>,
}

/// Why a plugin's tooling dependencies are credited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginToolingEvidence<'a> {
    /// The plugin found this config file, or the package.json with its config.
    OwnConfig(&'a Path),
    /// A script, CI workflow or git hook invokes this package.
    Reference(&'a str),
}

impl PluginToolingDependencies {
    /// The evidence that the project uses the plugin, given the packages that
    /// scripts, CI workflows and git hooks invoke. `None` means the plugin's
    /// tooling dependencies are not credited.
    #[must_use]
    pub fn evidence<'a>(
        &'a self,
        script_used_packages: &FxHashSet<String>,
    ) -> Option<PluginToolingEvidence<'a>> {
        if let Some(config) = &self.own_config {
            return Some(PluginToolingEvidence::OwnConfig(config));
        }
        self.references
            .iter()
            .find(|name| script_used_packages.contains(name.as_str()))
            .map(|name| PluginToolingEvidence::Reference(name))
    }
}

/// An alias prefix that points at a directory that a config names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedAliasPrefix {
    /// The workspace root that the alias applies to, relative to the project
    /// root. It is empty for an alias of the project root, which applies to
    /// every file.
    pub scope: String,
    /// The import prefix, for example `#layers/base/`.
    pub prefix: String,
}

impl CheckedAliasPrefix {
    /// Whether `specifier` in `from_file` is under this alias.
    #[must_use]
    pub fn covers(&self, root: &Path, from_file: &Path, specifier: &str) -> bool {
        specifier.starts_with(&self.prefix)
            && (self.scope.is_empty() || from_file.starts_with(root.join(&self.scope)))
    }
}

/// Aggregated results from all active plugins for a project.
#[derive(Debug, Clone, Default)]
pub struct AggregatedPluginResult {
    /// All entry point patterns from active plugins: (rule, plugin_name).
    pub entry_patterns: Vec<(PathRule, String)>,
    /// Plugins whose config already replaced their static entry patterns.
    /// A later config of a plugin that sets
    /// `accumulate_config_entry_patterns` adds to the config patterns and does
    /// not remove them.
    pub replaced_entry_plugins: FxHashSet<String>,
    /// The `(plugin, pattern)` pairs that config files added. The first
    /// replacing config of a plugin that sets
    /// `accumulate_config_entry_patterns` keeps these patterns.
    pub config_entry_patterns: FxHashSet<(String, String)>,
    /// Plugins whose config already replaced their static used-export rules.
    /// It has the same role for used-export rules as `replaced_entry_plugins`.
    pub replaced_used_export_plugins: FxHashSet<String>,
    /// The `(plugin, path pattern)` pairs of the used-export rules that config
    /// files added. It has the same role for used-export rules as
    /// `config_entry_patterns`.
    pub config_used_export_patterns: FxHashSet<(String, String)>,
    /// Coverage role for each plugin contributing entry point patterns.
    pub entry_point_roles: rustc_hash::FxHashMap<String, EntryPointRole>,
    /// All config file patterns from active plugins.
    pub config_patterns: Vec<String>,
    /// All always-used file patterns from active plugins: (pattern, plugin_name).
    pub always_used: Vec<(String, String)>,
    /// All used export rules from active plugins.
    pub used_exports: Vec<PluginUsedExportRule>,
    /// The config-file export credit of each active plugin: one `default`
    /// rule for each config pattern minus the plugin's
    /// `config_default_export_opt_out`, plus the anchored
    /// `config_file_exports` rules with their own export names, plus the
    /// entry export credits that config results give. The
    /// unused-export analysis reads these rules only under
    /// `includeEntryExports`, so they never change the default output.
    pub config_export_credits: Vec<PluginUsedExportRule>,
    /// Class member rules contributed by active plugins that should never be
    /// flagged as unused. Extends the built-in Angular/React lifecycle allowlist
    /// with framework-invoked method names, optionally scoped by class heritage.
    pub used_class_members: Vec<UsedClassMemberRule>,
    /// Exact framework contracts with plugin and package provenance.
    pub framework_class_member_contracts: Vec<fallow_types::semantic::SemanticFrameworkContract>,
    /// Dependencies referenced in config files (should not be flagged unused).
    pub referenced_dependencies: Vec<String>,
    /// Dependencies referenced by package.json metadata, scoped to that package.json path.
    pub package_referenced_dependencies: Vec<(PathBuf, String)>,
    /// Packages that a config needs installed, with the config location.
    pub required_dependencies: Vec<super::RequiredDependency>,
    /// The plugin and file behind each config-credited name, for the trace.
    pub dependency_references: Vec<super::DependencyReference>,
    /// Additional always-used files discovered from config parsing: (pattern, plugin_name).
    pub discovered_always_used: Vec<(String, String)>,
    /// Always-used file patterns relative to the project root:
    /// (pattern, plugin_name). The workspace prefix does not change them.
    pub project_root_always_used: Vec<(String, String)>,
    /// Setup files discovered from config parsing: (path, plugin_name).
    pub setup_files: Vec<(PathBuf, String)>,
    /// Tooling dependencies of every active plugin, whether or not the plugin
    /// found evidence that the project uses it. The unlisted-dependency and
    /// dev-dependency-in-production checks read this list.
    pub tooling_dependencies: Vec<String>,
    /// Tooling dependencies grouped by the active plugin that declares them,
    /// with the evidence that decides whether an unused devDependency check
    /// credits them. See [`PluginToolingDependencies`].
    pub plugin_tooling: Vec<PluginToolingDependencies>,
    /// Package names discovered as used in package.json scripts (binary invocations).
    pub script_used_packages: FxHashSet<String>,
    /// The binary names that the declared dependencies provide. Script
    /// analysis fills it for the root result; workspace results keep the
    /// default.
    pub dependency_binaries: crate::scripts::DependencyBinaries,
    /// The names that the root and workspace manifests declare in
    /// `devDependencies`. Script analysis fills it for the root result, so
    /// the trace credits a dependency only where the unused devDependency
    /// check would.
    pub dev_dependency_names: FxHashSet<String>,
    /// Import prefixes for virtual modules provided by active frameworks.
    /// Imports matching these prefixes should not be flagged as unlisted dependencies.
    pub virtual_module_prefixes: Vec<String>,
    /// Package name suffixes that identify virtual or convention-based specifiers.
    /// Extracted package names ending with any of these suffixes are not flagged as unlisted.
    pub virtual_package_suffixes: Vec<String>,
    /// Import suffixes for build-time generated relative imports.
    /// Unresolved imports ending with these suffixes are suppressed.
    pub generated_import_patterns: Vec<String>,
    /// Import prefixes for build-time generated type-only relative imports.
    /// Unresolved type-only imports starting with these prefixes are suppressed.
    pub generated_type_import_prefixes: Vec<String>,
    /// Import-specifier rules crediting the package that provides a plugin's
    /// virtual or generated modules, from the plugins that declare
    /// [`Plugin::virtual_module_package`]. The unused-dependency analysis
    /// credits the package of each rule an import specifier matches.
    pub virtual_module_providers: Vec<VirtualModuleProviderRule>,
    /// Path alias mappings from active plugins (prefix → replacement directory).
    /// Used by the resolver to substitute import prefixes before re-resolving.
    pub path_aliases: Vec<(String, String)>,
    /// Path alias mappings from the plugins of a workspace package. Each alias
    /// applies only to the files inside that workspace, so two packages can
    /// map the same prefix (SvelteKit `$lib`, Nuxt `~/`) to their own
    /// directories.
    pub scoped_path_aliases: Vec<fallow_graph::resolve::ScopedPathAlias>,
    /// Wildcard alias rules (such as Next.js `turbopack.resolveAlias`).
    pub wildcard_aliases: Vec<fallow_graph::resolve::WildcardAlias>,
    /// Alias prefixes that point at a directory that a config names. An
    /// unresolved import under one of them reports, also when a virtual module
    /// prefix matches it.
    pub checked_alias_prefixes: Vec<CheckedAliasPrefix>,
    /// Convention-based auto-import rules from active plugins (Nuxt components).
    /// The resolver matches each file's captured `auto_import_candidates` against
    /// these and synthesizes a graph edge to the rule's source. See issue #704.
    pub auto_imports: Vec<AutoImportRule>,
    /// Names of active plugins.
    pub active_plugins: Vec<String>,
    /// Each active built-in plugin with the project-relative root of the
    /// package where it is active: an empty string for the root project, the
    /// workspace prefix for a workspace package.
    pub active_plugin_scopes: Vec<(String, String)>,
    /// Test fixture glob patterns from active plugins: (pattern, plugin_name,
    /// default name). The default name is the static pattern of a built-in
    /// plugin before a workspace prefix, and `None` for a pattern from a
    /// config file. See [`PathRule::default_name`].
    pub fixture_patterns: Vec<(String, String, Option<String>)>,
    /// Absolute directories contributed by plugins that should be searched
    /// when resolving SCSS/Sass `@import`/`@use` specifiers. Populated from
    /// Angular's `stylePreprocessorOptions.includePaths` and equivalent
    /// framework settings. See issue #103.
    pub scss_include_paths: Vec<PathBuf>,
    /// Static directory mappings contributed by plugins.
    pub static_dir_mappings: Vec<(PathBuf, String)>,
    /// Mounts a framework serves for the whole project, so any HTML document
    /// reaches them, unlike the tool-scoped mounts above.
    pub framework_static_dir_mappings: Vec<(PathBuf, String)>,
    /// File-scoped dependency provider rules from active plugins.
    pub provided_dependencies: Vec<ProvidedDependencyRule>,
    /// Advisories about the config files active plugins read. Converted to
    /// workspace diagnostics once, at the end of the plugin run, where the
    /// project root is known.
    pub config_diagnostics: Vec<super::PluginConfigDiagnostic>,
    /// Where Module Federation configs expose files and declare remote
    /// aliases, for the trace output.
    pub federation_sources: Vec<super::FederationSource>,
    /// JSX import sources that bundler and test configs set, with the files
    /// each config transforms. The resolver adds the runtime edge to each
    /// matching module with `jsx_runtime_from_config` set.
    pub jsx_import_sources: Vec<JsxImportSourceRule>,
    /// Runtime packages that a JSX transform imports when its config sets no
    /// import source. The analysis credits a package only when a matching
    /// module has `jsx_runtime_from_config` set. These rules add no graph
    /// edge.
    pub jsx_package_credits: Vec<JsxPackageCreditRule>,
    /// The directories of the tsconfig files that set the JSX runtime of
    /// TypeScript files, each with the runtime that the tsconfig selects.
    pub tsconfig_jsx_dirs: Vec<TsconfigJsxDir>,
    /// In-root tsconfig files named by `references[].path`.
    pub tsconfig_references: Vec<PathBuf>,
    /// In-root tsconfig files targeted by `tsc`/`tsgo`/`tsrs` scripts.
    pub tsconfig_script_targets: Vec<PathBuf>,
    /// The directories of the apps that an end-to-end runner starts as its
    /// web server. Entry discovery moves the runtime entry points below such
    /// a directory to the support role when the directory is not a workspace
    /// package (issue #5270).
    pub web_server_app_dirs: Vec<PathBuf>,
    /// Absolute paths of configuration files that plugins parsed during this run.
    pub resolved_config_files: FxHashSet<PathBuf>,
}

/// A default JSX runtime package credit rule and the config file that sets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsxPackageCreditRule {
    /// The file-matching and runtime-package rule.
    pub rule: JsxImportSourceRule,
    /// The plugin that read the config, for example `vitest`.
    pub plugin: String,
    /// The config file that selects the runtime.
    pub config_path: PathBuf,
}

/// The directory of a tsconfig that sets the JSX runtime of the TypeScript
/// files below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsconfigJsxDir {
    /// The directory of the tsconfig file.
    pub dir: PathBuf,
    /// The tsconfig file that selects the JSX mode.
    pub config_path: PathBuf,
    /// `true` when the tsconfig sets `jsx` to `react-jsx` or `react-jsxdev`
    /// and no `jsxImportSource`, so a file with JSX imports the `react`
    /// runtime. `false` when the tsconfig sets `jsxImportSource`, or a `jsx`
    /// mode that adds no automatic runtime import.
    pub automatic_react: bool,
}

/// Append `incoming` string items to `target`, skipping values already present
/// in `target` or earlier in `incoming`. Matches the deduplication the
/// workspace merge applied via per-field `seen` sets before #444 centralized
/// it on [`AggregatedPluginResult::merge_into`].
fn extend_unique(target: &mut Vec<String>, incoming: Vec<String>) {
    let mut seen: FxHashSet<String> = target.iter().cloned().collect();
    for item in incoming {
        if seen.insert(item.clone()) {
            target.push(item);
        }
    }
}

/// Append each incoming item that `target` does not hold yet. For the small
/// lists whose items have no hash.
fn push_missing<T: PartialEq>(target: &mut Vec<T>, incoming: Vec<T>) {
    for item in incoming {
        if !target.contains(&item) {
            target.push(item);
        }
    }
}

/// Prefix a workspace-relative pattern so it matches from the monorepo root,
/// unless it is already workspace-prefixed or project-root-relative (leading
/// `/`, e.g. an angular.json path). Mirrors the pre-#444 inline closure.
fn prefix_if_needed(pat: &str, ws_prefix: &str) -> String {
    if pat.starts_with(ws_prefix) || pat.starts_with('/') {
        pat.to_string()
    } else {
        format!("{ws_prefix}/{pat}")
    }
}

impl AggregatedPluginResult {
    /// The entry patterns without exact repeats, in first-seen order.
    ///
    /// The project pass, each workspace pass, and each config file of a plugin
    /// can seed the same rule for the same plugin. A repeat adds no match, so
    /// the compiled glob set keeps one copy.
    pub(crate) fn unique_entry_patterns(&self) -> impl Iterator<Item = &(PathRule, String)> {
        let mut seen: FxHashSet<&(PathRule, String)> = FxHashSet::default();
        self.entry_patterns
            .iter()
            .filter(move |entry| seen.insert(entry))
    }

    /// Apply a workspace prefix to every path-bearing field in place.
    ///
    /// Workspace-package results are collected with patterns relative to the
    /// package root; to be matchable from the monorepo root they need the
    /// package's prefix applied. This transform is call-site-specific (it
    /// depends on `ws_prefix`), so it stays separate from [`Self::merge_into`],
    /// which is a prefix-agnostic union. The root project's own result is
    /// never prefixed.
    ///
    /// Fields that carry package names, absolute paths, or import-specifier
    /// boundaries (referenced/tooling deps, setup files, static dir mappings,
    /// auto-imports, virtual prefixes/suffixes, generated patterns) are left
    /// untouched, matching the pre-#444 merge loop. `config_diagnostics` is one
    /// of those: it holds the ABSOLUTE path of the config file a plugin read,
    /// which needs no prefix to name the right file from the monorepo root.
    /// `project_root_always_used` is one too: its patterns are relative to
    /// the project root by definition.
    fn apply_workspace_prefix(&mut self, ws_prefix: &str) {
        for (rule, _) in &mut self.entry_patterns {
            *rule = rule.prefixed(ws_prefix);
        }
        for (pat, _) in &mut self.always_used {
            *pat = prefix_if_needed(pat, ws_prefix);
        }
        for (pat, _) in &mut self.discovered_always_used {
            *pat = prefix_if_needed(pat, ws_prefix);
        }
        for (pat, _, _) in &mut self.fixture_patterns {
            *pat = prefix_if_needed(pat, ws_prefix);
        }
        for rule in &mut self.used_exports {
            *rule = rule.prefixed(ws_prefix);
        }
        for (_, scope) in &mut self.active_plugin_scopes {
            *scope = ws_prefix.to_string();
        }
        for rule in &mut self.virtual_module_providers {
            rule.scope = ws_prefix.to_string();
        }
        for rule in &mut self.config_export_credits {
            *rule = rule.prefixed(ws_prefix);
        }
        for rule in &mut self.provided_dependencies {
            *rule = rule.prefixed(ws_prefix);
        }
        for source in &mut self.federation_sources {
            *source = source.prefixed(ws_prefix);
        }
        if !ws_prefix.is_empty() {
            for checked in &mut self.checked_alias_prefixes {
                checked.scope = ws_prefix.to_string();
            }
            self.scoped_path_aliases
                .extend(
                    self.path_aliases
                        .drain(..)
                        .filter_map(|(prefix, replacement)| {
                            let replacement = if replacement.starts_with("../") {
                                let resolved =
                                    super::resolve_parent_relative_pattern(&replacement, ws_prefix);
                                (!resolved.starts_with("../")).then_some(resolved)?
                            } else if replacement.is_empty() {
                                ws_prefix.to_string()
                            } else {
                                format!("{ws_prefix}/{replacement}")
                            };
                            Some(fallow_graph::resolve::ScopedPathAlias {
                                scope: ws_prefix.to_string(),
                                prefix,
                                replacement,
                            })
                        }),
                );
            self.wildcard_aliases.retain_mut(|rule| {
                if rule.target_prefix.starts_with("../") {
                    let resolved =
                        super::resolve_parent_relative_pattern(&rule.target_prefix, ws_prefix);
                    if resolved.starts_with("../") {
                        return false;
                    }
                    rule.target_prefix = resolved;
                } else if rule.target_prefix.is_empty() {
                    rule.target_prefix = format!("{ws_prefix}/");
                } else {
                    rule.target_prefix = format!("{ws_prefix}/{}", rule.target_prefix);
                }
                rule.scope = if rule.scope.is_empty() {
                    ws_prefix.to_string()
                } else {
                    format!("{ws_prefix}/{}", rule.scope)
                };
                true
            });
        }
    }

    /// Add the result of a script stage that ran on an empty result.
    ///
    /// The sum equals the result of the script stage when it runs on `self`:
    /// plugin detection writes none of the script fields, the script stage
    /// sets them, and it only adds to the other fields. The script fields move
    /// as they are, so a hash set keeps the order in which the script stage
    /// filled it.
    pub(crate) fn absorb_script_stage(&mut self, mut scripts: Self) {
        debug_assert!(
            self.script_used_packages.is_empty() && self.dev_dependency_names.is_empty(),
            "plugin detection writes no script field"
        );
        let script_used_packages = std::mem::take(&mut scripts.script_used_packages);
        let dev_dependency_names = std::mem::take(&mut scripts.dev_dependency_names);
        let dependency_binaries = std::mem::take(&mut scripts.dependency_binaries);
        self.merge_into(scripts);
        self.script_used_packages = script_used_packages;
        self.dev_dependency_names = dev_dependency_names;
        self.dependency_binaries = dependency_binaries;
    }
}

impl PluginRegistry {
    /// Create a registry with all built-in plugins and optional external plugins.
    #[must_use]
    pub fn new(external: Vec<ExternalPluginDef>) -> Self {
        Self {
            plugins: builtin::create_builtin_plugins(),
            external_plugins: external,
            ignored_workspaces: None,
        }
    }

    /// Create a registry configured for `config`, binding its `ignoreWorkspaces`
    /// snapshot so external plugin manifest walks skip excluded workspaces.
    #[must_use]
    pub(crate) fn for_config(config: &fallow_config::ResolvedConfig) -> Self {
        let mut registry = Self::new(config.external_plugins.clone());
        if !config.ignore_workspaces.is_empty() {
            registry.ignored_workspaces = Some((
                config.root.clone(),
                config.ignore_workspaces.snapshot_for(&config.root),
            ));
        }
        registry
    }

    fn ignored_workspaces_scope(
        &self,
    ) -> Option<(&Path, &fallow_config::BoundIgnoreWorkspacesSnapshot)> {
        self.ignored_workspaces
            .as_ref()
            .map(|(root, snapshot)| (root.as_path(), snapshot))
    }

    /// Merge the result of each workspace run into `result`. Then move the
    /// packages that a root config of a nearest-config tool, such as
    /// Prettier, names to the root manifest and to each workspace without a
    /// config of its own. Returns the regex errors of all workspace runs.
    pub(crate) fn merge_workspace_results(
        &self,
        result: &mut AggregatedPluginResult,
        ws_results: Vec<Result<(AggregatedPluginResult, String), Vec<PluginRegexValidationError>>>,
        project_root: &Path,
        workspaces: &[fallow_config::WorkspaceInfo],
    ) -> Result<(), Vec<PluginRegexValidationError>> {
        result.merge_workspace_results(ws_results)?;
        let workspace_roots: Vec<&Path> = workspaces.iter().map(|ws| ws.root.as_path()).collect();
        config_scope::scope_root_config_dependencies(
            self.plugins.iter().map(AsRef::as_ref),
            result,
            project_root,
            &workspace_roots,
        );
        Ok(())
    }

    /// The preload files of the `bunfig.toml` at `root`, as absolute paths.
    /// Bun runs them before the tests of each `bun test` run, also when no
    /// package enables the Bun plugin.
    #[must_use]
    pub fn bun_preload_files(root: &Path) -> Vec<PathBuf> {
        super::bun::preload_files(root)
    }

    /// The `test.globalSetup` files of a Vitest or Vite config source, resolved
    /// against each project's root.
    #[must_use]
    pub fn vitest_global_setup_files(
        source: &str,
        config_path: &Path,
        run_dir: &Path,
    ) -> Vec<PathBuf> {
        super::vitest::extract_vitest_global_setup_files(source, config_path, run_dir)
    }

    /// The `test.setupFiles` files of a Vitest or Vite config source, resolved
    /// against each project's root.
    #[must_use]
    pub fn vitest_setup_files(source: &str, config_path: &Path, run_dir: &Path) -> Vec<PathBuf> {
        super::vitest::extract_vitest_setup_files(source, config_path, run_dir)
    }

    /// Non-default Vite `.env*` files configured by `envDir`, `root`, or `mode`
    /// in a Vitest or Vite config source.
    #[must_use]
    pub fn vitest_env_files(source: &str, config_path: &Path, run_dir: &Path) -> Vec<PathBuf> {
        super::vitest::extract_vitest_env_files(source, config_path, run_dir)
    }

    /// Hidden directory names that should be traversed before full plugin execution.
    ///
    /// Source discovery runs before plugin config parsing, so this helper only uses
    /// package-activation checks and static plugin metadata.
    #[must_use]
    pub fn discovery_hidden_dirs(&self, pkg: &PackageJson, root: &Path) -> Vec<String> {
        let all_deps = pkg.all_dependency_names();
        let mut seen = FxHashSet::default();
        let mut dirs = Vec::new();

        for plugin in &self.plugins {
            // Most plugins declare no hidden dir, and an enable check can
            // read config files, so the cheap test goes first.
            if plugin.discovery_hidden_dirs().is_empty()
                || !plugin.is_enabled_with_deps(&all_deps, root)
            {
                continue;
            }
            for dir in plugin.discovery_hidden_dirs() {
                if seen.insert(*dir) {
                    dirs.push((*dir).to_string());
                }
            }
        }

        dirs
    }

    /// Test convenience wrapper for running all plugins against a project.
    ///
    /// This discovers which plugins are active, collects their static patterns,
    /// then parses any config files to extract dynamic information.
    #[cfg(test)]
    fn run(
        &self,
        pkg: &PackageJson,
        root: &Path,
        discovered_files: &[PathBuf],
    ) -> AggregatedPluginResult {
        self.try_run(pkg, root, discovered_files)
            .unwrap_or_else(|errors| panic!("{}", format_plugin_regex_errors(&errors)))
    }

    /// Run all plugins, returning invalid plugin regexes as hard errors.
    pub fn try_run(
        &self,
        pkg: &PackageJson,
        root: &Path,
        discovered_files: &[PathBuf],
    ) -> Result<AggregatedPluginResult, Vec<PluginRegexValidationError>> {
        self.try_run_with_search_roots(pkg, root, discovered_files, &[root], false, None)
    }

    /// Run all plugins against a project with explicit config-file search roots,
    /// returning invalid plugin regexes as hard errors.
    #[expect(
        clippy::too_many_arguments,
        reason = "public PluginRegistry API; signature is part of the crate surface for embedders"
    )]
    pub(crate) fn try_run_with_search_roots(
        &self,
        pkg: &PackageJson,
        root: &Path,
        discovered_files: &[PathBuf],
        config_search_roots: &[&Path],
        production_mode: bool,
        candidate_index: Option<&ConfigCandidateIndex>,
    ) -> Result<AggregatedPluginResult, Vec<PluginRegexValidationError>> {
        let _span = tracing::info_span!("run_plugins").entered();
        let mut result = AggregatedPluginResult::default();
        let mut regex_errors = Vec::new();

        let PluginRunContext { all_deps, active } = self.prepare_plugin_run_context(
            pkg,
            root,
            discovered_files,
            production_mode,
            candidate_index,
        );

        self.run_plugin_preflight(&active, &all_deps, root, discovered_files);

        for plugin in &active {
            process_static_patterns(*plugin, root, &mut result);
        }
        process_package_json_metadata(&active, pkg, root, &mut result, &mut regex_errors);

        process_external_plugins(
            &self.external_plugins,
            &all_deps,
            root,
            discovered_files,
            self.ignored_workspaces_scope(),
            &mut result,
        );
        tooling_evidence::record_plugin_tooling(
            &tooling_evidence::ToolingEvidenceInput {
                active: &active,
                external_plugins: &self.external_plugins,
                all_deps: &all_deps,
                roots: &[root],
                // Production mode turns the unused devDependency check off, so a
                // workspace config file credits nothing there and the probe of
                // every search root is pure cost.
                extra_roots: if production_mode {
                    &[]
                } else {
                    config_search_roots
                },
                candidate_index,
                discovered_files,
            },
            &mut result,
        );

        let config_matchers = compile_config_matchers(&active);
        let relative_files =
            compute_relative_files(&config_matchers, &active, discovered_files, root);

        resolve_plugin_config_files(&mut PluginConfigResolutionInput {
            config_matchers: &config_matchers,
            relative_files: &relative_files,
            config_search_roots,
            production_mode,
            candidate_index,
            root,
            result: &mut result,
            regex_errors: &mut regex_errors,
        });

        process_package_json_inline_configs(
            &InlineConfigInput {
                active: &active,
                config_matchers: &config_matchers,
                relative_files: &relative_files,
                pkg,
                root,
                project_root: root,
            },
            &mut result,
            &mut regex_errors,
        );

        if regex_errors.is_empty() {
            Ok(result)
        } else {
            Err(regex_errors)
        }
    }

    /// Test convenience wrapper for the fast workspace plugin path.
    ///
    /// Reuses pre-compiled config matchers and pre-computed relative files from the root
    /// project run, avoiding repeated glob compilation and path computation per workspace.
    #[cfg(test)]
    fn run_workspace_fast(&self, input: &WorkspacePluginRunInput<'_>) -> AggregatedPluginResult {
        self.try_run_workspace_fast(input)
            .unwrap_or_else(|errors| panic!("{}", format_plugin_regex_errors(&errors)))
    }

    /// Fast variant of `try_run()` for workspace packages.
    ///
    /// Reuses pre-compiled config matchers and pre-computed relative files from the root
    /// project run, avoiding repeated glob compilation and path computation per workspace.
    /// Reads the inline tool config of the workspace `package.json` for each active
    /// plugin with a [`Plugin::package_json_config_key`] and no config file in the workspace.
    pub(crate) fn try_run_workspace_fast(
        &self,
        input: &WorkspacePluginRunInput<'_>,
    ) -> Result<AggregatedPluginResult, Vec<PluginRegexValidationError>> {
        let _span = tracing::info_span!("run_plugins").entered();
        let mut result = AggregatedPluginResult::default();
        let mut regex_errors = Vec::new();

        let (all_deps, script_packages) = workspace_activation_deps(
            input.pkg,
            (input.root, input.project_root),
            input.root_dependencies,
            input.production_mode,
        );
        let workspace_files: Vec<PathBuf> = input
            .relative_files
            .iter()
            .map(|(abs_path, _)| abs_path.clone())
            .collect();

        let active = self.collect_active_plugins(&PluginActivationInput {
            pkg: input.pkg,
            root: input.root,
            discovered_files: &workspace_files,
            all_deps: &all_deps,
            script_packages: &script_packages,
            candidate_index: input.candidate_index,
        });

        log_active_plugins(&active);

        self.emit_silent_fail_diagnostics(&active, &all_deps, input.root, &workspace_files);

        process_external_plugins(
            &self.external_plugins,
            &all_deps,
            input.root,
            &workspace_files,
            self.ignored_workspaces_scope(),
            &mut result,
        );

        if active.is_empty() && result.active_plugins.is_empty() {
            return Ok(result);
        }

        process_workspace_active_plugins(&active, input, &mut result, &mut regex_errors);
        // A config file at the project root applies to a workspace package too.
        let evidence_roots: &[&Path] = if input.root == input.project_root {
            &[input.root]
        } else {
            &[input.root, input.project_root]
        };
        tooling_evidence::record_plugin_tooling(
            &tooling_evidence::ToolingEvidenceInput {
                active: &active,
                external_plugins: &self.external_plugins,
                all_deps: &all_deps,
                roots: evidence_roots,
                extra_roots: &[],
                candidate_index: input.candidate_index,
                discovered_files: &workspace_files,
            },
            &mut result,
        );
        resolve_workspace_plugin_configs(&active, input, &mut result, &mut regex_errors);
        // The root run reads the root manifest already.
        if input.root != input.project_root {
            process_package_json_inline_configs(
                &InlineConfigInput {
                    active: &active,
                    config_matchers: input.precompiled_config_matchers,
                    relative_files: input.relative_files,
                    pkg: input.pkg,
                    root: input.root,
                    project_root: input.project_root,
                },
                &mut result,
                &mut regex_errors,
            );
        }

        if regex_errors.is_empty() {
            Ok(result)
        } else {
            Err(regex_errors)
        }
    }

    /// Pre-compile config pattern glob matchers for all plugins that have config patterns.
    /// Returns a vec of (plugin, matchers) pairs that can be reused across multiple `run_workspace_fast` calls.
    #[must_use]
    pub(crate) fn precompile_config_matchers(
        &self,
    ) -> Vec<(&dyn Plugin, Vec<fallow_config::PathMatcher>)> {
        self.plugins
            .iter()
            .filter(|p| !p.config_patterns().is_empty())
            .map(|p| (p.as_ref(), cached_plugin_config_matchers(p.as_ref())))
            .collect()
    }

    /// Resolve the config files that package scripts pass to a plugin binary
    /// with `--config` / `-c`.
    ///
    /// `package_root` is the directory of the `package.json` that holds the
    /// scripts, and `ws_prefix` is its path relative to `project_root`
    /// (empty for the root package). Each file is resolved into its own
    /// result, so a `test.include` in a script config adds entry patterns
    /// and does not replace the patterns of the plugin's default config.
    /// A file in the package root that a `config_patterns()` entry matches is
    /// skipped only when an enabler of that plugin is declared in the project,
    /// because the normal plugin run resolves it already.
    pub(crate) fn resolve_script_config_files(
        &self,
        config_files: &[scripts::BinaryConfigFile],
        package_root: &Path,
        project_root: &Path,
        ws_prefix: &str,
        declared_deps: &FxHashSet<String>,
    ) -> AggregatedPluginResult {
        let mut aggregated = AggregatedPluginResult::default();
        for config_file in config_files {
            let Some(rel_path) =
                scripts::normalize_script_entry_pattern(ws_prefix, &config_file.path)
            else {
                continue;
            };
            let abs_path = package_root.join(config_file.path.trim_start_matches("./"));
            // The normal plugin run reads a matched config with its own
            // directory as the directory that the tool runs in. A script runs
            // the tool in the package root, so a matched config below the
            // package root is also read here, against the package root.
            let in_package_root = abs_path.parent() == Some(package_root);
            // A script can run a binary by its path, such as
            // `node_modules/.bin/playwright`.
            let binary = config_file
                .binary
                .rsplit('/')
                .next()
                .unwrap_or(&config_file.binary);
            for plugin in &self.plugins {
                let plugin = plugin.as_ref();
                if !plugin.script_config_binaries().contains(&binary) {
                    continue;
                }
                config_scope::record_tsconfig_script_target(
                    plugin,
                    package_root,
                    &config_file.path,
                    project_root,
                    &mut aggregated,
                );
                let handled_by_normal_run = in_package_root
                    && plugin
                        .enablers()
                        .iter()
                        .any(|enabler| declared_deps.contains(*enabler))
                    && cached_plugin_config_matchers(plugin)
                        .iter()
                        .any(|m| m.is_match(rel_path.as_str()));
                if handled_by_normal_run {
                    continue;
                }
                if !super::config_parser::is_inside_root(&abs_path, project_root) {
                    continue;
                }
                let Some(source) = project_read::read_project_file(project_root, &abs_path) else {
                    continue;
                };
                let mut file_result = AggregatedPluginResult::default();
                file_result
                    .entry_point_roles
                    .insert(plugin.name().to_string(), plugin.entry_point_role());
                let mut plugin_result =
                    plugin.resolve_script_config(&abs_path, &source, package_root, project_root);
                config_scope::credit_script_config_package(
                    plugin,
                    &mut plugin_result,
                    package_root,
                    project_root,
                );
                config_scope::scope_config_dependencies(
                    plugin,
                    &mut plugin_result,
                    &abs_path,
                    project_root,
                );
                if let Err(errors) = process_config_result(
                    plugin.name(),
                    plugin_result,
                    &mut file_result,
                    Some(&abs_path),
                ) {
                    for error in errors {
                        tracing::warn!("{error}");
                    }
                    continue;
                }
                if !ws_prefix.is_empty() {
                    file_result.apply_workspace_prefix(ws_prefix);
                }
                // The tool loads the config module and reads its default export.
                file_result.used_exports.push(PluginUsedExportRule::new(
                    plugin.name().to_string(),
                    super::UsedExportRule::new(rel_path.clone(), ["default"]),
                ));
                aggregated.merge_into(file_result);
            }
        }
        aggregated
    }
}

fn process_workspace_active_plugins(
    active: &[&dyn Plugin],
    input: &WorkspacePluginRunInput<'_>,
    result: &mut AggregatedPluginResult,
    regex_errors: &mut Vec<PluginRegexValidationError>,
) {
    for plugin in active {
        process_static_patterns(*plugin, input.root, result);
    }
    process_package_json_metadata(active, input.pkg, input.root, result, regex_errors);
}

fn resolve_workspace_plugin_configs(
    active: &[&dyn Plugin],
    input: &WorkspacePluginRunInput<'_>,
    result: &mut AggregatedPluginResult,
    regex_errors: &mut Vec<PluginRegexValidationError>,
) {
    let workspace_matchers = select_workspace_matchers(
        input.precompiled_config_matchers,
        active,
        input.skip_config_plugins,
    );

    let mut resolved_ws_configs: FxHashSet<(&Path, &str)> = FxHashSet::default();
    for (plugin, matchers) in &workspace_matchers {
        resolve_plugin_matching_files(&mut PluginMatchingFilesInput {
            plugin: *plugin,
            matchers,
            relative_files: input.relative_files,
            root: input.root,
            project_root: input.project_root,
            result,
            regex_errors,
            resolved_configs: &mut resolved_ws_configs,
        });
    }

    load_workspace_filesystem_configs(&mut WorkspaceFsConfigInput {
        workspace_matchers: &workspace_matchers,
        resolved_ws_configs: &resolved_ws_configs,
        root: input.root,
        project_root: input.project_root,
        production_mode: input.production_mode,
        candidate_index: input.candidate_index,
        result,
        regex_errors,
    });
}

impl Default for PluginRegistry {
    fn default() -> Self {
        Self::new(vec![])
    }
}

impl PluginRegistry {
    fn prepare_plugin_run_context<'a>(
        &'a self,
        pkg: &PackageJson,
        root: &Path,
        discovered_files: &[PathBuf],
        production_mode: bool,
        candidate_index: Option<&ConfigCandidateIndex>,
    ) -> PluginRunContext<'a> {
        let all_deps = pkg.all_dependency_names();
        let script_packages =
            script_activation_packages(pkg, root, &[root], &all_deps, production_mode);
        let active = self.collect_active_plugins(&PluginActivationInput {
            pkg,
            root,
            discovered_files,
            all_deps: &all_deps,
            script_packages: &script_packages,
            candidate_index,
        });

        PluginRunContext { all_deps, active }
    }

    fn run_plugin_preflight(
        &self,
        active: &[&dyn Plugin],
        all_deps: &[String],
        root: &Path,
        discovered_files: &[PathBuf],
    ) {
        log_active_plugins(active);
        check_meta_framework_prerequisites(active, root);
        self.emit_silent_fail_diagnostics(active, all_deps, root, discovered_files);
    }

    /// Collect every built-in plugin enabled for this project via files,
    /// scripts, or package.json. Shared by the root and workspace-fast paths.
    fn collect_active_plugins<'a>(
        &'a self,
        activation: &PluginActivationInput<'_>,
    ) -> Vec<&'a dyn Plugin> {
        self.plugins
            .iter()
            .filter(|p| {
                p.is_enabled_with_files(
                    activation.all_deps,
                    activation.root,
                    activation.discovered_files,
                    activation.candidate_index,
                ) || p.is_enabled_with_scripts(activation.script_packages, activation.root)
                    || p.is_enabled_with_package_json(activation.pkg, activation.root)
            })
            .map(AsRef::as_ref)
            .collect()
    }

    /// Collect the active subset of external plugins, run the silent-fail
    /// diagnostics (#479), and emit one `tracing::warn!` per finding (dedup'd
    /// across analysis passes via [`plugin_warn_dedupe`]).
    ///
    /// Called from both `run_with_search_roots` (top-level) and
    /// `run_workspace_fast` (per-workspace) so a typo'd enabler or pattern
    /// collision surfaces regardless of which entry point dispatched the
    /// analysis.
    fn emit_silent_fail_diagnostics(
        &self,
        active: &[&dyn Plugin],
        all_deps: &[String],
        root: &Path,
        discovered_files: &[PathBuf],
    ) {
        let active_external: Vec<&ExternalPluginDef> = self
            .external_plugins
            .iter()
            .filter(|ext| is_external_plugin_active(ext, all_deps, root, discovered_files))
            .collect();
        let mut diagnostics = detect_pattern_collisions(active, &active_external);
        diagnostics.extend(detect_enabler_typos(&self.external_plugins, all_deps));
        emit_plugin_diagnostics(&diagnostics);
    }
}

/// Process-wide dedupe key cache for plugin-system diagnostic warnings.
///
/// Analysis passes in the same process can encounter the same plugin diagnostic.
/// The shared set lets them emit the warning only once per key.
fn plugin_warn_dedupe() -> &'static std::sync::Mutex<FxHashSet<String>> {
    static WARNED: std::sync::OnceLock<std::sync::Mutex<FxHashSet<String>>> =
        std::sync::OnceLock::new();
    WARNED.get_or_init(|| std::sync::Mutex::new(FxHashSet::default()))
}

struct PluginConfigResolutionInput<'a> {
    config_matchers: &'a [(&'a dyn Plugin, Vec<fallow_config::PathMatcher>)],
    relative_files: &'a [(PathBuf, String)],
    config_search_roots: &'a [&'a Path],
    production_mode: bool,
    candidate_index: Option<&'a ConfigCandidateIndex>,
    root: &'a Path,
    result: &'a mut AggregatedPluginResult,
    regex_errors: &'a mut Vec<PluginRegexValidationError>,
}

/// Filter pre-compiled matchers down to active plugins, keeping a config-skipped
/// plugin only when it must still parse its workspace config while root-active.
fn select_workspace_matchers<'a>(
    precompiled_config_matchers: &[(&'a dyn Plugin, Vec<fallow_config::PathMatcher>)],
    active: &[&dyn Plugin],
    skip_config_plugins: &FxHashSet<&str>,
) -> Vec<(&'a dyn Plugin, Vec<fallow_config::PathMatcher>)> {
    let active_names: FxHashSet<&str> = active.iter().map(|p| p.name()).collect();
    precompiled_config_matchers
        .iter()
        .filter(|(p, _)| {
            active_names.contains(p.name())
                && (!skip_config_plugins.contains(p.name())
                    || must_parse_workspace_config_when_root_active(p.name()))
        })
        .map(|(plugin, matchers)| (*plugin, matchers.clone()))
        .collect()
}

struct WorkspaceFsConfigInput<'a, 'b> {
    workspace_matchers: &'a [(&'b dyn Plugin, Vec<fallow_config::PathMatcher>)],
    resolved_ws_configs: &'a FxHashSet<(&'b Path, &'b str)>,
    root: &'a Path,
    project_root: &'a Path,
    production_mode: bool,
    candidate_index: Option<&'a ConfigCandidateIndex>,
    result: &'a mut AggregatedPluginResult,
    regex_errors: &'a mut Vec<PluginRegexValidationError>,
}

/// Discover workspace-local config files first, falling back to `project_root`
/// only for plugins that have no config file inside `input.root`.
fn discover_workspace_filesystem_configs<'a>(
    input: &WorkspaceFsConfigInput<'_, 'a>,
) -> Vec<(PathBuf, &'a dyn Plugin)> {
    let mut ws_configs = discover_config_files(
        input.workspace_matchers,
        input.resolved_ws_configs,
        &[input.root],
        input.production_mode,
        input.candidate_index,
    );
    if input.root == input.project_root {
        return ws_configs;
    }

    let mut workspace_local_plugins: FxHashSet<&str> = input
        .resolved_ws_configs
        .iter()
        .map(|(_, plugin_name)| *plugin_name)
        .collect();
    for (_, plugin) in &ws_configs {
        workspace_local_plugins.insert(plugin.name());
    }
    let fallback_matchers: Vec<_> = input
        .workspace_matchers
        .iter()
        .filter(|(plugin, _)| !workspace_local_plugins.contains(plugin.name()))
        .cloned()
        .collect();
    if !fallback_matchers.is_empty() {
        ws_configs.extend(discover_config_files(
            &fallback_matchers,
            input.resolved_ws_configs,
            &[input.project_root],
            input.production_mode,
            input.candidate_index,
        ));
    }
    ws_configs
}

/// Discover and parse workspace config files on disk that Phase 3a did not
/// already check against discovered source files (workspace filesystem fallback).
fn load_workspace_filesystem_configs(input: &mut WorkspaceFsConfigInput<'_, '_>) {
    let ws_json_configs = discover_workspace_filesystem_configs(input);
    for (abs_path, plugin) in &ws_json_configs {
        let Some(source) =
            crate::discover::project_read::read_project_file(input.project_root, abs_path)
        else {
            continue;
        };
        let mut plugin_result =
            crate::discover::project_read::with_project_root(input.project_root, || {
                plugin.resolve_config_in_project(abs_path, &source, input.root, input.project_root)
            });
        config_scope::scope_config_dependencies(
            *plugin,
            &mut plugin_result,
            abs_path,
            input.project_root,
        );
        if plugin_result.is_empty() {
            continue;
        }
        let rel = abs_path
            .strip_prefix(input.project_root)
            .map(|p| p.to_string_lossy())
            .unwrap_or_default();
        tracing::debug!(
            plugin = plugin.name(),
            config = %rel,
            entries = plugin_result.entry_patterns.len(),
            deps = plugin_result.referenced_dependencies.len(),
            "resolved config (workspace filesystem fallback)"
        );
        if let Err(mut errors) =
            process_config_result(plugin.name(), plugin_result, input.result, Some(abs_path))
        {
            input.regex_errors.append(&mut errors);
        }
    }
}

fn resolve_plugin_config_files(input: &mut PluginConfigResolutionInput<'_>) {
    use rayon::prelude::*;

    if input.config_matchers.is_empty() {
        return;
    }

    // The root run starts on a thread outside the pool while the parse runs
    // on the pool, and a pool worker takes a job from outside the pool only
    // when no parse work is left. One job for the configs of all plugins
    // waits once, not once for each plugin. The merge keeps the plugin order
    // and the file order.
    let trace = crate::trace_context::TraceContext::current();
    let root = input.root;
    let relative_files = input.relative_files;
    let per_plugin: Vec<MatchedPluginFiles<'_>> = input
        .config_matchers
        .par_iter()
        .map(|(plugin, matchers)| {
            resolve_matching_files(*plugin, matchers, relative_files, (root, root), &trace)
        })
        .collect();
    let mut resolved_configs: FxHashSet<(&Path, &str)> = FxHashSet::default();
    for ((plugin, _), matched) in input.config_matchers.iter().zip(per_plugin) {
        merge_matching_files(
            *plugin,
            matched,
            input.result,
            input.regex_errors,
            &mut resolved_configs,
        );
    }

    let json_configs = discover_config_files(
        input.config_matchers,
        &resolved_configs,
        input.config_search_roots,
        input.production_mode,
        input.candidate_index,
    );
    let fs_results: Vec<Option<PluginResult>> = json_configs
        .par_iter()
        .map(|(abs_path, plugin)| {
            trace.run(|| resolve_plugin_filesystem_config(*plugin, abs_path, root))
        })
        .collect();
    for ((abs_path, plugin), plugin_result) in json_configs.iter().zip(fs_results) {
        let Some(plugin_result) = plugin_result else {
            continue;
        };
        let rel = abs_path
            .strip_prefix(root)
            .map(|p| p.to_string_lossy())
            .unwrap_or_default();
        process_resolved_plugin_config(ResolvedPluginConfigInput {
            plugin: *plugin,
            abs_path,
            plugin_result,
            result: input.result,
            regex_errors: input.regex_errors,
            message: "resolved config (filesystem fallback)",
            config_display: rel,
        });
    }
}

struct PluginMatchingFilesInput<'plugins, 'data, 'state> {
    plugin: &'plugins dyn Plugin,
    matchers: &'data [fallow_config::PathMatcher],
    relative_files: &'data [(PathBuf, String)],
    root: &'data Path,
    project_root: &'data Path,
    result: &'state mut AggregatedPluginResult,
    regex_errors: &'state mut Vec<PluginRegexValidationError>,
    resolved_configs: &'state mut FxHashSet<(&'data Path, &'plugins str)>,
}

struct MatchedPluginFiles<'f> {
    checked_paths: Vec<&'f Path>,
    resolved: Vec<(&'f PathBuf, PluginResult)>,
}

fn resolve_plugin_matching_files(input: &mut PluginMatchingFilesInput<'_, '_, '_>) {
    let trace = crate::trace_context::TraceContext::current();
    let matched = resolve_matching_files(
        input.plugin,
        input.matchers,
        input.relative_files,
        (input.root, input.project_root),
        &trace,
    );
    merge_matching_files(
        input.plugin,
        matched,
        input.result,
        input.regex_errors,
        input.resolved_configs,
    );
}

/// Read and resolve each file of `relative_files` that a matcher of `plugin`
/// matches. The root run of a monorepo matches the configs of every
/// workspace, so the reads and parses run in parallel. The result keeps the
/// file order.
fn resolve_matching_files<'f>(
    plugin: &dyn Plugin,
    matchers: &[fallow_config::PathMatcher],
    relative_files: &'f [(PathBuf, String)],
    (root, project_root): (&Path, &Path),
    trace: &crate::trace_context::TraceContext,
) -> MatchedPluginFiles<'f> {
    use rayon::prelude::*;

    let plugin_hits: Vec<&'f PathBuf> = relative_files
        .par_iter()
        .filter_map(|(abs_path, rel_path)| {
            matchers
                .iter()
                .any(|m| m.is_match(rel_path.as_str()))
                .then_some(abs_path)
        })
        .collect();
    let resolved = plugin_hits
        .par_iter()
        .copied()
        .filter_map(|abs_path| {
            trace.run(|| {
                let source =
                    crate::discover::project_read::read_project_file(project_root, abs_path)?;
                let mut plugin_result =
                    crate::discover::project_read::with_project_root(project_root, || {
                        plugin.resolve_config_in_project(abs_path, &source, root, project_root)
                    });
                config_scope::scope_config_dependencies(
                    plugin,
                    &mut plugin_result,
                    abs_path,
                    project_root,
                );
                (!plugin_result.is_empty()).then_some((abs_path, plugin_result))
            })
        })
        .collect();
    let checked_paths = plugin_hits.into_iter().map(PathBuf::as_path).collect();
    MatchedPluginFiles {
        checked_paths,
        resolved,
    }
}

/// Merge the results of [`resolve_matching_files`] in their order.
fn merge_matching_files<'f, 'p>(
    plugin: &'p dyn Plugin,
    matched: MatchedPluginFiles<'f>,
    result: &mut AggregatedPluginResult,
    regex_errors: &mut Vec<PluginRegexValidationError>,
    resolved_configs: &mut FxHashSet<(&'f Path, &'p str)>,
) {
    for abs_path in matched.checked_paths {
        resolved_configs.insert((abs_path, plugin.name()));
    }
    for (abs_path, plugin_result) in matched.resolved {
        process_resolved_plugin_config(ResolvedPluginConfigInput {
            plugin,
            abs_path,
            plugin_result,
            result,
            regex_errors,
            message: "resolved config",
            config_display: abs_path.display(),
        });
    }
}

/// Read and resolve a config file that the filesystem fallback found.
/// Returns `None` for an unreadable file or an empty result.
fn resolve_plugin_filesystem_config(
    plugin: &dyn Plugin,
    abs_path: &Path,
    root: &Path,
) -> Option<PluginResult> {
    let source = crate::discover::project_read::read_project_file(root, abs_path)?;
    // A warning that a parser emits for this file, such as a YAML file that
    // the alias budget refuses, then names the file.
    let config_span = tracing::warn_span!(
        "config",
        path = %abs_path.strip_prefix(root).unwrap_or(abs_path).display()
    );
    let mut plugin_result = config_span.in_scope(|| {
        crate::discover::project_read::with_project_root(root, || {
            plugin.resolve_config(abs_path, &source, root)
        })
    });
    config_scope::scope_config_dependencies(plugin, &mut plugin_result, abs_path, root);
    (!plugin_result.is_empty()).then_some(plugin_result)
}

struct ResolvedPluginConfigInput<'a, D> {
    plugin: &'a dyn Plugin,
    abs_path: &'a Path,
    plugin_result: PluginResult,
    result: &'a mut AggregatedPluginResult,
    regex_errors: &'a mut Vec<PluginRegexValidationError>,
    message: &'static str,
    config_display: D,
}

fn process_resolved_plugin_config(input: ResolvedPluginConfigInput<'_, impl std::fmt::Display>) {
    tracing::debug!(
        plugin = input.plugin.name(),
        config = %input.config_display,
        entries = input.plugin_result.entry_patterns.len(),
        deps = input.plugin_result.referenced_dependencies.len(),
        input.message
    );
    if let Err(mut errors) = process_config_result(
        input.plugin.name(),
        input.plugin_result,
        input.result,
        Some(input.abs_path),
    ) {
        input.regex_errors.append(&mut errors);
    }
}

/// Insert `key` into the dedupe set and return `true` when it was newly
/// inserted (caller should emit). Returns `true` on a poisoned mutex so
/// over-warning beats swallowing.
fn should_warn(key: String) -> bool {
    plugin_warn_dedupe()
        .lock()
        .map_or(true, |mut set| set.insert(key))
}
/// Phase 4 of `PluginRegistry::run_with_search_roots`, and the last phase of
/// the workspace run: for any active plugin that supports inline package.json
/// configuration via [`Plugin::package_json_config_key`] and has no config
/// file in `relative_files`, take the value of that key from `pkg`, the
/// manifest of `root`, and resolve it like a config file in `root`.
///
/// A package that the root manifest names counts as used in every package.
/// A package that a workspace manifest names counts as used only for the
/// manifests that the tool resolves the package from: the workspace manifest
/// and each manifest above it, up to the root manifest. A sibling workspace
/// that declares the same package gets no credit.
fn process_package_json_inline_configs(
    input: &InlineConfigInput<'_>,
    result: &mut AggregatedPluginResult,
    regex_errors: &mut Vec<PluginRegexValidationError>,
) {
    let pkg_path = input.root.join("package.json");
    for plugin in input.active {
        let Some(key) = plugin.package_json_config_key() else {
            continue;
        };
        let Some(config_value) = input.pkg.inline_tool_config(key) else {
            continue;
        };
        if check_has_config_file(*plugin, input.config_matchers, input.relative_files) {
            continue;
        }
        let config_json = serde_json::to_string(config_value).unwrap_or_default();
        let fake_path = input.root.join(format!("{key}.config.json"));
        let mut plugin_result =
            crate::discover::project_read::with_project_root(input.project_root, || {
                plugin.resolve_config_in_project(
                    &fake_path,
                    &config_json,
                    input.root,
                    input.project_root,
                )
            });
        if plugin_result.is_empty() {
            continue;
        }
        tracing::debug!(
            plugin = plugin.name(),
            key = key,
            "resolved inline package.json config"
        );
        config_scope::scope_package_dependencies(
            &mut plugin_result,
            input.root,
            input.project_root,
        );
        if let Err(mut errors) =
            process_config_result(plugin.name(), plugin_result, result, Some(&pkg_path))
        {
            regex_errors.append(&mut errors);
        }
    }
}

/// The inputs of [`process_package_json_inline_configs`] for one manifest.
struct InlineConfigInput<'a> {
    active: &'a [&'a dyn Plugin],
    config_matchers: &'a [(&'a dyn Plugin, Vec<fallow_config::PathMatcher>)],
    relative_files: &'a [(PathBuf, String)],
    pkg: &'a PackageJson,
    root: &'a Path,
    project_root: &'a Path,
}

/// A missing meta-framework prerequisite: the per-process dedupe key and the
/// warning message to emit.
#[derive(Debug)]
struct MetaFrameworkWarning {
    dedupe_key: &'static str,
    message: &'static str,
}

/// Pure detection: which active meta-frameworks are missing their generated
/// config/types directory under `root`. Separated from emission so the
/// detection logic is unit-testable without a tracing subscriber or the
/// process-wide dedupe set.
///
/// When adding a framework here, also extend `MATERIALIZED_CONTEXT_DIRS` in
/// `fallow-cli`'s `audit.rs` with its generated dir, otherwise `fallow audit`'s
/// base worktree will not symlink that dir and the broken-tsconfig-chain bug
/// resurfaces on the base pass for the new framework.
fn missing_meta_framework_prerequisites(
    active_plugins: &[&dyn Plugin],
    root: &Path,
) -> Vec<MetaFrameworkWarning> {
    active_plugins
        .iter()
        .filter_map(|plugin| match plugin.name() {
            "nuxt" if !root.join(".nuxt/tsconfig.json").exists() => Some(MetaFrameworkWarning {
                dedupe_key: "meta-prereq::nuxt",
                message: "Nuxt project missing .nuxt/tsconfig.json: run `nuxt prepare` \
                          before fallow for accurate analysis",
            }),
            "astro" if !root.join(".astro").exists() => Some(MetaFrameworkWarning {
                dedupe_key: "meta-prereq::astro",
                message: "Astro project missing .astro/ types: run `astro sync` \
                          before fallow for accurate analysis",
            }),
            _ => None,
        })
        .collect()
}

/// Warn when meta-frameworks are active but their generated configs are missing.
///
/// Meta-frameworks like Nuxt and Astro generate tsconfig/types files during a
/// "prepare" step. Without these, the tsconfig extends chain breaks and
/// extensionless imports fail wholesale (e.g. 2000+ unresolved imports).
///
/// Deduped per framework so combined-mode (check + dupes + health through one
/// loader) does not re-warn. The advice is generic and does not name the root,
/// so one line per process per framework is the right bound (issue #637).
fn check_meta_framework_prerequisites(active_plugins: &[&dyn Plugin], root: &Path) {
    for warning in missing_meta_framework_prerequisites(active_plugins, root) {
        if should_warn(warning.dedupe_key.to_owned()) {
            tracing::warn!("{}", warning.message);
        }
    }
}

/// The dependency names and script packages that activate plugins for a
/// workspace package.
///
/// A package manager hoists the dependencies of the root `package.json`, so a
/// workspace script can call `mocha` or `vite` with no declaration of its own.
/// A root dependency counts for the workspace only when a workspace script
/// calls it. A root dependency that no workspace script calls stays out, so
/// a root tool does not activate its plugin in every workspace.
fn workspace_activation_deps(
    pkg: &PackageJson,
    (root, project_root): (&Path, &Path),
    root_dependencies: &[String],
    production_mode: bool,
) -> (Vec<String>, FxHashSet<String>) {
    let mut deps = pkg.all_dependency_names();
    let own: FxHashSet<&str> = deps.iter().map(String::as_str).collect();
    let hoisted: Vec<String> = root_dependencies
        .iter()
        .filter(|dep| !own.contains(dep.as_str()))
        .cloned()
        .collect();
    let mut script_deps = deps.clone();
    script_deps.extend(hoisted.iter().cloned());
    let script_packages = script_activation_packages(
        pkg,
        root,
        &[root, project_root],
        &script_deps,
        production_mode,
    );
    deps.extend(
        hoisted
            .into_iter()
            .filter(|dep| script_packages.contains(dep)),
    );
    (deps, script_packages)
}

/// The dependency names that activate plugins for the workspace package
/// `pkg` in `root`: its own dependencies plus each root dependency that one
/// of its scripts calls. The analysis uses the same set.
#[must_use]
pub fn workspace_activation_dependencies(
    pkg: &PackageJson,
    root: &Path,
    project_root: &Path,
    root_dependencies: &[String],
    production_mode: bool,
) -> Vec<String> {
    workspace_activation_deps(
        pkg,
        (root, project_root),
        root_dependencies,
        production_mode,
    )
    .0
}

/// The packages that the scripts of `pkg` call. `node_modules_roots` are
/// the directories whose `node_modules` map a binary name to its package.
fn script_activation_packages(
    pkg: &PackageJson,
    root: &Path,
    node_modules_roots: &[&Path],
    all_deps: &[String],
    production_mode: bool,
) -> FxHashSet<String> {
    let Some(pkg_scripts) = pkg.scripts.as_ref() else {
        return FxHashSet::default();
    };

    let scripts_to_analyze = if production_mode {
        scripts::filter_production_scripts(pkg_scripts)
    } else {
        pkg_scripts.clone()
    };

    let mut nm_roots: Vec<&Path> = Vec::new();
    for nm_root in node_modules_roots {
        if !nm_roots.contains(nm_root) && nm_root.join("node_modules").is_dir() {
            nm_roots.push(nm_root);
        }
    }
    let bin_map = scripts::build_bin_to_package_map(&nm_roots, all_deps);
    let dep_set: FxHashSet<String> = all_deps.iter().cloned().collect();
    let catalog =
        scripts::ScriptCatalog::from_scripts_with_bodies(pkg_scripts, &scripts_to_analyze);

    scripts::analyze_scripts_with_dependency_context(
        &scripts_to_analyze,
        root,
        &bin_map,
        &dep_set,
        &catalog,
        scripts::IgnoredCommandEntries::NONE,
    )
    .used_packages
}

#[cfg(test)]
mod absorb_script_stage_tests;
#[cfg(test)]
mod entry_pattern_tests;
#[cfg(test)]
mod root_config_order_tests;
#[cfg(test)]
mod tests;
