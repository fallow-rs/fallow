//! Verified TypeScript and similar-code companion clients.
#![warn(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        reason = "tests use expect to keep fixture setup concise"
    )
)]

type ProgrammaticResult<T> = Result<T, fallow_output::ProgrammaticError>;

// The schema must cover the concrete report type that the engine supplies.
#[cfg(feature = "schema")]
const _: () = {
    const fn require_schema<T: schemars::JsonSchema>() {}
    require_schema::<
        fallow_output::output_contracts::FallowOutput<
            fallow_engine::duplicates::EngineCloneMetadata,
        >,
    >();
};

mod companion_install;
/// Local advisory similar-code discovery and provider status.
pub mod similar_code;
mod type_aware;

pub use similar_code::runtime::{
    inspect_similar_code, parse_similar_code_candidate_snapshot, review_similar_code,
    run_similar_code, select_similar_code_candidate_snapshot,
};
#[cfg(feature = "mutation")]
pub use type_aware::mutation::{run_mutation, run_mutation_with_progress};
pub use type_aware::{
    DEFAULT_BACKEND_FAMILY as DEFAULT_TYPE_AWARE_BACKEND_FAMILY, SemanticCouplingOutcome,
    SemanticDeadCodeOutcome, SemanticInspectOutcome, TypeAwareError, TypeAwareFileChanges,
    TypeAwareOutcome, TypeAwareSession, TypeAwareStatus,
    configured_type_coupling as analyze_type_coupling, discard_unverified_semantic_candidates,
    discover_companion, inspect_symbol as inspect_type_aware_symbol, merge_semantic_identity,
    merge_type_aware_meta,
    refine_configured_dead_code_results as refine_type_aware_results_with_config,
    refine_configured_dead_code_results_with_signatures as refine_type_aware_results_with_signatures,
    refine_programmatic_dead_code, refine_programmatic_dead_code_in_session,
    shutdown_type_aware_sidecars, status as type_aware_status,
    symbol_impact as run_type_aware_symbol_impact, symbol_impact as type_aware_symbol_impact,
    terminate_active_type_aware_sidecars, trace_symbol as run_type_aware_symbol_trace,
    trace_symbol as trace_type_aware_symbol,
};
