//! Import specifier resolution using `oxc_resolver`.
//!
//! Orchestrates the resolution pipeline: for every extracted module, resolves all
//! import specifiers in parallel (via rayon) to an [`ResolveResult`], internal file,
//! npm package, external file, or unresolvable. The entry point is [`resolve_all_imports`].
//!
//! Resolution is split into submodules by import kind:
//! - `static_imports`: ES `import` declarations
//! - `dynamic_imports`: `import()` expressions and glob-based dynamic patterns
//! - `require_imports`: CommonJS `require()` calls
//! - `re_exports`: `export { x } from './y'` re-export sources
//! - `upgrades`: post-resolution pass fixing non-deterministic bare specifier results
//!
//! Handles tsconfig path aliases (auto-discovered per file), pnpm virtual store paths,
//! React Native platform extensions, and package.json `exports` subpath resolution with
//! output-to-source directory fallback.

mod application_root;
mod auto_imports;
mod base_url_directory;
mod canonical_index;
mod css_style_subpath;
mod declared_package;
mod dynamic_imports;
mod extension_alias;
pub(crate) mod fallbacks;
mod file_attempt;
mod glob_starts;
mod inline_loaders;
mod jsx_runtime;
mod literal_question_mark;
mod memo;
mod missing_tsconfigs;
mod output_entry;
mod package_aliases;
mod package_credit;
mod package_import_conditions;
mod package_manifests;
mod path_info;
#[cfg(test)]
mod platform_variant_tests;
mod project_root;
mod re_exports;
mod react_native;
mod require_imports;
mod root_relative;
mod scoped_aliases;
mod semver_range;
mod specifier;
mod static_dirs;
mod static_imports;
mod style_context;
mod style_load_paths;
#[cfg(test)]
mod tests;
mod tsconfig_scope;
mod type_declarations;
mod types;
pub(crate) use types::multiline_statement_spans;
mod upgrades;
mod url_suffix;
mod wildcard_aliases;
mod work;
mod worker_script_urls;
mod workspace_alias;

pub use auto_imports::{UnreadableAutoImportRead, unreadable_auto_import_reads};
pub use fallbacks::extract_package_name_from_node_modules_path;
pub use inline_loaders::InlineLoaderRequest;
pub use output_entry::{
    directory_index_entry, output_entry_to_source_path, output_entry_to_source_path_where,
    output_source_dirs,
};
pub use package_aliases::{is_package_alias_replacement, package_alias_replacement};
pub use path_info::{
    extract_package_name, has_custom_scheme, has_url_scheme, is_bare_specifier, is_path_alias,
    is_valid_package_name, normalize_npm_specifier,
};
pub use react_native::{PlatformFamilyKey, has_react_native_plugin, platform_family_key};
pub use style_load_paths::{PreprocessorSyntax, StyleLoadPaths};
pub use type_declarations::resolve_type_declaration;
pub use types::{
    MISSING_ONLY_OUTPUT_DIRS, MissingExportTarget, OUTPUT_DIRS, ResolveResult, ResolvedImport,
    ResolvedModule, ResolvedProject, ResolvedReExport, ResolvedReplacedModuleTarget,
    ResolvedSourceEdge, ScopedPathAlias, WildcardAlias,
};
pub use work::ResolveWork;

use std::sync::Arc;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::{AutoImportKind, AutoImportRule, JsxImportSourceRule};
use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::{ImportInfo, ImportedName, ModuleInfo, SemanticFact, StyleImport};

use crate::missed_probes::MissRecorder;
use auto_imports::synthesize_auto_import_edges;
use dynamic_imports::{
    GlobMatcherCache, PatternScope, resolve_dynamic_imports, resolve_dynamic_patterns,
};
use glob_starts::project_glob_starts;
use jsx_runtime::resolve_config_jsx_runtime_imports;
pub use jsx_runtime::{CompiledJsxRule, compile_jsx_rules};
use package_aliases::apply_package_aliases;
use package_import_conditions::synthesize_package_import_condition_edges;
use package_manifests::PackageManifests;
use re_exports::resolve_re_exports;
pub(crate) use react_native::build_extensions;
use react_native::{build_condition_names, synthesize_platform_family_edges};
use require_imports::resolve_require_imports;
use scoped_aliases::ScopedAliases;
use specifier::build_resolve_options;
use static_imports::{drop_runtime_stylesheet_urls, resolve_static_imports};
use types::{DenoImportMapEntry, PackageManifestInfo, ResolveContext};
use upgrades::{ResolvedVitestMockOperation, apply_specifier_upgrades};
use wildcard_aliases::synthesize_wildcard_alias_edges;
use worker_script_urls::synthesize_worker_script_url_edges;

