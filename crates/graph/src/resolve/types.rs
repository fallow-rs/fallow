//! Type definitions and constants for import resolution.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use dashmap::DashMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use serde_json::Value;

use fallow_config::{MergedTsconfig, SourceLoader, TsconfigOutputMap};
use fallow_types::discover::FileId;

use super::style_context::{StyleResolvers, StylesheetIds};
use crate::read_trace::Resolver;

/// Result of resolving an import specifier.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum ResolveResult {
    /// Resolved to a file within the project.
    InternalModule(FileId),
    /// Resolved from a CommonJS `require()` to a file within the project.
    CommonJsInternalModule(FileId),
    /// Resolved to a project file through a framework convention auto-import.
    SyntheticAutoImport(FileId),
    /// Resolved to a workspace or self package source file while preserving
    /// dependency usage for package accounting.
    InternalPackageModule {
        /// Internal source file reached by the package map.
        file_id: FileId,
        /// Package name that was used in the import specifier.
        package_name: String,
    },
    /// Resolved from a CommonJS `require()` to workspace or self-package source.
    CommonJsInternalPackageModule {
        /// Internal source file reached by the package map.
        file_id: FileId,
        /// Package name used in the require specifier.
        package_name: String,
    },
    /// Resolved to a file outside the project (`node_modules`, `.json`, etc.).
    ExternalFile(PathBuf),
    /// Bare specifier — an npm package.
    NpmPackage(String),
    /// Bare npm package referenced through CommonJS `require()`.
    CommonJsNpmPackage(String),
    /// Bare npm package referenced only at build time (for example a CSS
    /// `@plugin` inside an external stylesheet).
    BuildTimeNpmPackage(String),
    /// Could not resolve.
    Unresolvable(String),
}

impl ResolveResult {
    /// Return the target file for any project-internal result.
    #[must_use]
    pub const fn internal_file_id(&self) -> Option<FileId> {
        match self {
            Self::InternalModule(file_id)
            | Self::CommonJsInternalModule(file_id)
            | Self::SyntheticAutoImport(file_id)
            | Self::InternalPackageModule { file_id, .. }
            | Self::CommonJsInternalPackageModule { file_id, .. } => Some(*file_id),
            Self::ExternalFile(_)
            | Self::NpmPackage(_)
            | Self::CommonJsNpmPackage(_)
            | Self::BuildTimeNpmPackage(_)
            | Self::Unresolvable(_) => None,
        }
    }

    /// Return whether this edge was synthesized from framework auto-import conventions.
    #[must_use]
    pub const fn is_synthetic_auto_import(&self) -> bool {
        matches!(self, Self::SyntheticAutoImport(_))
    }

    /// Return whether this edge originated from CommonJS `require()`.
    #[must_use]
    pub const fn is_commonjs_require(&self) -> bool {
        matches!(
            self,
            Self::CommonJsInternalModule(_)
                | Self::CommonJsInternalPackageModule { .. }
                | Self::CommonJsNpmPackage(_)
        )
    }

    /// Return whether this target is an unresolved bare package edge.
    #[must_use]
    pub const fn is_bare_package(&self) -> bool {
        matches!(
            self,
            Self::NpmPackage(_) | Self::CommonJsNpmPackage(_) | Self::BuildTimeNpmPackage(_)
        )
    }

    /// Return whether this target is a build-time-only bare package edge.
    #[must_use]
    pub(crate) const fn is_build_time_package(&self) -> bool {
        matches!(self, Self::BuildTimeNpmPackage(_))
    }

    /// Retain CommonJS provenance on targets that can participate in upgrades.
    #[must_use]
    pub(crate) fn into_commonjs_require(self) -> Self {
        match self {
            Self::InternalModule(file_id) => Self::CommonJsInternalModule(file_id),
            Self::InternalPackageModule {
                file_id,
                package_name,
            } => Self::CommonJsInternalPackageModule {
                file_id,
                package_name,
            },
            Self::NpmPackage(package_name) => Self::CommonJsNpmPackage(package_name),
            other => other,
        }
    }

    /// Return the package name that should receive dependency usage credit.
    #[must_use]
    pub fn package_usage_name(&self) -> Option<&str> {
        match self {
            Self::InternalPackageModule { package_name, .. }
            | Self::CommonJsInternalPackageModule { package_name, .. }
            | Self::NpmPackage(package_name)
            | Self::CommonJsNpmPackage(package_name)
            | Self::BuildTimeNpmPackage(package_name) => Some(package_name),
            Self::InternalModule(_)
            | Self::CommonJsInternalModule(_)
            | Self::SyntheticAutoImport(_)
            | Self::ExternalFile(_)
            | Self::Unresolvable(_) => None,
        }
    }
}

/// Resolver output for one extracted project.
#[derive(Debug, Default)]
pub struct ResolvedProject {
    /// Modules with every ordinary import and re-export resolved.
    pub modules: Vec<ResolvedModule>,
    /// Proven test-time replacements whose targets resolve inside the project.
    pub replaced_module_targets: Vec<ResolvedReplacedModuleTarget>,
    /// Deterministic work counts of the resolution that built this project.
    /// Zero for a project restored from the graph cache.
    pub work: super::ResolveWork,
    /// The paths below the root that the resolution checked and did not
    /// find. A file that appears at one of them can change a resolution, so
    /// the graph cache stores them (see [`crate::missed_probes`]).
    pub missed_probes: crate::missed_probes::MissedProbes,
    /// The package manifests below `node_modules` that the resolution read,
    /// sorted. A path above the root has `../` steps. The graph cache keys
    /// the versions of the Bun installs among them (see
    /// [`crate::installed_versions`]). A project restored from the graph
    /// cache holds the list of the run that resolved the imports.
    pub package_manifests: Vec<String>,
    /// The errors of the tsconfig files that did not load, sorted. The graph
    /// cache stores them, so a run that restores this project logs them too.
    pub tsconfig_errors: Vec<String>,
    /// The tsconfig files that the resolver read, and the package manifests
    /// that select the config of an `extends`. A run writes no graph cache
    /// when the cache key does not cover one of these paths. Empty for a
    /// project restored from the graph cache.
    pub tsconfig_reads: Vec<PathBuf>,
}

