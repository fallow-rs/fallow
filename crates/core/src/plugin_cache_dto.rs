//! Serialization DTOs for [`crate::plugins::AggregatedPluginResult`].
//!
//! Kept in a dedicated module so [`super`] stays focused on manifest
//! construction, bounded validation, and cache I/O.

use std::path::{Path, PathBuf};

use fallow_config::{
    AutoImportKind, AutoImportRule, EntryPointRole, JsxImportSourceRule, ScopedUsedClassMemberRule,
    UsedClassMemberRule,
};
use fallow_graph::resolve::{PreprocessorSyntax, ScopedPathAlias, StyleLoadPaths, WildcardAlias};
use fallow_types::semantic::SemanticFrameworkContract;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::plugins::marked_files::{BasedGlob, CallMark, TemplateMark};
use crate::plugins::registry::{JsxPackageCreditRule, TsconfigJsxDir};
use crate::plugins::{
    AggregatedPluginResult, CheckedAliasPrefix, DependencyReference, FederationSource,
    FederationSourceTarget, MarkedFileRule, MochaFiles, PathRule, PluginConfigDiagnostic,
    PluginToolingDependencies, PluginUsedExportRule, ProductionOutputBundling,
    ProvidedDependencyRule, RequiredDependency, VirtualModuleProviderRule,
};
use crate::scripts::DependencyBinaries;

pub(super) fn path_to_utf8(path: &Path) -> Option<String> {
    path.to_str().map(str::to_owned)
}

fn opt_path_to_utf8(path: Option<&Path>) -> Result<Option<String>, ()> {
    path.map(|p| path_to_utf8(p).ok_or(())).transpose()
}

fn paths_to_utf8(paths: &[PathBuf]) -> Option<Vec<String>> {
    paths.iter().map(|path| path_to_utf8(path)).collect()
}

fn path_pairs_to_utf8(pairs: &[(PathBuf, String)]) -> Option<Vec<(String, String)>> {
    pairs
        .iter()
        .map(|(path, label)| Some((path_to_utf8(path)?, label.clone())))
        .collect()
}

fn utf8_to_paths(paths: Vec<String>) -> Vec<PathBuf> {
    paths.into_iter().map(PathBuf::from).collect()
}

fn utf8_pairs_to_paths(pairs: Vec<(String, String)>) -> Vec<(PathBuf, String)> {
    pairs
        .into_iter()
        .map(|(path, label)| (PathBuf::from(path), label))
        .collect()
}

#[derive(Serialize, Deserialize)]
struct CachedDependencyBinaries {
    root: String,
    bin_map: Vec<(String, String)>,
    declared_packages: Vec<String>,
}

impl CachedDependencyBinaries {
    fn from_runtime(bins: &DependencyBinaries) -> Option<Self> {
        let mut bin_map: Vec<(String, String)> = bins
            .bin_map()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        bin_map.sort_unstable();
        let mut declared_packages: Vec<String> = bins.declared_packages().iter().cloned().collect();
        declared_packages.sort_unstable();
        Some(Self {
            root: path_to_utf8(bins.root())?,
            bin_map,
            declared_packages,
        })
    }

    fn into_runtime(self) -> DependencyBinaries {
        let bin_map: FxHashMap<String, String> = self.bin_map.into_iter().collect();
        let declared_packages: FxHashSet<String> = self.declared_packages.into_iter().collect();
        DependencyBinaries::new(PathBuf::from(self.root), bin_map, declared_packages)
    }
}

