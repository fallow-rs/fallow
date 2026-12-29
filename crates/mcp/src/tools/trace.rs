use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::params::{
    TraceChainParams, TraceCloneParams, TraceDependencyParams, TraceErrorParams, TraceExportParams,
    TraceFileParams, TraceImportPathParams,
};

use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::{
    DuplicationOptions, TraceCloneOptions, TraceCloneTarget, TraceDependencyOptions,
    TraceErrorOptions, TraceExportOptions, TraceFileOptions, TraceImportPathOptions,
    run_trace_clone, run_trace_dependency, run_trace_error, run_trace_file, run_trace_import_path,
    serialize_trace_clone_programmatic_json, serialize_trace_dependency_programmatic_json,
    serialize_trace_error_programmatic_json, serialize_trace_file_programmatic_json,
    serialize_trace_import_path_programmatic_json,
};
use fallow_types::trace_usage::{DependencyUsageQuery, SitePageRequest};
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::{
    api_runtime::{
        call_cancellation, json_success, programmatic_error_body, run_api_blocking, shared_params,
        typed_api_value, typed_tool_result,
    },
    duplication_mode_from_param, min_occurrences_from_param, min_tokens_from_param,
    require_non_empty,
    run_inputs::{ToolProduction, TypedTool, typed_call},
    typed_validation_error_body, validation_error_body,
};

pub async fn run_trace_chain_tool(params: TraceChainParams) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("trace", params, limit, run_trace_chain_report).await
}

pub(super) fn run_trace_chain_report(
    params: &TraceChainParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use fallow_types::trace_chain::{DEFAULT_TRACE_DEPTH, SymbolChainQuery, TraceDirections};

    let directions = TraceDirections {
        callers: params
            .callers
            .unwrap_or_else(|| params.callees != Some(true)),
        callees: params
            .callees
            .unwrap_or_else(|| params.callers != Some(true)),
    };
    if !directions.callers && !directions.callees {
        return Err(super::embedded::invalid(validation_error_body(
            "Select at least one direction with callers or callees.",
        )));
    }
    let target = &params.target;
    let analysis =
        super::embedded::analysis(shared_params!(target), target.production, None, token);
    let query = SymbolChainQuery {
        file: &target.file,
        symbol: &target.export_name,
        depth: params.depth.unwrap_or(DEFAULT_TRACE_DEPTH),
        directions,
    };
    let trace =
        fallow_engine::programmatic::run_trace_symbol_chain(&analysis, query, params.limit)?;
    fallow_output::serialize_trace_json_output(trace, None).map_err(super::embedded::serialization)
}

fn export_report(options: &TraceExportOptions) -> super::embedded::Report {
    use fallow_engine::programmatic::inspect::{FocusedTrace, run_focused_trace};
    run_focused_trace(
        &options.analysis,
        &options.file,
        FocusedTrace::Export(&options.export_name),
        &fallow_type_aware::InspectCompanion(&options.analysis, None),
    )
}

pub async fn run_trace_export_tool(params: TraceExportParams) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = match trace_export_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    };
    let result = run_api_blocking("trace_export", cancellation, move || {
        export_report(&options)
    })
    .await?;
    Ok(typed_tool_result("trace_export", result))
}

/// Run `trace_file` through the typed API.
pub async fn run_trace_file_tool(params: TraceFileParams) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = match trace_file_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    };
    let result = run_api_blocking("trace_file", cancellation, move || {
        run_trace_file(&options).and_then(serialize_trace_file_programmatic_json)
    })
    .await?
    .map_or_else(
        |err| CallToolResult::error(vec![ContentBlock::text(programmatic_error_body(&err))]),
        |value| json_success("trace_file", &value),
    );
    Ok(result)
}

