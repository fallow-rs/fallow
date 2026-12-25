//! Shared request execution for MCP and the isolated Code Mode worker.
use super::api_runtime::{self, EnvScope, SharedParams};
use fallow_engine::programmatic::{
    AnalysisOptions, WriteGate,
    run::{EnvSnapshot, HostInputs, Surface},
};
use fallow_output::ProgrammaticError;
use rmcp::{
    ErrorData,
    model::{CallToolResult, ContentBlock},
};
use serde_json::Value;
use std::sync::{Arc, atomic::AtomicBool};

pub(super) type Token = Option<Arc<AtomicBool>>;
pub(super) type Report = Result<Value, ProgrammaticError>;

pub(super) async fn call<P: Send + 'static>(
    name: &'static str,
    params: P,
    limit: Option<usize>,
    run: fn(&P, Token) -> Report,
) -> Result<CallToolResult, ErrorData> {
    call_with_gate(name, params, limit, None, run).await
}

/// [`call`] for a tool that writes project files behind `write_gate`.
pub(super) async fn call_with_gate<P: Send + 'static>(
    name: &'static str,
    params: P,
    limit: Option<usize>,
    write_gate: Option<Arc<WriteGate>>,
    run: fn(&P, Token) -> Report,
) -> Result<CallToolResult, ErrorData> {
    let token = api_runtime::call_cancellation();
    let result =
        api_runtime::run_gated_api_blocking(name, Arc::clone(&token), write_gate, move || {
            run(&params, Some(token))
        })
        .await?;
    Ok(match result {
        Ok(Value::String(text)) => {
            let limit = super::output_limit(limit);
            if text.len() > limit {
                super::over_limit_result(
                    &super::OverLimit {
                        tool: name,
                        stream: "result",
                        context: "typed",
                        captured: &text,
                        total: text.len(),
                    },
                    limit,
                )
            } else {
                CallToolResult::success(vec![ContentBlock::text(text)])
            }
        }
        Ok(mut value) => {
            let _ = super::PRESENTATION.try_with(|options| options.apply(&mut value));
            api_runtime::json_success_with_limit(name, &value, super::output_limit(limit))
        }
        Err(error) => CallToolResult::error(vec![ContentBlock::text(
            api_runtime::programmatic_error_body(&error),
        )]),
    })
}

pub(super) fn analysis(
    shared: SharedParams<'_>,
    production: Option<bool>,
    workspace: Option<&str>,
    token: Token,
) -> AnalysisOptions {
    let env = EnvSnapshot::capture();
    let shared = api_runtime::shared_analysis_options(shared, EnvScope::Own, &env, token);
    AnalysisOptions {
        host: Some(HostInputs {
            surface: Surface::Mcp,
            env,
        }),
        production: production.unwrap_or(false),
        production_override: production,
        workspace: api_runtime::workspace_patterns_from_param(workspace),
        ..shared
    }
}

pub(super) fn invalid(message: String) -> ProgrammaticError {
    let body = serde_json::from_str::<Value>(&message).ok();
    ProgrammaticError::new(
        body.as_ref()
            .and_then(|v| v["message"].as_str())
            .map_or(message, str::to_owned),
        2,
    )
    .with_code(
        body.as_ref()
            .and_then(|v| v["code"].as_str())
            .unwrap_or("FALLOW_INVALID_INPUT")
            .to_owned(),
    )
}
pub(super) fn serialization(error: impl std::fmt::Display) -> ProgrammaticError {
    ProgrammaticError::new(error.to_string(), 2)
}
