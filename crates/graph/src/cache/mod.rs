//! Persisted graph-cache identity contracts and on-disk store.
//!
//! The manifest types here define the invalidation surface a persisted graph
//! cache must satisfy before a cached graph can be trusted. Exact manifest hits
//! can reuse a previously-built `ModuleGraph`; stable-key resolver hits can
//! reuse resolver output and rebuild the graph with current `FileId`s.

use std::sync::Arc;

use std::path::{Path, PathBuf};

use fallow_types::cache_rejection::CacheRejection;
use fallow_types::discover::{DiscoveredFile, FileId, StableFileKey};
use fallow_types::extract::{ImportInfo, ReExportInfo, StyleImport, VisibilityTag};
use oxc_span::Span;

use crate::resolve::{
    MissingExportTarget, ResolveResult, ResolvedImport, ResolvedModule, ResolvedProject,
    ResolvedReExport, ResolvedReplacedModuleTarget,
};

mod resolve_hash;
#[cfg(test)]
mod source_pin;
mod store;

use resolve_hash::{NO_MODULE_RESOLVE_HASH, resolve_inputs_hash};
pub use store::{GRAPH_CACHE_FILE, GraphCacheStore};

/// Persisted graph cache schema version.
///
/// Bump this whenever the serialized shape of the persisted graph (any of the
/// graph types that derive serde for the cache, the manifest types, or the
/// store envelope) changes, so a stale `graph-cache.bin` written by an older
/// binary is rejected rather than deserialized into the wrong shape.
///
/// Bump it for import-resolution semantics changes too, not only for wire-shape
/// changes. The manifest compares this constant, the cache mode, and per-file
/// fingerprints, and carries no binary version, so a cache written before a
/// classification change replays the old classification verbatim on an
/// unmodified tree and silently hides the new behaviour. The same applies to
/// plugin config extraction, which seeds entry points and path aliases.
///
/// The `source_pin` test pins this value to a hash of the production code of
/// this crate, so a change to that code fails the test until the author
/// decides about a bump.
///
/// Never reuse a version number that a published build wrote, even from a
/// development commit. Git history and the CHANGELOG record the reason for
/// each bump.
pub const GRAPH_CACHE_VERSION: u32 = 4069;

/// Cached form of a resolved target.
///
/// Internal targets are stored by stable file key, not by `FileId`, so resolver
/// output can be reused across a future FileId assignment shift. The persisted
/// `ModuleGraph` itself is still `FileId`-keyed; callers may only trust the
/// cached graph when the manifest's `file_id` assignments match, but they may
/// remap this resolver payload and rebuild the graph.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum CachedResolveResult {
    /// Resolved to a file within the project.
    InternalModule(StableFileKey),
    /// Resolved from CommonJS to a file within the project.
    CommonJsInternalModule(StableFileKey),
    /// Resolved to a project file through a framework convention auto-import.
    SyntheticAutoImport(StableFileKey),
    /// Resolved to a workspace or self package source file.
    InternalPackageModule {
        /// Stable source file reached by the package map.
        key: StableFileKey,
        /// Package name that was used in the import specifier.
        package_name: String,
    },
    /// Resolved from CommonJS to workspace or self-package source.
    CommonJsInternalPackageModule {
        /// Stable source file reached by the package map.
        key: StableFileKey,
        /// Package name used in the require specifier.
        package_name: String,
    },
    /// Resolved to a file outside the project.
    ExternalFile(PathBuf),
    /// Bare specifier.
    NpmPackage(String),
    /// Bare specifier referenced through CommonJS `require()`.
    CommonJsNpmPackage(String),
    /// Bare specifier referenced only at build time.
    BuildTimeNpmPackage(String),
    /// Could not resolve.
    Unresolvable(String),
}

impl CachedResolveResult {
    fn from_resolve_result(
        target: &ResolveResult,
        key_by_file_id: &rustc_hash::FxHashMap<FileId, StableFileKey>,
    ) -> Option<Self> {
        Some(match target {
            ResolveResult::InternalModule(file_id) => {
                Self::InternalModule(key_by_file_id.get(file_id)?.clone())
            }
            ResolveResult::CommonJsInternalModule(file_id) => {
                Self::CommonJsInternalModule(key_by_file_id.get(file_id)?.clone())
            }
            ResolveResult::SyntheticAutoImport(file_id) => {
                Self::SyntheticAutoImport(key_by_file_id.get(file_id)?.clone())
            }
            ResolveResult::InternalPackageModule {
                file_id,
                package_name,
            } => Self::InternalPackageModule {
                key: key_by_file_id.get(file_id)?.clone(),
                package_name: package_name.clone(),
            },
            ResolveResult::CommonJsInternalPackageModule {
                file_id,
                package_name,
            } => Self::CommonJsInternalPackageModule {
                key: key_by_file_id.get(file_id)?.clone(),
                package_name: package_name.clone(),
            },
            ResolveResult::ExternalFile(path) => Self::ExternalFile(path.clone()),
            ResolveResult::NpmPackage(package_name) => Self::NpmPackage(package_name.clone()),
            ResolveResult::CommonJsNpmPackage(package_name) => {
                Self::CommonJsNpmPackage(package_name.clone())
            }
            ResolveResult::BuildTimeNpmPackage(package_name) => {
                Self::BuildTimeNpmPackage(package_name.clone())
            }
            ResolveResult::Unresolvable(specifier) => Self::Unresolvable(specifier.clone()),
        })
    }

    fn into_resolve_result(
        self,
        id_by_key: &rustc_hash::FxHashMap<StableFileKey, FileId>,
    ) -> Result<ResolveResult, CacheRestoreError> {
        Ok(match self {
            Self::InternalModule(key) => {
                ResolveResult::InternalModule(restore_file_id(id_by_key, &key)?)
            }
            Self::CommonJsInternalModule(key) => {
                ResolveResult::CommonJsInternalModule(restore_file_id(id_by_key, &key)?)
            }
            Self::SyntheticAutoImport(key) => {
                ResolveResult::SyntheticAutoImport(restore_file_id(id_by_key, &key)?)
            }
            Self::InternalPackageModule { key, package_name } => {
                ResolveResult::InternalPackageModule {
                    file_id: restore_file_id(id_by_key, &key)?,
                    package_name,
                }
            }
            Self::CommonJsInternalPackageModule { key, package_name } => {
                ResolveResult::CommonJsInternalPackageModule {
                    file_id: restore_file_id(id_by_key, &key)?,
                    package_name,
                }
            }
            Self::ExternalFile(path) => ResolveResult::ExternalFile(path),
            Self::NpmPackage(package_name) => ResolveResult::NpmPackage(package_name),
            Self::CommonJsNpmPackage(package_name) => {
                ResolveResult::CommonJsNpmPackage(package_name)
            }
            Self::BuildTimeNpmPackage(package_name) => {
                ResolveResult::BuildTimeNpmPackage(package_name)
            }
            Self::Unresolvable(specifier) => ResolveResult::Unresolvable(specifier),
        })
    }
}

/// Cached import edge that can be restored without re-running resolution.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CachedResolvedImport {
    /// Import metadata mirrored from extraction or resolver synthesis.
    info: CachedImportInfo,
    /// Resolved target for this import edge.
    target: CachedResolveResult,
}

impl CachedResolvedImport {
    fn from_resolved(
        import: &ResolvedImport,
        key_by_file_id: &rustc_hash::FxHashMap<FileId, StableFileKey>,
    ) -> Option<Self> {
        Some(Self {
            info: CachedImportInfo::from(&import.info),
            target: CachedResolveResult::from_resolve_result(&import.target, key_by_file_id)?,
        })
    }

    fn into_resolved(
        self,
        id_by_key: &rustc_hash::FxHashMap<StableFileKey, FileId>,
    ) -> Result<ResolvedImport, CacheRestoreError> {
        Ok(ResolvedImport {
            info: self.info.into(),
            target: self.target.into_resolve_result(id_by_key)?,
        })
    }
}

/// Cached re-export edge that can be restored without re-running resolution.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CachedResolvedReExport {
    /// Re-export metadata mirrored from extraction.
    info: CachedReExportInfo,
    /// Resolved target for this re-export source.
    target: CachedResolveResult,
}

