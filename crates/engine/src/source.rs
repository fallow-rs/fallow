//! Source parsing contracts owned by the engine boundary.

#[cfg(feature = "analysis")]
use std::sync::atomic::AtomicBool;

#[cfg(feature = "analysis")]
use fallow_types::discover::DiscoveredFile;
#[cfg(test)]
pub use fallow_types::extract::{ExportName, MemberKind, VisibilityTag};
pub use fallow_types::extract::{ModuleInfo, ParseResult, SourceReadFailure};

#[cfg(feature = "analysis")]
type CacheStore = fallow_extract::cache::CacheStore;

pub use fallow_extract::source_content_hash;

/// Parse the `fallow-ignore-next-line` and `fallow-ignore-file` comments of
/// the raw source text of the file at `path`. Unknown tokens are dropped. A
/// marker inside a string or template literal of the file's scripts has no
/// effect.
#[must_use]
pub(crate) fn suppressions_from_text(
    path: &std::path::Path,
    source: &str,
) -> Vec<fallow_types::suppress::Suppression> {
    fallow_extract::parse_suppressions_for_file(path, source).suppressions
}

pub use fallow_extract::SuppressionMarker;

/// The `fallow-ignore-next-line` and `fallow-ignore-file` markers of the raw
/// source text of the file at `path`, with the byte range of the targets
/// that the analysis reads. A marker inside a string or other text that only
/// looks like a comment has no confirmed range.
#[must_use]
pub fn suppression_markers(path: &std::path::Path, source: &str) -> Vec<SuppressionMarker> {
    fallow_extract::suppression_markers_for_file(path, source)
}

/// The files that an analysis of `config` reads suppression comments from.
#[cfg(feature = "analysis")]
pub struct SuppressionFiles {
    /// The analyzed source files.
    pub sources: Vec<std::path::PathBuf>,
    /// The `pnpm-workspace.yaml` files whose catalogs the analysis reads.
    pub pnpm_workspaces: Vec<std::path::PathBuf>,
}

/// The files that an analysis of `config` reads suppression comments from.
#[must_use]
#[cfg(feature = "analysis")]
pub fn suppression_files(config: &fallow_config::ResolvedConfig) -> SuppressionFiles {
    let discovery = crate::discover::prepare_analysis_discovery(config);
    let pnpm_workspaces = crate::core_backend::pnpm_catalog_files(config, discovery.workspaces());
    let sources = discovery
        .into_files()
        .into_iter()
        .map(|file| file.path)
        .collect();
    SuppressionFiles {
        sources,
        pnpm_workspaces,
    }
}

/// On-demand, transient function extraction for local similar-code inference.
pub mod similar_code {
    use std::path::Path;

    pub use fallow_types::similar_code::{
        ExtractedSimilarCodeFunction, SIMILAR_CODE_EXTRACTION_SEMANTICS_VERSION,
        SimilarCodeExtraction, SimilarCodeExtractionLimits, SimilarCodeExtractionSkip,
        SimilarCodeExtractionSkipReason, SimilarCodeFunctionKind, SimilarCodeFunctionLocation,
        SimilarCodeSideEffectHint, SimilarCodeSourceDigest,
    };

    /// Extract bounded named functions without touching the normal parse cache.
    #[must_use]
    pub fn extract(
        path: &Path,
        source: &str,
        limits: SimilarCodeExtractionLimits,
    ) -> SimilarCodeExtraction {
        fallow_extract::extract_similar_code_functions(path, source, limits)
    }
}

/// Whether the file at `path` with the text `source` is generated code: a
/// generator writes it again on its next run, so an edit of it does not last.
#[must_use]
#[cfg(feature = "analysis")]
pub(crate) fn is_generated_file(path: &std::path::Path, source: &str) -> bool {
    fallow_extract::is_generated_file(path, source)
}

/// Source inventory walking for coverage and upload surfaces.
pub mod inventory {
    use std::path::Path;

    use rustc_hash::FxHashMap;