impl ResolvedProject {
    /// Log one warning for each tsconfig file that did not load.
    ///
    /// The resolver finds the errors on pool threads, where the log settings
    /// of the calling thread do not apply. So call this on the thread of the
    /// analysis: a scan that must stay silent then stays silent.
    pub fn log_tsconfig_errors(&self) {
        for error in &self.tsconfig_errors {
            tracing::warn!(
                target: fallow_types::ANALYSIS_DIAGNOSTIC_LOG_TARGET,
                "tsconfig chain not fully loaded: {error}. Falling back to resolver-less \
                 resolution for the affected files. Relative imports, bare imports, and path \
                 aliases declared in a discovered root or workspace tsconfig still resolve (fallow \
                 applies those project-wide), so this is usually harmless and is common when \
                 analyzing before dependencies are installed. Only aliases declared solely in the \
                 unreadable inherited config are affected: if imports look misreported, install \
                 dependencies so the referenced config resolves, or fix the extends/references \
                 chain."
            );
        }
    }
}

/// One project-internal module replacement resolved from its declaring source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedReplacedModuleTarget {
    /// File that declares the replacement fact.
    pub source_file: FileId,
    /// Project file replaced for this source's test-root traversal.
    pub target_file: FileId,
}

/// A resolved import with its target.
#[derive(Debug, Clone)]
pub struct ResolvedImport {
    /// The original import information.
    pub info: fallow_types::extract::ImportInfo,
    /// Where the import resolved to.
    pub target: ResolveResult,
}

/// A resolved re-export with its target.
#[derive(Debug, Clone)]
pub struct ResolvedReExport {
    /// The original re-export information.
    pub info: fallow_types::extract::ReExportInfo,
    /// Where the re-export source resolved to.
    pub target: ResolveResult,
}

/// Any source-bearing module edge that resolves one literal specifier.
pub enum ResolvedSourceEdge<'a> {
    /// Static or literal dynamic import edge.
    Import(&'a ResolvedImport),
    /// Re-export source edge.
    ReExport(&'a ResolvedReExport),
}

impl<'a> ResolvedSourceEdge<'a> {
    /// Return the original source specifier.
    #[must_use]
    pub fn source_specifier(&self) -> &'a str {
        match self {
            Self::Import(import) => &import.info.source,
            Self::ReExport(re_export) => &re_export.info.source,
        }
    }

    /// Return the resolved target.
    #[must_use]
    pub const fn target(&self) -> &'a ResolveResult {
        match self {
            Self::Import(import) => &import.target,
            Self::ReExport(re_export) => &re_export.target,
        }
    }

    /// Return whether this edge is type-only.
    #[must_use]
    pub const fn is_type_only(&self) -> bool {
        match self {
            Self::Import(import) => import.info.is_type_only,
            Self::ReExport(re_export) => re_export.info.is_type_only,
        }
    }

    /// Return whether this edge came from a JSDoc type comment.
    #[must_use]
    pub const fn is_jsdoc(&self) -> bool {
        match self {
            Self::Import(import) => import.info.is_jsdoc(),
            Self::ReExport(_) => false,
        }
    }

    /// Return the span of the full import or re-export declaration.
    #[must_use]
    pub const fn span(&self) -> oxc_span::Span {
        match self {
            Self::Import(import) => import.info.span,
            Self::ReExport(re_export) => re_export.info.span,
        }
    }

    /// Return the source literal span when the extractor has one.
    #[must_use]
    pub const fn source_span(&self) -> oxc_span::Span {
        match self {
            Self::Import(import) => import.info.source_span,
            Self::ReExport(re_export) => re_export.info.source_span,
        }
    }

    /// Return the span of the enclosing statement.
    ///
    /// Imports do not record a statement span, so their per-binding
    /// declaration span is the closest available statement anchor.
    #[must_use]
    pub const fn statement_span(&self) -> oxc_span::Span {
        match self {
            Self::Import(import) => import.info.span,
            Self::ReExport(re_export) => re_export.info.statement_span,
        }
    }
}