/// Inputs used to resolve imports for a complete extracted project.
pub struct ResolveAllImportsInput<'a> {
    /// Extracted modules whose imports should be resolved.
    pub modules: &'a [ModuleInfo],
    /// Discovered source files indexed by [`FileId`].
    pub files: &'a [DiscoveredFile],
    /// Workspace package roots used for package self-resolution.
    pub workspaces: &'a [fallow_config::WorkspaceInfo],
    /// Active plugin names that affect extensions and resolver conditions.
    pub active_plugins: &'a [String],
    /// Path alias pairs from `tsconfig` and plugins. See `ResolveContext`.
    pub path_aliases: &'a [(String, String)],
    /// Plugin path aliases that apply only to the files of one workspace.
    pub scoped_path_aliases: &'a [ScopedPathAlias],
    /// Wildcard alias rules (such as Next.js `turbopack.resolveAlias`).
    pub wildcard_aliases: &'a [WildcardAlias],
    /// Auto-import rules that synthesize implicit graph edges.
    pub auto_imports: &'a [AutoImportRule],
    /// JSX import sources from bundler and test configs. Each adds a runtime
    /// edge to the matching modules that have JSX and no runtime pragma.
    pub jsx_import_sources: &'a [JsxImportSourceRule],
    /// Additional Sass and SCSS include directories.
    pub scss_include_paths: &'a [PathBuf],
    /// The Sass load paths of the bundler configs.
    pub style_load_paths: &'a [StyleLoadPaths],
    /// Static directory mappings for framework-specific asset resolution.
    pub static_dir_mappings: &'a [(PathBuf, String)],
    /// Mounts a framework serves for the whole project; see `ResolveContext`.
    pub framework_static_dir_mappings: &'a [(PathBuf, String)],
    /// Project root used for package manifest and relative-path resolution.
    pub root: &'a Path,
    /// Extra resolver conditions supplied by configuration.
    pub extra_conditions: &'a [String],
    /// Symlink canonicalization state recorded during source discovery. On Unix
    /// with a canonical `root`, `Known(targets)` avoids the full-repository
    /// `CanonicalFallback` walk by indexing only discovered symlink targets.
    pub discovered_symlinks: &'a fallow_types::discover::DiscoveredSymlinks,
    /// Whether to record missed resolution probes and read `node_modules`
    /// package manifests for the persisted graph cache.
    pub record_cache_probes: bool,
}

/// Reusable per-project resolver state: the resolver instances, package
/// manifests, and workspace canonicalization that do not depend on the specific
/// modules being resolved.
///
/// Building these is the bulk of `resolve_all_imports`'s non-parallel setup cost
/// (workspace `dunce::canonicalize`, root + workspace `package.json` loads, and
/// resolver construction). A caller that resolves many small inputs against the
/// same project (the external-stylesheet scanner resolves dozens of node_modules
/// stylesheets one file at a time) builds a session once and reuses it across
/// every resolution instead of rebuilding this state per call.
pub struct ResolverSession {
    resolver: crate::read_trace::Resolver,
    script_resolver: crate::read_trace::Resolver,
    style_resolvers: style_context::StyleResolvers,
    /// The tsconfig files that all resolvers read and the paths that
    /// `missing_tsconfigs` adds.
    tsconfig_reads: crate::read_trace::TsconfigReadLog,
    extensions: Vec<String>,
    condition_names: Vec<String>,
    package_manifests: PackageManifests,
    has_deno_import_maps: bool,
    canonical_ws_roots: Vec<PathBuf>,
    root_is_canonical: bool,
}

impl ResolverSession {
    /// Build the reusable resolver state for `input`'s project context (root,
    /// workspaces, active plugins, and resolver conditions).
    ///
    /// The session is valid for any later [`resolve_all_imports_with_session`]
    /// call whose input shares that project context; in particular the
    /// `workspaces` slice must be the same (same entries and order) so workspace
    /// names line up with the cached `canonical_ws_roots`.
    #[must_use]
    pub fn new(input: &ResolveAllImportsInput<'_>) -> Self {
        let canonical_ws_roots: Vec<PathBuf> = input
            .workspaces
            .par_iter()
            .map(|ws| crate::read_trace::canonicalize(&ws.root).unwrap_or_else(|_| ws.root.clone()))
            .collect();
        let package_manifests =
            PackageManifests::new(build_package_manifests(input, &canonical_ws_roots));
        let has_deno_import_maps = package_manifests
            .iter()
            .any(|manifest| !manifest.deno_import_map.is_empty());
        let root_is_canonical =
            crate::read_trace::canonicalize(input.root).is_ok_and(|c| c == input.root);

        let extensions = build_extensions(input.active_plugins);
        let condition_names = build_condition_names(input.active_plugins, input.extra_conditions);
        let tsconfig_reads = crate::read_trace::TsconfigReadLog::default();
        let resolver = crate::read_trace::resolver_for_root(
            input.root,
            build_resolve_options(input.root, input.active_plugins, input.extra_conditions),
            tsconfig_reads.clone(),
        );
        let script_resolver = specifier::create_script_resolver(&resolver);
        let style_resolvers = style_context::StyleResolvers::for_root(
            input.root,
            input.active_plugins,
            input.extra_conditions,
            tsconfig_reads.clone(),
        );

        Self {
            resolver,
            script_resolver,
            style_resolvers,
            tsconfig_reads,
            extensions,
            condition_names,
            package_manifests,
            has_deno_import_maps,
            canonical_ws_roots,
            root_is_canonical,
        }
    }

    /// Each tsconfig file that this session read, sorted. The list also has
    /// the directory of each installed package whose config file is missing.
    #[must_use]
    pub fn tsconfig_reads(&self) -> Vec<PathBuf> {
        self.tsconfig_reads.paths()
    }
}

/// The main resolver of a [`ResolverSession`], for a test that needs no
/// session.
#[cfg(test)]
fn create_resolver(
    root: &Path,
    active_plugins: &[String],
    extra_conditions: &[String],
) -> crate::read_trace::Resolver {
    crate::read_trace::resolver_for_root(
        root,
        build_resolve_options(root, active_plugins, extra_conditions),
        crate::read_trace::TsconfigReadLog::default(),
    )
}

