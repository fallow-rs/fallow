//! The size and generated-file filters of source discovery, and the record of
//! the boundary zones and policy files that production mode empties.

use std::path::{Path, PathBuf};

use fallow_config::{
    BannedDependencyEntry, PathMatcher, ResolvedBoundaryConfig, ResolvedConfig, Severity,
    compile_path_glob, try_compile_matcher,
};
use fallow_types::discover::DiscoveredFileMetadata;
use rustc_hash::FxHashSet;

use super::bin_scripts::BinScripts;
use super::walk::is_probably_minified_generated_js;

/// A discovered file path paired with its on-disk size in bytes.
pub(super) type SizedFile = (PathBuf, u64);

/// A discovered source entry collected by the parallel walker before `FileId`
/// assignment, carrying its `lstat` metadata when available.
pub(super) struct WalkedFile {
    pub(super) path: PathBuf,
    pub(super) size_bytes: u64,
    pub(super) metadata: Option<DiscoveredFileMetadata>,
}

impl WalkedFile {
    pub(super) const fn new(
        path: PathBuf,
        size_bytes: u64,
        metadata: Option<DiscoveredFileMetadata>,
    ) -> Self {
        Self {
            path,
            size_bytes,
            metadata,
        }
    }

    pub(super) fn into_discovered(
        self,
        id: fallow_types::discover::FileId,
    ) -> fallow_types::discover::DiscoveredFile {
        fallow_types::discover::DiscoveredFile {
            id,
            path: self.path,
            size_bytes: self.size_bytes,
            metadata: self.metadata,
        }
    }
}

pub(super) fn to_sized_files(files: Vec<WalkedFile>) -> Vec<SizedFile> {
    files
        .into_iter()
        .map(|file| (file.path, file.size_bytes))
        .collect()
}

/// Path and byte size access shared by `SizedFile` and `WalkedFile` for the
/// size and generated-file filters.
pub(super) trait HasPathAndSize {
    fn file_path(&self) -> &Path;
    fn file_size_bytes(&self) -> u64;
}

impl HasPathAndSize for SizedFile {
    fn file_path(&self) -> &Path {
        &self.0
    }

    fn file_size_bytes(&self) -> u64 {
        self.1
    }
}

impl HasPathAndSize for WalkedFile {
    fn file_path(&self) -> &Path {
        &self.path
    }

    fn file_size_bytes(&self) -> u64 {
        self.size_bytes
    }
}

/// What source discovery probes on production-excluded source files.
pub(super) struct ProductionExcludeProbe<'a> {
    boundaries: Option<&'a ResolvedBoundaryConfig>,
    policy_files: Vec<PathMatcher>,
}

impl<'a> ProductionExcludeProbe<'a> {
    /// Build the production-excluded probe: active only in production mode and
    /// only when boundary zones or policy `files` globs exist, so other runs
    /// pay nothing.
    pub(super) fn new(config: &'a ResolvedConfig) -> Option<Self> {
        if !config.production() {
            return None;
        }
        let boundaries = (!config.boundaries.zones.is_empty()).then_some(&config.boundaries);
        let policy_files = compile_policy_file_matchers(config);
        if boundaries.is_none() && policy_files.is_empty() {
            return None;
        }
        Some(Self {
            boundaries,
            policy_files,
        })
    }

    fn matches(&self, relative: &str) -> bool {
        self.boundaries
            .is_some_and(|boundaries| boundaries.classify_zone(relative).is_some())
            || self
                .policy_files
                .iter()
                .any(|matcher| matcher.is_match(relative))
    }

