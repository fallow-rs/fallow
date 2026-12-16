//! Project-level analysis contracts owned by the engine boundary.

use std::path::PathBuf;

use rustc_hash::FxHashSet;

pub use crate::api_entry_points::configured_api_entry_paths;
pub use crate::public_api::{
    PublicApiEntryPoints, public_api_entry_paths_for_graph, public_api_entry_points_for_graph,
    public_export_consumers_for_graph, public_export_keys_for_graph,
};
pub use crate::results::{ProjectAnalysisArtifacts, ProjectAnalysisOutput};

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
    /// Collect the content hash of each parsed file, also when the module
    /// graph is dropped.
    pub collect_file_hashes: bool,
}