#[derive(Serialize, Deserialize)]
struct CachedDependencyReference {
    name: String,
    plugin: String,
    config: Option<String>,
    manifest: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct CachedPluginToolingDependencies {
    plugin: String,
    dependencies: Vec<String>,
    references: Vec<String>,
    own_config: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct CachedPluginConfigDiagnostic {
    config_path: String,
    plugin: String,
    key: String,
    reason: String,
    effect: crate::plugins::PluginConfigEffect,
}

#[derive(Serialize, Deserialize)]
struct CachedTsconfigJsxDir {
    dir: String,
    config_path: String,
    automatic_react: bool,
}

#[derive(Serialize, Deserialize)]
struct CachedScopedPathAlias {
    scope: String,
    prefix: String,
    replacement: String,
    fallback_scope: Option<String>,
}

#[derive(Serialize, Deserialize)]
enum CachedPreprocessorSyntax {
    Scss,
    Sass,
    Less,
}

#[derive(Serialize, Deserialize)]
struct CachedStyleLoadPaths {
    config_dir: String,
    syntax: CachedPreprocessorSyntax,
    dirs: Vec<String>,
    has_unknown_dirs: bool,
}

#[derive(Serialize, Deserialize)]
struct CachedMochaFiles {
    root: String,
    dir: String,
    raw_patterns: Vec<PathRule>,
    ordered: Vec<String>,
    exports: bool,
}

#[derive(Serialize, Deserialize)]
struct CachedBasedGlob {
    dir: String,
    pattern: String,
}

#[derive(Serialize, Deserialize)]
enum CachedFigmaConnectCallMark {
    React,
    Html,
    Other,
}

#[derive(Serialize, Deserialize)]
enum CachedTemplateMark {
    FigmaConnect,
}

#[derive(Serialize, Deserialize)]
enum CachedUnlessConfigFile {
    FigmaConfigJson,
}

#[derive(Serialize, Deserialize)]
struct CachedMarkedFileRule {
    include: Vec<CachedBasedGlob>,
    exclude: Vec<CachedBasedGlob>,
    call: CachedFigmaConnectCallMark,
    template: CachedTemplateMark,
    unless_config_below: Option<(String, CachedUnlessConfigFile)>,
}

#[derive(Serialize, Deserialize)]
struct CachedWildcardAlias {
    scope: String,
    find_prefix: String,
    find_suffix: String,
    target_prefix: String,
    target_suffix: String,
}

#[derive(Serialize, Deserialize)]
enum CachedAutoImportKind {
    Named,
    Default,
    DefaultComponent,
}

#[derive(Serialize, Deserialize)]
struct CachedAutoImportRule {
    name: String,
    source: String,
    kind: CachedAutoImportKind,
    scope: Vec<String>,
}

#[derive(Serialize, Deserialize)]
enum CachedUsedClassMemberRule {
    Name(String),
    Scoped {
        extends: Option<String>,
        implements: Option<String>,
        members: Vec<String>,
    },
}

#[derive(Serialize, Deserialize)]
struct CachedJsxImportSourceRule {
    source: String,
    config_dir: String,
    include: Vec<String>,
    exclude: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct CachedJsxPackageCreditRule {
    rule: CachedJsxImportSourceRule,
    plugin: String,
    config_path: String,
}

#[derive(Serialize, Deserialize)]
enum CachedFederationKey {
    Exposes,
    Remotes,
}

#[derive(Serialize, Deserialize)]
enum CachedRequiredProviders {
    None,
    EffectTsgo,
}

#[derive(Serialize, Deserialize)]
struct CachedRequiredDependency {
    package_name: String,
    config_path: String,
    line: u32,
    col: u32,
    dev_only: bool,
    provided_by: CachedRequiredProviders,
    credits_every_manifest: bool,
}

#[derive(Serialize, Deserialize)]
struct CachedFederationSource {
    target: FederationSourceTarget,
    config_path: String,
    plugin: String,
    key: CachedFederationKey,
}

#[derive(Serialize, Deserialize)]
pub(super) struct CachedAggregatedPluginResult {
    entry_patterns: Vec<(PathRule, String)>,
    replaced_entry_plugins: Vec<String>,
    config_entry_patterns: Vec<(String, String)>,
    replaced_used_export_plugins: Vec<String>,
    config_used_export_patterns: Vec<(String, String)>,
    entry_point_roles: Vec<(String, EntryPointRole)>,
    config_patterns: Vec<String>,
    always_used: Vec<(String, String)>,
    unloaded_config_files: Vec<String>,
    used_exports: Vec<PluginUsedExportRule>,
    config_export_credits: Vec<PluginUsedExportRule>,
    used_class_members: Vec<CachedUsedClassMemberRule>,
    framework_class_member_contracts: Vec<SemanticFrameworkContract>,
    referenced_dependencies: Vec<String>,
    package_referenced_dependencies: Vec<(String, String)>,
    required_dependencies: Vec<CachedRequiredDependency>,
    dependency_references: Vec<CachedDependencyReference>,
    discovered_always_used: Vec<(String, String)>,
    project_root_always_used: Vec<(String, String)>,
    setup_files: Vec<(String, String)>,
    mocha_files: Vec<CachedMochaFiles>,
    marked_files: Vec<(CachedMarkedFileRule, String)>,
    test_alias_files: Vec<(String, String)>,
    tooling_dependencies: Vec<String>,
    plugin_tooling: Vec<CachedPluginToolingDependencies>,
    script_used_packages: Vec<String>,
    dependency_binaries: CachedDependencyBinaries,
    dev_dependency_names: Vec<String>,
    virtual_module_prefixes: Vec<String>,
    virtual_package_suffixes: Vec<String>,
    generated_import_patterns: Vec<String>,
    generated_type_import_prefixes: Vec<String>,
    virtual_module_providers: Vec<VirtualModuleProviderRule>,
    path_aliases: Vec<(String, String)>,
    scoped_path_aliases: Vec<CachedScopedPathAlias>,
    wildcard_aliases: Vec<CachedWildcardAlias>,
    checked_alias_prefixes: Vec<CheckedAliasPrefix>,
    auto_imports: Vec<CachedAutoImportRule>,
    active_plugins: Vec<String>,
    active_plugin_scopes: Vec<(String, String)>,
    fixture_patterns: Vec<(String, String, Option<String>)>,
    scss_include_paths: Vec<String>,
    style_load_paths: Vec<CachedStyleLoadPaths>,
    static_dir_mappings: Vec<(String, String)>,
    framework_static_dir_mappings: Vec<(String, String)>,
    provided_dependencies: Vec<ProvidedDependencyRule>,
    config_diagnostics: Vec<CachedPluginConfigDiagnostic>,
    federation_sources: Vec<CachedFederationSource>,
    jsx_import_sources: Vec<CachedJsxImportSourceRule>,
    jsx_package_credits: Vec<CachedJsxPackageCreditRule>,
    tsconfig_jsx_dirs: Vec<CachedTsconfigJsxDir>,
    tsconfig_references: Vec<String>,
    tsconfig_script_targets: Vec<String>,
    web_server_app_dirs: Vec<String>,
    resolved_config_files: Vec<String>,
    production_output_bundling: Vec<(String, String, ProductionOutputBundling)>,
}

impl CachedAggregatedPluginResult {
    pub(super) fn from_runtime(r: &AggregatedPluginResult) -> Option<Self> {
        Some(Self {
            entry_patterns: r.entry_patterns.clone(),
            replaced_entry_plugins: sorted_set(&r.replaced_entry_plugins),
            config_entry_patterns: sorted_pair_set(&r.config_entry_patterns),
            replaced_used_export_plugins: sorted_set(&r.replaced_used_export_plugins),
            config_used_export_patterns: sorted_pair_set(&r.config_used_export_patterns),
            entry_point_roles: sorted_role_map(&r.entry_point_roles),
            config_patterns: r.config_patterns.clone(),
            always_used: r.always_used.clone(),
            unloaded_config_files: sorted_path_set(&r.unloaded_config_files)?,
            used_exports: r.used_exports.clone(),
            config_export_credits: r.config_export_credits.clone(),
            used_class_members: cached_used_class_members(&r.used_class_members),
            framework_class_member_contracts: r.framework_class_member_contracts.clone(),
            referenced_dependencies: r.referenced_dependencies.clone(),
            package_referenced_dependencies: path_pairs_to_utf8(
                &r.package_referenced_dependencies,
            )?,
            required_dependencies: cached_required_dependencies(&r.required_dependencies)?,
            dependency_references: cached_dependency_references(&r.dependency_references)?,
            discovered_always_used: r.discovered_always_used.clone(),
            project_root_always_used: r.project_root_always_used.clone(),
            setup_files: path_pairs_to_utf8(&r.setup_files)?,
            mocha_files: cached_mocha_files(&r.mocha_files)?,
            marked_files: cached_marked_files(&r.marked_files)?,
            test_alias_files: path_pairs_to_utf8(&r.test_alias_files)?,
            tooling_dependencies: r.tooling_dependencies.clone(),
            plugin_tooling: cached_plugin_tooling(&r.plugin_tooling)?,
            script_used_packages: sorted_set(&r.script_used_packages),
            dependency_binaries: CachedDependencyBinaries::from_runtime(&r.dependency_binaries)?,
            dev_dependency_names: sorted_set(&r.dev_dependency_names),
            virtual_module_prefixes: r.virtual_module_prefixes.clone(),
            virtual_package_suffixes: r.virtual_package_suffixes.clone(),
            generated_import_patterns: r.generated_import_patterns.clone(),
            generated_type_import_prefixes: r.generated_type_import_prefixes.clone(),
            virtual_module_providers: r.virtual_module_providers.clone(),
            path_aliases: r.path_aliases.clone(),
            scoped_path_aliases: cached_scoped_aliases(&r.scoped_path_aliases),
            wildcard_aliases: cached_wildcard_aliases(&r.wildcard_aliases),
            checked_alias_prefixes: r.checked_alias_prefixes.clone(),
            auto_imports: cached_auto_imports(&r.auto_imports)?,
            active_plugins: r.active_plugins.clone(),
            active_plugin_scopes: r.active_plugin_scopes.clone(),
            fixture_patterns: r.fixture_patterns.clone(),
            scss_include_paths: paths_to_utf8(&r.scss_include_paths)?,
            style_load_paths: cached_style_load_paths(&r.style_load_paths)?,
            static_dir_mappings: path_pairs_to_utf8(&r.static_dir_mappings)?,
            framework_static_dir_mappings: path_pairs_to_utf8(&r.framework_static_dir_mappings)?,
            provided_dependencies: r.provided_dependencies.clone(),
            config_diagnostics: cached_config_diagnostics(&r.config_diagnostics)?,
            federation_sources: cached_federation_sources(&r.federation_sources)?,
            jsx_import_sources: r
                .jsx_import_sources
                .iter()
                .map(cached_jsx_rule)
                .collect::<Option<Vec<_>>>()?,
            jsx_package_credits: cached_jsx_credits(&r.jsx_package_credits)?,
            tsconfig_jsx_dirs: cached_tsconfig_jsx_dirs(&r.tsconfig_jsx_dirs)?,
            tsconfig_references: paths_to_utf8(&r.tsconfig_references)?,
            tsconfig_script_targets: paths_to_utf8(&r.tsconfig_script_targets)?,
            web_server_app_dirs: paths_to_utf8(&r.web_server_app_dirs)?,
            resolved_config_files: sorted_path_set(&r.resolved_config_files)?,
            production_output_bundling: r.production_output_bundling.clone(),
        })
    }

    pub(super) fn into_runtime(self) -> AggregatedPluginResult {
        AggregatedPluginResult {
            entry_patterns: self.entry_patterns,
            replaced_entry_plugins: self.replaced_entry_plugins.into_iter().collect(),
            config_entry_patterns: self.config_entry_patterns.into_iter().collect(),
            replaced_used_export_plugins: self.replaced_used_export_plugins.into_iter().collect(),
            config_used_export_patterns: self.config_used_export_patterns.into_iter().collect(),
            entry_point_roles: self.entry_point_roles.into_iter().collect(),
            config_patterns: self.config_patterns,
            always_used: self.always_used,
            unloaded_config_files: self
                .unloaded_config_files
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            used_exports: self.used_exports,
            config_export_credits: self.config_export_credits,
            used_class_members: runtime_used_class_members(self.used_class_members),
            framework_class_member_contracts: self.framework_class_member_contracts,
            referenced_dependencies: self.referenced_dependencies,
            package_referenced_dependencies: utf8_pairs_to_paths(
                self.package_referenced_dependencies,
            ),
            required_dependencies: runtime_required_dependencies(self.required_dependencies),
            dependency_references: runtime_dependency_references(self.dependency_references),
            discovered_always_used: self.discovered_always_used,
            project_root_always_used: self.project_root_always_used,
            setup_files: utf8_pairs_to_paths(self.setup_files),
            mocha_files: runtime_mocha_files(self.mocha_files),
            marked_files: runtime_marked_files(self.marked_files),
            test_alias_files: utf8_pairs_to_paths(self.test_alias_files),
            tooling_dependencies: self.tooling_dependencies,
            plugin_tooling: runtime_plugin_tooling(self.plugin_tooling),
            script_used_packages: self.script_used_packages.into_iter().collect(),
            dependency_binaries: self.dependency_binaries.into_runtime(),
            dev_dependency_names: self.dev_dependency_names.into_iter().collect(),
            virtual_module_prefixes: self.virtual_module_prefixes,
            virtual_package_suffixes: self.virtual_package_suffixes,
            generated_import_patterns: self.generated_import_patterns,
            generated_type_import_prefixes: self.generated_type_import_prefixes,
            virtual_module_providers: self.virtual_module_providers,
            path_aliases: self.path_aliases,
            scoped_path_aliases: runtime_scoped_aliases(self.scoped_path_aliases),
            wildcard_aliases: runtime_wildcard_aliases(self.wildcard_aliases),
            checked_alias_prefixes: self.checked_alias_prefixes,
            auto_imports: runtime_auto_imports(self.auto_imports),
            active_plugins: self.active_plugins,
            active_plugin_scopes: self.active_plugin_scopes,
            fixture_patterns: self.fixture_patterns,
            scss_include_paths: utf8_to_paths(self.scss_include_paths),
            style_load_paths: runtime_style_load_paths(self.style_load_paths),
            static_dir_mappings: utf8_pairs_to_paths(self.static_dir_mappings),
            framework_static_dir_mappings: utf8_pairs_to_paths(self.framework_static_dir_mappings),
            provided_dependencies: self.provided_dependencies,
            config_diagnostics: runtime_config_diagnostics(self.config_diagnostics),
            federation_sources: runtime_federation_sources(self.federation_sources),
            jsx_import_sources: self
                .jsx_import_sources
                .into_iter()
                .map(runtime_jsx_rule)
                .collect(),
            jsx_package_credits: runtime_jsx_credits(self.jsx_package_credits),
            tsconfig_jsx_dirs: runtime_tsconfig_jsx_dirs(self.tsconfig_jsx_dirs),
            tsconfig_references: utf8_to_paths(self.tsconfig_references),
            tsconfig_script_targets: utf8_to_paths(self.tsconfig_script_targets),
            web_server_app_dirs: utf8_to_paths(self.web_server_app_dirs),
            resolved_config_files: self
                .resolved_config_files
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            production_output_bundling: self.production_output_bundling,
        }
    }
}

fn cached_dependency_references(
    refs: &[DependencyReference],
) -> Option<Vec<CachedDependencyReference>> {
    refs.iter()
        .map(|entry| {
            Some(CachedDependencyReference {
                name: entry.name.clone(),
                plugin: entry.plugin.clone(),
                config: opt_path_to_utf8(entry.config.as_deref()).ok()?,
                manifest: opt_path_to_utf8(entry.manifest.as_deref()).ok()?,
            })
        })
        .collect()
}

fn runtime_dependency_references(refs: Vec<CachedDependencyReference>) -> Vec<DependencyReference> {
    refs.into_iter()
        .map(|entry| DependencyReference {
            name: entry.name,
            plugin: entry.plugin,
            config: entry.config.map(PathBuf::from),
            manifest: entry.manifest.map(PathBuf::from),
        })
        .collect()
}

fn cached_plugin_tooling(
    entries: &[PluginToolingDependencies],
) -> Option<Vec<CachedPluginToolingDependencies>> {
    entries
        .iter()
        .map(|entry| {
            Some(CachedPluginToolingDependencies {
                plugin: entry.plugin.clone(),
                dependencies: entry.dependencies.clone(),
                references: entry.references.clone(),
                own_config: opt_path_to_utf8(entry.own_config.as_deref()).ok()?,
            })
        })
        .collect()
}

fn runtime_plugin_tooling(
    entries: Vec<CachedPluginToolingDependencies>,
) -> Vec<PluginToolingDependencies> {
    entries
        .into_iter()
        .map(|entry| PluginToolingDependencies {
            plugin: entry.plugin,
            dependencies: entry.dependencies,
            references: entry.references,
            own_config: entry.own_config.map(PathBuf::from),
        })
        .collect()
}

fn cached_config_diagnostics(
    diags: &[PluginConfigDiagnostic],
) -> Option<Vec<CachedPluginConfigDiagnostic>> {
    diags
        .iter()
        .map(|diag| {
            Some(CachedPluginConfigDiagnostic {
                config_path: path_to_utf8(&diag.config_path)?,
                plugin: diag.plugin.clone(),
                key: diag.key.clone(),
                reason: diag.reason.clone(),
                effect: diag.effect,
            })
        })
        .collect()
}

fn runtime_config_diagnostics(
    diags: Vec<CachedPluginConfigDiagnostic>,
) -> Vec<PluginConfigDiagnostic> {
    diags
        .into_iter()
        .map(|diag| PluginConfigDiagnostic {
            config_path: PathBuf::from(diag.config_path),
            plugin: diag.plugin,
            key: diag.key,
            reason: diag.reason,
            effect: diag.effect,
        })
        .collect()
}

fn cached_tsconfig_jsx_dirs(dirs: &[TsconfigJsxDir]) -> Option<Vec<CachedTsconfigJsxDir>> {
    dirs.iter()
        .map(|entry| {
            Some(CachedTsconfigJsxDir {
                dir: path_to_utf8(&entry.dir)?,
                config_path: path_to_utf8(&entry.config_path)?,
                automatic_react: entry.automatic_react,
            })
        })
        .collect()
}

fn runtime_tsconfig_jsx_dirs(dirs: Vec<CachedTsconfigJsxDir>) -> Vec<TsconfigJsxDir> {
    dirs.into_iter()
        .map(|entry| TsconfigJsxDir {
            dir: PathBuf::from(entry.dir),
            config_path: PathBuf::from(entry.config_path),
            automatic_react: entry.automatic_react,
        })
        .collect()
}

fn cached_federation_sources(sources: &[FederationSource]) -> Option<Vec<CachedFederationSource>> {
    sources
        .iter()
        .map(|src| {
            let key = match src.key {
                "exposes" => CachedFederationKey::Exposes,
                "remotes" => CachedFederationKey::Remotes,
                _ => return None,
            };
            Some(CachedFederationSource {
                target: src.target.clone(),
                config_path: path_to_utf8(&src.config_path)?,
                plugin: src.plugin.clone(),
                key,
            })
        })
        .collect()
}

fn runtime_federation_sources(sources: Vec<CachedFederationSource>) -> Vec<FederationSource> {
    sources
        .into_iter()
        .map(|src| FederationSource {
            target: src.target,
            config_path: PathBuf::from(src.config_path),
            plugin: src.plugin,
            key: match src.key {
                CachedFederationKey::Exposes => "exposes",
                CachedFederationKey::Remotes => "remotes",
            },
        })
        .collect()
}

fn cached_required_dependencies(
    deps: &[RequiredDependency],
) -> Option<Vec<CachedRequiredDependency>> {
    deps.iter()
        .map(|req| {
            let provided_by = match req.provided_by {
                [] => CachedRequiredProviders::None,
                ["@effect/tsgo"] => CachedRequiredProviders::EffectTsgo,
                _ => return None,
            };
            Some(CachedRequiredDependency {
                package_name: req.package_name.clone(),
                config_path: path_to_utf8(&req.config_path)?,
                line: req.line,
                col: req.col,
                dev_only: req.dev_only,
                provided_by,
                credits_every_manifest: req.credits_every_manifest,
            })
        })
        .collect()
}

fn runtime_required_dependencies(deps: Vec<CachedRequiredDependency>) -> Vec<RequiredDependency> {
    deps.into_iter()
        .map(|req| RequiredDependency {
            package_name: req.package_name,
            config_path: PathBuf::from(req.config_path),
            line: req.line,
            col: req.col,
            dev_only: req.dev_only,
            provided_by: match req.provided_by {
                CachedRequiredProviders::None => &[],
                CachedRequiredProviders::EffectTsgo => &["@effect/tsgo"],
            },
            credits_every_manifest: req.credits_every_manifest,
        })
        .collect()
}

fn cached_scoped_aliases(aliases: &[ScopedPathAlias]) -> Vec<CachedScopedPathAlias> {
    aliases
        .iter()
        .map(|a| CachedScopedPathAlias {
            scope: a.scope.clone(),
            prefix: a.prefix.clone(),
            replacement: a.replacement.clone(),
            fallback_scope: a.fallback_scope.clone(),
        })
        .collect()
}

fn runtime_scoped_aliases(aliases: Vec<CachedScopedPathAlias>) -> Vec<ScopedPathAlias> {
    aliases
        .into_iter()
        .map(|a| ScopedPathAlias {
            scope: a.scope,
            prefix: a.prefix,
            replacement: a.replacement,
            fallback_scope: a.fallback_scope,
        })
        .collect()
}

fn cached_style_load_paths(paths: &[StyleLoadPaths]) -> Option<Vec<CachedStyleLoadPaths>> {
    paths
        .iter()
        .map(|entry| {
            Some(CachedStyleLoadPaths {
                config_dir: path_to_utf8(&entry.config_dir)?,
                syntax: match entry.syntax {
                    PreprocessorSyntax::Scss => CachedPreprocessorSyntax::Scss,
                    PreprocessorSyntax::Sass => CachedPreprocessorSyntax::Sass,
                    PreprocessorSyntax::Less => CachedPreprocessorSyntax::Less,
                },
                dirs: paths_to_utf8(&entry.dirs)?,
                has_unknown_dirs: entry.has_unknown_dirs,
            })
        })
        .collect()
}

fn runtime_style_load_paths(paths: Vec<CachedStyleLoadPaths>) -> Vec<StyleLoadPaths> {
    paths
        .into_iter()
        .map(|entry| StyleLoadPaths {
            config_dir: PathBuf::from(entry.config_dir),
            syntax: match entry.syntax {
                CachedPreprocessorSyntax::Scss => PreprocessorSyntax::Scss,
                CachedPreprocessorSyntax::Sass => PreprocessorSyntax::Sass,
                CachedPreprocessorSyntax::Less => PreprocessorSyntax::Less,
            },
            dirs: utf8_to_paths(entry.dirs),
            has_unknown_dirs: entry.has_unknown_dirs,
        })
        .collect()
}

fn cached_mocha_files(entries: &[MochaFiles]) -> Option<Vec<CachedMochaFiles>> {
    entries
        .iter()
        .map(|entry| {
            Some(CachedMochaFiles {
                root: path_to_utf8(entry.root())?,
                dir: path_to_utf8(entry.dir())?,
                raw_patterns: entry.raw_patterns().to_vec(),
                ordered: paths_to_utf8(&entry.ordered)?,
                exports: entry.exports,
            })
        })
        .collect()
}

fn runtime_mocha_files(entries: Vec<CachedMochaFiles>) -> Vec<MochaFiles> {
    entries
        .into_iter()
        .map(|entry| {
            MochaFiles::from_parts(
                PathBuf::from(entry.root),
                PathBuf::from(entry.dir),
                entry.raw_patterns,
                utf8_to_paths(entry.ordered),
                entry.exports,
            )
        })
        .collect()
}

fn cached_based_globs(globs: &[BasedGlob]) -> Option<Vec<CachedBasedGlob>> {
    globs
        .iter()
        .map(|glob| {
            Some(CachedBasedGlob {
                dir: path_to_utf8(glob.dir())?,
                pattern: glob.pattern().to_owned(),
            })
        })
        .collect()
}

fn runtime_based_globs(globs: Vec<CachedBasedGlob>) -> Vec<BasedGlob> {
    globs
        .into_iter()
        .filter_map(|glob| BasedGlob::new(&PathBuf::from(glob.dir), &glob.pattern))
        .collect()
}

fn cached_marked_files(
    entries: &[(MarkedFileRule, String)],
) -> Option<Vec<(CachedMarkedFileRule, String)>> {
    entries
        .iter()
        .map(|(rule, plugin)| {
            let call = match (rule.call.callee, rule.call.extensions) {
                ("figma.connect", ["tsx", "jsx"]) => CachedFigmaConnectCallMark::React,
                ("figma.connect", ["ts"]) => CachedFigmaConnectCallMark::Html,
                ("figma.connect", []) => CachedFigmaConnectCallMark::Other,
                _ => return None,
            };
            let template = match (rule.template.suffixes, rule.template.directives) {
                (
                    [
                        ".figma.ts",
                        ".figma.js",
                        ".figma.template.ts",
                        ".figma.template.js",
                    ],
                    ["url=", "component=", "source="],
                ) => CachedTemplateMark::FigmaConnect,
                _ => return None,
            };
            let unless_config_below = match &rule.unless_config_below {
                None => None,
                Some((dir, "figma.config.json")) => {
                    Some((path_to_utf8(dir)?, CachedUnlessConfigFile::FigmaConfigJson))
                }
                Some(_) => return None,
            };
            Some((
                CachedMarkedFileRule {
                    include: cached_based_globs(&rule.include)?,
                    exclude: cached_based_globs(&rule.exclude)?,
                    call,
                    template,
                    unless_config_below,
                },
                plugin.clone(),
            ))
        })
        .collect()
}

fn runtime_marked_files(
    entries: Vec<(CachedMarkedFileRule, String)>,
) -> Vec<(MarkedFileRule, String)> {
    entries
        .into_iter()
        .map(|(rule, plugin)| {
            let call = match rule.call {
                CachedFigmaConnectCallMark::React => CallMark {
                    callee: "figma.connect",
                    extensions: &["tsx", "jsx"],
                },
                CachedFigmaConnectCallMark::Html => CallMark {
                    callee: "figma.connect",
                    extensions: &["ts"],
                },
                CachedFigmaConnectCallMark::Other => CallMark {
                    callee: "figma.connect",
                    extensions: &[],
                },
            };
            let template = match rule.template {
                CachedTemplateMark::FigmaConnect => TemplateMark {
                    suffixes: &[
                        ".figma.ts",
                        ".figma.js",
                        ".figma.template.ts",
                        ".figma.template.js",
                    ],
                    directives: &["url=", "component=", "source="],
                },
            };
            let unless_config_below = rule.unless_config_below.map(|(dir, file)| {
                let name = match file {
                    CachedUnlessConfigFile::FigmaConfigJson => "figma.config.json",
                };
                (PathBuf::from(dir), name)
            });
            (
                MarkedFileRule {
                    include: runtime_based_globs(rule.include),
                    exclude: runtime_based_globs(rule.exclude),
                    call,
                    template,
                    unless_config_below,
                },
                plugin,
            )
        })
        .collect()
}

fn cached_wildcard_aliases(aliases: &[WildcardAlias]) -> Vec<CachedWildcardAlias> {
    aliases
        .iter()
        .map(|a| CachedWildcardAlias {
            scope: a.scope.clone(),
            find_prefix: a.find_prefix.clone(),
            find_suffix: a.find_suffix.clone(),
            target_prefix: a.target_prefix.clone(),
            target_suffix: a.target_suffix.clone(),
        })
        .collect()
}

fn runtime_wildcard_aliases(aliases: Vec<CachedWildcardAlias>) -> Vec<WildcardAlias> {
    aliases
        .into_iter()
        .map(|a| WildcardAlias {
            scope: a.scope,
            find_prefix: a.find_prefix,
            find_suffix: a.find_suffix,
            target_prefix: a.target_prefix,
            target_suffix: a.target_suffix,
        })
        .collect()
}

fn cached_auto_imports(rules: &[AutoImportRule]) -> Option<Vec<CachedAutoImportRule>> {
    rules
        .iter()
        .map(|rule| {
            Some(CachedAutoImportRule {
                name: rule.name.clone(),
                source: path_to_utf8(&rule.source)?,
                kind: match rule.kind {
                    AutoImportKind::Named => CachedAutoImportKind::Named,
                    AutoImportKind::Default => CachedAutoImportKind::Default,
                    AutoImportKind::DefaultComponent => CachedAutoImportKind::DefaultComponent,
                },
                scope: paths_to_utf8(&rule.scope)?,
            })
        })
        .collect()
}

fn runtime_auto_imports(rules: Vec<CachedAutoImportRule>) -> Vec<AutoImportRule> {
    rules
        .into_iter()
        .map(|rule| AutoImportRule {
            name: rule.name,
            source: PathBuf::from(rule.source),
            kind: match rule.kind {
                CachedAutoImportKind::Named => AutoImportKind::Named,
                CachedAutoImportKind::Default => AutoImportKind::Default,
                CachedAutoImportKind::DefaultComponent => AutoImportKind::DefaultComponent,
            },
            scope: utf8_to_paths(rule.scope),
        })
        .collect()
}

fn cached_jsx_credits(credits: &[JsxPackageCreditRule]) -> Option<Vec<CachedJsxPackageCreditRule>> {
    credits
        .iter()
        .map(|credit| {
            Some(CachedJsxPackageCreditRule {
                rule: cached_jsx_rule(&credit.rule)?,
                plugin: credit.plugin.clone(),
                config_path: path_to_utf8(&credit.config_path)?,
            })
        })
        .collect()
}

fn runtime_jsx_credits(credits: Vec<CachedJsxPackageCreditRule>) -> Vec<JsxPackageCreditRule> {
    credits
        .into_iter()
        .map(|credit| JsxPackageCreditRule {
            rule: runtime_jsx_rule(credit.rule),
            plugin: credit.plugin,
            config_path: PathBuf::from(credit.config_path),
        })
        .collect()
}

fn cached_used_class_members(rules: &[UsedClassMemberRule]) -> Vec<CachedUsedClassMemberRule> {
    rules
        .iter()
        .map(|rule| match rule {
            UsedClassMemberRule::Name(name) => CachedUsedClassMemberRule::Name(name.clone()),
            UsedClassMemberRule::Scoped(scoped) => CachedUsedClassMemberRule::Scoped {
                extends: scoped.extends.clone(),
                implements: scoped.implements.clone(),
                members: scoped.members.clone(),
            },
        })
        .collect()
}

fn runtime_used_class_members(rules: Vec<CachedUsedClassMemberRule>) -> Vec<UsedClassMemberRule> {
    rules
        .into_iter()
        .map(|rule| match rule {
            CachedUsedClassMemberRule::Name(name) => UsedClassMemberRule::Name(name),
            CachedUsedClassMemberRule::Scoped {
                extends,
                implements,
                members,
            } => UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
                extends,
                implements,
                members,
            }),
        })
        .collect()
}

fn cached_jsx_rule(rule: &JsxImportSourceRule) -> Option<CachedJsxImportSourceRule> {
    Some(CachedJsxImportSourceRule {
        source: rule.source.clone(),
        config_dir: path_to_utf8(&rule.config_dir)?,
        include: rule.include.clone(),
        exclude: rule.exclude.clone(),
    })
}

fn runtime_jsx_rule(rule: CachedJsxImportSourceRule) -> JsxImportSourceRule {
    JsxImportSourceRule {
        source: rule.source,
        config_dir: PathBuf::from(rule.config_dir),
        include: rule.include,
        exclude: rule.exclude,
    }
}

fn sorted_set(set: &FxHashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = set.iter().cloned().collect();
    out.sort_unstable();
    out
}

fn sorted_pair_set(set: &FxHashSet<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = set.iter().cloned().collect();
    out.sort_unstable();
    out
}

fn sorted_path_set(set: &FxHashSet<PathBuf>) -> Option<Vec<String>> {
    let mut out: Vec<String> = set
        .iter()
        .map(|path| path_to_utf8(path))
        .collect::<Option<Vec<_>>>()?;
    out.sort_unstable();
    Some(out)
}

fn sorted_role_map(map: &FxHashMap<String, EntryPointRole>) -> Vec<(String, EntryPointRole)> {
    let mut out: Vec<(String, EntryPointRole)> = map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    out.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    out
}

/// Hash any `Serialize` value canonically into `hasher` so unordered maps
/// (such as `HashMap` or `serde_json::Map`) produce identical digests
/// regardless of iteration order, without building an intermediate JSON tree.
pub(super) fn hash_canonical_serde<T: Serialize>(
    hasher: &mut xxhash_rust::xxh3::Xxh3,
    value: &T,
) -> Option<()> {
    value.serialize(CanonicalXxh3Serializer(hasher)).ok()
}

#[derive(Debug)]
struct CanonicalHashError;

impl std::fmt::Display for CanonicalHashError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("canonical serialization failed")
    }
}