/// Run `trace_import_path` through the typed API.
pub async fn run_trace_import_path_tool(
    params: TraceImportPathParams,
) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = match trace_import_path_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    };
    let result = run_api_blocking("trace_import_path", cancellation, move || {
        run_trace_import_path(&options).and_then(serialize_trace_import_path_programmatic_json)
    })
    .await?
    .map_or_else(
        |err| CallToolResult::error(vec![ContentBlock::text(programmatic_error_body(&err))]),
        |value| json_success("trace_import_path", &value),
    );
    Ok(result)
}

/// Run `trace_error` through the typed API.
pub async fn run_trace_error_tool(params: TraceErrorParams) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = trace_error_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    );
    let result = run_api_blocking("trace_error", cancellation, move || {
        run_trace_error(&options).and_then(serialize_trace_error_programmatic_json)
    })
    .await?
    .map_or_else(
        |err| CallToolResult::error(vec![ContentBlock::text(programmatic_error_body(&err))]),
        |value| json_success("trace_error", &value),
    );
    Ok(result)
}

/// Run `trace_dependency` through the typed API.
pub async fn run_trace_dependency_tool(
    params: TraceDependencyParams,
) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = match trace_dependency_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    };
    let result = run_api_blocking("trace_dependency", cancellation, move || {
        run_trace_dependency(&options).and_then(serialize_trace_dependency_programmatic_json)
    })
    .await?
    .map_or_else(
        |err| CallToolResult::error(vec![ContentBlock::text(programmatic_error_body(&err))]),
        |value| json_success("trace_dependency", &value),
    );
    Ok(result)
}

/// Run `trace_clone` through the typed API.
pub async fn run_trace_clone_tool(params: TraceCloneParams) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = match trace_clone_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    };
    let result = run_api_blocking("trace_clone", cancellation, move || {
        run_trace_clone(&options).and_then(serialize_trace_clone_programmatic_json)
    })
    .await?
    .map_or_else(
        |err| CallToolResult::error(vec![ContentBlock::text(programmatic_error_body(&err))]),
        |value| json_success("trace_clone", &value),
    );
    Ok(result)
}

/// The Code Mode form of [`run_trace_export_tool`]: `Ok(None)` asks the
/// caller to run the CLI.
pub fn run_trace_export_api_value(
    params: &TraceExportParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    let options = trace_export_options_from_params(params, cancellation, EnvSnapshot::capture())?;
    typed_api_value(export_report(&options))
}