/// Reusable resolution state for computing a delta project where only a small
/// subset of modules changed in place while the file list, workspaces, and
/// package manifests stayed identical.
pub struct DeltaResolveState {
    session: ResolverSession,
    pre_upgrade_outputs: Vec<Option<ResolvedModuleOutput>>,
}

/// Resolve all imports across all modules in parallel.
#[must_use]
pub fn resolve_all_imports(input: &ResolveAllImportsInput<'_>) -> ResolvedProject {
    let session = ResolverSession::new(input);
    resolve_all_imports_with_session(input, &session)
}

enum ResolveDeltaMode<'a> {
    Plain,
    Capture,
    Reuse(Vec<Option<ResolvedModuleOutput>>, &'a [usize]),
}

/// Resolve all imports across all modules and retain [`DeltaResolveState`] so a
/// follow-up base pass can re-resolve only modified module indices.
#[must_use]
pub fn resolve_all_imports_capturing_delta(
    input: &ResolveAllImportsInput<'_>,
) -> (ResolvedProject, DeltaResolveState) {
    let session = ResolverSession::new(input);
    let (project, pre_upgrade_outputs) =
        resolve_all_imports_inner(input, &session, ResolveDeltaMode::Capture);
    (
        project,
        DeltaResolveState {
            session,
            pre_upgrade_outputs: pre_upgrade_outputs.unwrap_or_default(),
        },
    )
}

/// Re-resolve only `changed_indices` against `delta.session`, reusing the
/// pre-upgrade resolution outputs of every unchanged module and re-running the
/// exact post-resolution upgrade and edge-synthesis passes.
#[must_use]
pub fn resolve_delta_imports(
    input: &ResolveAllImportsInput<'_>,
    delta: DeltaResolveState,
    changed_indices: &[usize],
) -> ResolvedProject {
    let DeltaResolveState {
        session,
        pre_upgrade_outputs,
    } = delta;
    let (project, _) = resolve_all_imports_inner(
        input,
        &session,
        ResolveDeltaMode::Reuse(pre_upgrade_outputs, changed_indices),
    );
    project
}

/// Resolve all imports for `input`, reusing a prebuilt [`ResolverSession`].
///
/// This is the single resolution code path; [`resolve_all_imports`] is the
/// convenience wrapper that builds a fresh session first. `session` MUST have
/// been built from an input with the same project context as `input` (same
/// `root`, `workspaces` slice and order, `active_plugins`, and
/// `extra_conditions`); only `modules` and `files` may differ.
#[must_use]
pub fn resolve_all_imports_with_session(
    input: &ResolveAllImportsInput<'_>,
    session: &ResolverSession,
) -> ResolvedProject {
    resolve_all_imports_inner(input, session, ResolveDeltaMode::Plain).0
}

fn resolve_all_imports_inner(
    input: &ResolveAllImportsInput<'_>,
    session: &ResolverSession,
    delta_mode: ResolveDeltaMode<'_>,
) -> (ResolvedProject, Option<Vec<Option<ResolvedModuleOutput>>>) {
    // `ResolverSession::new` reads only the root, the workspace roots and
    // their manifests, which the graph cache key covers by name.
    let missed_probes = if input.record_cache_probes {
        MissRecorder::start(input.root, input.files)
    } else {
        MissRecorder::default()
    };
    let root_is_canonical = session.root_is_canonical;
    let workspace_roots = build_workspace_roots(input.workspaces, &session.canonical_ws_roots);
    let canonical_paths =
        build_canonical_file_paths(input.files, root_is_canonical, &missed_probes);
    let mut work = ResolveWork {
        canonicalize_calls: canonical_paths.len() as u64,
        ..ResolveWork::default()
    };
    let path_to_id = build_path_to_id(input.files, &canonical_paths, root_is_canonical);
    let raw_path_to_id = build_raw_path_to_id(input.files);

    let file_paths: Vec<&Path> = input.files.iter().map(|f| f.path.as_path()).collect();

    let canonical_fallback = missed_probes.in_scope(|| {
        build_canonical_fallback(
            root_is_canonical,
            input.discovered_symlinks,
            input.files,
            &raw_path_to_id,
        )
    });

    let _canonical_dir_pass = fallow_io::canonical_cache::join_canonical_dir_pass();
    let tsconfig_errors: Mutex<FxHashSet<String>> = Mutex::new(FxHashSet::default());
    let tsconfig_cache = types::TsconfigCache::default();
    let canonicalize_cache = types::CanonicalizeCache::for_root(input.root);
    let glob_matcher_cache = GlobMatcherCache::with_module_extensions(&session.extensions);
    let pattern_root = root_for_patterns(input.root, &canonical_paths, &missed_probes);
    let jsx_rules = compile_jsx_rules(input.jsx_import_sources);

    let ctx = ResolveContext {
        resolver: &session.resolver,
        script_resolver: &session.script_resolver,
        style_resolvers: &session.style_resolvers,
        stylesheet_ids: &style_context::StylesheetIds::default(),
        extensions: &session.extensions,
        path_to_id: &path_to_id,
        raw_path_to_id: &raw_path_to_id,
        workspace_roots: &workspace_roots,
        package_manifests: &session.package_manifests,
        has_deno_import_maps: session.has_deno_import_maps,
        condition_names: &session.condition_names,
        path_aliases: input.path_aliases,
        scoped_path_aliases: &ScopedAliases::new(input.root, input.scoped_path_aliases),
        scss_include_paths: input.scss_include_paths,
        style_load_paths: input.style_load_paths,
        static_dir_mappings: input.static_dir_mappings,
        framework_static_dir_mappings: input.framework_static_dir_mappings,
        root: input.root,
        canonical_fallback: canonical_fallback.as_ref(),
        tsconfig_errors: &tsconfig_errors,
        tsconfig_cache: &tsconfig_cache,
        canonicalize_cache: &canonicalize_cache,
    };

    let rules = ProjectResolveRules {
        missed_probes: &missed_probes,
        glob_matcher_cache: &glob_matcher_cache,
        pattern_root: &pattern_root,
        package_roots: &package_roots_for_patterns(input, session, &canonical_paths),
        jsx_rules: &jsx_rules,
    };
    missed_probes.in_scope(|| session.package_manifests.note_import_map_requests());
    let (resolved_outputs, captured) = resolve_module_outputs(
        input,
        &ctx,
        &rules,
        &file_paths,
        &canonical_paths,
        delta_mode,
    );
    let mut resolved = Vec::with_capacity(resolved_outputs.len());
    let mut vitest_mock_operations = Vec::new();
    for output in resolved_outputs {
        resolved.push(output.module);
        vitest_mock_operations.extend(output.vitest_mock_operations);
        work += output.work;
    }
    work.canonicalize_calls += canonicalize_cache.distinct_paths() as u64;

    let keeps_package = declared_package::keeps_declared_package(&ctx, &file_paths);
    apply_specifier_upgrades(&mut resolved, &mut vitest_mock_operations, keeps_package);

    missed_probes.in_scope(|| synthesize_project_edges(&mut resolved, input, &ctx));

    let replaced_module_targets = final_replaced_module_targets(vitest_mock_operations);
    let tsconfig_errors = tsconfig_errors
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    missing_tsconfigs::note(input.root, &session.tsconfig_reads, &missed_probes);
    let probes = missed_probes.finish(input.files);

    (
        ResolvedProject {
            modules: resolved,
            replaced_module_targets,
            work,
            missed_probes: probes.missed,
            package_manifests: probes.package_manifests,
            tsconfig_errors: sorted_messages(tsconfig_errors),
            tsconfig_reads: reads_for_cache_key(input, session),
        },
        captured,
    )
}