impl std::error::Error for CanonicalHashError {}

impl serde::ser::Error for CanonicalHashError {
    fn custom<T: std::fmt::Display>(_msg: T) -> Self {
        Self
    }
}

struct CanonicalXxh3Serializer<'a>(&'a mut xxhash_rust::xxh3::Xxh3);

impl CanonicalXxh3Serializer<'_> {
    fn tag(&mut self, byte: u8) {
        self.0.update(&[byte]);
    }

    fn write_len(&mut self, len: usize) {
        self.0.update(&(len as u64).to_le_bytes());
    }
}

impl<'a> serde::Serializer for CanonicalXxh3Serializer<'a> {
    type Ok = ();
    type Error = CanonicalHashError;
    type SerializeSeq = SeqHasher<'a>;
    type SerializeTuple = SeqHasher<'a>;
    type SerializeTupleStruct = SeqHasher<'a>;
    type SerializeTupleVariant = SeqHasher<'a>;
    type SerializeMap = MapHasher<'a>;
    type SerializeStruct = StructHasher<'a>;
    type SerializeStructVariant = StructHasher<'a>;

    fn serialize_bool(mut self, v: bool) -> Result<(), Self::Error> {
        self.tag(0x01);
        self.0.update(&[u8::from(v)]);
        Ok(())
    }