/// Fully resolved module with all imports mapped to targets.
///
/// The `Arc<[T]>` fields are refcounted views of the same allocations owned by
/// the source [`fallow_types::extract::ModuleInfo`], not copies; see the note
/// on that struct.
#[derive(Debug, Clone)]
pub struct ResolvedModule {
    /// Unique file identifier.
    pub file_id: FileId,
    /// Absolute path to the module file.
    pub path: PathBuf,
    /// All export declarations in this module.
    pub exports: Arc<[fallow_types::extract::ExportInfo]>,
    /// All re-exports with resolved targets.
    pub re_exports: Vec<ResolvedReExport>,
    /// All static imports with resolved targets.
    pub resolved_imports: Vec<ResolvedImport>,
    /// All dynamic imports with resolved targets.
    pub resolved_dynamic_imports: Vec<ResolvedImport>,
    /// The module augmentations (`declare module "x" { ... }`) with resolved
    /// targets: one type-only named import for each top-level name that the
    /// augmentation declares, or one type-only side-effect import when it
    /// declares none. Proof producer rules read them. An augmentation of a
    /// project file becomes a type-only graph edge that credits the merged
    /// exports.
    pub resolved_augmentations: Vec<ResolvedImport>,
    /// Dynamic import patterns and their matched target files.
    pub resolved_dynamic_patterns: Vec<(fallow_types::extract::DynamicImportPattern, Vec<FileId>)>,
    /// Static member accesses (e.g., `Status.Active`).
    pub member_accesses: Arc<[fallow_types::extract::MemberAccess]>,
    /// Typed semantic facts produced by extraction for cross-layer analysis.
    pub semantic_facts: Arc<[fallow_types::extract::SemanticFact]>,
    /// Identifiers used as whole objects (Object.values, for..in, spread, etc.).
    pub whole_object_uses: Arc<[String]>,
    /// Whether this module uses `CommonJS` exports.
    pub has_cjs_exports: bool,
    /// Whether this module declares at least one Angular `@Component({
    /// templateUrl: ... })` decorator. Mirrors `ModuleInfo.has_angular_component_template_url`;
    /// see that field for the contract this gate enforces.
    pub has_angular_component_template_url: bool,
    /// Local names of import bindings that are never referenced in this file.
    pub unused_import_bindings: FxHashSet<String>,
    /// Local import bindings referenced from type positions.
    pub type_referenced_import_bindings: Vec<String>,
    /// Local import bindings referenced from runtime/value positions.
    pub value_referenced_import_bindings: Vec<String>,
    /// Namespace-import aliases re-exported through an object literal.
    /// See `fallow_types::extract::NamespaceObjectAlias` for the shape.
    pub namespace_object_aliases: Vec<fallow_types::extract::NamespaceObjectAlias>,
    /// Exported free-function factories that provably return one class instance.
    /// See `fallow_types::extract::FactoryReturnExport` and issue #1441 (Part A).
    pub exported_factory_returns: Arc<[fallow_types::extract::FactoryReturnExport]>,
    /// Object-literal factory-return shapes (`export function createUi() {
    /// return { orders: factory.ordersPage } }`), threaded from `ModuleInfo` for
    /// the analyze-layer member-crediting join. See issue #1858.
    pub exported_factory_return_object_shapes:
        Arc<[fallow_types::extract::FactoryReturnObjectShapeExport]>,
    /// Named-type property types declared by this module's top-level interfaces
    /// and type-literal aliases. See `fallow_types::extract::TypeMemberTypeEntry`
    /// and issue #1785.
    pub type_member_types: Arc<[fallow_types::extract::TypeMemberTypeEntry]>,
    /// Unresolved specifiers with known missing target paths, in specifier
    /// order: a bare specifier whose package `exports` entry names only paths
    /// that do not exist, or a specifier that a path alias substitutes. The
    /// resolver records the paths so that the unresolved-import check can test
    /// them against the ignore rules of the repository. No edge points at
    /// these paths.
    pub missing_export_targets: Vec<MissingExportTarget>,
    /// Spans of the import and `export ... from` statements of this module
    /// that span more than one line, sorted by start and without duplicates.
    /// A finding on a binding inside such a statement anchors on the
    /// statement start, so a suppression comment above the statement covers
    /// it (issue #5831). A one-line statement keeps the binding position.
    pub multiline_statement_spans: Box<[oxc_span::Span]>,
}

/// Collect the spans of the import and `export ... from` statements of
/// `module` that span more than one line. The line offsets of the module
/// decide the lines.
#[must_use]
pub fn multiline_statement_spans(
    module: &fallow_types::extract::ModuleInfo,
) -> Box<[oxc_span::Span]> {
    let line_of = |offset: u32| {
        fallow_types::extract::byte_offset_to_line_col(&module.line_offsets, offset).0
    };
    let mut spans: Vec<oxc_span::Span> = module
        .imports
        .iter()
        .map(|import| import.statement_span)
        .chain(module.re_exports.iter().map(|re| re.statement_span))
        .filter(|span| !span.is_empty() && line_of(span.start) != line_of(span.end - 1))
        .collect();
    spans.sort_unstable_by_key(|span| (span.start, span.end));
    spans.dedup();
    spans.into_boxed_slice()
}

/// A plugin path alias that applies only to the files of one workspace package.
///
/// A framework alias such as SvelteKit `$lib` or Nuxt `~/` maps to a directory
/// of the package that owns the framework config. Two packages can declare the
/// same prefix, so the resolver must apply an alias only to an importing file
/// inside the package that declared it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ScopedPathAlias {
    /// The workspace root, relative to the project root. A workspace outside
    /// the project tree keeps its absolute path.
    pub scope: String,
    /// The import prefix, for example `$lib/`. A trailing `$`, as in `react$`,
    /// marks an exact key.
    pub prefix: String,
    /// The replacement path, relative to the project root, or a package
    /// specifier from [`super::package_alias_replacement`].
    pub replacement: String,
    /// The wider scope that also holds a copy of this alias, for shared source
    /// files that the package bundles. The empty scope is the project root, and
    /// its copy is in the project-wide `path_aliases`. `None` when only the
    /// files inside `scope` use the alias.
    pub fallback_scope: Option<String>,
}