/// Dynamic import patterns match against canonical file paths when the root is
/// not canonical, so their root containment check needs the canonical root too.
fn root_for_patterns(
    root: &Path,
    canonical_paths: &[PathBuf],
    missed_probes: &MissRecorder,
) -> PathBuf {
    if canonical_paths.is_empty() {
        return root.to_path_buf();
    }
    missed_probes
        .in_scope(|| crate::read_trace::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()))
}

/// The workspace roots in the same form as `root_for_patterns`.
fn package_roots_for_patterns(
    input: &ResolveAllImportsInput<'_>,
    session: &ResolverSession,
    canonical_paths: &[PathBuf],
) -> Vec<PathBuf> {
    if canonical_paths.is_empty() {
        input.workspaces.iter().map(|ws| ws.root.clone()).collect()
    } else {
        session.canonical_ws_roots.clone()
    }
}

fn reads_for_cache_key(
    input: &ResolveAllImportsInput<'_>,
    session: &ResolverSession,
) -> Vec<PathBuf> {
    if input.record_cache_probes {
        session.tsconfig_reads()
    } else {
        Vec::new()
    }
}

fn sorted_messages(errors: FxHashSet<String>) -> Vec<String> {
    let mut messages: Vec<String> = errors.into_iter().collect();
    messages.sort_unstable();
    messages
}

fn synthesize_project_edges(
    resolved: &mut [ResolvedModule],
    input: &ResolveAllImportsInput<'_>,
    ctx: &ResolveContext<'_>,
) {
    style_load_paths::apply_config_load_paths(resolved, ctx);
    static_imports::drop_unresolved_less_optional_imports(resolved);
    synthesize_platform_family_edges(resolved, input.files, input.active_plugins);
    synthesize_package_import_condition_edges(resolved, ctx);
    apply_package_aliases(resolved, input.modules, ctx);
    synthesize_wildcard_alias_edges(resolved, input.wildcard_aliases, ctx);
    synthesize_worker_script_url_edges(resolved, ctx);
    synthesize_auto_import_edges(
        resolved,
        input.modules,
        input.auto_imports,
        ctx.path_to_id,
        ctx.raw_path_to_id,
    );
}

fn resolve_module_outputs(
    input: &ResolveAllImportsInput<'_>,
    ctx: &ResolveContext<'_>,
    rules: &ProjectResolveRules<'_>,
    file_paths: &[&Path],
    canonical_paths: &[PathBuf],
    delta_mode: ResolveDeltaMode<'_>,
) -> (
    Vec<ResolvedModuleOutput>,
    Option<Vec<Option<ResolvedModuleOutput>>>,
) {
    match delta_mode {
        ResolveDeltaMode::Reuse(mut outputs, changed_indices)
            if outputs.len() == input.modules.len() =>
        {
            for &idx in changed_indices {
                if let Some(module) = input.modules.get(idx) {
                    outputs[idx] = resolve_module_imports(
                        module,
                        ctx,
                        rules,
                        file_paths,
                        canonical_paths,
                        input.files,
                    );
                }
            }
            (outputs.into_iter().flatten().collect(), None)
        }
        ResolveDeltaMode::Capture => {
            let slot_outputs: Vec<Option<ResolvedModuleOutput>> = input
                .modules
                .par_iter()
                .map(|module| {
                    resolve_module_imports(
                        module,
                        ctx,
                        rules,
                        file_paths,
                        canonical_paths,
                        input.files,
                    )
                })
                .collect();
            let resolved_outputs = slot_outputs.iter().filter_map(Clone::clone).collect();
            (resolved_outputs, Some(slot_outputs))
        }
        ResolveDeltaMode::Plain | ResolveDeltaMode::Reuse(_, _) => {
            let resolved_outputs = input
                .modules
                .par_iter()
                .filter_map(|module| {
                    resolve_module_imports(
                        module,
                        ctx,
                        rules,
                        file_paths,
                        canonical_paths,
                        input.files,
                    )
                })
                .collect();
            (resolved_outputs, None)
        }
    }
}

