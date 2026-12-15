use super::{AnalysisOutput, AnalysisSession, FallowError, ResolvedConfig};

fallow_types::flag_set! {
    pub(super) struct AnalysisFlags {
        RETAIN_GRAPH,
        COLLECT_USAGES,
        COMPLEXITY,
        RETAIN_MODULES,
    }
}

pub fn analyze_full(
    config: &ResolvedConfig,
    flags: AnalysisFlags,
) -> Result<AnalysisOutput, FallowError> {
    let _span = tracing::info_span!("fallow_analyze").entered();
    AnalysisSession::new(config)?.run_full(flags)
}
