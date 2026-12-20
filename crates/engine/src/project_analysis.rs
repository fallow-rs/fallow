//! Project-level analysis contracts owned by the engine boundary.

use std::path::PathBuf;

use rustc_hash::FxHashSet;

pub use crate::api_entry_points::configured_api_entry_paths;
pub(crate) use crate::public_api::public_export_consumers_for_graph;
pub use crate::public_api::{
    PublicApiEntryPoints, public_api_entry_paths_for_graph, public_api_entry_points_for_graph,
    public_export_keys_for_graph,
};
pub use crate::results::{ProjectAnalysisArtifacts, ProjectAnalysisOutput};

/// Which parsed files should supply content hashes for the caller.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SourceHashes {
    /// Only collect hashes when the caller keeps the module graph.
    #[default]
    WithGraph,
    /// Collect hashes even when the caller drops the graph, for editor diagnostics.
    Always,
}

/// Artifact retention options for one project-level analysis run.
#[derive(Debug, Default)]
pub struct ProjectAnalysisArtifactOptions {
    /// Keep parser artifacts needed by inline complexity and health overlays.
    pub retain_complexity_artifacts: bool,
    /// Keep the module graph for trace, routing, and decision-surface facts.
    pub retain_graph: bool,
    /// Changed files already resolved by the caller for this command run.
    pub changed_files: Option<FxHashSet<PathBuf>>,
    /// Collect source metadata fingerprints for follow-up cache decisions.
    pub collect_source_fingerprints: bool,
    /// Content hashes let an editor compare its buffers with the parsed files.
    pub source_hashes: SourceHashes,
}
