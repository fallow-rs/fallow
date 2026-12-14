//! Plan and validate source edits without file access or protocol output.

pub mod catalog;
mod encoding;
pub mod exports;
mod snapshots;

pub use encoding::{EncodingError, EncodingMetadata, bytes_with_optional_bom, classify_source};
pub use snapshots::{
    DroppedEdit, PostEditInput, QueueOutcome, SourceEdit, SourceSnapshots, line_deletions,
    line_edit, unused_export_names,
};

/// Why a file was skipped during a fix run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The file changed after analysis, so the offsets are stale.
    ContentChanged,
    /// The file mixes CRLF and LF line endings, or has a bare CR line ending.
    MixedLineEndings,
    /// Conservative skip for files whose consumers may be off-graph.
    LowConfidenceOffGraph,
    /// Conservative skip for files with unresolved imports.
    LowConfidenceUnresolvedImports,
    /// The analysis found an incomplete import graph.
    LowConfidenceIncompleteAnalysis,
    /// A re-export still needs the name.
    KeptReExport,
    /// The same keyword exports a name that the caller must keep.
    SharedDeclarationInUse,
    /// The file is generated code. Its generator writes the file again on its
    /// next run, so an edit of the file does not last.
    GeneratedSource,
    /// A file outside the production scope imports this name.
    TestImporters,
    /// An import that the caller cannot remove still needs this name.
    KeptImport,
}

impl SkipReason {
    /// The stable value for the skip reason in a report.
    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::ContentChanged => "content_changed",
            Self::MixedLineEndings => "mixed_line_endings",
            Self::LowConfidenceOffGraph => "low_confidence_off_graph",
            Self::LowConfidenceUnresolvedImports => "low_confidence_unresolved_imports",
            Self::LowConfidenceIncompleteAnalysis => "low_confidence_incomplete_analysis",
            Self::KeptReExport => "kept_re_export",
            Self::SharedDeclarationInUse => "shared_declaration_in_use",
            Self::GeneratedSource => "generated_source",
            Self::TestImporters => "test_importers",
            Self::KeptImport => "kept_import",
        }
    }

    /// True for conservative skips rather than recoverable failures.
    pub fn is_intentional(self) -> bool {
        matches!(
            self,
            Self::LowConfidenceOffGraph
                | Self::LowConfidenceUnresolvedImports
                | Self::LowConfidenceIncompleteAnalysis
                | Self::KeptReExport
                | Self::SharedDeclarationInUse
                | Self::GeneratedSource
                | Self::TestImporters
                | Self::KeptImport
        )
    }
}
