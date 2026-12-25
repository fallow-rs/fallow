//! Programmatic read-only graph and extraction query runner.
//!
//! Executes a batch of [`GraphQueryItem`] operations against one shared
//! `QueryIndex` built from the session's live `ModuleGraph`, resolved
//! modules, and extracted `ModuleInfo` slice, without running dead-code
//! detectors or spawning any external runtime.

use fallow_output::ProgrammaticError;
use serde::{Deserialize, Serialize};

use crate::graph_queries::{QueryIndex, SUPPORTED_QUERY_OPS, query_needs_complexity};
use crate::programmatic::AnalysisOptions;
use crate::programmatic::run::{ProgrammaticEntry, resolve_programmatic_run};

use super::{ProgrammaticResult, resolve_programmatic_analysis_context};

/// Maximum number of queries accepted in a single [`run_graph_query`] batch.
pub const MAX_GRAPH_QUERIES: usize = 32;

/// Current schema version for the `graph-query` report envelope.
pub const GRAPH_QUERY_SCHEMA_VERSION: u32 = 1;

/// All read-only query operations supported by [`run_graph_query`].
pub const SUPPORTED_GRAPH_QUERY_OPS: &[&str] = SUPPORTED_QUERY_OPS;

/// One read-only query operation and its optional JSON filter object.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphQueryItem {
    /// Operation name (for example `"graph.modules"`, `"graph.impactClosure"`,
    /// `"facts.imports"`, `"facts.callees"`, `"facts.complexity"`).
    pub op: String,
    /// Optional camelCase filter object for `op`.
    #[serde(default)]
    pub params: serde_json::Value,
}

/// Inputs to a batched [`run_graph_query`] call.
#[derive(Debug, Clone, Default)]
pub struct GraphQueryOptions {
    /// Shared project, root, config, cache, workspace, and cancellation options.
    pub analysis: AnalysisOptions,
    /// Ordered list of read-only queries executed against one shared index.
    pub queries: Vec<GraphQueryItem>,
}

/// Result for one [`GraphQueryItem`] in positional order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphQueryResultItem {
    /// Operation name echoed from the request.
    pub op: String,
    /// Structured query output.
    pub data: serde_json::Value,
}

/// Output of [`run_graph_query`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphQueryProgrammaticOutput {
    /// Query results aligned positionally with [`GraphQueryOptions::queries`].
    pub results: Vec<GraphQueryResultItem>,
}

fn validate_graph_query_options(options: &GraphQueryOptions) -> ProgrammaticResult<()> {
    if options.queries.is_empty() {
        return Err(
            ProgrammaticError::new("queries must contain at least one query item", 2)
                .with_code("FALLOW_INVALID_QUERY")
                .with_help(format!(
                    "Pass one or more {{ op, params }} entries. Supported ops: {}.",
                    SUPPORTED_QUERY_OPS.join(", ")
                ))
                .with_context("graph_query"),
        );
    }
    if options.queries.len() > MAX_GRAPH_QUERIES {
        return Err(ProgrammaticError::new(
            format!(
                "queries contains {} items, exceeding the limit of {MAX_GRAPH_QUERIES}",
                options.queries.len()
            ),
            2,
        )
        .with_code("FALLOW_INVALID_QUERY")
        .with_context("graph_query"));
    }
    for query in &options.queries {
        if !SUPPORTED_QUERY_OPS.contains(&query.op.as_str()) {
            return Err(ProgrammaticError::new(
                format!(
                    "unsupported query op '{}'; expected one of: {}",
                    query.op,
                    SUPPORTED_QUERY_OPS.join(", ")
                ),
                2,
            )
            .with_code("FALLOW_INVALID_QUERY")
            .with_context("graph_query"));
        }
    }

    if options
        .analysis
        .workspace
        .as_ref()
        .is_some_and(|ws| !ws.is_empty())
    {
        return Err(ProgrammaticError::new(
            "run_graph_query does not accept a top-level workspace option",
            2,
        )
        .with_code("FALLOW_INVALID_QUERY")
        .with_help("Pass `workspace` inside per-query `params` (for example on `graph.modules`).")
        .with_context("graph_query"));
    }
    if options.analysis.changed_since.is_some() || options.analysis.diff_file.is_some() {
        return Err(ProgrammaticError::new(
            "run_graph_query does not accept changed_since or diff_file options",
            2,
        )
        .with_code("FALLOW_INVALID_QUERY")
        .with_help(
            "Pass changed file paths to `graph.impactClosure` or `graph.affectedWorkspaces`, or filter with `params.files`.",
        )
        .with_context("graph_query"));
    }
    Ok(())
}

/// Execute a batch of read-only graph and fact queries against one built
/// module graph, reusing the warm parse store and persisted graph cache.
///
/// # Errors
///
/// Returns a structured [`ProgrammaticError`] for empty or oversized batches,
/// unknown query ops, invalid filter parameters, invalid config/root options,
/// or cancellation.
pub fn run_graph_query(
    options: &GraphQueryOptions,
) -> ProgrammaticResult<GraphQueryProgrammaticOutput> {
    validate_graph_query_options(options)?;

    let need_complexity = options
        .queries
        .iter()
        .any(|q| query_needs_complexity(&q.op));

    let resolved = resolve_programmatic_analysis_context(&options.analysis)?;
    resolved.install(|| {
        let run = resolve_programmatic_run(&options.analysis, &ProgrammaticEntry::TraceChain)?;
        let session = super::dead_code::load_dead_code_session(
            &super::dead_code::default_dead_code_options(&options.analysis),
            &resolved,
            &run,
        )?;

        let artifacts = session
            .build_query_artifacts(need_complexity)
            .map_err(|err| {
                super::dead_code::map_engine_error(
                    &err,
                    "graph query failed",
                    "FALLOW_GRAPH_QUERY_FAILED",
                    "graph_query",
                )
            })?;

        let index = QueryIndex::new(
            session.config(),
            artifacts.graph.as_graph(),
            &artifacts.resolved,
            &artifacts.modules,
            session.workspaces(),
        );

        let mut results = Vec::with_capacity(options.queries.len());
        for query in &options.queries {
            session.ensure_not_cancelled("graph query").map_err(|err| {
                super::dead_code::map_engine_error(
                    &err,
                    "graph query failed",
                    "FALLOW_GRAPH_QUERY_FAILED",
                    "graph_query",
                )
            })?;
            let data = index.answer_op(&query.op, &query.params).map_err(|msg| {
                ProgrammaticError::new(msg, 2)
                    .with_code("FALLOW_INVALID_QUERY")
                    .with_context("graph_query")
            })?;
            results.push(GraphQueryResultItem {
                op: query.op.clone(),
                data,
            });
        }

        Ok(GraphQueryProgrammaticOutput { results })
    })
}

/// Serialize a [`GraphQueryProgrammaticOutput`] as a Fallow JSON report with
/// `kind: "graph-query"`, `protocol_version`, and `schema_version`.
///
/// # Errors
///
/// Returns a [`ProgrammaticError`] if serialization fails.
pub fn serialize_graph_query_programmatic_json(
    output: GraphQueryProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    fallow_output::serialize_named_json_output(output, "graph-query").map_err(|err| {
        ProgrammaticError::new(format!("failed to serialize graph query output: {err}"), 2)
            .with_code("FALLOW_GRAPH_QUERY_FAILED")
            .with_context("graph_query")
    })
}
