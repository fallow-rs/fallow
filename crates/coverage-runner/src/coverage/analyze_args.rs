use std::fmt;
use std::path::PathBuf;

fallow_types::flag_set! {
    /// Flags for [`AnalyzeArgs`].
    pub struct AnalyzeArgsFlags {
        CLOUD,
        PRODUCTION,
        BLAST_RADIUS,
        IMPORTANCE,
        /// List every cloud runtime function that found no local counterpart on
        /// stderr, instead of only counting them in the `cloud_functions_unmatched`
        /// warning.
        DEBUG_UNMATCHED,
    }
}

#[derive(Clone, Default)]
pub struct AnalyzeArgs {
    pub runtime_coverage: Option<PathBuf>,
    pub(crate) flags: AnalyzeArgsFlags,
    pub api_key: Option<String>,
    pub api_endpoint: Option<String>,
    pub repo: Option<String>,
    pub project_id: Option<String>,
    pub coverage_period: u16,
    pub environment: Option<String>,
    pub commit_sha: Option<String>,
    pub min_invocations_hot: u64,
    pub min_observation_volume: Option<u32>,
    pub low_traffic_threshold: Option<f64>,
    pub top: Option<usize>,
}

impl fmt::Debug for AnalyzeArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnalyzeArgs")
            .field("runtime_coverage", &self.runtime_coverage)
            .field("cloud", &self.flags.contains(AnalyzeArgsFlags::CLOUD))
            .field("api_key", &self.api_key.as_ref().map(|_| "***"))
            .field("api_endpoint", &self.api_endpoint)
            .field("repo", &self.repo)
            .field("project_id", &self.project_id)
            .field("coverage_period", &self.coverage_period)
            .field("environment", &self.environment)
            .field("commit_sha", &self.commit_sha)
            .field(
                "production",
                &self.flags.contains(AnalyzeArgsFlags::PRODUCTION),
            )
            .field("min_invocations_hot", &self.min_invocations_hot)
            .field("min_observation_volume", &self.min_observation_volume)
            .field("low_traffic_threshold", &self.low_traffic_threshold)
            .field("top", &self.top)
            .field(
                "blast_radius",
                &self.flags.contains(AnalyzeArgsFlags::BLAST_RADIUS),
            )
            .field(
                "importance",
                &self.flags.contains(AnalyzeArgsFlags::IMPORTANCE),
            )
            .field(
                "debug_unmatched",
                &self.flags.contains(AnalyzeArgsFlags::DEBUG_UNMATCHED),
            )
            .finish()
    }
}