    fn serialize_i8(mut self, v: i8) -> Result<(), Self::Error> {
        self.tag(0x02);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_i16(mut self, v: i16) -> Result<(), Self::Error> {
        self.tag(0x03);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_i32(mut self, v: i32) -> Result<(), Self::Error> {
        self.tag(0x04);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_i64(mut self, v: i64) -> Result<(), Self::Error> {
        self.tag(0x05);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_i128(mut self, v: i128) -> Result<(), Self::Error> {
        self.tag(0x06);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u8(mut self, v: u8) -> Result<(), Self::Error> {
        self.tag(0x07);
        self.0.update(&[v]);
        Ok(())
    }

    fn serialize_u16(mut self, v: u16) -> Result<(), Self::Error> {
        self.tag(0x08);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u32(mut self, v: u32) -> Result<(), Self::Error> {
        self.tag(0x09);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u64(mut self, v: u64) -> Result<(), Self::Error> {
        self.tag(0x0a);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u128(mut self, v: u128) -> Result<(), Self::Error> {
        self.tag(0x0b);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_f32(mut self, v: f32) -> Result<(), Self::Error> {
        self.tag(0x0c);
        let bits = if v == 0.0 {
            0.0_f32.to_bits()
        } else {
            v.to_bits()
        };
        self.0.update(&bits.to_le_bytes());
        Ok(())
    }

    fn serialize_f64(mut self, v: f64) -> Result<(), Self::Error> {
        self.tag(0x0d);
        let bits = if v == 0.0 {
            0.0_f64.to_bits()
        } else {
            v.to_bits()
        };
        self.0.update(&bits.to_le_bytes());
        Ok(())
    }

    fn serialize_char(mut self, v: char) -> Result<(), Self::Error> {
        self.tag(0x0e);
        self.0.update(&u32::from(v).to_le_bytes());
        Ok(())
    }

    fn serialize_str(mut self, v: &str) -> Result<(), Self::Error> {
        self.tag(0x0f);
        self.write_len(v.len());
        self.0.update(v.as_bytes());
        Ok(())
    }

    fn serialize_bytes(mut self, v: &[u8]) -> Result<(), Self::Error> {
        self.tag(0x10);
        self.write_len(v.len());
        self.0.update(v);
        Ok(())
    }

    fn serialize_none(mut self) -> Result<(), Self::Error> {
        self.tag(0x11);
        Ok(())
    }

    fn serialize_some<T: Serialize + ?Sized>(mut self, value: &T) -> Result<(), Self::Error> {
        self.tag(0x12);
        value.serialize(self)
    }

    fn serialize_unit(mut self) -> Result<(), Self::Error> {
        self.tag(0x13);
        Ok(())
    }

    fn serialize_unit_struct(mut self, name: &'static str) -> Result<(), Self::Error> {
        self.tag(0x14);
        self.write_len(name.len());
        self.0.update(name.as_bytes());
        Ok(())
    }

    fn serialize_unit_variant(
        mut self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
    ) -> Result<(), Self::Error> {
        self.tag(0x15);
        self.write_len(name.len());
        self.0.update(name.as_bytes());
        self.0.update(&variant_index.to_le_bytes());
        self.write_len(variant.len());
        self.0.update(variant.as_bytes());
        Ok(())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        mut self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.tag(0x16);
        self.write_len(name.len());
        self.0.update(name.as_bytes());
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        mut self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.tag(0x17);
        self.write_len(name.len());
        self.0.update(name.as_bytes());
        self.0.update(&variant_index.to_le_bytes());
        self.write_len(variant.len());
        self.0.update(variant.as_bytes());
        value.serialize(self)
    }

    fn serialize_seq(mut self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        self.tag(0x18);
        Ok(SeqHasher {
            hasher: self.0,
            count: 0,
        })
    }

    fn serialize_tuple(mut self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        self.tag(0x19);
        Ok(SeqHasher {
            hasher: self.0,
            count: 0,
        })
    }

    fn serialize_tuple_struct(
        mut self,
        name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        self.tag(0x1a);
        self.write_len(name.len());
        self.0.update(name.as_bytes());
        Ok(SeqHasher {
            hasher: self.0,
            count: 0,
        })
    }

    fn serialize_tuple_variant(
        mut self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        self.tag(0x1b);
        self.write_len(name.len());
        self.0.update(name.as_bytes());
        self.0.update(&variant_index.to_le_bytes());
        self.write_len(variant.len());
        self.0.update(variant.as_bytes());
        Ok(SeqHasher {
            hasher: self.0,
            count: 0,
        })
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Ok(MapHasher {
            parent: self.0,
            entries: Vec::with_capacity(len.unwrap_or(0)),
            pending_key: None,
        })
    }

    fn serialize_struct(
        mut self,
        name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        self.tag(0x1d);
        self.write_len(name.len());
        self.0.update(name.as_bytes());
        Ok(StructHasher {
            hasher: self.0,
            count: 0,
        })
    }

    fn serialize_struct_variant(
        mut self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        self.tag(0x1e);
        self.write_len(name.len());
        self.0.update(name.as_bytes());
        self.0.update(&variant_index.to_le_bytes());
        self.write_len(variant.len());
        self.0.update(variant.as_bytes());
        Ok(StructHasher {
            hasher: self.0,
            count: 0,
        })
    }
}

struct SeqHasher<'a> {
    hasher: &'a mut xxhash_rust::xxh3::Xxh3,
    count: u64,
}

impl SeqHasher<'_> {
    fn push<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), CanonicalHashError> {
        self.count += 1;
        value.serialize(CanonicalXxh3Serializer(self.hasher))
    }

    fn finish(self) {
        self.hasher.update(&[0xff]);
        self.hasher.update(&self.count.to_le_bytes());
    }
}

impl serde::ser::SerializeSeq for SeqHasher<'_> {
    type Ok = ();
    type Error = CanonicalHashError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.push(value)
    }

    fn end(self) -> Result<(), Self::Error> {
        self.finish();
        Ok(())
    }
}

impl serde::ser::SerializeTuple for SeqHasher<'_> {
    type Ok = ();
    type Error = CanonicalHashError;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.push(value)
    }

    fn end(self) -> Result<(), Self::Error> {
        self.finish();
        Ok(())
    }
}

impl serde::ser::SerializeTupleStruct for SeqHasher<'_> {
    type Ok = ();
    type Error = CanonicalHashError;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.push(value)
    }