impl CachedResolvedReExport {
    fn from_resolved(
        re_export: &ResolvedReExport,
        key_by_file_id: &rustc_hash::FxHashMap<FileId, StableFileKey>,
    ) -> Option<Self> {
        Some(Self {
            info: CachedReExportInfo::from(&re_export.info),
            target: CachedResolveResult::from_resolve_result(&re_export.target, key_by_file_id)?,
        })
    }

    fn into_resolved(
        self,
        id_by_key: &rustc_hash::FxHashMap<StableFileKey, FileId>,
    ) -> Result<ResolvedReExport, CacheRestoreError> {
        Ok(ResolvedReExport {
            info: self.info.into(),
            target: self.target.into_resolve_result(id_by_key)?,
        })
    }
}

/// Cache-friendly mirror of [`ImportInfo`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CachedImportInfo {
    /// Import source specifier.
    source: String,
    /// Imported binding shape.
    imported_name: fallow_types::extract::ImportedName,
    /// Absent when the imported name supplies the local name.
    local_name: Option<String>,
    /// Whether this import is type-only.
    is_type_only: bool,
    /// Whether this whole-module import only carries the target's type meanings.
    is_type_only_star: bool,
    /// Whether this import came from a JSDoc type comment.
    is_jsdoc: bool,
    /// The stylesheet syntax of this import.
    style: StyleImport,
    /// Span of the full import declaration.
    span: [u32; 2],
    /// Span of the import source literal.
    source_span: [u32; 2],
    /// Span of the whole import statement.
    statement_span: [u32; 2],
}

impl From<&ImportInfo> for CachedImportInfo {
    fn from(info: &ImportInfo) -> Self {
        Self {
            source: info.source.clone(),
            imported_name: info.imported_name().into_owned(),
            local_name: info.explicit_local_name().map(str::to_owned),
            is_type_only: info.is_type_only,
            is_type_only_star: info.is_type_only_star,
            is_jsdoc: info.is_jsdoc(),
            style: info.style,
            span: span_to_pair(info.span),
            source_span: span_to_pair(info.source_span),
            statement_span: span_to_pair(info.statement_span),
        }
    }
}

impl From<CachedImportInfo> for ImportInfo {
    fn from(info: CachedImportInfo) -> Self {
        match (info.imported_name, info.local_name) {
            (fallow_types::extract::ImportedName::Named(name), None) => {
                Self::named(info.source, name)
            }
            (imported, local) => Self::new(info.source, imported, local.unwrap_or_default()),
        }
        .with_spans(
            pair_to_span(info.span),
            pair_to_span(info.source_span),
            pair_to_span(info.statement_span),
        )
        .with_type_only(info.is_type_only)
        .with_type_only_star(info.is_type_only_star)
        .with_jsdoc(info.is_jsdoc)
        .with_style(info.style)
    }
}

/// Cache-friendly mirror of [`ReExportInfo`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CachedReExportInfo {
    /// Re-export source specifier.
    source: String,
    /// Imported name from the source module.
    imported_name: String,
    /// Exported name from this module.
    exported_name: String,
    /// Whether this re-export is type-only.
    is_type_only: bool,
    /// Span of the re-export declaration.
    span: [u32; 2],
    /// Span of the enclosing re-export statement.
    statement_span: [u32; 2],
    /// Span of the source string literal.
    source_span: [u32; 2],
    /// JSDoc visibility tag on the re-export statement.
    visibility: VisibilityTag,
    /// Reason text of an `@expected-unused` tag on the re-export statement.
    expected_unused_reason: Option<String>,
}

impl From<&ReExportInfo> for CachedReExportInfo {
    fn from(info: &ReExportInfo) -> Self {
        Self {
            source: info.source.clone(),
            imported_name: info.imported_name.clone(),
            exported_name: info.exported_name.clone(),
            is_type_only: info.is_type_only,
            span: span_to_pair(info.span),
            statement_span: span_to_pair(info.statement_span),
            source_span: span_to_pair(info.source_span),
            visibility: info.visibility,
            expected_unused_reason: info.expected_unused_reason.clone(),
        }
    }
}

impl From<CachedReExportInfo> for ReExportInfo {
    fn from(info: CachedReExportInfo) -> Self {
        Self {
            source: info.source,
            imported_name: info.imported_name,
            exported_name: info.exported_name,
            is_type_only: info.is_type_only,
            span: pair_to_span(info.span),
            statement_span: pair_to_span(info.statement_span),
            source_span: pair_to_span(info.source_span),
            visibility: info.visibility,
            expected_unused_reason: info.expected_unused_reason,
        }
    }
}

/// Cached resolver output for one module.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CachedResolvedModule {
    /// Stable identity of the source module.
    key: StableFileKey,
    /// Static import and require edges after resolution.
    resolved_imports: Vec<CachedResolvedImport>,
    /// Literal dynamic import edges after resolution.
    resolved_dynamic_imports: Vec<CachedResolvedImport>,
    /// Module augmentation targets after resolution.
    resolved_augmentations: Vec<CachedResolvedImport>,
    /// Re-export source edges after resolution.
    re_exports: Vec<CachedResolvedReExport>,
    /// Dynamic import pattern targets, aligned with current extracted patterns.
    resolved_dynamic_pattern_targets: Vec<Vec<StableFileKey>>,
    /// Missing `exports` paths of unresolved bare specifiers.
    missing_export_targets: Vec<MissingExportTarget>,
}

impl CachedResolvedModule {
    fn from_resolved(
        module: &ResolvedModule,
        key_by_file_id: &rustc_hash::FxHashMap<FileId, StableFileKey>,
    ) -> Option<Self> {
        Some(Self {
            key: key_by_file_id.get(&module.file_id)?.clone(),
            resolved_imports: module
                .resolved_imports
                .iter()
                .map(|import| CachedResolvedImport::from_resolved(import, key_by_file_id))
                .collect::<Option<Vec<_>>>()?,
            resolved_dynamic_imports: module
                .resolved_dynamic_imports
                .iter()
                .map(|import| CachedResolvedImport::from_resolved(import, key_by_file_id))
                .collect::<Option<Vec<_>>>()?,
            resolved_augmentations: module
                .resolved_augmentations
                .iter()
                .map(|import| CachedResolvedImport::from_resolved(import, key_by_file_id))
                .collect::<Option<Vec<_>>>()?,
            re_exports: module
                .re_exports
                .iter()
                .map(|re_export| CachedResolvedReExport::from_resolved(re_export, key_by_file_id))
                .collect::<Option<Vec<_>>>()?,
            resolved_dynamic_pattern_targets: module
                .resolved_dynamic_patterns
                .iter()
                .map(|(_, targets)| {
                    targets
                        .iter()
                        .map(|target| key_by_file_id.get(target).cloned())
                        .collect::<Option<Vec<_>>>()
                })
                .collect::<Option<Vec<_>>>()?,
            missing_export_targets: module.missing_export_targets.clone(),
        })
    }
}

/// Stable-key cache form of one resolved project-internal replacement.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct CachedResolvedReplacedModuleTarget {
    source_key: StableFileKey,
    target_key: StableFileKey,
}

impl CachedResolvedReplacedModuleTarget {
    fn from_resolved(
        target: ResolvedReplacedModuleTarget,
        key_by_file_id: &rustc_hash::FxHashMap<FileId, StableFileKey>,
    ) -> Option<Self> {
        Some(Self {
            source_key: key_by_file_id.get(&target.source_file)?.clone(),
            target_key: key_by_file_id.get(&target.target_file)?.clone(),
        })
    }

    fn into_resolved(
        self,
        id_by_key: &rustc_hash::FxHashMap<StableFileKey, FileId>,
    ) -> Result<ResolvedReplacedModuleTarget, CacheRestoreError> {
        Ok(ResolvedReplacedModuleTarget {
            source_file: restore_file_id(id_by_key, &self.source_key)?,
            target_file: restore_file_id(id_by_key, &self.target_key)?,
        })
    }
}

