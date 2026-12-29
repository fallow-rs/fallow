//! Symbol trace types exposed through the engine boundary.

use crate::{EngineError, EngineResult, session::AnalysisSession};

use fallow_types::trace_chain::{DEFAULT_CALLEE_LIMIT, SymbolChainQuery, SymbolChainTrace};

#[path = "trace_chain_impl.rs"]
mod trace_chain_impl;

/// Run symbol-level call-chain tracing through an existing analysis session.
///
/// # Errors
///
/// Returns an error if parsing, graph construction, or retained module
/// analysis fails.
pub fn trace_symbol_chain_with_session(
    session: &AnalysisSession,
    query: SymbolChainQuery<'_>,
) -> EngineResult<Option<SymbolChainTrace>> {
    trace_symbol_chain_with_limit(session, query, Some(0))
}

/// Trace a symbol with a limit on resolved callee hops. Zero returns all hops.
///
/// # Errors
///
/// Returns an error if the session cannot build the module graph.
pub fn trace_symbol_chain_with_limit(
    session: &AnalysisSession,
    query: SymbolChainQuery<'_>,
    limit: Option<u16>,
) -> EngineResult<Option<SymbolChainTrace>> {
    let output = session.analyze_dead_code_with_shared_artifacts(true, true)?;
    let graph = output
        .graph
        .as_ref()
        .ok_or_else(|| EngineError::new("trace requires a retained module graph"))?;
    let modules = output.modules.as_deref().unwrap_or(&[]);
    let mut trace = trace_chain_impl::trace_symbol_chain(
        graph.as_graph(),
        modules,
        session.root(),
        query,
        limit.unwrap_or(DEFAULT_CALLEE_LIMIT),
    );
    if let Some(chain) = &mut trace {
        chain.apply_provenance(&output.trace_provenance);
    }
    Ok(trace)
}