fn build_workspace_roots<'a>(
    workspaces: &'a [fallow_config::WorkspaceInfo],
    canonical_ws_roots: &'a [PathBuf],
) -> FxHashMap<&'a str, &'a Path> {
    workspaces
        .iter()
        .zip(canonical_ws_roots.iter())
        .map(|(ws, canonical)| (ws.name.as_str(), canonical.as_path()))
        .collect()
}

fn build_canonical_file_paths(
    files: &[DiscoveredFile],
    root_is_canonical: bool,
    missed_probes: &MissRecorder,
) -> Vec<PathBuf> {
    if root_is_canonical {
        return Vec::new();
    }

    files
        .par_iter()
        .map(|f| {
            missed_probes.in_scope(|| {
                crate::read_trace::canonicalize(&f.path).unwrap_or_else(|_| f.path.clone())
            })
        })
        .collect()
}

/// Load the root package manifest plus each workspace manifest into the
/// `PackageManifestInfo` list used for `exports` / `imports` resolution.
///
/// Manifests come from `package.json` when present, otherwise `deno.json` /
/// `deno.jsonc` (`name` + `exports`), so pure Deno workspaces resolve without
/// npm bridge files.
fn build_package_manifests(
    input: &ResolveAllImportsInput<'_>,
    canonical_ws_roots: &[PathBuf],
) -> Vec<PackageManifestInfo> {
    let root_canonical =
        crate::read_trace::canonicalize(input.root).unwrap_or_else(|_| input.root.to_path_buf());
    let root_probe = fallow_config::probe_dir_manifest(input.root);
    let root_import_map = merge_deno_import_maps(&[], input.root, root_probe.deno_import_map);
    let mut package_manifests = Vec::new();
    if let Ok(Some((_name, package_json, _deps))) = root_probe.manifest {
        package_manifests.push(PackageManifestInfo {
            root: input.root.to_path_buf(),
            canonical_root: root_canonical,
            name: package_json.name.clone(),
            package_json,
            deno_import_map: root_import_map.clone(),
        });
    }
    let ws_manifests: Vec<PackageManifestInfo> = input
        .workspaces
        .par_iter()
        .zip(canonical_ws_roots.par_iter())
        .filter_map(|(ws, canonical_root)| {
            let ws_probe = fallow_config::probe_dir_manifest(&ws.root);
            let Ok(Some((_name, package_json, _deps))) = ws_probe.manifest else {
                return None;
            };
            Some(PackageManifestInfo {
                root: ws.root.clone(),
                canonical_root: canonical_root.clone(),
                name: package_json.name.clone().or_else(|| Some(ws.name.clone())),
                package_json,
                deno_import_map: merge_deno_import_maps(
                    &root_import_map,
                    &ws.root,
                    ws_probe.deno_import_map,
                ),
            })
        })
        .collect();
    package_manifests.extend(ws_manifests);
    package_manifests
}

/// Merge inherited and package-local Deno import maps once per resolver
/// session. Equal local keys replace inherited keys while retaining the
/// declaring directory needed for relative target resolution. The local map
/// comes from the caller's single-probe manifest load so the Deno config is
/// not read and parsed a second time.
fn merge_deno_import_maps(
    inherited: &[DenoImportMapEntry],
    package_root: &Path,
    local: Option<(PathBuf, Vec<(String, String)>)>,
) -> Vec<DenoImportMapEntry> {
    let mut entries: FxHashMap<String, DenoImportMapEntry> = inherited
        .iter()
        .cloned()
        .map(|entry| (entry.key.clone(), entry))
        .collect();

    if let Some((config_path, local_entries)) = local {
        let declaring_dir = config_path.parent().unwrap_or(package_root).to_path_buf();
        for (key, target) in local_entries {
            entries.insert(
                key.clone(),
                DenoImportMapEntry {
                    key,
                    target,
                    declaring_dir: declaring_dir.clone(),
                },
            );
        }
    }

    let mut entries: Vec<_> = entries.into_values().collect();
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    entries
}

/// Build the canonical path fallback for `resolve_all_imports_with_session`.
///
/// On Unix with a canonical project root, known symlink targets populate a
/// compact lookup table directly without canonicalizing the whole repository.
fn build_canonical_fallback<'a>(
    root_is_canonical: bool,
    discovered_symlinks: &fallow_types::discover::DiscoveredSymlinks,
    files: &'a [DiscoveredFile],
    raw_path_to_id: &FxHashMap<&Path, FileId>,
) -> Option<types::CanonicalFallback<'a>> {
    if !root_is_canonical {
        return None;
    }
    if cfg!(unix)
        && let fallow_types::discover::DiscoveredSymlinks::Known(targets) = discovered_symlinks
    {
        return types::CanonicalFallback::from_symlink_targets(targets, raw_path_to_id);
    }
    Some(types::CanonicalFallback::new(files))
}