/// Cache-friendly mirror of the complete resolver output.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CachedResolvedProject {
    modules: Vec<CachedResolvedModule>,
    replaced_module_targets: Vec<CachedResolvedReplacedModuleTarget>,
    /// The paths that the resolution checked and did not find (see
    /// [`ResolvedProject::missed_probes`]).
    missed_probes: crate::missed_probes::MissedProbes,
    /// The resolved targets below the root that are not discovered files
    /// and not below `node_modules`, root-relative and sorted.
    external_targets: Vec<String>,
    /// The versions of the hoisted Bun packages that the resolution read.
    installed_versions: crate::installed_versions::InstalledVersions,
    /// The package manifests that the resolution read (see
    /// [`ResolvedProject::package_manifests`]). A run that restores this
    /// payload and writes the cache again reads the installed versions from
    /// this list, as the run that resolved the imports did.
    package_manifests: Vec<String>,
    /// The errors of the tsconfig files that did not load (see
    /// [`ResolvedProject::tsconfig_errors`]), with [`ROOT_TOKEN`] for the
    /// project root.
    tsconfig_errors: Vec<String>,
}

/// The project root in a stored message, so a moved project logs its own
/// path.
const ROOT_TOKEN: &str = "\0root\0";

impl CachedResolvedProject {
    /// True when each decoded path has the shape that a cold run writes: a
    /// probed path or an external target is a plain path below the root,
    /// and a manifest path is a `package.json` key below `node_modules`. A
    /// graph cache file from a clone can hold any path, and the probes read
    /// these paths, so a cached resolution that fails the check is not
    /// restored.
    fn has_well_formed_paths(&self) -> bool {
        self.missed_probes.has_plain_paths()
            && self
                .external_targets
                .iter()
                .all(|target| crate::missed_probes::is_plain_relative(target))
            && self.installed_versions.has_manifest_keys()
            && self
                .package_manifests
                .iter()
                .all(|manifest| crate::installed_versions::is_manifest_key(manifest))
    }

    /// Check dependencies that discovery omits, such as extensionless files
    /// and build output in ignored directories.
    fn check_probes(&self, root: &Path) -> Result<(), CacheRestoreError> {
        let start = std::time::Instant::now();
        let result = if self.missed_probes.key.changed(root)
            || self.missed_probes.any_exists(root)
            || self.missed_probes.crossed.changed(root)
            || crate::missed_probes::any_missing(root, &self.external_targets)
        {
            Err(CacheRestoreError::ProbeChanged)
        } else if self.installed_versions.any_changed(root) {
            Err(CacheRestoreError::InstalledVersionChanged)
        } else {
            Ok(())
        };
        tracing::debug!(
            missed_probes = self.missed_probes.len(),
            external_targets = self.external_targets.len(),
            installed_versions = self.installed_versions.len(),
            elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
            changed = result.is_err(),
            "checked the probed paths of the graph cache"
        );
        result
    }
}

/// The root-relative paths of the [`ResolveResult::ExternalFile`] targets
/// below `root` and not below `node_modules`.
fn external_targets(
    root: &Path,
    resolved: &ResolvedProject,
    key: &mut crate::missed_probes::ProbeKey,
) -> Vec<String> {
    // The resolver can spell a target with the canonical root. Most projects
    // have no external target, so the root is canonicalized only on demand.
    let canonical_root = std::cell::OnceCell::new();
    let mut targets: Vec<String> = resolved
        .modules
        .iter()
        .flat_map(ResolvedModule::all_resolved_source_edges)
        .filter_map(|edge| match edge.target() {
            ResolveResult::ExternalFile(path) => crate::missed_probes::project_relative(root, path)
                .or_else(|| {
                    canonical_root
                        .get_or_init(|| dunce::canonicalize(root).ok())
                        .as_deref()
                        .and_then(|canonical| {
                            crate::missed_probes::project_relative(canonical, path)
                        })
                }),
            _ => None,
        })
        .filter_map(|relative| key.record(root, relative))
        .collect();
    targets.sort_unstable();
    targets.dedup();
    targets
}

/// Convert a resolved project into the compact graph-cache resolver payload.
#[must_use]
pub fn cache_resolved_project(
    root: &Path,
    files: &[DiscoveredFile],
    resolved: &ResolvedProject,
) -> Option<CachedResolvedProject> {
    let key_by_file_id = stable_key_by_file_id(root, files);
    let modules = resolved
        .modules
        .iter()
        .map(|module| CachedResolvedModule::from_resolved(module, &key_by_file_id))
        .collect::<Option<Vec<_>>>()?;
    let replaced_module_targets = resolved
        .replaced_module_targets
        .iter()
        .copied()
        .map(|target| CachedResolvedReplacedModuleTarget::from_resolved(target, &key_by_file_id))
        .collect::<Option<Vec<_>>>()?;
    let mut missed_probes = resolved.missed_probes.clone();
    let external_targets = external_targets(root, resolved, &mut missed_probes.key);
    for target in &external_targets {
        missed_probes.crossed.add_target(root, target);
    }
    let mut cached = CachedResolvedProject {
        modules,
        replaced_module_targets,
        missed_probes,
        external_targets,
        installed_versions: crate::installed_versions::InstalledVersions::default(),
        package_manifests: resolved.package_manifests.clone(),
        tsconfig_errors: replace_in_each(
            &resolved.tsconfig_errors,
            &root.to_string_lossy(),
            ROOT_TOKEN,
        ),
    };
    if !cached.has_well_formed_paths() {
        tracing::debug!("Skipped graph cache write because a resolver path has no safe cache key");
        return None;
    }
    cached.installed_versions =
        crate::installed_versions::InstalledVersions::read(root, &cached.package_manifests);
    Some(cached)
}

/// Why the graph cache could not restore the resolver output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheRestoreError {
    /// A stored path fails validation.
    MalformedPath,
    /// A missed path appeared, a directory changed, or an external target disappeared.
    ProbeChanged,
    /// A package manifest has a different version or disappeared.
    InstalledVersionChanged,
    /// The current modules and the cached modules do not match.
    MissingModule,
    /// A stable file key has no corresponding file.
    UnknownKey,
    /// A module has a different number of dynamic import patterns.
    PatternArity,
}

/// Restore the resolver output after the manifest check.
///
/// # Errors
///
/// Returns the first invalid path, changed dependency, or mismatch with the
/// current project. Validate all paths before any file system access.
pub fn restore_resolved_project(
    root: &Path,
    modules: &[fallow_types::extract::ModuleInfo],
    files: &[DiscoveredFile],
    cached: &CachedResolvedProject,
) -> Result<ResolvedProject, CacheRestoreError> {
    if !cached.has_well_formed_paths() {
        return Err(CacheRestoreError::MalformedPath);
    }
    if modules.len() != cached.modules.len() {
        return Err(CacheRestoreError::MissingModule);
    }
    cached.check_probes(root)?;

    let mut indexes = RestoreResolvedModuleIndexes::new(root, modules, files);
    let resolved_modules = cached
        .modules
        .iter()
        .map(|entry| restore_cached_resolved_module(entry, &mut indexes))
        .collect::<Result<Vec<_>, _>>()?;
    let mut replaced_module_targets = cached
        .replaced_module_targets
        .iter()
        .cloned()
        .map(|target| target.into_resolved(&indexes.file_ids))
        .collect::<Result<Vec<_>, _>>()?;
    replaced_module_targets
        .sort_unstable_by_key(|target| (target.source_file.0, target.target_file.0));
    replaced_module_targets.dedup();
    Ok(ResolvedProject {
        modules: resolved_modules,
        replaced_module_targets,
        work: crate::resolve::ResolveWork::default(),
        missed_probes: cached.missed_probes.clone(),
        package_manifests: cached.package_manifests.clone(),
        tsconfig_errors: replace_in_each(
            &cached.tsconfig_errors,
            ROOT_TOKEN,
            &root.to_string_lossy(),
        ),
        tsconfig_reads: Vec::new(),
    })
}

fn replace_in_each(messages: &[String], from: &str, to: &str) -> Vec<String> {
    messages
        .iter()
        .map(|message| message.replace(from, to))
        .collect()
}

struct RestoreResolvedModuleIndexes<'a> {
    file_ids: rustc_hash::FxHashMap<StableFileKey, FileId>,
    modules: rustc_hash::FxHashMap<StableFileKey, &'a fallow_types::extract::ModuleInfo>,
    paths: rustc_hash::FxHashMap<StableFileKey, std::path::PathBuf>,
}