/// A wildcard alias mapping from a plugin config, such as Next.js
/// `turbopack.resolveAlias` (`"foo/*": "./stubs/*"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WildcardAlias {
    /// Workspace root relative to the project root, or empty for root scope.
    pub scope: String,
    /// Literal prefix before `*` in the alias key (e.g. `foo/`).
    pub find_prefix: String,
    /// Literal suffix after `*` in the alias key (e.g. `""` or `.js`).
    pub find_suffix: String,
    /// Root-relative target prefix before `*` (e.g. `stubs/`).
    pub target_prefix: String,
    /// Target suffix after `*` (e.g. `""` or `.ts`).
    pub target_suffix: String,
}

/// The missing paths that the `exports` map of a project package names for
/// one unresolved bare specifier.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MissingExportTarget {
    /// The import specifier, for example `store/enums`.
    pub specifier: String,
    /// The absolute paths that the matched `exports` entry names.
    pub paths: Vec<PathBuf>,
}

impl Default for ResolvedModule {
    fn default() -> Self {
        Self {
            file_id: FileId(0),
            path: PathBuf::new(),
            exports: Arc::default(),
            re_exports: vec![],
            resolved_imports: vec![],
            resolved_dynamic_imports: vec![],
            resolved_augmentations: vec![],
            resolved_dynamic_patterns: vec![],
            member_accesses: Arc::default(),
            semantic_facts: Arc::default(),
            whole_object_uses: Arc::default(),
            has_cjs_exports: false,
            has_angular_component_template_url: false,
            unused_import_bindings: FxHashSet::default(),
            type_referenced_import_bindings: vec![],
            value_referenced_import_bindings: vec![],
            namespace_object_aliases: vec![],
            exported_factory_returns: Arc::default(),
            exported_factory_return_object_shapes: Arc::default(),
            type_member_types: Arc::default(),
            missing_export_targets: vec![],
            multiline_statement_spans: Box::default(),
        }
    }
}

impl ResolvedModule {
    /// Iterate over all concrete resolved imports in source order buckets.
    ///
    /// Includes static `import`/`require` edges and literal dynamic `import()`
    /// edges. Dynamic import patterns are intentionally excluded because they
    /// resolve to sets of files rather than single import specifiers.
    pub fn all_resolved_imports(&self) -> impl Iterator<Item = &ResolvedImport> {
        self.resolved_imports
            .iter()
            .chain(self.resolved_dynamic_imports.iter())
    }

    /// Iterate over every literal source edge that has one resolved target.
    ///
    /// Includes static imports, literal dynamic imports, and re-export sources.
    /// Dynamic import patterns are excluded because they resolve to sets of
    /// files rather than single import specifiers.
    pub fn all_resolved_source_edges(&self) -> impl Iterator<Item = ResolvedSourceEdge<'_>> {
        self.resolved_imports
            .iter()
            .map(ResolvedSourceEdge::Import)
            .chain(
                self.resolved_dynamic_imports
                    .iter()
                    .map(ResolvedSourceEdge::Import),
            )
            .chain(self.re_exports.iter().map(ResolvedSourceEdge::ReExport))
    }
}

/// Shared context for resolving import specifiers.
///
/// Groups the immutable lookup tables and caches that are shared across all
/// `resolve_specifier` calls within a single `resolve_all_imports` invocation.
pub(super) struct ResolveContext<'a> {
    /// The oxc_resolver instance (configured once, shared across threads).
    pub resolver: &'a Resolver,
    /// Script and JSON extension inference, with explicit asset targets intact.
    /// Shares the broad resolver's filesystem and PnP cache.
    pub script_resolver: &'a Resolver,
    /// The resolvers of stylesheet imports, with the `style` and `sass`
    /// conditions of package.json.
    pub(super) style_resolvers: &'a StyleResolvers,
    /// The stylesheets of the project.
    pub(super) stylesheet_ids: &'a StylesheetIds,
    /// Ordered extension list used by the resolver.
    pub extensions: &'a [String],
    /// Canonical path → FileId lookup (raw paths when root is canonical).
    pub path_to_id: &'a FxHashMap<&'a Path, FileId>,
    /// Raw (non-canonical) path → FileId lookup.
    pub raw_path_to_id: &'a FxHashMap<&'a Path, FileId>,
    /// Workspace name → canonical root path.
    pub workspace_roots: &'a FxHashMap<&'a str, &'a Path>,
    /// Package manifests for the root package and workspace packages.
    pub package_manifests: &'a super::package_manifests::PackageManifests,
    /// Whether any package scope declared a Deno import map; false skips map
    /// lookup per import.
    pub has_deno_import_maps: bool,
    /// Ordered package condition names matching the resolver configuration.
    pub condition_names: &'a [String],
    /// Plugin-provided path aliases (prefix, replacement). A prefix that ends in
    /// `$`, such as `react$`, matches only the exact specifier. A replacement
    /// is a path, or a package specifier from
    /// [`super::package_alias_replacement`].
    pub path_aliases: &'a [(String, String)],
    /// Plugin-provided path aliases that apply only inside one workspace.
    pub scoped_path_aliases: &'a super::scoped_aliases::ScopedAliases<'a>,
    /// Absolute directories to search when resolving bare SCSS/Sass
    /// `@import` / `@use` specifiers. Populated from Angular's
    /// `stylePreprocessorOptions.includePaths` and equivalent settings.
    pub scss_include_paths: &'a [PathBuf],
    /// The Sass load paths of the bundler configs.
    pub style_load_paths: &'a [super::StyleLoadPaths],
    /// Static directory URL mappings from framework config.
    /// Each tuple is `(absolute_source_dir, normalized_url_mount)`.
    pub static_dir_mappings: &'a [(PathBuf, String)],
    /// Mounts a framework serves for the whole project, reachable from any HTML
    /// document, unlike `static_dir_mappings`, which stays scoped to the tool
    /// whose config declared it.
    pub framework_static_dir_mappings: &'a [(PathBuf, String)],
    /// Project root directory.
    pub root: &'a Path,
    /// Lazy canonical path → FileId fallback for intra-project symlinks.
    /// Only initialized on first miss when root is canonical. `None` when
    /// path_to_id already uses canonical paths (root is not canonical).
    pub canonical_fallback: Option<&'a CanonicalFallback<'a>>,
    /// The distinct errors of the tsconfig files that did not load, from all
    /// parallel resolver threads. See [`ResolvedProject::tsconfig_errors`].
    pub tsconfig_errors: &'a Mutex<FxHashSet<String>>,
    /// Per-analysis cache for local tsconfig discovery and JSON parsing.
    /// Import resolution calls these fallbacks for every unresolved or
    /// tsconfig-poisoned specifier, so keeping it session-local avoids
    /// repeated filesystem work without risking stale data across runs.
    pub tsconfig_cache: &'a TsconfigCache,
    /// Per-analysis cache of `dunce::canonicalize` results keyed by resolved
    /// path. Every import resolving to a `node_modules` / output-dir / symlinked
    /// target is realpath'd during classification, and the same package path is
    /// re-canonicalized for every file that imports the package. The result is a
    /// pure function of the path's on-disk state (constant within a run), so the
    /// cache is session-local for watch-mode safety.
    pub canonicalize_cache: &'a CanonicalizeCache,
}