pub fn run_trace_file_api_value(
    params: &TraceFileParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<serde_json::Value, String> {
    let options = trace_file_options_from_params(params, cancellation, EnvSnapshot::capture())?;
    run_trace_file(&options)
        .and_then(serialize_trace_file_programmatic_json)
        .map_err(|err| programmatic_error_body(&err))
}

pub fn run_trace_dependency_api_value(
    params: &TraceDependencyParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<serde_json::Value, String> {
    let options =
        trace_dependency_options_from_params(params, cancellation, EnvSnapshot::capture())?;
    run_trace_dependency(&options)
        .and_then(serialize_trace_dependency_programmatic_json)
        .map_err(|err| programmatic_error_body(&err))
}

pub fn run_trace_clone_api_value(
    params: &TraceCloneParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<serde_json::Value, String> {
    let options = trace_clone_options_from_params(params, cancellation, EnvSnapshot::capture())?;
    run_trace_clone(&options)
        .and_then(serialize_trace_clone_programmatic_json)
        .map_err(|err| programmatic_error_body(&err))
}

pub(super) fn trace_export_options_from_params(
    params: &TraceExportParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<TraceExportOptions, String> {
    require_non_empty("file", &params.file).map_err(validation_error_body)?;
    require_non_empty("export_name", &params.export_name).map_err(validation_error_body)?;
    Ok(TraceExportOptions {
        analysis: typed_call(
            TypedTool::TraceExport,
            shared_params!(params),
            ToolProduction::global(params.production),
            env,
            cancellation,
        )
        .analysis,
        file: params.file.clone(),
        export_name: params.export_name.clone(),
    })
}

pub(super) fn trace_file_options_from_params(
    params: &TraceFileParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<TraceFileOptions, String> {
    require_non_empty("file", &params.file).map_err(validation_error_body)?;
    Ok(TraceFileOptions {
        analysis: typed_call(
            TypedTool::TraceFile,
            shared_params!(params),
            ToolProduction::global(params.production),
            env,
            cancellation,
        )
        .analysis,
        file: params.file.clone(),
    })
}

pub(super) fn trace_import_path_options_from_params(
    params: &TraceImportPathParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<TraceImportPathOptions, String> {
    require_non_empty("from", &params.from).map_err(validation_error_body)?;
    require_non_empty("to", &params.to).map_err(validation_error_body)?;
    Ok(TraceImportPathOptions {
        analysis: typed_call(
            TypedTool::TraceImportPath,
            shared_params!(params),
            ToolProduction::global(params.production),
            env,
            cancellation,
        )
        .analysis,
        from: params.from.clone(),
        to: params.to.clone(),
        eager_only: false,
    })
}

/// The `source` label reported back when the caller supplied none. An MCP
/// caller pastes the trace itself rather than naming a file, so the honest
/// label is where it arrived from, not a path that does not exist.
const MCP_TRACE_SOURCE: &str = "mcp";

/// Build the typed options without pre-validating `trace`.
///
/// The API layer refuses an empty or oversized trace with a `code`, a `help`
/// and a `context`; short-circuiting the empty case here replaced that with a
/// bare `{error, message, exit_code}` body, so the weakest refusal on the tool
/// was the one an agent hits first.
pub(super) fn trace_error_options_from_params(
    params: &TraceErrorParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> TraceErrorOptions {
    let source = params
        .source
        .as_deref()
        .map(str::trim)
        .filter(|source| !source.is_empty())
        .unwrap_or(MCP_TRACE_SOURCE);
    TraceErrorOptions {
        analysis: typed_call(
            TypedTool::TraceError,
            shared_params!(params),
            ToolProduction::global(params.production),
            env,
            cancellation,
        )
        .analysis,
        trace: params.trace.clone(),
        source: source.to_string(),
    }
}

pub(super) fn trace_dependency_options_from_params(
    params: &TraceDependencyParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<TraceDependencyOptions, String> {
    require_non_empty("package_name", &params.package_name).map_err(validation_error_body)?;
    Ok(TraceDependencyOptions {
        analysis: typed_call(
            TypedTool::TraceDependency,
            shared_params!(params),
            ToolProduction::global(params.production),
            env,
            cancellation,
        )
        .analysis,
        package_name: params.package_name.clone(),
        usage: dependency_usage_query(params)?,
    })
}

/// Whether the call asks for a page of usage sites.
fn sites_requested(params: &TraceDependencyParams) -> bool {
    params.specifiers.is_some()
        || params.sites == Some(true)
        || params.limit.is_some()
        || params.cursor.is_some()
}

/// Whether the call asks for the `usage` object.
fn usage_requested(params: &TraceDependencyParams) -> bool {
    params.usage == Some(true) || params.closure_depth.is_some() || sites_requested(params)
}

/// The validated usage query, or `None` when no usage parameter is set. The
/// API constructor checks the ranges that the JSON schema declares.
fn dependency_usage_query(
    params: &TraceDependencyParams,
) -> Result<Option<DependencyUsageQuery>, String> {
    if !usage_requested(params) {
        return Ok(None);
    }
    let sites = sites_requested(params).then(|| SitePageRequest {
        limit: params
            .limit
            .unwrap_or(fallow_types::trace_usage::DEFAULT_USAGE_SITE_LIMIT),
        cursor: params.cursor.clone(),
    });
    DependencyUsageQuery::new(
        params.specifiers.clone().unwrap_or_default(),
        sites,
        params.closure_depth,
    )
    .map(Some)
    .map_err(|err| validation_error_body(err.to_string()))
}

pub(super) fn trace_clone_options_from_params(
    params: &TraceCloneParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<TraceCloneOptions, String> {
    Ok(TraceCloneOptions {
        duplication: DuplicationOptions {
            analysis: typed_call(
                TypedTool::TraceClone,
                shared_params!(params),
                ToolProduction::default(),
                env,
                cancellation,
            )
            .analysis,
            mode: duplication_mode_from_param(params.mode.as_deref())?,
            near: params.near,
            min_tokens: min_tokens_from_param(params.min_tokens)?,
            min_lines: params.min_lines.map(|value| value as usize),
            min_occurrences: min_occurrences_from_param(params.min_occurrences)?,
            threshold: super::duplication_threshold_from_param(params.threshold)?,
            skip_local: params.skip_local,
            ignore_symlinks: params.ignore_symlinks,
            cross_language: params.cross_language,
            ignore_imports: params.ignore_imports,
            ..DuplicationOptions::default()
        },
        target: trace_clone_target(params)?,
    })
}

fn trace_clone_target(params: &TraceCloneParams) -> Result<TraceCloneTarget, String> {
    let has_location = params.file.is_some() || params.line.is_some();
    let has_fingerprint = params
        .fingerprint
        .as_deref()
        .is_some_and(|fp| !fp.trim().is_empty());

    match (has_location, has_fingerprint) {
        (true, true) => Err(typed_validation_error_body(
            "provide either file + line OR fingerprint, not both",
            "FALLOW_INVALID_TRACE_OPTIONS",
            "Pass file and line to trace a source location, or pass fingerprint from analyze (kind = duplication).",
            "trace_clone",
        )),
        (false, false) => Err(typed_validation_error_body(
            "provide file + line (a clone location) or fingerprint (a dup:<id> from analyze with kind = duplication)",
            "FALLOW_INVALID_TRACE_OPTIONS",
            "Pass file and line to trace a source location, or pass fingerprint from analyze (kind = duplication).",
            "trace_clone",
        )),
        (true, false) => trace_clone_location_target(params),
        (false, true) => Ok(TraceCloneTarget::Fingerprint(
            params
                .fingerprint
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_string(),
        )),
    }
}

fn trace_clone_location_target(params: &TraceCloneParams) -> Result<TraceCloneTarget, String> {
    let file = params.file.as_deref().unwrap_or_default();
    if file.trim().is_empty() {
        return Err(typed_validation_error_body(
            "file must not be empty",
            "FALLOW_INVALID_TRACE_OPTIONS",
            "Pass a project-relative file path with line, or pass fingerprint.",
            "trace_clone.file",
        ));
    }

    match params.line {
        None => Err(typed_validation_error_body(
            "line is required with file",
            "FALLOW_INVALID_TRACE_OPTIONS",
            "Pass a 1-based line number with file, or pass fingerprint.",
            "trace_clone.line",
        )),
        Some(0) => Err(typed_validation_error_body(
            "line must be greater than 0",
            "FALLOW_INVALID_TRACE_OPTIONS",
            "Pass a 1-based line number with file.",
            "trace_clone.line",
        )),
        Some(line) => Ok(TraceCloneTarget::Location {
            file: file.to_string(),
            line,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty `trace` is a refused input, and every other refusal on this
    /// tool (the oversized trace beside it, the sibling trace tools) carries a
    /// `code`, a `help` and a `context`. If MCP validates the field itself, the
    /// call never reaches the API's typed error and loses that shape.
    #[tokio::test]
    async fn empty_trace_is_refused_with_the_typed_error_shape() {
        let params: TraceErrorParams = serde_json::from_value(serde_json::json!({
            "trace": "   ",
        }))
        .expect("trace error params");

        let result = run_trace_error_tool(params)
            .await
            .expect("empty trace stays a tool result");

        assert_eq!(result.is_error, Some(true));
        let ContentBlock::Text(text) = result.content.first().expect("refusal body") else {
            panic!("refusal body must be text");
        };
        let body: serde_json::Value =
            serde_json::from_str(&text.text).expect("refusal body is JSON");
        assert_eq!(body["error"], true);
        assert_eq!(body["exit_code"], 2);
        assert_eq!(body["code"], "FALLOW_INVALID_TRACE_OPTIONS");
        assert_eq!(body["context"], "trace_error");
        assert!(
            body["help"].as_str().is_some_and(|help| !help.is_empty()),
            "a refusal without a help leaves the caller guessing: {body}"
        );
    }

    #[tokio::test]
    async fn oversized_trace_is_refused_with_the_documented_error_code() {
        const OVERSIZED_TRACE_BYTES: usize = 1024 * 1024 + 1;
        let params: TraceErrorParams = serde_json::from_value(serde_json::json!({
            "trace": "x".repeat(OVERSIZED_TRACE_BYTES),
        }))
        .expect("trace error params");

        let result = run_trace_error_tool(params)
            .await
            .expect("oversized trace stays a tool result");

        assert_eq!(result.is_error, Some(true));
        let ContentBlock::Text(text) = result.content.first().expect("refusal body") else {
            panic!("refusal body must be text");
        };
        let body: serde_json::Value =
            serde_json::from_str(&text.text).expect("refusal body is JSON");
        assert_eq!(body["error"], true);
        assert_eq!(body["exit_code"], 2);
        assert_eq!(body["code"], "FALLOW_INVALID_TRACE_OPTIONS");
        assert_eq!(body["context"], "trace_error");
        assert!(
            body["help"].as_str().is_some_and(|help| !help.is_empty()),
            "a refusal without a help leaves the caller guessing: {body}"
        );
    }

    #[test]
    fn trace_clone_target_refusals_carry_typed_error_code() {
        for (params, expected_context) in [
            (TraceCloneParams::default(), "trace_clone"),
            (
                TraceCloneParams {
                    line: Some(10),
                    ..TraceCloneParams::default()
                },
                "trace_clone.file",
            ),
            (
                TraceCloneParams {
                    file: Some("   ".to_string()),
                    line: Some(10),
                    ..TraceCloneParams::default()
                },
                "trace_clone.file",
            ),
            (
                TraceCloneParams {
                    file: Some("src/a.ts".to_string()),
                    ..TraceCloneParams::default()
                },
                "trace_clone.line",
            ),
            (
                TraceCloneParams {
                    file: Some("src/a.ts".to_string()),
                    line: Some(0),
                    ..TraceCloneParams::default()
                },
                "trace_clone.line",
            ),
        ] {
            let err = trace_clone_options_from_params(&params, None, EnvSnapshot::capture())
                .expect_err("invalid clone target must fail");
            let body: serde_json::Value = serde_json::from_str(&err).expect("refusal body is JSON");
            assert_eq!(body["error"], true, "{body}");
            assert_eq!(body["exit_code"], 2, "{body}");
            assert_eq!(body["code"], "FALLOW_INVALID_TRACE_OPTIONS", "{body}");
            assert_eq!(body["context"], expected_context, "{body}");
            assert!(
                body["help"].as_str().is_some_and(|help| !help.is_empty()),
                "missing help: {body}"
            );
        }
    }

    #[test]
    fn trace_clone_forwards_near_detection() {
        let params = TraceCloneParams {
            fingerprint: Some("dup:12345678".to_string()),
            near: Some(true),
            ..TraceCloneParams::default()
        };
        assert_eq!(
            trace_clone_options_from_params(&params, None, EnvSnapshot::capture())
                .expect("trace clone options")
                .duplication
                .near,
            Some(true)
        );
    }

    #[test]
    fn typed_dead_code_traces_forward_remote_extends_opt_in() {
        for (value, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
            let export: TraceExportParams = serde_json::from_value(serde_json::json!({
                "file": "src/main.ts",
                "export_name": "main",
                "allow_remote_extends": value,
            }))
            .expect("trace export params");
            let file: TraceFileParams = serde_json::from_value(serde_json::json!({
                "file": "src/main.ts",
                "allow_remote_extends": value,
            }))
            .expect("trace file params");
            let dependency: TraceDependencyParams = serde_json::from_value(serde_json::json!({
                "package_name": "react",
                "allow_remote_extends": value,
            }))
            .expect("trace dependency params");

            assert_eq!(
                trace_export_options_from_params(&export, None, EnvSnapshot::capture())
                    .expect("trace export options")
                    .analysis
                    .allow_remote_extends,
                expected
            );
            assert_eq!(
                trace_file_options_from_params(&file, None, EnvSnapshot::capture())
                    .expect("trace file options")
                    .analysis
                    .allow_remote_extends,
                expected
            );
            assert_eq!(
                trace_dependency_options_from_params(&dependency, None, EnvSnapshot::capture())
                    .expect("trace dependency options")
                    .analysis
                    .allow_remote_extends,
                expected
            );
        }
    }

    #[tokio::test]
    async fn configured_type_aware_runs_in_process() {
        use super::super::api_runtime::write_type_aware_config;
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","main":"index.ts"}"#,
        )
        .expect("write package");
        std::fs::write(project.path().join("index.ts"), "export const a = 1;\n")
            .expect("write source");
        let params = || TraceExportParams {
            file: "index.ts".to_string(),
            export_name: "a".to_string(),
            root: Some(project.path().display().to_string()),
            config: None,
            allow_remote_extends: None,
            production: None,
            no_cache: Some(true),
            threads: None,
        };
        assert!(
            run_trace_export_api_value(&params(), None)
                .expect("typed trace")
                .is_some(),
            "a syntactic config stays on the typed route"
        );

        write_type_aware_config(project.path(), r#"{"typeAware":{"enabled":true}}"#);

        let result = run_trace_export_tool(params())
            .await
            .expect("in-process trace");
        if result.is_error == Some(true) {
            assert!(
                result.content[0]
                    .as_text()
                    .unwrap()
                    .text
                    .contains("Type-aware trace failed")
            );
        } else {
            assert!(result.structured_content.is_some());
        }
    }
}

#[cfg(test)]
mod shared_settings_tests {
    use super::super::shared_settings::Scope;
    use super::*;

    #[test]
    fn every_shared_param_reaches_the_options() {
        super::super::shared_settings::assert_shared_settings(
            "trace_export",
            &serde_json::json!({ "file": "src/a.ts", "export_name": "used" }),
            Scope::PRODUCTION,
            |params: &TraceExportParams| {
                trace_export_options_from_params(params, None, EnvSnapshot::capture())
                    .expect("options")
                    .analysis
            },
        );
        super::super::shared_settings::assert_shared_settings(
            "trace_file",
            &serde_json::json!({ "file": "src/a.ts" }),
            Scope::PRODUCTION,
            |params: &TraceFileParams| {
                trace_file_options_from_params(params, None, EnvSnapshot::capture())
                    .expect("options")
                    .analysis
            },
        );
        super::super::shared_settings::assert_shared_settings(
            "trace_dependency",
            &serde_json::json!({ "package_name": "react" }),
            Scope::PRODUCTION,
            |params: &TraceDependencyParams| {
                trace_dependency_options_from_params(params, None, EnvSnapshot::capture())
                    .expect("options")
                    .analysis
            },
        );
        super::super::shared_settings::assert_shared_settings(
            "trace_clone",
            &serde_json::json!({ "fingerprint": "dup:0123abcd" }),
            Scope::NONE,
            |params: &TraceCloneParams| {
                trace_clone_options_from_params(params, None, EnvSnapshot::capture())
                    .expect("options")
                    .duplication
                    .analysis
            },
        );
    }
}