impl<'a> RestoreResolvedModuleIndexes<'a> {
    fn new(
        root: &Path,
        modules: &'a [fallow_types::extract::ModuleInfo],
        files: &[DiscoveredFile],
    ) -> Self {
        let key_by_file_id = stable_key_by_file_id(root, files);
        let id_by_key: rustc_hash::FxHashMap<_, _> = key_by_file_id
            .iter()
            .map(|(file_id, key)| (key.clone(), *file_id))
            .collect();
        let by_key: rustc_hash::FxHashMap<_, _> = modules
            .iter()
            .filter_map(|module| {
                key_by_file_id
                    .get(&module.file_id)
                    .map(|key| (key.clone(), module))
            })
            .collect();
        let path_by_key: rustc_hash::FxHashMap<_, _> = files
            .iter()
            .map(|file| {
                (
                    StableFileKey::host_exact(root, &file.path),
                    file.path.clone(),
                )
            })
            .collect();

        Self {
            file_ids: id_by_key,
            modules: by_key,
            paths: path_by_key,
        }
    }
}

fn restore_cached_resolved_module(
    entry: &CachedResolvedModule,
    indexes: &mut RestoreResolvedModuleIndexes<'_>,
) -> Result<ResolvedModule, CacheRestoreError> {
    let module = indexes
        .modules
        .remove(&entry.key)
        .ok_or(CacheRestoreError::MissingModule)?;
    let path = indexes
        .paths
        .get(&entry.key)
        .ok_or(CacheRestoreError::UnknownKey)?
        .clone();
    let resolved_dynamic_pattern_targets =
        restore_dynamic_pattern_targets(entry, module, &indexes.file_ids)?;

    Ok(ResolvedModule {
        file_id: module.file_id,
        path,
        exports: Arc::clone(&module.exports),
        re_exports: entry
            .re_exports
            .iter()
            .cloned()
            .map(|re_export| re_export.into_resolved(&indexes.file_ids))
            .collect::<Result<Vec<_>, _>>()?,
        resolved_imports: entry
            .resolved_imports
            .iter()
            .cloned()
            .map(|import| import.into_resolved(&indexes.file_ids))
            .collect::<Result<Vec<_>, _>>()?,
        resolved_dynamic_imports: entry
            .resolved_dynamic_imports
            .iter()
            .cloned()
            .map(|import| import.into_resolved(&indexes.file_ids))
            .collect::<Result<Vec<_>, _>>()?,
        resolved_augmentations: entry
            .resolved_augmentations
            .iter()
            .cloned()
            .map(|import| import.into_resolved(&indexes.file_ids))
            .collect::<Result<Vec<_>, _>>()?,
        resolved_dynamic_patterns: module
            .dynamic_import_patterns
            .iter()
            .cloned()
            .zip(resolved_dynamic_pattern_targets)
            .collect(),
        member_accesses: Arc::clone(&module.member_accesses),
        semantic_facts: Arc::clone(&module.semantic_facts),
        whole_object_uses: Arc::clone(&module.whole_object_uses),
        has_cjs_exports: module.has_cjs_exports(),
        has_angular_component_template_url: module.has_angular_component_template_url(),
        unused_import_bindings: module.unused_import_bindings.iter().cloned().collect(),
        type_referenced_import_bindings: module.type_referenced_import_bindings.clone(),
        value_referenced_import_bindings: module.value_referenced_import_bindings.clone(),
        namespace_object_aliases: module.namespace_object_aliases.clone(),
        exported_factory_returns: Arc::clone(&module.exported_factory_returns),
        exported_factory_return_object_shapes: Arc::clone(
            &module.exported_factory_return_object_shapes,
        ),
        type_member_types: Arc::clone(&module.type_member_types),
        missing_export_targets: entry.missing_export_targets.clone(),
        multiline_statement_spans: crate::resolve::multiline_statement_spans(module),
    })
}

fn restore_dynamic_pattern_targets(
    entry: &CachedResolvedModule,
    module: &fallow_types::extract::ModuleInfo,
    id_by_key: &rustc_hash::FxHashMap<StableFileKey, FileId>,
) -> Result<Vec<Vec<FileId>>, CacheRestoreError> {
    if entry.resolved_dynamic_pattern_targets.len() != module.dynamic_import_patterns.len() {
        return Err(CacheRestoreError::PatternArity);
    }
    entry
        .resolved_dynamic_pattern_targets
        .iter()
        .map(|targets| {
            targets
                .iter()
                .map(|key| restore_file_id(id_by_key, key))
                .collect()
        })
        .collect()
}

fn restore_file_id(
    id_by_key: &rustc_hash::FxHashMap<StableFileKey, FileId>,
    key: &StableFileKey,
) -> Result<FileId, CacheRestoreError> {
    id_by_key
        .get(key)
        .copied()
        .ok_or(CacheRestoreError::UnknownKey)
}

fn stable_key_by_file_id(
    root: &Path,
    files: &[DiscoveredFile],
) -> rustc_hash::FxHashMap<FileId, StableFileKey> {
    files
        .iter()
        .map(|file| (file.id, StableFileKey::host_exact(root, &file.path)))
        .collect()
}

fn span_to_pair(span: Span) -> [u32; 2] {
    [span.start, span.end]
}

fn pair_to_span(pair: [u32; 2]) -> Span {
    Span::new(pair[0], pair[1])
}

/// Serialize an [`oxc_span::Span`] as a `[start, end]` `u32` pair.
///
/// `oxc_span::Span` does not enable its own serde feature in this workspace, so
/// the graph types that carry spans route them through this module via
/// `#[serde(with = "crate::cache::span_serde")]`. A 2-element array keeps the
/// postcard encoding compact (two varints) and is trivially lossless: a `Span`
/// is fully described by its `start` / `end` offsets.
pub(crate) mod span_serde {
    use oxc_span::Span;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde `serialize_with` / `with` requires a `&T` signature"
    )]
    pub fn serialize<S: Serializer>(span: &Span, serializer: S) -> Result<S::Ok, S::Error> {
        [span.start, span.end].serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Span, D::Error> {
        let [start, end] = <[u32; 2]>::deserialize(deserializer)?;
        Ok(Span::new(start, end))
    }
}

/// Lossless cache format for the members of an export.
///
/// `fallow_types::extract::MemberInfo` derives only `serde::Serialize`, and its
/// `span` field uses `serialize_with` with no matching deserializer, so it
/// cannot be deserialized through a plain derive. Rather than change the shared
/// type's serde shape (which would ripple into JSON output), the cache mirrors
/// it field-for-field into a dedicated `CachedMemberInfo` and converts both
/// ways. Every `MemberInfo` field is carried, so the round-trip is lossless.
pub(crate) mod member_serde {
    use fallow_types::extract::{MemberInfo, MemberKind};
    use oxc_span::Span;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[expect(
        clippy::struct_excessive_bools,
        reason = "The cache format stores each field separately"
    )]
    struct CachedMemberInfo {
        name: String,
        kind: MemberKind,
        span: [u32; 2],
        has_decorator: bool,
        decorator_names: Vec<String>,
        is_instance_returning_static: bool,
        is_self_returning: bool,
        override_base: Option<String>,
        #[serde(default)]
        is_protected: bool,
        #[serde(default)]
        is_static: bool,
        #[serde(default)]
        pairs_with_symbol_dispose: bool,
        #[serde(default)]
        is_declaration_only: bool,
    }

    impl From<&MemberInfo> for CachedMemberInfo {
        fn from(member: &MemberInfo) -> Self {
            Self {
                name: member.name.clone(),
                kind: member.kind,
                span: [member.span.start, member.span.end],
                has_decorator: member.has_decorator,
                decorator_names: member.decorator_names.clone(),
                is_instance_returning_static: member.is_instance_returning_static,
                is_self_returning: member.is_self_returning,
                override_base: member.override_base.clone(),
                is_protected: member.is_protected,
                is_static: member.is_static,
                pairs_with_symbol_dispose: member.pairs_with_symbol_dispose,
                is_declaration_only: member.is_declaration_only,
            }
        }
    }