/// Session-local cache of `dunce::canonicalize` results keyed by input path.
///
/// Inside an audit base snapshot, a canonical path that escaped through an
/// overlay symlink (such as a linked ignored build output `dist/` or
/// `node_modules/`) is mapped back to its snapshot-local path so output-to-source
/// resolution and package ownership match the head pass.
#[derive(Default)]
pub(super) struct CanonicalizeCache {
    map: DashMap<PathBuf, Option<PathBuf>, FxBuildHasher>,
    dirs: fallow_io::canonical_cache::CanonicalDirCache,
    snapshot: Option<(PathBuf, Arc<fallow_io::snapshot_checkout::SnapshotCheckout>)>,
}

impl CanonicalizeCache {
    /// Create a cache bound to `root`. When `root` is inside a registered
    /// audit base snapshot, resolved checkout paths are mapped back into the
    /// snapshot.
    pub fn for_root(root: &Path) -> Self {
        Self {
            snapshot: fallow_io::snapshot_checkout::snapshot_checkout_arc(root),
            ..Self::default()
        }
    }

    /// Return the cached `dunce::canonicalize(path)` outcome, computing it on
    /// first miss. `None` (a path that fails to canonicalize) is cached too so a
    /// repeated probe of the same missing path does not re-issue the syscall.
    pub fn get(&self, path: &Path) -> Option<PathBuf> {
        if let Some(value) = self.map.get(path) {
            return value.clone();
        }
        let value = crate::read_trace::canonicalize_probe_with_cache(path, Some(&self.dirs))
            .ok()
            .map(|canonical| {
                if let Some((snapshot_top, relation)) = &self.snapshot
                    && let Some(mapped) = relation.map_checkout_path(snapshot_top, &canonical)
                {
                    mapped
                } else {
                    canonical
                }
            });
        self.map.insert(path.to_path_buf(), value.clone());
        value
    }

    /// Number of distinct paths this cache canonicalized. Two threads that
    /// miss the same path at once can both call the filesystem, so this is the
    /// work the run needs, not an exact syscall count.
    pub fn distinct_paths(&self) -> usize {
        self.map.len()
    }
}

/// Result of looking up a directory in [`TsconfigCache::nearest`].
pub(super) enum NearestTsconfig {
    /// This directory has not been probed yet.
    Unknown,
    /// This directory was probed; `Some(path)` is the nearest
    /// `tsconfig.json` or `jsconfig.json`.
    Found(Option<PathBuf>),
}

/// Session-local cache for tsconfig helper lookups used during import resolution.
#[derive(Default)]
pub(super) struct TsconfigCache {
    json: DashMap<PathBuf, Option<Arc<Value>>, FxBuildHasher>,
    chains: DashMap<PathBuf, Arc<[PathBuf]>, FxBuildHasher>,
    merged: DashMap<PathBuf, Option<Arc<MergedTsconfig>>, FxBuildHasher>,
    output_maps: DashMap<PathBuf, Arc<TsconfigOutputMap>, FxBuildHasher>,
    scopes:
        DashMap<PathBuf, Option<Arc<super::tsconfig_scope::CompiledTsconfigScope>>, FxBuildHasher>,
    references: DashMap<PathBuf, Arc<[PathBuf]>, FxBuildHasher>,
    nearest: DashMap<PathBuf, Option<PathBuf>, FxBuildHasher>,
    lookups: DashMap<PathBuf, super::file_attempt::ConfigLookup, FxBuildHasher>,
}

impl TsconfigCache {
    /// Return a cached parsed tsconfig JSON value, loading it on first miss.
    ///
    /// Handing back an [`Arc`] rather than a clone matters: a tsconfig chain is
    /// walked several times per import specifier, and deep-copying every parsed
    /// document on each hop dominated resolution on large project-reference
    /// graphs.
    pub fn json(
        &self,
        path: &Path,
        load: impl FnOnce(&Path) -> Option<Value>,
    ) -> Option<Arc<Value>> {
        if let Some(value) = self.json.get(path) {
            return value.clone();
        }

        let value = load(path).map(Arc::new);
        self.json.insert(path.to_path_buf(), value.clone());
        value
    }