    /// Return the path and size of a production-excluded source file that
    /// matches a boundary zone or policy `files` glob. The walk passes the
    /// size of a symlink target that it checked, so a dangling or outside link
    /// never reaches this method.
    pub(super) fn collect(
        &self,
        entry: &ignore::DirEntry,
        relative: &Path,
        bin_scripts: &BinScripts,
        symlink_size: Option<u64>,
    ) -> Option<SizedFile> {
        let path = entry.path();
        let is_source = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| super::SOURCE_EXTENSIONS.contains(&ext))
            || bin_scripts.admits(relative);
        if !is_source {
            return None;
        }
        let relative = relative.to_string_lossy().replace('\\', "/");
        if !self.matches(&relative) {
            return None;
        }
        let size = symlink_size.unwrap_or_else(|| entry.metadata().map_or(0, |meta| meta.len()));
        Some((path.to_path_buf(), size))
    }

    /// Record the zones and policy-matched paths of `candidates`, the source
    /// files that the walk dropped only because of a production pattern. A
    /// candidate counts only when it passes the size and generated-file
    /// filters that a kept file passes.
    pub(super) fn record(&self, config: &ResolvedConfig, candidates: Vec<SizedFile>) {
        let (kept, _) = partition_by_size(candidates, config.max_file_size_bytes);
        let (kept, _) = partition_minified_generated_js(kept, config.max_file_size_bytes);
        if let Some(boundaries) = self.boundaries {
            let mut zones = FxHashSet::default();
            let mut public_file_zones = FxHashSet::default();
            for (path, _) in &kept {
                let Ok(relative) = path.strip_prefix(&config.root) else {
                    continue;
                };
                let relative = relative.to_string_lossy().replace('\\', "/");
                let Some(zone) = boundaries.classify_zone(&relative) else {
                    continue;
                };
                zones.insert(zone.to_owned());
                if boundaries.is_public_file(zone, &relative) {
                    public_file_zones.insert(zone.to_owned());
                }
            }
            boundaries
                .production_excluded_zones
                .replace(zones, public_file_zones);
        }
        if !self.policy_files.is_empty() {
            let policy_paths: Vec<PathBuf> = kept
                .into_iter()
                .filter_map(|(path, _)| {
                    let relative = path.strip_prefix(&config.root).ok()?;
                    let relative = relative.to_string_lossy().replace('\\', "/");
                    self.policy_files
                        .iter()
                        .any(|matcher| matcher.is_match(&relative))
                        .then_some(path)
                })
                .collect();
            config.production_excluded_files.replace(policy_paths);
        }
    }
}

/// Whether a path is a TypeScript declaration file (`.d.ts`/`.d.mts`/`.d.cts`).
/// Declaration files are exempt from the per-file size skip because they are
/// reachability roots for global types: skipping a large `auto-imports.d.ts`
/// would false-flag the files whose types it provides.
pub(super) fn is_declaration_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts")
}

/// Split discovered entries into the kept set and the set skipped for
/// exceeding `max_file_size_bytes`. Declaration files are never skipped.
pub(super) fn partition_by_size<T: HasPathAndSize>(
    raw: Vec<T>,
    max_file_size_bytes: Option<u64>,
) -> (Vec<T>, Vec<T>) {
    let Some(limit) = max_file_size_bytes else {
        return (raw, Vec::new());
    };
    raw.into_iter()
        .partition(|item| item.file_size_bytes() <= limit || is_declaration_file(item.file_path()))
}

/// Split discovered entries into files kept for parsing and files skipped
/// because they look like generated minified JavaScript.
pub(super) fn partition_minified_generated_js<T: HasPathAndSize>(
    raw: Vec<T>,
    max_file_size_bytes: Option<u64>,
) -> (Vec<T>, Vec<T>) {
    if max_file_size_bytes.is_none() {
        return (raw, Vec::new());
    }
    raw.into_iter().partition(|item| {
        !is_probably_minified_generated_js(item.file_path(), item.file_size_bytes())
    })
}

fn compile_policy_file_matchers(config: &ResolvedConfig) -> Vec<PathMatcher> {
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    let rule_pack_globs = config
        .rule_packs
        .iter()
        .flat_map(|pack| &pack.rules)
        .filter(|rule| rule.severity != Some(Severity::Off))
        .flat_map(|rule| rule.files.iter().map(String::as_str));
    let banned_dep_globs = config
        .banned_dependencies
        .entries
        .values()
        .flat_map(|entry| match entry {
            BannedDependencyEntry::Detailed(rule) => rule.files.as_slice(),
            BannedDependencyEntry::Reason(_) => &[],
        })
        .map(String::as_str);

    rule_pack_globs
        .chain(banned_dep_globs)
        .filter(|pattern| seen.insert(pattern))
        .filter_map(|pattern| compile_path_glob(pattern).ok())
        .filter_map(|glob| try_compile_matcher(&glob).ok())
        .collect()
}
