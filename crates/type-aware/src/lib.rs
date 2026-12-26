//! TypeScript semantic companion client for Fallow.
#![warn(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        reason = "tests use expect to keep fixture setup concise"
    )
)]

#[cfg(feature = "mutation")]
type ProgrammaticResult<T> = Result<T, fallow_output::ProgrammaticError>;

pub mod fix;
mod inspect;
mod type_aware;
pub use inspect::InspectCompanion;

#[cfg(feature = "mutation")]
pub use type_aware::mutation::{run_mutation, run_mutation_with_progress};
pub use type_aware::{
    DEFAULT_BACKEND_FAMILY as DEFAULT_TYPE_AWARE_BACKEND_FAMILY, SemanticCouplingOutcome,
    SemanticDeadCodeOutcome, SemanticInspectOutcome, TypeAwareError, TypeAwareFileChanges,
    TypeAwareOutcome, TypeAwareSession, TypeAwareStatus, WarmTypeAwarePool,
    WarmTypeAwarePoolLimits, configured_type_coupling as analyze_type_coupling,
    discard_unverified_semantic_candidates, discover_companion, effective_run_external_code,
    inspect_symbol as inspect_type_aware_symbol, install_session_pool, merge_semantic_identity,
    merge_type_aware_meta, refine_audit,
    refine_configured_dead_code_results as refine_type_aware_results_with_config,
    refine_configured_dead_code_results_with_signatures as refine_type_aware_results_with_signatures,
    refine_programmatic_dead_code, refine_programmatic_dead_code_in_session, set_run_external_code,
    status as type_aware_status, symbol_impact as run_type_aware_symbol_impact,
    terminate_active_type_aware_sidecars, trace_symbol as run_type_aware_symbol_trace,
};

/// Supply the verified companion to the engine's health report.
pub fn programmatic_coupling(
    config: &fallow_config::ResolvedConfig,
    projects: &[std::path::PathBuf],
    _require: fallow_config::TypeAwareRequire,
) -> Result<fallow_types::envelope::TypeAwareMeta, fallow_output::ProgrammaticError> {
    analyze_type_coupling(&config.root, config, projects)
        .map(|outcome| outcome.type_aware.meta)
        .map_err(|error| {
            fallow_output::ProgrammaticError::new(error.to_string(), 2)
                .with_code("FALLOW_TYPE_AWARE_FAILED")
        })
}