    /// A single static-inventory entry for one function.
    ///
    /// This is the engine-owned inventory contract exposed to CLI upload
    /// surfaces. The extractor owns AST traversal; the engine owns the public
    /// shape that downstream crates construct and upload.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct InventoryEntry {
        /// Beacon-compatible function name.
        pub name: String,
        /// 1-based source line of the function declaration.
        pub line: u32,
        /// 1-indexed UTF-16 column of the function node start.
        pub start_column: u32,
        /// 1-based source line where the function node ends.
        pub end_line: u32,
        /// 1-indexed UTF-16 column of the function node end.
        pub end_column: u32,
        /// Content digest of the function's full-span source slice. `None`
        /// for a function with too many nested functions below it.
        pub source_hash: Option<String>,
        /// Whether the name came from the callee of the call this function is
        /// passed to (`arr.map(cb)` -> `map`) rather than from a declaration,
        /// a binding, or a property key.
        pub is_callback: bool,
        /// Name of the module-scope binding that holds this function, which
        /// is the name an export of the binding uses. `None` for a nested
        /// function, a method, or a callback.
        pub module_binding: Option<String>,
    }

    impl From<fallow_extract::inventory::InventoryEntry> for InventoryEntry {
        fn from(entry: fallow_extract::inventory::InventoryEntry) -> Self {
            Self {
                name: entry.name,
                line: entry.line,
                start_column: entry.start_column,
                end_line: entry.end_line,
                end_column: entry.end_column,
                source_hash: entry.source_hash,
                is_callback: entry.is_callback,
                module_binding: entry.module_binding,
            }
        }
    }

    /// Per-function static complexity collected alongside the inventory walk.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct InventoryComplexity {
        /// `McCabe` cyclomatic complexity (1 + decision points).
        pub cyclomatic: u16,
        /// `SonarSource` cognitive complexity (structural + nesting penalty).
        pub cognitive: u16,
    }

    impl From<fallow_extract::inventory::InventoryComplexity> for InventoryComplexity {
        fn from(complexity: fallow_extract::inventory::InventoryComplexity) -> Self {
            Self {
                cyclomatic: complexity.cyclomatic,
                cognitive: complexity.cognitive,
            }
        }
    }

    /// Walk source and emit engine-owned function inventory entries.
    #[must_use]
    pub fn walk_source(path: &Path, source: &str) -> Vec<InventoryEntry> {
        fallow_extract::inventory::walk_source(path, source)
            .into_iter()
            .map(InventoryEntry::from)
            .collect()
    }

    /// Walk source once and emit inventory entries plus static complexity by source hash.
    #[must_use]
    pub fn walk_source_with_complexity(
        path: &Path,
        source: &str,
    ) -> (Vec<InventoryEntry>, FxHashMap<String, InventoryComplexity>) {
        let (entries, complexity) =
            fallow_extract::inventory::walk_source_with_complexity(path, source);
        let entries = entries.into_iter().map(InventoryEntry::from).collect();
        let complexity = complexity
            .into_iter()
            .map(|(hash, metrics)| (hash, InventoryComplexity::from(metrics)))
            .collect();
        (entries, complexity)
    }
}

/// Parse discovered source files into typed module facts.
///
/// Keeping parsing behind the engine boundary lets sessions and future
/// incremental runners choose cache policy without exposing the extract crate
/// as the public orchestration layer.
///
/// `cancellation`, when set mid-parse, turns every remaining file into a no-op
/// and truncates the returned modules; see
/// [`fallow_extract::parse_all_files_cancellable`]. `flag_patterns` are the
/// user flag patterns of the config the cache is keyed on.
#[must_use]
#[cfg(feature = "analysis")]
pub(crate) fn parse_all_files(
    files: &[DiscoveredFile],
    cache: Option<&CacheStore>,
    needs: fallow_extract::ParseNeeds,
    cancellation: Option<&AtomicBool>,
    flag_patterns: &fallow_types::extract::FlagPatterns,
    mode: fallow_types::shared_state::ExtractionMode,
) -> ParseResult {
    fallow_extract::parse_all_files_with_mode(
        files,
        cache,
        needs,
        cancellation,
        flag_patterns,
        mode,
    )
}