    /// Return the merged settings of a tsconfig and its `extends` chain,
    /// reading them through `load` on first miss.
    pub fn merged(&self, path: &Path, load: &SourceLoader<'_>) -> Option<Arc<MergedTsconfig>> {
        if let Some(merged) = self.merged.get(path) {
            return merged.clone();
        }
        let merged = MergedTsconfig::read_with_loader(path, load).map(Arc::new);
        self.merged.insert(path.to_path_buf(), merged.clone());
        merged
    }

    /// Return the cached scope matcher for a normalized tsconfig path.
    pub fn scope(
        &self,
        normalized_path: &Path,
        build: impl FnOnce() -> Option<Arc<super::tsconfig_scope::CompiledTsconfigScope>>,
    ) -> Option<Arc<super::tsconfig_scope::CompiledTsconfigScope>> {
        if let Some(scope) = self.scopes.get(normalized_path) {
            return scope.clone();
        }
        let scope = build();
        self.scopes
            .insert(normalized_path.to_path_buf(), scope.clone());
        scope
    }

    /// Return the cached reference paths that exist for a tsconfig.
    pub fn references(
        &self,
        tsconfig_path: &Path,
        build: impl FnOnce() -> Vec<PathBuf>,
    ) -> Arc<[PathBuf]> {
        if let Some(refs) = self.references.get(tsconfig_path) {
            return Arc::clone(&refs);
        }
        let refs: Arc<[PathBuf]> = build().into();
        self.references
            .insert(tsconfig_path.to_path_buf(), Arc::clone(&refs));
        refs
    }

    /// Return the cached nearest `tsconfig.json` for a directory.
    #[cfg(test)]
    pub fn nearest(&self, dir: &Path, find: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
        if let Some(entry) = self.nearest.get(dir) {
            return entry.clone();
        }
        let found = find();
        self.nearest.insert(dir.to_path_buf(), found.clone());
        found
    }

    /// Look up a cached nearest config entry for `dir`.
    pub fn get_nearest(&self, dir: &Path) -> NearestTsconfig {
        match self.nearest.get(dir) {
            Some(entry) => NearestTsconfig::Found(entry.clone()),
            None => NearestTsconfig::Unknown,
        }
    }

    /// Cache the nearest config for `dir`.
    pub fn insert_nearest(&self, dir: &Path, found: Option<PathBuf>) {
        self.nearest.insert(dir.to_path_buf(), found);
    }

    /// Return how to look up the config of a source file, deciding it on first
    /// miss.
    pub fn lookup(
        &self,
        from_file: &Path,
        find: impl FnOnce() -> super::file_attempt::ConfigLookup,
    ) -> super::file_attempt::ConfigLookup {
        if let Some(lookup) = self.lookups.get(from_file) {
            return lookup.clone();
        }
        let lookup = find();
        self.lookups.insert(from_file.to_path_buf(), lookup.clone());
        lookup
    }

    /// Return the cached tsconfig chain for a source file, if one exists.
    pub fn chain(&self, from_file: &Path) -> Option<Arc<[PathBuf]>> {
        self.chains.get(from_file).map(|entry| Arc::clone(&entry))
    }

    /// Store the computed tsconfig chain for a source file.
    pub fn store_chain(&self, from_file: &Path, chain: Arc<[PathBuf]>) {
        self.chains.insert(from_file.to_path_buf(), chain);
    }

    /// Return the output-to-source map of a package root, building it on
    /// first miss. Each package root reads its tsconfig files once per run.
    pub fn output_map(&self, package_root: &Path) -> Arc<TsconfigOutputMap> {
        if let Some(map) = self.output_maps.get(package_root) {
            return Arc::clone(&map);
        }
        let map = Arc::new(TsconfigOutputMap::from_project(package_root));
        self.output_maps
            .insert(package_root.to_path_buf(), Arc::clone(&map));
        map
    }
}

/// Package manifest data used by source fallbacks.
#[derive(Debug, Clone)]
pub(super) struct PackageManifestInfo {
    /// Package root path as discovered from the workspace tree.
    pub root: PathBuf,
    /// Canonical package root path for node_modules symlink comparisons.
    pub canonical_root: PathBuf,
    /// Parsed package name.
    pub name: Option<String>,
    /// Parsed package.json fields.
    pub package_json: fallow_config::PackageJson,
    /// Effective Deno import map for this package scope.
    pub deno_import_map: Vec<DenoImportMapEntry>,
}

/// One effective Deno import-map entry with the directory that declared it.
#[derive(Debug, Clone)]
pub(super) struct DenoImportMapEntry {
    pub key: String,
    pub target: String,
    pub declaring_dir: PathBuf,
}

/// Thread-safe canonical path index, either precomputed from exact discovered
/// symlink targets or lazily built on first access.
pub(super) enum CanonicalFallback<'a> {
    Lazy {
        files: &'a [fallow_types::discover::DiscoveredFile],
        map: std::sync::OnceLock<FxHashMap<std::path::PathBuf, FileId>>,
    },
    Precomputed(FxHashMap<std::path::PathBuf, FileId>),
}

impl<'a> CanonicalFallback<'a> {
    pub const fn new(files: &'a [fallow_types::discover::DiscoveredFile]) -> Self {
        Self::Lazy {
            files,
            map: std::sync::OnceLock::new(),
        }
    }