/// The file of each path as discovery gives it, without symlink resolution.
fn build_raw_path_to_id(files: &[DiscoveredFile]) -> FxHashMap<&Path, FileId> {
    files
        .iter()
        .map(|file| (file.path.as_path(), file.id))
        .collect()
}

/// Build the path-to-`FileId` index, keyed by canonical paths when the root is
/// not already canonical and by raw paths otherwise.
fn build_path_to_id<'a>(
    files: &'a [DiscoveredFile],
    canonical_paths: &'a [PathBuf],
    root_is_canonical: bool,
) -> FxHashMap<&'a Path, FileId> {
    if root_is_canonical {
        files.iter().map(|f| (f.path.as_path(), f.id)).collect()
    } else {
        canonical_paths
            .iter()
            .enumerate()
            .map(|(idx, canonical)| (canonical.as_path(), files[idx].id))
            .collect()
    }
}

/// Per-run state that every module resolution reads.
struct ProjectResolveRules<'a> {
    missed_probes: &'a MissRecorder,
    glob_matcher_cache: &'a GlobMatcherCache,
    pattern_root: &'a Path,
    package_roots: &'a [PathBuf],
    jsx_rules: &'a [CompiledJsxRule<'a>],
}

fn resolve_module_imports(
    module: &ModuleInfo,
    ctx: &ResolveContext<'_>,
    rules: &ProjectResolveRules<'_>,
    file_paths: &[&Path],
    canonical_paths: &[PathBuf],
    files: &[DiscoveredFile],
) -> Option<ResolvedModuleOutput> {
    let Some(file_path) = file_paths.get(module.file_id.0 as usize) else {
        tracing::warn!(
            file_id = module.file_id.0,
            "Skipping module with unknown file_id during resolution"
        );
        return None;
    };

    let resolve = || {
        let mut all_imports = resolve_static_imports(ctx, file_path, &module.imports);
        drop_runtime_stylesheet_urls(&mut all_imports, module.runtime_stylesheet_urls());
        all_imports.extend(resolve_config_jsx_runtime_imports(
            ctx,
            file_path,
            module,
            rules.jsx_rules,
        ));
        all_imports.extend(resolve_require_imports(
            ctx,
            file_path,
            &module.require_calls,
        ));

        let from_dir = if canonical_paths.is_empty() {
            file_path.parent().unwrap_or(file_path)
        } else {
            canonical_paths
                .get(module.file_id.0 as usize)
                .and_then(|p| p.parent())
                .unwrap_or(file_path)
        };

        let vitest_mock_operations =
            resolve_vitest_mock_operations(module.file_id, &module.semantic_facts, ctx, file_path);
        let module = build_resolved_module(ResolvedModuleBuildInput {
            module,
            ctx,
            glob_matcher_cache: rules.glob_matcher_cache,
            pattern_root: rules.pattern_root,
            package_roots: rules.package_roots,
            file_path,
            from_dir,
            canonical_paths,
            files,
            all_imports,
        });
        (module, vitest_mock_operations)
    };
    let ((module, vitest_mock_operations), work) = rules
        .missed_probes
        .in_scope(|| memo::in_file_scope(file_path, || work::in_module_scope(resolve)));

    Some(ResolvedModuleOutput {
        module,
        vitest_mock_operations,
        work,
    })
}

#[derive(Clone)]
struct ResolvedModuleOutput {
    module: ResolvedModule,
    vitest_mock_operations: Vec<ResolvedVitestMockOperation>,
    work: ResolveWork,
}

fn resolve_vitest_mock_operations(
    source_file: FileId,
    semantic_facts: &[SemanticFact],
    ctx: &ResolveContext<'_>,
    file_path: &Path,
) -> Vec<ResolvedVitestMockOperation> {
    let mut operations: Vec<_> = semantic_facts
        .iter()
        .filter_map(|fact| {
            let SemanticFact::VitestModuleMockOperation(operation) = fact else {
                return None;
            };
            Some(ResolvedVitestMockOperation {
                source_file,
                source_specifier: operation.source.clone(),
                call_start: operation.call_start,
                action: operation.action,
                target: specifier::resolve_import_specifier(
                    ctx,
                    file_path,
                    &operation.source,
                    StyleImport::None,
                ),
            })
        })
        .collect();
    operations.sort_unstable_by(|left, right| {
        left.call_start
            .cmp(&right.call_start)
            .then_with(|| left.source_specifier.cmp(&right.source_specifier))
    });
    operations
}

fn final_replaced_module_targets(
    mut operations: Vec<ResolvedVitestMockOperation>,
) -> Vec<ResolvedReplacedModuleTarget> {
    operations.sort_unstable_by(|left, right| {
        left.source_file
            .0
            .cmp(&right.source_file.0)
            .then_with(|| left.call_start.cmp(&right.call_start))
            .then_with(|| left.source_specifier.cmp(&right.source_specifier))
    });

    let mut final_operations = FxHashMap::default();
    for operation in operations {
        let Some(target_file) = operation.target.internal_file_id() else {
            continue;
        };
        final_operations.insert((operation.source_file, target_file), operation.action);
    }

    let mut targets: Vec<_> = final_operations
        .into_iter()
        .filter_map(|((source_file, target_file), action)| {
            action
                .replaces_original()
                .then_some(ResolvedReplacedModuleTarget {
                    source_file,
                    target_file,
                })
        })
        .collect();
    targets.sort_unstable_by_key(|target| (target.source_file.0, target.target_file.0));
    targets
}