    impl From<CachedMemberInfo> for MemberInfo {
        fn from(cached: CachedMemberInfo) -> Self {
            Self {
                name: cached.name,
                kind: cached.kind,
                span: Span::new(cached.span[0], cached.span[1]),
                has_decorator: cached.has_decorator,
                decorator_names: cached.decorator_names,
                is_instance_returning_static: cached.is_instance_returning_static,
                is_self_returning: cached.is_self_returning,
                override_base: cached.override_base,
                is_protected: cached.is_protected,
                is_static: cached.is_static,
                pairs_with_symbol_dispose: cached.pairs_with_symbol_dispose,
                is_declaration_only: cached.is_declaration_only,
            }
        }
    }

    pub fn serialize<S: Serializer>(
        members: &[MemberInfo],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mirror: Vec<CachedMemberInfo> = members.iter().map(CachedMemberInfo::from).collect();
        mirror.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Box<[MemberInfo]>, D::Error> {
        let mirror = Vec::<CachedMemberInfo>::deserialize(deserializer)?;
        Ok(mirror.into_iter().map(MemberInfo::from).collect())
    }
}

/// Option dimensions that affect graph construction.
///
/// The hashes are intentionally opaque to this crate. Callers decide which
/// resolver/plugin/entry-point inputs feed each hash, while this contract keeps
/// graph-cache validation explicit and typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct GraphCacheMode {
    /// Extraction cache version that produced the parsed module facts.
    extraction_version: u32,
    /// Import resolver and tsconfig-relevant options.
    resolver_options: u64,
    /// Entry point set and reachability root options.
    entry_points: u64,
    /// Plugin-derived graph-affecting configuration.
    plugin_config: u64,
}

impl GraphCacheMode {
    /// Build a mode from the extraction cache version and explicit hash dimensions.
    #[must_use]
    pub const fn new(
        extraction_version: u32,
        resolver_options_hash: u64,
        entry_points_hash: u64,
        plugin_config_hash: u64,
    ) -> Self {
        Self {
            extraction_version,
            resolver_options: resolver_options_hash,
            entry_points: entry_points_hash,
            plugin_config: plugin_config_hash,
        }
    }

    /// Extraction cache version recorded for this graph cache entry.
    #[must_use]
    pub const fn extraction_version(&self) -> u32 {
        self.extraction_version
    }
}

/// Source freshness for one file in a graph-cache manifest.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct GraphCacheFile {
    /// Persistable identity for the file.
    pub key: StableFileKey,
    /// Current in-memory identifier for the file.
    ///
    /// The stable key is the durable identity, but the persisted `ModuleGraph`
    /// is still `FileId`-keyed. Until a future graph-cache format remaps graph
    /// edges through stable keys, a changed assignment must miss rather than
    /// trust a graph whose `modules[file_id]` indexes point at different files.
    pub file_id: FileId,
    /// xxh3 hash of the parsed source content.
    ///
    /// Content, not `(mtime, size)`: the metadata pair is writer-controlled and
    /// a same-length rewrite with a restored mtime leaves it unchanged, so a
    /// metadata-keyed manifest can hand back the previous run's graph for a
    /// tree that no longer matches it. The hash is free here because the parse
    /// stage already computed it, and unlike a ctime it survives `cp -Rp` and
    /// CI cache restores, which is what makes a warm graph reusable across
    /// checkouts at all.
    ///
    /// `0` when the run produced no module for the file (an unreadable source).
    pub content_hash: u64,
    /// Hash of the facts of the file that import resolution reads (see
    /// `resolve_hash.rs`). An edit that keeps this hash for every file
    /// keeps every resolved import, so the resolver payload stays valid while
    /// the graph is built again from the new modules.
    ///
    /// `0` when the run produced no module for the file. Equal to `content_hash` for a project with auto-import rules,
    /// where resolution also reads facts that the hash does not cover.
    pub resolve_hash: u64,
}

/// The two hashes of one file in a graph-cache manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphCacheFileHashes {
    /// See [`GraphCacheFile::content_hash`].
    pub content_hash: u64,
    /// See [`GraphCacheFile::resolve_hash`].
    pub resolve_hash: u64,
}

impl GraphCacheFileHashes {
    /// The hashes of a file that has no parsed module.
    pub const NO_MODULE: Self = Self {
        content_hash: 0,
        resolve_hash: NO_MODULE_RESOLVE_HASH,
    };

    /// The hashes of a parsed module in a project without auto-import rules.
    #[must_use]
    pub fn of_module(module: &fallow_types::extract::ModuleInfo) -> Self {
        Self {
            content_hash: module.content_hash,
            resolve_hash: resolve_inputs_hash(module),
        }
    }

    /// Hashes that make each content change a resolution change. For a
    /// project with auto-import rules, whose resolution reads facts that
    /// the resolve hash does not cover.
    #[must_use]
    pub const fn content_only(content_hash: u64) -> Self {
        Self {
            content_hash,
            resolve_hash: content_hash,
        }
    }
}

impl GraphCacheFile {
    /// Build a graph-cache file row from a discovered file and content hash.
    #[must_use]
    fn from_discovered_file(
        root: &Path,
        file: &DiscoveredFile,
        hashes: GraphCacheFileHashes,
    ) -> Self {
        Self {
            key: StableFileKey::host_exact(root, &file.path),
            file_id: file.id,
            content_hash: hashes.content_hash,
            resolve_hash: hashes.resolve_hash,
        }
    }

    /// True when the cached resolution of this file is not valid for
    /// `current`: a resolver input changed, or the file gained or lost its
    /// module.
    fn resolution_inputs_differ(&self, current: &Self) -> bool {
        self.resolve_hash != current.resolve_hash
            || (self.content_hash == 0) != (current.content_hash == 0)
    }
}

/// Manifest inputs required to trust a persisted graph cache entry.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GraphCacheManifest {
    /// Root anchoring the absolute paths retained in the graph and resolver payload.
    pub root: PathBuf,
    /// Schema version used by the persisted graph-cache entry.
    pub version: u32,
    /// Graph-affecting option dimensions.
    pub mode: GraphCacheMode,
    /// Stable file identities, current FileId assignments, and freshness metadata.
    pub files: Vec<GraphCacheFile>,
}

impl GraphCacheManifest {
    /// Build a manifest and sort files by stable key for deterministic compare.
    #[must_use]
    fn new(root: &Path, mode: GraphCacheMode, mut files: Vec<GraphCacheFile>) -> Self {
        sort_files(&mut files);
        Self {
            root: root.to_path_buf(),
            version: GRAPH_CACHE_VERSION,
            mode,
            files,
        }
    }

    /// Build a manifest from discovered files plus a provider of the hashes
    /// of each file.
    pub fn from_discovered_files(
        root: &Path,
        files: &[DiscoveredFile],
        mode: GraphCacheMode,
        mut hashes_for_file: impl FnMut(&DiscoveredFile) -> GraphCacheFileHashes,
    ) -> Self {
        let rows = files
            .iter()
            .map(|file| GraphCacheFile::from_discovered_file(root, file, hashes_for_file(file)))
            .collect();
        Self::new(root, mode, rows)
    }

    /// True when a persisted manifest matches the current graph inputs.
    #[must_use]
    pub fn matches_inputs(&self, current: &Self) -> bool {
        self.version == GRAPH_CACHE_VERSION
            && current.version == GRAPH_CACHE_VERSION
            && self.root == current.root
            && self.mode == current.mode
            && self.files == current.files
    }

    /// True when a file of the current run has another content hash than
    /// the same file of this manifest. Compare only manifests with the same
    /// file set.
    #[must_use]
    pub fn content_differs(&self, current: &Self) -> bool {
        self.files
            .iter()
            .zip(current.files.iter())
            .any(|(cached, current)| cached.content_hash != current.content_hash)
    }

    /// Name the first input dimension that differs from the current run, for
    /// a manifest whose resolution inputs may differ from the current run.
    ///
    /// A changed content hash alone is not a difference: resolution reads
    /// only the facts under [`GraphCacheFile::resolve_hash`].
    ///
    /// The caller decides graph reuse after a successful, fully paid load, so
    /// this is the most expensive refusal in the pipeline, and it must not be
    /// silent. `None` means the resolution inputs actually match and
    /// the caller should not be asking.
    #[must_use]
    pub fn classify_resolution_mismatch(&self, current: &Self) -> Option<CacheRejection> {
        if self.version != GRAPH_CACHE_VERSION || current.version != GRAPH_CACHE_VERSION {
            return Some(CacheRejection::VersionMismatch);
        }
        if self.root != current.root {
            return Some(CacheRejection::RootMismatch);
        }
        if self.mode.extraction_version != current.mode.extraction_version {
            return Some(CacheRejection::VersionMismatch);
        }
        if self.mode != current.mode {
            return Some(CacheRejection::ModeMismatch);
        }
        if self.files.len() != current.files.len()
            || self
                .files
                .iter()
                .zip(current.files.iter())
                .any(|(cached, current)| cached.key != current.key)
        {
            return Some(CacheRejection::FileSetChanged);
        }
        self.files
            .iter()
            .zip(current.files.iter())
            .any(|(cached, current)| cached.resolution_inputs_differ(current))
            .then_some(CacheRejection::FingerprintChanged)
    }
}