    /// Build a compact lookup table directly from the `(link_path, canonical_target)`
    /// pairs recorded during discovery, avoiding a full-repository canonicalize walk.
    pub fn from_symlink_targets(
        targets: &[(std::path::PathBuf, std::path::PathBuf)],
        raw_path_to_id: &FxHashMap<&Path, FileId>,
    ) -> Option<Self> {
        let mut pairs: Vec<(FileId, &Path)> = targets
            .iter()
            .filter_map(|(link, target)| {
                raw_path_to_id
                    .get(link.as_path())
                    .map(|&id| (id, target.as_path()))
            })
            .collect();
        if pairs.is_empty() {
            return None;
        }
        // Match `canonical_file_index` tie-breaking: later `FileId` wins when
        // multiple discovered symlinks share one canonical target.
        pairs.sort_unstable_by_key(|(id, _)| id.0);
        let mut map = FxHashMap::with_capacity_and_hasher(pairs.len(), FxBuildHasher);
        for (id, target) in pairs {
            map.insert(target.to_path_buf(), id);
        }
        Some(Self::Precomputed(map))
    }

    /// Look up a canonical path, lazily building the full index on first call
    /// when symlink targets were not precomputed.
    pub fn get(&self, canonical: &Path) -> Option<FileId> {
        match self {
            Self::Precomputed(map) => map.get(canonical).copied(),
            Self::Lazy { files, map } => {
                let index = map.get_or_init(|| {
                    super::work::note_canonicalize(files.len() as u64);
                    tracing::debug!(
                        "intra-project symlinks detected, building canonical path index ({} files)",
                        files.len()
                    );
                    super::canonical_index::canonical_file_index(files)
                });
                index.get(canonical).copied()
            }
        }
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;
    use fallow_types::discover::DiscoveredFile;

    #[test]
    fn canonical_fallback_returns_none_for_empty_files() {
        let files: Vec<DiscoveredFile> = vec![];
        let fallback = CanonicalFallback::new(&files);
        assert!(fallback.get(Path::new("/nonexistent")).is_none());
    }

    #[test]
    fn from_symlink_targets_breaks_ties_by_latest_file_id_and_skips_dropped_links() {
        let link_a = PathBuf::from("/repo/src/a.ts");
        let link_b = PathBuf::from("/repo/src/b.ts");
        let dropped = PathBuf::from("/repo/src/big.ts");
        let shared_target = PathBuf::from("/repo/real/shared.ts");
        let dropped_target = PathBuf::from("/repo/real/big.ts");

        let mut raw_path_to_id: FxHashMap<&Path, FileId> = FxHashMap::default();
        raw_path_to_id.insert(link_a.as_path(), FileId(3));
        raw_path_to_id.insert(link_b.as_path(), FileId(7));

        // Reverse order in targets must still pick FileId(7), matching `canonical_file_index`.
        let fallback = CanonicalFallback::from_symlink_targets(
            &[
                (link_b.clone(), shared_target.clone()),
                (link_a.clone(), shared_target.clone()),
                (dropped.clone(), dropped_target.clone()),
            ],
            &raw_path_to_id,
        )
        .expect("non-empty fallback");
        assert_eq!(fallback.get(&shared_target), Some(FileId(7)));
        assert_eq!(fallback.get(&dropped_target), None);

        // When every recorded symlink was dropped by size/minification filters, return None.
        assert!(
            CanonicalFallback::from_symlink_targets(&[(dropped, dropped_target)], &raw_path_to_id)
                .is_none()
        );
    }

    #[test]
    fn canonical_fallback_finds_existing_file() {
        let temp = std::env::temp_dir().join("fallow-test-canonical-fallback");
        let _ = std::fs::create_dir_all(&temp);
        let test_file = temp.join("test.ts");
        std::fs::write(&test_file, "").unwrap();

        let files = vec![DiscoveredFile {
            id: FileId(42),
            path: test_file.clone(),
            size_bytes: 0,
        }];
        let fallback = CanonicalFallback::new(&files);

        let canonical = dunce::canonicalize(&test_file).unwrap();
        assert_eq!(fallback.get(&canonical), Some(FileId(42)));

        assert_eq!(fallback.get(&canonical), Some(FileId(42)));

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn canonical_fallback_returns_none_for_missing_path() {
        let temp = std::env::temp_dir().join("fallow-test-canonical-miss");
        let _ = std::fs::create_dir_all(&temp);
        let test_file = temp.join("exists.ts");
        std::fs::write(&test_file, "").unwrap();

        let files = vec![DiscoveredFile {
            id: FileId(1),
            path: test_file,
            size_bytes: 0,
        }];
        let fallback = CanonicalFallback::new(&files);
        assert!(fallback.get(Path::new("/nonexistent/file.ts")).is_none());

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn tsconfig_cache_loads_once_and_shares_the_parsed_document() {
        let cache = TsconfigCache::default();
        let path = Path::new("/project/tsconfig.json");
        let loads = std::sync::atomic::AtomicUsize::new(0);
        let load = |_: &Path| {
            loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(serde_json::json!({ "compilerOptions": {} }))
        };

        let first = cache.json(path, load).unwrap();
        let second = cache.json(path, load).unwrap();

        assert_eq!(loads.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(
            Arc::ptr_eq(&first, &second),
            "repeat reads must share one allocation rather than deep-copy"
        );
    }

    /// An unreadable tsconfig is cached as a miss so the read is not retried.
    #[test]
    fn tsconfig_cache_caches_a_failed_load() {
        let cache = TsconfigCache::default();
        let path = Path::new("/project/missing.json");
        let loads = std::sync::atomic::AtomicUsize::new(0);
        let load = |_: &Path| {
            loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            None
        };

        assert!(cache.json(path, load).is_none());
        assert!(cache.json(path, load).is_none());
        assert_eq!(loads.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn tsconfig_cache_round_trips_a_chain() {
        let cache = TsconfigCache::default();
        let from_file = Path::new("/project/src/index.ts");
        assert!(cache.chain(from_file).is_none());

        let chain: Arc<[PathBuf]> = vec![PathBuf::from("/project/tsconfig.json")].into();
        cache.store_chain(from_file, Arc::clone(&chain));

        assert!(Arc::ptr_eq(&cache.chain(from_file).unwrap(), &chain));
    }

    #[test]
    fn tsconfig_cache_caches_references_and_nearest_once() {
        let cache = TsconfigCache::default();
        let tsconfig = Path::new("/project/tsconfig.json");
        let ref_builds = std::sync::atomic::AtomicUsize::new(0);
        let first_refs = cache.references(tsconfig, || {
            ref_builds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            vec![PathBuf::from("/project/packages/a/tsconfig.json")]
        });
        let second_refs = cache.references(tsconfig, || {
            ref_builds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Vec::new()
        });
        assert_eq!(ref_builds.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(Arc::ptr_eq(&first_refs, &second_refs));

        let dir = Path::new("/project/src");
        let nearest_calls = std::sync::atomic::AtomicUsize::new(0);
        assert_eq!(
            cache.nearest(dir, || {
                nearest_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Some(tsconfig.to_path_buf())
            }),
            Some(tsconfig.to_path_buf())
        );
        assert_eq!(
            cache.nearest(dir, || {
                nearest_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                None
            }),
            Some(tsconfig.to_path_buf())
        );
        assert_eq!(nearest_calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        let missing_dir = Path::new("/project/none");
        let miss_calls = std::sync::atomic::AtomicUsize::new(0);
        assert_eq!(
            cache.nearest(missing_dir, || {
                miss_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                None
            }),
            None
        );
        assert_eq!(
            cache.nearest(missing_dir, || {
                miss_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Some(tsconfig.to_path_buf())
            }),
            None
        );
        assert_eq!(miss_calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        let scope_misses = std::sync::atomic::AtomicUsize::new(0);
        assert!(
            cache
                .scope(tsconfig, || {
                    scope_misses.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    None
                })
                .is_none()
        );
        assert!(
            cache
                .scope(tsconfig, || {
                    scope_misses.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    None
                })
                .is_none()
        );
        assert_eq!(scope_misses.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// Both caches are read concurrently by rayon workers during resolution.
    #[test]
    fn tsconfig_cache_is_consistent_under_concurrent_access() {
        const THREADS: usize = 8;
        const PATHS: usize = 32;

        let cache = TsconfigCache::default();
        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    for index in 0..PATHS {
                        let path = PathBuf::from(format!("/project/{index}/tsconfig.json"));
                        let json = cache
                            .json(&path, |_| Some(serde_json::json!({ "index": index })))
                            .unwrap();
                        assert_eq!(json["index"], index);
                    }
                });
            }
        });
    }

    #[test]
    fn canonicalize_cache_returns_the_same_result_on_repeat_lookups() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let file = temp.path().join("file.ts");
        std::fs::write(&file, "").unwrap();

        let cache = CanonicalizeCache::default();
        let expected = dunce::canonicalize(&file).ok();
        assert_eq!(cache.get(&file), expected);
        assert_eq!(cache.get(&file), expected);
        assert!(cache.get(&temp.path().join("missing.ts")).is_none());
    }

    #[test]
    fn commonjs_provenance_wraps_internal_and_bare_package_targets() {
        assert!(matches!(
            ResolveResult::InternalModule(FileId(4)).into_commonjs_require(),
            ResolveResult::CommonJsInternalModule(FileId(4))
        ));
        assert!(matches!(
            ResolveResult::InternalPackageModule {
                file_id: FileId(5),
                package_name: "pkg".to_string(),
            }
            .into_commonjs_require(),
            ResolveResult::CommonJsInternalPackageModule {
                file_id: FileId(5),
                package_name,
            } if package_name == "pkg"
        ));
        assert!(matches!(
            ResolveResult::NpmPackage("pkg".to_string()).into_commonjs_require(),
            ResolveResult::CommonJsNpmPackage(package_name) if package_name == "pkg"
        ));
    }
}

/// Known output directory names that may appear in exports map targets.
/// When an exports map points to `./dist/utils.js`, we try replacing these
/// prefixes with `src/` (the conventional source directory) to find the tracked
/// source file.
pub const OUTPUT_DIRS: &[&str] = &["dist", "build", "out", "esm", "cjs"];

/// Output directory names that map to `src/` only when the target is absent.
///
/// Many TypeScript libraries build `src/` into `lib/`, but older packages keep
/// hand-written source in `lib/`. Thus `lib` maps to `src/` only when the
/// `lib/` target is absent from the analyzed file set (for example in a fresh
/// clone before the build, or a gitignored build), and only for package
/// manifest targets. A `lib/` file in the file set always wins, and generic
/// relative imports never use this list.
pub const MISSING_ONLY_OUTPUT_DIRS: &[&str] = &["lib"];

/// Source extensions to try when mapping a built output file back to source.
pub const SOURCE_EXTS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// React Native platform extension prefixes.
/// Metro resolves platform-specific files (e.g., `./foo` -> `./foo.web.tsx` on web).
pub const RN_PLATFORM_PREFIXES: &[&str] = &[".web", ".ios", ".android", ".native"];