    fn end(self) -> Result<(), Self::Error> {
        self.finish();
        Ok(())
    }
}

impl serde::ser::SerializeTupleVariant for SeqHasher<'_> {
    type Ok = ();
    type Error = CanonicalHashError;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.push(value)
    }

    fn end(self) -> Result<(), Self::Error> {
        self.finish();
        Ok(())
    }
}

struct StructHasher<'a> {
    hasher: &'a mut xxhash_rust::xxh3::Xxh3,
    count: u64,
}

impl StructHasher<'_> {
    fn field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), CanonicalHashError> {
        self.count += 1;
        self.hasher.update(&(key.len() as u64).to_le_bytes());
        self.hasher.update(key.as_bytes());
        value.serialize(CanonicalXxh3Serializer(self.hasher))
    }

    fn finish(self) {
        self.hasher.update(&[0xfe]);
        self.hasher.update(&self.count.to_le_bytes());
    }
}

impl serde::ser::SerializeStruct for StructHasher<'_> {
    type Ok = ();
    type Error = CanonicalHashError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.field(key, value)
    }

    fn end(self) -> Result<(), Self::Error> {
        self.finish();
        Ok(())
    }
}

impl serde::ser::SerializeStructVariant for StructHasher<'_> {
    type Ok = ();
    type Error = CanonicalHashError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.field(key, value)
    }

    fn end(self) -> Result<(), Self::Error> {
        self.finish();
        Ok(())
    }
}