fn sort_files(files: &mut [GraphCacheFile]) {
    files.sort_unstable_by(|a, b| a.key.cmp(&b.key));
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use fallow_types::discover::FileId;
    use fallow_types::extract::{DynamicImportPattern, ModuleInfo, ModuleLoadMechanism};
    use rustc_hash::FxHashMap;

    use super::*;

    fn file(id: u32, path: &str) -> DiscoveredFile {
        DiscoveredFile {
            id: FileId(id),
            path: PathBuf::from(path),
            size_bytes: 1,
        }
    }

    fn mode() -> GraphCacheMode {
        GraphCacheMode::new(0, 1, 2, 3)
    }

    fn content_hashes(pairs: &[(&str, u64)]) -> FxHashMap<PathBuf, u64> {
        pairs
            .iter()
            .map(|(path, hash)| (PathBuf::from(path), *hash))
            .collect()
    }

    fn manifest(
        files: &[DiscoveredFile],
        mode: GraphCacheMode,
        map: &FxHashMap<PathBuf, u64>,
    ) -> GraphCacheManifest {
        GraphCacheManifest::from_discovered_files(Path::new("/project"), files, mode, |file| {
            GraphCacheFileHashes::content_only(*map.get(&file.path).unwrap())
        })
    }

    fn import_info(source: &str) -> ImportInfo {
        ImportInfo::new(
            source.to_string(),
            fallow_types::extract::ImportedName::SideEffect,
            String::new(),
        )
        .with_spans(Span::new(0, 0), Span::new(0, 0), oxc_span::Span::default())
    }

    #[test]
    fn cached_import_info_round_trip_keeps_every_field() {
        // The resolver payload is replayed into a fresh graph build, so any
        // field the mirror drops silently changes analysis behaviour behind a
        // cache hit. Compare the debug rendering so a future field that is not
        // mirrored fails here instead of in a warm-only output diff.
        let original = ImportInfo::new(
            "./impl".to_string(),
            fallow_types::extract::ImportedName::Namespace,
            "ns".to_string(),
        )
        .with_spans(
            Span::new(3, 41),
            Span::new(17, 25),
            oxc_span::Span::default(),
        )
        .with_type_only(true)
        .with_type_only_star(true)
        .with_jsdoc(true)
        .with_style(fallow_types::extract::StyleImport::Sass);

        let restored = ImportInfo::from(CachedImportInfo::from(&original));

        assert_eq!(format!("{restored:?}"), format!("{original:?}"));
    }

    #[test]
    fn cached_re_export_info_round_trip_keeps_every_field() {
        // A dropped field changes analysis behaviour only behind a cache hit,
        // so compare the debug rendering of every field.
        let original = ReExportInfo {
            source: "./impl".to_string(),
            imported_name: "a".to_string(),
            exported_name: "b".to_string(),
            is_type_only: true,
            span: Span::new(3, 41),
            statement_span: Span::new(0, 42),
            source_span: Span::new(30, 38),
            visibility: VisibilityTag::ExpectedUnused,
            expected_unused_reason: Some("kept for the next major".to_string()),
        };

        let restored = ReExportInfo::from(CachedReExportInfo::from(&original));

        assert_eq!(format!("{restored:?}"), format!("{original:?}"));
    }

    #[test]
    fn manifest_sorts_by_stable_file_key() {
        let files = vec![file(0, "/project/src/z.ts"), file(1, "/project/src/a.ts")];
        let map = content_hashes(&[("/project/src/z.ts", 10), ("/project/src/a.ts", 20)]);

        let manifest = manifest(&files, mode(), &map);

        let keys: Vec<&str> = manifest
            .files
            .iter()
            .map(|file| file.key.as_str())
            .collect();
        assert_eq!(keys, vec!["src/a.ts", "src/z.ts"]);
    }

    #[test]
    fn manifest_misses_on_file_id_shift_until_graph_remap_exists() {
        let before = vec![file(0, "/project/src/a.ts"), file(1, "/project/src/c.ts")];
        let after = vec![file(9, "/project/src/c.ts"), file(2, "/project/src/a.ts")];
        let map = content_hashes(&[("/project/src/a.ts", 10), ("/project/src/c.ts", 20)]);

        let cached = manifest(&before, mode(), &map);
        let current = manifest(&after, mode(), &map);

        assert!(
            !cached.matches_inputs(&current),
            "the persisted graph is still FileId-keyed, so FileId shifts cannot trust it"
        );
        assert_eq!(
            cached.classify_resolution_mismatch(&current),
            None,
            "stable-keyed resolver payloads may be remapped across FileId shifts"
        );
    }

    #[test]
    fn cached_resolve_result_remaps_internal_targets_by_stable_key() {
        let key_a =
            StableFileKey::host_exact(Path::new("/project"), Path::new("/project/src/a.ts"));
        let key_b =
            StableFileKey::host_exact(Path::new("/project"), Path::new("/project/src/b.ts"));
        let key_by_file_id =
            FxHashMap::from_iter([(FileId(0), key_a.clone()), (FileId(1), key_b.clone())]);
        let id_by_key = FxHashMap::from_iter([(key_a, FileId(7)), (key_b, FileId(9))]);

        let cached = CachedResolveResult::from_resolve_result(
            &ResolveResult::InternalPackageModule {
                file_id: FileId(1),
                package_name: "@scope/pkg".to_string(),
            },
            &key_by_file_id,
        )
        .expect("target file id should map to a stable key");

        assert!(matches!(
            cached.clone().into_resolve_result(&FxHashMap::default()),
            Err(CacheRestoreError::UnknownKey)
        ));
        let restored = cached
            .into_resolve_result(&id_by_key)
            .expect("stable key should map to current FileId");

        assert!(matches!(
            restored,
            ResolveResult::InternalPackageModule {
                file_id: FileId(9),
                ref package_name,
            } if package_name == "@scope/pkg"
        ));
    }

    #[test]
    fn cached_resolve_result_preserves_commonjs_provenance() {
        let key = StableFileKey::host_exact(
            Path::new("/project"),
            Path::new("/project/src/dependency.ts"),
        );
        let key_by_file_id = FxHashMap::from_iter([(FileId(3), key.clone())]);
        let id_by_key = FxHashMap::from_iter([(key, FileId(8))]);

        let cached = CachedResolveResult::from_resolve_result(
            &ResolveResult::CommonJsInternalModule(FileId(3)),
            &key_by_file_id,
        )
        .expect("CommonJS target should map to a stable key");
        let restored = cached
            .into_resolve_result(&id_by_key)
            .expect("stable key should map to the current FileId");

        assert!(matches!(
            restored,
            ResolveResult::CommonJsInternalModule(FileId(8))
        ));
    }

    #[test]
    fn cached_resolve_result_preserves_commonjs_bare_package_provenance() {
        let cached = CachedResolveResult::from_resolve_result(
            &ResolveResult::CommonJsNpmPackage("shared-package".to_string()),
            &FxHashMap::default(),
        )
        .expect("bare CommonJS package should not need a stable file key");
        let restored = cached
            .into_resolve_result(&FxHashMap::default())
            .expect("bare CommonJS package should restore without a file map");

        assert!(matches!(
            restored,
            ResolveResult::CommonJsNpmPackage(package_name)
                if package_name == "shared-package"
        ));
    }

    #[test]
    fn cache_resolved_project_rejects_unknown_internal_targets() {
        let files = vec![file(0, "/project/src/a.ts")];
        let module = ResolvedModule {
            file_id: FileId(0),
            path: PathBuf::from("/project/src/a.ts"),
            resolved_imports: vec![ResolvedImport {
                info: import_info("./missing"),
                target: ResolveResult::InternalModule(FileId(1)),
            }],
            ..ResolvedModule::default()
        };
        let project = ResolvedProject {
            modules: vec![module],
            replaced_module_targets: Vec::new(),
            ..ResolvedProject::default()
        };

        let cached = cache_resolved_project(Path::new("/project"), &files, &project);

        assert!(cached.is_none());
    }

    #[test]
    fn cached_graph_restores_current_factory_property_sources() {
        use fallow_types::extract::{
            FactoryPropertySource, FactoryReturnObjectPropertySourceFact, SemanticFact,
        };
        let files = vec![file(0, "/project/src/app.ts")];
        let project = ResolvedProject {
            modules: vec![ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/src/app.ts"),
                ..ResolvedModule::default()
            }],
            ..ResolvedProject::default()
        };
        let cached = cache_resolved_project(Path::new("/project"), &files, &project)
            .expect("stable graph cache");
        let fact = SemanticFact::FactoryReturnObjectPropertySource(Box::new(
            FactoryReturnObjectPropertySourceFact {
                factory_export_name: "createUi".into(),
                property_path: "page".into(),
                source: FactoryPropertySource::FunctionReturn {
                    callee_name: "make".into(),
                },
            },
        ));
        let callback_source = SemanticFact::FactoryReturnObjectPropertySource(Box::new(
            FactoryReturnObjectPropertySourceFact {
                factory_export_name: "wrap".into(),
                property_path: "value".into(),
                source: FactoryPropertySource::CallbackParameterReturn { parameter_index: 0 },
            },
        ));
        let callback_access = SemanticFact::CallbackFactoryPropertyAccess(Box::new(
            fallow_types::extract::CallbackFactoryPropertyAccessFact {
                callee_name: "wrap".into(),
                callee_member: None,
                property_path: "value".into(),
                member: "go".into(),
                vue_only: false,
                assigned_class: Some("Assigned".into()),
                arguments: vec![fallow_types::extract::CallbackFactoryArgument {
                    parameter_index: 0,
                    class_local_name: "C".into(),
                    getter: true,
                    lazy_safe: true,
                }],
            },
        ));
        for current in [vec![fact, callback_source, callback_access], Vec::new()] {
            let module = ModuleInfo {
                semantic_facts: current.clone().into(),
                ..ModuleInfo::empty(FileId(0))
            };
            let restored =
                restore_resolved_project(Path::new("/project"), &[module], &files, &cached)
                    .expect("current parsed facts with cached resolution");
            assert_eq!(
                restored.modules[0].semantic_facts.as_ref(),
                current.as_slice()
            );
        }
    }

    /// A graph cache file from a clone can hold any path. A probed path or
    /// a package manifest key that leaves the root, or that names no
    /// `package.json` below `node_modules`, takes the cache miss path before
    /// a probe reads it.
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_decoded_path_that_leaves_the_root_takes_the_cache_miss_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(temp.path().join("outside.txt"), "x").unwrap();
        let app = root.join("src/app.ts");
        let files = vec![DiscoveredFile {
            id: FileId(0),
            path: app.clone(),
            size_bytes: 1,
        }];
        let module = ModuleInfo::empty(FileId(0));
        let resolved = ResolvedProject {
            modules: vec![ResolvedModule {
                file_id: FileId(0),
                path: app,
                ..ResolvedModule::default()
            }],
            ..ResolvedProject::default()
        };
        let cached = cache_resolved_project(&root, &files, &resolved).expect("stable keys");
        let restore = |cached: &CachedResolvedProject| {
            restore_resolved_project(&root, std::slice::from_ref(&module), &files, cached)
        };
        assert!(restore(&cached).is_ok(), "plain paths are restored");
        assert!(matches!(
            restore_resolved_project(&root, &[], &files, &cached),
            Err(CacheRestoreError::MissingModule)
        ));

        let mut leaving = cached.clone();
        leaving.external_targets = vec!["../outside.txt".to_string()];
        assert!(
            matches!(restore(&leaving), Err(CacheRestoreError::MalformedPath)),
            "an external target above the root"
        );

        let mut leaving = cached.clone();
        leaving.missed_probes =
            crate::missed_probes::MissedProbes::from_paths(vec!["../missing.ts".to_string()]);
        assert!(
            matches!(restore(&leaving), Err(CacheRestoreError::MalformedPath)),
            "a missed path above the root"
        );

        let mut leaving = cached.clone();
        leaving.package_manifests = vec!["../outside.txt".to_string()];
        assert!(
            matches!(restore(&leaving), Err(CacheRestoreError::MalformedPath)),
            "a manifest key with no package.json"
        );

        let mut missing = cached.clone();
        missing.installed_versions = serde_json::from_str(
            r#"{"entries":[{"manifest":"node_modules/pkg/package.json","version":"1"}]}"#,
        )
        .unwrap();
        assert!(matches!(
            restore(&missing),
            Err(CacheRestoreError::InstalledVersionChanged)
        ));

        let mut leaving = cached;
        leaving.installed_versions = serde_json::from_str(
            r#"{"entries":[{"manifest":"node_modules/../../outside.txt","version":null}]}"#,
        )
        .unwrap();
        assert!(
            matches!(restore(&leaving), Err(CacheRestoreError::MalformedPath)),
            "an installed version key that leaves node_modules"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_changed_probed_path_takes_the_cache_miss_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/data.json"), "{}\n").unwrap();
        let app = root.join("src/app.ts");
        let files = vec![DiscoveredFile {
            id: FileId(0),
            path: app.clone(),
            size_bytes: 1,
        }];
        let module = ModuleInfo {
            imports: vec![import_info("./data")],
            ..ModuleInfo::empty(FileId(0))
        };
        let resolved = ResolvedProject {
            modules: vec![ResolvedModule {
                file_id: FileId(0),
                path: app,
                resolved_imports: vec![ResolvedImport {
                    info: import_info("./data"),
                    target: ResolveResult::ExternalFile(root.join("bin/../src/data.json")),
                }],
                ..ResolvedModule::default()
            }],
            missed_probes: crate::missed_probes::MissedProbes::from_paths(vec![
                "src/data".to_string(),
            ]),
            ..ResolvedProject::default()
        };
        assert!(cache_resolved_project(root, &files, &resolved).is_none());
        std::fs::create_dir(root.join("bin")).unwrap();
        let cached = cache_resolved_project(root, &files, &resolved).expect("stable keys");
        assert_eq!(cached.external_targets, ["src/data.json"]);
        let restore =
            || restore_resolved_project(root, std::slice::from_ref(&module), &files, &cached);
        assert!(restore().is_ok(), "no probed path changed");

        std::fs::write(root.join("src/data"), "export {};\n").unwrap();
        assert!(
            matches!(restore(), Err(CacheRestoreError::ProbeChanged)),
            "a file appeared at a missed path"
        );
        std::fs::remove_file(root.join("src/data")).unwrap();
        assert!(restore().is_ok());

        std::fs::remove_dir(root.join("bin")).unwrap();
        assert!(matches!(restore(), Err(CacheRestoreError::ProbeChanged)));
        std::fs::create_dir(root.join("bin")).unwrap();
        assert!(restore().is_ok());

        std::fs::remove_file(root.join("src/data.json")).unwrap();
        assert!(
            matches!(restore(), Err(CacheRestoreError::ProbeChanged)),
            "a resolved target outside discovery is gone"
        );
    }

    #[test]
    fn cached_dynamic_pattern_targets_preserve_empty_rows() {
        let files = vec![file(0, "/project/src/app.ts")];
        let pattern = DynamicImportPattern {
            prefix: "./missing/".into(),
            suffix: Some(".ts".into()),
            span: Span::new(0, 1),
            mechanism: ModuleLoadMechanism::EsModule,
            excludes: Vec::new(),
            imported_name: fallow_types::extract::ImportedName::Namespace,
            any_name: false,
        };
        let module = ModuleInfo {
            dynamic_import_patterns: vec![pattern.clone()],
            ..ModuleInfo::empty(FileId(0))
        };
        let resolved = ResolvedProject {
            modules: vec![ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/src/app.ts"),
                resolved_dynamic_patterns: vec![(pattern, Vec::new())],
                ..ResolvedModule::default()
            }],
            replaced_module_targets: Vec::new(),
            ..ResolvedProject::default()
        };

        let cached = cache_resolved_project(Path::new("/project"), &files, &resolved)
            .expect("all dynamic pattern targets should have stable keys");
        let restored = restore_resolved_project(
            Path::new("/project"),
            std::slice::from_ref(&module),
            &files,
            &cached,
        )
        .expect("cached dynamic pattern rows should align with extracted patterns");

        assert_eq!(restored.modules[0].resolved_dynamic_patterns.len(), 1);
        assert!(
            restored.modules[0].resolved_dynamic_patterns[0]
                .1
                .is_empty()
        );

        let mut sparse_cached = cached;
        sparse_cached.modules[0]
            .resolved_dynamic_pattern_targets
            .clear();
        assert!(
            restore_resolved_project(
                Path::new("/project"),
                std::slice::from_ref(&module),
                &files,
                &sparse_cached,
            )
            .is_err_and(|error| error == CacheRestoreError::PatternArity),
            "version-50 sparse rows must take the safe cache-miss path"
        );
    }

    #[test]
    fn a_restored_project_keeps_the_tsconfig_errors_with_the_current_root() {
        let resolved = ResolvedProject {
            tsconfig_errors: vec!["Tsconfig not found /old/place/base.json".to_string()],
            ..ResolvedProject::default()
        };
        let cached = cache_resolved_project(Path::new("/old/place"), &[], &resolved)
            .expect("a project without modules is cacheable");

        let restored = restore_resolved_project(Path::new("/new"), &[], &[], &cached)
            .expect("an unchanged project restores");

        assert_eq!(
            restored.tsconfig_errors,
            ["Tsconfig not found /new/base.json"]
        );
    }

    #[test]
    fn cached_replaced_target_remaps_both_file_ids_by_stable_key() {
        let source_key = StableFileKey::host_exact(
            Path::new("/project"),
            Path::new("/project/src/example.test.ts"),
        );
        let target_key = StableFileKey::host_exact(
            Path::new("/project"),
            Path::new("/project/src/dependency.ts"),
        );
        let key_by_file_id = FxHashMap::from_iter([
            (FileId(2), source_key.clone()),
            (FileId(3), target_key.clone()),
        ]);
        let id_by_key = FxHashMap::from_iter([(source_key, FileId(8)), (target_key, FileId(9))]);
        let resolved = ResolvedReplacedModuleTarget {
            source_file: FileId(2),
            target_file: FileId(3),
        };

        let cached = CachedResolvedReplacedModuleTarget::from_resolved(resolved, &key_by_file_id)
            .expect("both file ids should map to stable keys");
        let restored = cached
            .into_resolved(&id_by_key)
            .expect("both stable keys should map to current file ids");

        assert_eq!(
            restored,
            ResolvedReplacedModuleTarget {
                source_file: FileId(8),
                target_file: FileId(9),
            }
        );
    }

    #[test]
    fn cache_resolved_project_rejects_unknown_replacement_targets() {
        let files = vec![file(0, "/project/src/example.test.ts")];
        let project = ResolvedProject {
            modules: vec![ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/src/example.test.ts"),
                ..ResolvedModule::default()
            }],
            replaced_module_targets: vec![ResolvedReplacedModuleTarget {
                source_file: FileId(0),
                target_file: FileId(1),
            }],
            ..ResolvedProject::default()
        };

        let cached = cache_resolved_project(Path::new("/project"), &files, &project);

        assert!(cached.is_none());
    }

    #[test]
    fn manifest_misses_on_content_change() {
        let files = vec![file(0, "/project/src/a.ts")];
        let cached_map = content_hashes(&[("/project/src/a.ts", 10)]);
        let current_map = content_hashes(&[("/project/src/a.ts", 11)]);

        let cached = manifest(&files, mode(), &cached_map);
        let current = manifest(&files, mode(), &current_map);

        assert!(!cached.matches_inputs(&current));
    }

    #[test]
    fn manifest_misses_on_file_rename_with_same_content() {
        let before = vec![file(0, "/project/src/old.ts")];
        let after = vec![file(0, "/project/src/new.ts")];
        let map = content_hashes(&[("/project/src/old.ts", 10), ("/project/src/new.ts", 10)]);

        let cached = manifest(&before, mode(), &map);
        let current = manifest(&after, mode(), &map);

        assert!(!cached.matches_inputs(&current));
    }

    #[test]
    fn manifest_misses_on_workspace_scoped_file_set() {
        let full_project = vec![
            file(0, "/project/packages/app/src/index.ts"),
            file(1, "/project/packages/shared/src/index.ts"),
        ];
        let workspace_scoped = vec![file(0, "/project/packages/app/src/index.ts")];
        let map = content_hashes(&[
            ("/project/packages/app/src/index.ts", 10),
            ("/project/packages/shared/src/index.ts", 20),
        ]);

        let cached = manifest(&full_project, mode(), &map);
        let current = manifest(&workspace_scoped, mode(), &map);

        assert!(!cached.matches_inputs(&current));
        assert_eq!(
            cached.classify_resolution_mismatch(&current),
            Some(CacheRejection::FileSetChanged)
        );
    }

    #[test]
    fn manifest_misses_on_mode_change() {
        let files = vec![file(0, "/project/src/a.ts")];
        let map = content_hashes(&[("/project/src/a.ts", 10)]);

        let cached = manifest(&files, mode(), &map);
        let current = manifest(&files, GraphCacheMode::new(0, 1, 99, 3), &map);

        assert!(!cached.matches_inputs(&current));
        assert_eq!(
            cached.classify_resolution_mismatch(&current),
            Some(CacheRejection::ModeMismatch)
        );
    }

    #[test]
    fn manifest_misses_on_another_extraction_version() {
        let files = vec![file(0, "/project/src/a.ts")];
        let map = content_hashes(&[("/project/src/a.ts", 10)]);

        let cached = manifest(&files, GraphCacheMode::new(100, 1, 2, 3), &map);
        let current = manifest(&files, GraphCacheMode::new(101, 1, 2, 3), &map);

        assert!(!cached.matches_inputs(&current));
        assert_eq!(
            cached.classify_resolution_mismatch(&current),
            Some(CacheRejection::VersionMismatch)
        );
    }

    #[test]
    fn manifest_matches_equal_inputs() {
        let files_a = vec![file(0, "/project/src/z.ts"), file(1, "/project/src/a.ts")];
        let files_b = vec![file(1, "/project/src/a.ts"), file(0, "/project/src/z.ts")];
        let map = content_hashes(&[("/project/src/a.ts", 10), ("/project/src/z.ts", 20)]);

        let cached = manifest(&files_a, mode(), &map);
        let current = manifest(&files_b, mode(), &map);

        assert_eq!(cached.version, GRAPH_CACHE_VERSION);
        assert_eq!(current.version, GRAPH_CACHE_VERSION);
        assert!(cached.matches_inputs(&current));
    }

    #[test]
    fn manifest_misses_on_root_change() {
        let cached_files = vec![file(0, "/project-a/src/a.ts")];
        let current_files = vec![file(0, "/project-b/src/a.ts")];

        let cached = GraphCacheManifest::from_discovered_files(
            Path::new("/project-a"),
            &cached_files,
            mode(),
            |_| GraphCacheFileHashes::content_only(10),
        );
        let current = GraphCacheManifest::from_discovered_files(
            Path::new("/project-b"),
            &current_files,
            mode(),
            |_| GraphCacheFileHashes::content_only(10),
        );

        assert_eq!(cached.files, current.files);
        assert!(!cached.matches_inputs(&current));
    }

    #[test]
    fn manifest_misses_on_version_change() {
        let files = vec![file(0, "/project/src/a.ts")];
        let map = content_hashes(&[("/project/src/a.ts", 10)]);
        let mut stale_cached = manifest(&files, mode(), &map);
        let mut stale_current = manifest(&files, mode(), &map);
        let valid = manifest(&files, mode(), &map);

        stale_cached.version = GRAPH_CACHE_VERSION + 1;
        stale_current.version = GRAPH_CACHE_VERSION + 1;

        assert!(!stale_cached.matches_inputs(&valid));
        assert!(!valid.matches_inputs(&stale_current));
    }
}