struct ResolvedModuleBuildInput<'a> {
    module: &'a ModuleInfo,
    ctx: &'a ResolveContext<'a>,
    glob_matcher_cache: &'a GlobMatcherCache,
    pattern_root: &'a Path,
    package_roots: &'a [PathBuf],
    file_path: &'a Path,
    from_dir: &'a Path,
    canonical_paths: &'a [PathBuf],
    files: &'a [DiscoveredFile],
    all_imports: Vec<types::ResolvedImport>,
}

fn build_resolved_module(input: ResolvedModuleBuildInput<'_>) -> ResolvedModule {
    let ctx = input.ctx;
    let mut module = resolved_module_without_export_hints(input);
    module.missing_export_targets = collect_missing_export_targets(ctx, &module);
    module
}

/// Record the missing target paths of each unresolved specifier once: the
/// `exports` paths of a bare specifier, or else the paths that a matching
/// path alias substitutes.
fn collect_missing_export_targets(
    ctx: &ResolveContext<'_>,
    module: &ResolvedModule,
) -> Vec<MissingExportTarget> {
    let mut lookup_by_specifier: FxHashMap<&str, style_context::StyleLookup> = FxHashMap::default();
    for edge in module.all_resolved_source_edges() {
        let ResolveResult::Unresolvable(specifier) = edge.target() else {
            continue;
        };
        let style = match edge {
            types::ResolvedSourceEdge::Import(import) => import.info.style,
            types::ResolvedSourceEdge::ReExport(_) => StyleImport::None,
        };
        let lookup = style_context::style_lookup(style, &module.path);
        let widest = lookup_by_specifier.entry(specifier).or_insert(lookup);
        *widest = lookup.max(*widest);
    }
    let mut targets: Vec<MissingExportTarget> = lookup_by_specifier
        .into_iter()
        .filter_map(|(specifier, lookup)| {
            let aliased = workspace_alias::aliased_specifier(ctx, &module.path, specifier);
            fallbacks::missing_package_export_paths(
                ctx,
                aliased.as_deref().unwrap_or(specifier),
                lookup,
            )
            .or_else(|| missing_alias_targets(ctx, &module.path, specifier))
            .map(|paths| MissingExportTarget {
                specifier: specifier.to_string(),
                paths,
            })
        })
        .collect();
    targets.sort_unstable_by(|left, right| left.specifier.cmp(&right.specifier));
    targets
}