struct MapHasher<'a> {
    parent: &'a mut xxhash_rust::xxh3::Xxh3,
    entries: Vec<(u128, u128)>,
    pending_key: Option<u128>,
}

impl serde::ser::SerializeMap for MapHasher<'_> {
    type Ok = ();
    type Error = CanonicalHashError;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Self::Error> {
        let mut key_hasher = xxhash_rust::xxh3::Xxh3::new();
        key.serialize(CanonicalXxh3Serializer(&mut key_hasher))?;
        self.pending_key = Some(key_hasher.digest128());
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        let key_digest = self.pending_key.take().ok_or(CanonicalHashError)?;
        let mut val_hasher = xxhash_rust::xxh3::Xxh3::new();
        value.serialize(CanonicalXxh3Serializer(&mut val_hasher))?;
        self.entries.push((key_digest, val_hasher.digest128()));
        Ok(())
    }

    fn end(mut self) -> Result<(), Self::Error> {
        self.entries.sort_unstable();
        self.parent.update(&[0x1c]);
        self.parent
            .update(&(self.entries.len() as u64).to_le_bytes());
        for (key_digest, val_digest) in self.entries {
            self.parent.update(&key_digest.to_le_bytes());
            self.parent.update(&val_digest.to_le_bytes());
        }
        Ok(())
    }
}