/// The paths that the nearest tsconfig `paths` entry substitutes for an
/// unresolved `specifier`, or else the paths that a plugin path alias
/// substitutes. `None` when no alias matches.
fn missing_alias_targets(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<Vec<PathBuf>> {
    let tsconfig_targets =
        package_credit::nearest_tsconfig_alias_targets(ctx, from_file, specifier);
    if tsconfig_targets.is_empty() {
        return fallbacks::missing_path_alias_targets(ctx, from_file, specifier);
    }
    Some(
        tsconfig_targets
            .iter()
            .map(|target| fallbacks::normalize_path_lexically(target))
            .collect(),
    )
}

fn resolved_module_without_export_hints(input: ResolvedModuleBuildInput<'_>) -> ResolvedModule {
    ResolvedModule {
        file_id: input.module.file_id,
        path: input.file_path.to_path_buf(),
        exports: Arc::clone(&input.module.exports),
        re_exports: resolve_re_exports(input.ctx, input.file_path, &input.module.re_exports),
        resolved_imports: input.all_imports,
        resolved_dynamic_imports: resolve_dynamic_imports(
            input.ctx,
            input.file_path,
            &input.module.dynamic_imports,
        ),
        resolved_augmentations: resolve_augmentations(input.ctx, input.file_path, input.module),
        resolved_dynamic_patterns: resolve_dynamic_patterns(
            input.glob_matcher_cache,
            &PatternScope {
                root: input.pattern_root,
                importer: input.module.file_id,
                from_dir: input.from_dir,
                package_roots: input.package_roots,
                project_starts: &|glob| {
                    project_glob_starts(input.ctx, input.file_path, input.pattern_root, glob)
                },
            },
            &input.module.dynamic_import_patterns,
            input.canonical_paths,
            input.files,
        ),
        member_accesses: Arc::clone(&input.module.member_accesses),
        semantic_facts: Arc::clone(&input.module.semantic_facts),
        whole_object_uses: Arc::clone(&input.module.whole_object_uses),
        has_cjs_exports: input.module.has_cjs_exports(),
        has_angular_component_template_url: input.module.has_angular_component_template_url(),
        unused_import_bindings: input
            .module
            .unused_import_bindings
            .iter()
            .cloned()
            .collect(),
        type_referenced_import_bindings: input.module.type_referenced_import_bindings.clone(),
        value_referenced_import_bindings: input.module.value_referenced_import_bindings.clone(),
        namespace_object_aliases: input.module.namespace_object_aliases.clone(),
        exported_factory_returns: Arc::clone(&input.module.exported_factory_returns),
        exported_factory_return_object_shapes: Arc::clone(
            &input.module.exported_factory_return_object_shapes,
        ),
        type_member_types: Arc::clone(&input.module.type_member_types),
        missing_export_targets: Vec::new(),
        multiline_statement_spans: types::multiline_statement_spans(input.module),
    }
}

/// Resolve the specifier of each module augmentation that the proof facts of
/// `module` record, with the resolver that resolves its imports.
///
/// Each augmentation gives one type-only named import for each name that its
/// body declares, with the qualified name (`Plugins.Options`) for a
/// namespace member. TypeScript merges such a declaration into the export or
/// namespace member of the same name in the augmented module, so the
/// augmentation uses it (issue #6547). The span of each import starts at the
/// `declare module` keyword, so a finding on the import points at the
/// augmentation.
fn resolve_augmentations(
    ctx: &ResolveContext<'_>,
    file_path: &Path,
    module: &ModuleInfo,
) -> Vec<types::ResolvedImport> {
    let Some(facts) = module.proof_facts.as_deref() else {
        return Vec::new();
    };
    let mut resolved = Vec::new();
    for site in &facts.type_sites {
        if site.form != fallow_types::extract::ProofTypeForm::ModuleAugmentation {
            continue;
        }
        let fallow_types::extract::ProofTypeTarget::Augmentation {
            specifier,
            declared,
        } = &site.target
        else {
            continue;
        };
        let target =
            specifier::resolve_import_specifier(ctx, file_path, specifier, StyleImport::None);
        let mut names: Vec<&str> = declared.iter().map(|name| &**name).collect();
        names.sort_unstable();
        names.dedup();
        let span = oxc_span::Span::new(site.span_start, site.span_start + 1);
        for name in names {
            resolved.push(types::ResolvedImport {
                target: target.clone(),
                info: fallow_types::extract::ImportInfo::new(
                    specifier.to_string(),
                    fallow_types::extract::ImportedName::Named(name.to_string()),
                    String::new(),
                )
                .with_type_only(true)
                .with_spans(span, span, span),
            });
        }
    }
    resolved
}

fn is_auto_import_builtin(name: &str) -> bool {
    is_js_auto_import_builtin(name)
        || is_vue_auto_import_builtin(name)
        || is_nuxt_auto_import_builtin(name)
}

fn is_js_auto_import_builtin(name: &str) -> bool {
    matches!(
        name,
        "AbortController"
            | "AbortSignal"
            | "Array"
            | "ArrayBuffer"
            | "BigInt"
            | "Blob"
            | "Boolean"
            | "Buffer"
            | "CSS"
            | "DOMParser"
            | "Date"
            | "Document"
            | "Error"
            | "Event"
            | "EventTarget"
            | "File"
            | "FormData"
            | "Intl"
            | "JSON"
            | "Map"
            | "Math"
            | "Number"
            | "Object"
            | "Promise"
            | "Reflect"
            | "RegExp"
            | "Response"
            | "Set"
            | "String"
            | "Symbol"
            | "URL"
            | "URLSearchParams"
            | "WeakMap"
            | "WeakSet"
            | "Window"
            | "alert"
            | "clearInterval"
            | "clearTimeout"
            | "console"
            | "document"
            | "fetch"
            | "global"
            | "globalThis"
            | "localStorage"
            | "navigator"
            | "process"
            | "requestAnimationFrame"
            | "sessionStorage"
            | "setInterval"
            | "setTimeout"
            | "window"
    )
}

fn is_vue_auto_import_builtin(name: &str) -> bool {
    matches!(name, |"computed"| "customRef"
        | "defineAsyncComponent"
        | "defineComponent"
        | "effectScope"
        | "getCurrentInstance"
        | "h"
        | "inject"
        | "isProxy"
        | "isReactive"
        | "isReadonly"
        | "isRef"
        | "markRaw"
        | "nextTick"
        | "onActivated"
        | "onBeforeMount"
        | "onBeforeUnmount"
        | "onBeforeUpdate"
        | "onDeactivated"
        | "onErrorCaptured"
        | "onMounted"
        | "onRenderTracked"
        | "onRenderTriggered"
        | "onScopeDispose"
        | "onServerPrefetch"
        | "onUnmounted"
        | "onUpdated"
        | "provide"
        | "reactive"
        | "readonly"
        | "ref"
        | "resolveComponent"
        | "shallowReactive"
        | "shallowReadonly"
        | "shallowRef"
        | "toRaw"
        | "toRef"
        | "toRefs"
        | "triggerRef"
        | "unref"
        | "watch"
        | "watchEffect"
        | "watchPostEffect"
        | "watchSyncEffect")
}

fn is_nuxt_auto_import_builtin(name: &str) -> bool {
    matches!(name, |"useAsyncData"| "useCookie"
        | "useError"
        | "useFetch"
        | "useHead"
        | "useLazyAsyncData"
        | "useLazyFetch"
        | "useNuxtApp"
        | "useRequestEvent"
        | "useRequestHeaders"
        | "useRoute"
        | "useRouter"
        | "useRuntimeConfig"
        | "useSeoMeta"
        | "useState")
}

/// Build a synthetic [`ImportInfo`] for a convention auto-import. Component and
/// default kinds credit the default export; named kinds credit the named export.
fn synthetic_auto_import_info(name: &str, kind: AutoImportKind) -> ImportInfo {
    let imported_name = match kind {
        AutoImportKind::Named => ImportedName::Named(name.to_string()),
        AutoImportKind::Default | AutoImportKind::DefaultComponent => ImportedName::Default,
    };
    ImportInfo::new(
        format!("<auto-import:{name}>"),
        imported_name,
        name.to_string(),
    )
}
