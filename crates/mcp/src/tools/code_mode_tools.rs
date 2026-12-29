use fallow_engine::programmatic::CombinedFlags;
use fallow_engine::programmatic::ComplexityFlags;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use crate::params::{
    AnalyzeParams, CombinedParams, FeatureFlagsParams, ListBoundariesParams, ProjectInfoParams,
    TraceCloneParams, TraceDependencyParams, TraceExportParams, TraceFileParams,
};

use fallow_config::DetectionMode as DuplicationMode;
use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::{
    CombinedOptions, ComplexityOptions, CoverageInputs, DuplicationOptions, run_combined,
    serialize_combined_programmatic_json,
};
use fallow_output::explain::serialize_explain_programmatic_json;

use super::super::{
    VALID_DUPLICATION_MODES,
    analyze::run_changed_api_value,
    api_runtime::{
        non_empty_path, non_empty_string, programmatic_error_body, resolve_typed_coverage_inputs,
        shared_params, typed_api_value, typed_type_aware, workspace_patterns_from_param,
    },
    duplication_threshold_from_param,
    flags::run_feature_flags_api_value,
    list_boundaries::run_list_boundaries_api_value,
    project_info::run_project_info_api_value,
    run_inputs::{ToolProduction, TypedTool, typed_call},
    trace::{
        run_trace_clone_api_value, run_trace_dependency_api_value, run_trace_export_api_value,
        run_trace_file_api_value,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CodeModeTool {
    Analyze,
    Combined,
    ChangedDeadCode,
    SecurityCandidates,
    FindDuplication,
    ProjectInfo,
    TraceExport,
    TraceFile,
    ImpactClosure,
    GraphQuery,
    TraceDependency,
    TraceClone,
    CheckHealth,
    Audit,
    FallowExplain,
    ListBoundaries,
    FeatureFlags,
    CheckRuntimeCoverage,
    GetHotPaths,
    GetBlastRadius,
    GetImportance,
    GetCleanupCandidates,
    CheckArchitecture,
    Guard,
    Target,
    ImportPath,
    ErrorTrace,
    Symbol,
    SymbolChain,
    SymbolImpact,
    Suppressions,
    Decision,
    Brief,
    CloudContext,
    CloudReview,
    CloudChanges,
}
impl CodeModeTool {
    const OPERATIONS: &[(Self, &str)] = &[
        (Self::Analyze, "dead-code"),
        (Self::Combined, "combined"),
        (Self::SecurityCandidates, ""),
        (Self::FindDuplication, "duplication"),
        (Self::ProjectInfo, "info"),
        (Self::TraceExport, "export"),
        (Self::TraceFile, "file"),
        (Self::ImpactClosure, "impact-closure"),
        (Self::GraphQuery, "query"),
        (Self::TraceDependency, "dependency"),
        (Self::TraceClone, "clone"),
        (Self::CheckHealth, "health"),
        (Self::Audit, "report"),
        (Self::FallowExplain, ""),
        (Self::ListBoundaries, "boundaries"),
        (Self::FeatureFlags, "flags"),
        (Self::CheckRuntimeCoverage, "summary"),
        (Self::GetHotPaths, "hot-paths"),
        (Self::GetBlastRadius, "blast-radius"),
        (Self::GetImportance, "importance"),
        (Self::GetCleanupCandidates, "cleanup-candidates"),
        (Self::CheckArchitecture, "architecture"),
        (Self::Guard, ""),
        (Self::Target, "target"),
        (Self::ImportPath, "import-path"),
        (Self::ErrorTrace, "error"),
        (Self::Symbol, "symbol"),
        (Self::SymbolChain, "symbol-chain"),
        (Self::SymbolImpact, "symbol-impact"),
        (Self::Suppressions, "suppressions"),
        (Self::Decision, "decision-surface"),
        (Self::Brief, "brief"),
        (Self::CloudContext, "cloud-context"),
        (Self::CloudReview, "cloud-review-packet"),
        (Self::CloudChanges, "cloud-deployment-changes"),
    ];

    #[cfg(test)]
    fn all() -> impl Iterator<Item = &'static Self> {
        Self::OPERATIONS
            .iter()
            .map(|(tool, _)| tool)
            .chain([&Self::ChangedDeadCode])
    }

    /// Refusal for a tool name the sandbox does not expose. The allowlist is
    /// in hand at the refusal, so a near miss names the tool the caller meant
    /// instead of making it re-read the manifest.
    fn unknown_code_mode_tool_message(name: &str) -> String {
        let allowlist = fallow_types::mcp_manifest::code_mode_allowlist();
        let names: Vec<&str> = allowlist
            .iter()
            .flat_map(|(alias, wire)| [*alias, *wire])
            .collect();
        fallow_config::levenshtein::closest_match(name, names).map_or_else(
            || format!("unsupported code mode fallow tool '{name}'"),
            |nearest| {
                format!("unsupported code mode fallow tool '{name}'; did you mean '{nearest}'?")
            },
        )
    }

    /// Find the tool of a host call and check its params. Blank scopes leave
    /// `params` here, so the root check, the memo key and the analysis read
    /// the same call.
    pub(super) fn resolve(name: &str, params: &mut serde_json::Value) -> Result<Self, String> {
        match name {
            "fix_apply" | "fix_preview" => {
                return Err("Code Mode does not expose fix tools.".into());
            }
            "similar_code" => {
                return Err(concat!(
                    "Use standalone MCP similar_code ",
                    "with its dedicated 15-minute timeout."
                )
                .into());
            }
            "mutation" => {
                return Err(
                    "mutation testing is not exposed through Code Mode. Use mutation.".into(),
                );
            }
            _ => {}
        }
        let Some((_, wire)) = CODE_MODE_ALIASES
            .iter()
            .find(|(alias, wire)| name == *wire || name == *alias)
        else {
            return Err(
                retired_call(name).unwrap_or_else(|| Self::unknown_code_mode_tool_message(name))
            );
        };
        let group = crate::routes::group(wire).ok_or("Unknown tool")?;
        let args = params.as_object_mut().ok_or("Expected an object.")?;
        let kind = group
            .validate(args)
            .map_err(|error| format!("invalid tool params: {error}"))?;
        crate::routes::drop_blank_scopes(args);
        let tool = Self::OPERATIONS
            .iter()
            .find(|(tool, op)| *op == kind && tool.name() == *wire)
            .map(|(tool, _)| *tool)
            .ok_or_else(|| format!("Use the standalone {name} tool for {kind}."))?;
        if tool == Self::Analyze
            && args.contains_key("changed_since")
            && args.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "root"
                        | "kind"
                        | "config"
                        | "changed_since"
                        | "no_cache"
                        | "threads"
                        | "workspace"
                        | "allow_remote_extends"
                        | "production"
                        | "include_entry_exports"
                        | "show_cascade"
                        | "no_baseline"
                        | "report_only"
                        | "findings_gate"
                        | "fail_on_findings"
                )
            })
        {
            return Ok(Self::ChangedDeadCode);
        }
        Ok(tool)
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Analyze
            | Self::Combined
            | Self::ChangedDeadCode
            | Self::FindDuplication
            | Self::CheckHealth
            | Self::FeatureFlags
            | Self::CheckArchitecture => "analyze",
            Self::SecurityCandidates => "security",
            Self::ProjectInfo | Self::ListBoundaries | Self::Suppressions => "project",
            Self::TraceExport
            | Self::TraceFile
            | Self::ImpactClosure
            | Self::GraphQuery
            | Self::Target => "inspect",
            Self::TraceDependency
            | Self::TraceClone
            | Self::ImportPath
            | Self::ErrorTrace
            | Self::Symbol
            | Self::SymbolChain
            | Self::SymbolImpact => "trace",
            Self::Audit | Self::Decision | Self::Brief => "audit",
            Self::FallowExplain => "explain",
            Self::CheckRuntimeCoverage
            | Self::GetHotPaths
            | Self::GetBlastRadius
            | Self::GetImportance
            | Self::GetCleanupCandidates
            | Self::CloudContext
            | Self::CloudReview
            | Self::CloudChanges => "coverage",
            Self::Guard => "guard",
        }
    }
    #[cfg(test)]
    pub(super) fn from_name(name: &str) -> Result<Self, String> {
        Self::resolve(name, &mut serde_json::json!({}))
    }
    /// Which of Code Mode's two execution paths this host call takes.
    pub(super) fn backing(self) -> CodeModeBacking {
        if api_route(self).is_some() {
            CodeModeBacking::Api
        } else {
            CodeModeBacking::Subprocess
        }
    }
}

/// The sandbox cancels analyses cooperatively and stops cloud children at the deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CodeModeBacking {
    Api,
    Subprocess,
}

fn import_path(
    params: serde_json::Value,
    token: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    let options = crate::tools::trace::trace_import_path_options_from_params(
        &parse_params(params)?,
        token,
        EnvSnapshot::capture(),
    )?;
    use fallow_engine::programmatic::{
        run_trace_import_path, serialize_trace_import_path_programmatic_json,
    };
    run_trace_import_path(&options)
        .and_then(serialize_trace_import_path_programmatic_json)
        .map(Some)
        .map_err(|error| programmatic_error_body(&error))
}

fn error_trace(
    params: serde_json::Value,
    token: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    let options = crate::tools::trace::trace_error_options_from_params(
        &parse_params(params)?,
        token,
        EnvSnapshot::capture(),
    );
    use fallow_engine::programmatic::{run_trace_error, serialize_trace_error_programmatic_json};
    run_trace_error(&options)
        .and_then(serialize_trace_error_programmatic_json)
        .map(Some)
        .map_err(|error| programmatic_error_body(&error))
}

fn decision_surface(
    params: serde_json::Value,
    token: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    let options = crate::tools::decision_surface::decision_surface_options_from_params(
        &parse_params(params)?,
        token,
        EnvSnapshot::capture(),
    );
    use fallow_engine::programmatic::{
        run_decision_surface, serialize_decision_surface_programmatic_json,
    };
    run_decision_surface(&options)
        .and_then(serialize_decision_surface_programmatic_json)
        .map(Some)
        .map_err(|error| programmatic_error_body(&error))
}

/// The in-process route for a host call, or `None` when the call belongs to a
/// child process.
///
/// This match is the only place a tool's backing is decided:
/// [`CodeModeTool::backing`] reads it and [`run_api_tool`] runs it, so neither
/// can claim a route the other does not have and no dispatch arm can go
/// unreachable.
fn api_route(tool: CodeModeTool) -> Option<ApiRoute> {
    macro_rules! report_route {
        ($report:path) => {
            Some(|params, token| typed_api_value($report(&parse_params(params)?, token)))
        };
    }
    match tool {
        CodeModeTool::ImportPath => Some(import_path),
        CodeModeTool::ErrorTrace => Some(error_trace),
        CodeModeTool::Decision => Some(decision_surface),
        CodeModeTool::Combined => Some(call_combined),
        CodeModeTool::Analyze | CodeModeTool::ChangedDeadCode => Some(|params, cancellation| {
            let params: AnalyzeParams = parse_params(params)?;
            run_changed_api_value(&params, cancellation)
        }),
        CodeModeTool::ProjectInfo => Some(call_project_info),
        CodeModeTool::TraceExport => Some(call_trace_export),
        CodeModeTool::TraceFile => Some(call_trace_file),
        CodeModeTool::TraceDependency => Some(call_trace_dependency),
        CodeModeTool::TraceClone => Some(call_trace_clone),
        CodeModeTool::FallowExplain => Some(|params, _cancellation| {
            if let Some(name) = params["tool"].as_str()
                && params.get("rule").is_none()
            {
                return crate::tool_guides::tool_guide(name)
                    .map(crate::resources::tool_guide_payload)
                    .map(Some)
                    .ok_or_else(|| format!("Unknown tool '{name}'."));
            }
            if params.get("tool").is_some() {
                return Err("Use exactly one of rule or tool.".into());
            }
            let rule = params["rule"].as_str().ok_or("Set rule or tool.")?;
            serialize_explain_programmatic_json(rule, None)
                .map(Some)
                .map_err(|error| error.message)
        }),
        CodeModeTool::FeatureFlags => Some(call_feature_flags),
        CodeModeTool::ListBoundaries => Some(call_list_boundaries),
        CodeModeTool::CheckArchitecture => Some(call_check_architecture),
        CodeModeTool::FindDuplication => Some(call_find_duplication),
        CodeModeTool::CheckHealth => Some(call_check_health),
        CodeModeTool::Audit => Some(call_audit),
        CodeModeTool::SecurityCandidates => {
            report_route!(crate::tools::security::run_security_candidates_report)
        }
        CodeModeTool::ImpactClosure => {
            report_route!(crate::tools::impact::run_impact_closure_report)
        }
        CodeModeTool::GraphQuery => {
            report_route!(crate::tools::query::run_graph_query_report)
        }
        CodeModeTool::Guard => report_route!(crate::tools::guard::run_guard_report),
        CodeModeTool::Target => report_route!(crate::tools::inspect_target::inspect_target_report),
        CodeModeTool::Symbol => report_route!(crate::tools::semantic::run_symbol_trace_report),
        CodeModeTool::SymbolChain => report_route!(crate::tools::trace::run_trace_chain_report),
        CodeModeTool::SymbolImpact => {
            report_route!(crate::tools::semantic::run_symbol_impact_report)
        }
        CodeModeTool::Suppressions => {
            report_route!(crate::tools::suppressions::run_list_suppressions_report)
        }
        CodeModeTool::CheckRuntimeCoverage
        | CodeModeTool::GetHotPaths
        | CodeModeTool::GetBlastRadius
        | CodeModeTool::GetImportance
        | CodeModeTool::GetCleanupCandidates => {
            report_route!(crate::tools::check_runtime_coverage::coverage_report)
        }
        CodeModeTool::Brief => report_route!(crate::tools::audit::brief_report),
        CodeModeTool::CloudContext | CodeModeTool::CloudReview | CodeModeTool::CloudChanges => None,
    }
}

fn call_combined(
    params: serde_json::Value,
    cancellation: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    let params: CombinedParams = parse_params(params)?;
    run_combined_api_value(&params, cancellation)
}

fn call_project_info(
    params: serde_json::Value,
    cancellation: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    let params: ProjectInfoParams = parse_params(params)?;
    run_project_info_api_value(&params, cancellation)
}

fn call_trace_export(
    params: serde_json::Value,
    cancellation: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    let params: TraceExportParams = parse_params(params)?;
    run_trace_export_api_value(&params, cancellation)
}

fn call_trace_file(
    params: serde_json::Value,
    cancellation: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    let params: TraceFileParams = parse_params(params)?;
    run_trace_file_api_value(&params, cancellation).map(Some)
}

fn call_trace_dependency(
    params: serde_json::Value,
    cancellation: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    let params: TraceDependencyParams = parse_params(params)?;
    run_trace_dependency_api_value(&params, cancellation).map(Some)
}

fn call_trace_clone(
    params: serde_json::Value,
    cancellation: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    let params: TraceCloneParams = parse_params(params)?;
    run_trace_clone_api_value(&params, cancellation).map(Some)
}

fn call_feature_flags(
    params: serde_json::Value,
    cancellation: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    let params: FeatureFlagsParams = parse_params(params)?;
    run_feature_flags_api_value(&params, cancellation)
}

fn call_list_boundaries(
    params: serde_json::Value,
    cancellation: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    let params: ListBoundariesParams = parse_params(params)?;
    run_list_boundaries_api_value(&params, cancellation)
}

fn call_check_architecture(
    params: serde_json::Value,
    token: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    use fallow_engine::programmatic::{run_architecture, serialize_architecture_programmatic_json};
    let options = crate::tools::architecture::architecture_options_from_params(
        &parse_params(params)?,
        token,
        EnvSnapshot::capture(),
    )?;
    typed_api_value(run_architecture(&options).and_then(serialize_architecture_programmatic_json))
}

fn call_find_duplication(
    params: serde_json::Value,
    token: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    use fallow_engine::programmatic::{run_duplication, serialize_duplication_programmatic_json};
    let options = crate::tools::duplication::duplication_options_from_params(
        &parse_params(params)?,
        token,
        EnvSnapshot::capture(),
    )?;
    typed_api_value(run_duplication(&options).and_then(serialize_duplication_programmatic_json))
}

fn call_check_health(
    params: serde_json::Value,
    token: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    use crate::tools::health::*;
    let options = health_report_from_params(&parse_params(params)?, token, EnvSnapshot::capture())?;
    typed_api_value(health_typed_value(options, None))
}

fn call_audit(
    params: serde_json::Value,
    token: crate::tools::embedded::Token,
) -> Result<Option<serde_json::Value>, String> {
    use crate::tools::audit::*;
    let options = audit_options_from_params(&parse_params(params)?, token, EnvSnapshot::capture())?;
    typed_api_value(audit_typed_value(options, None))
}

/// An in-process host call: params and a cancellation token in, serialized
/// fallow JSON out.
///
/// The token is a parameter rather than a captured value because `ApiRoute` is
/// a bare `fn` pointer. Setting it asks the analysis behind the call to stop at
/// its next stage boundary and return a `FALLOW_CANCELLED` error.
type ApiRoute =
    fn(serde_json::Value, Option<Arc<AtomicBool>>) -> Result<Option<serde_json::Value>, String>;

/// A script can use a wire name or its camelCase alias.
pub(super) fn retired_call(name: &str) -> Option<String> {
    let mut wire = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_uppercase() {
            wire.push('_');
        }
        wire.push(ch.to_ascii_lowercase());
    }
    crate::nearest::removed_tool(&wire)
}

/// The sandbox host API, as `(camelCase alias, wire tool name)` pairs,
/// projected from `fallow_types::mcp_manifest` so the allowlist has exactly
/// one source of truth. Adding a tool to Code Mode means setting
/// `code_mode_alias` on its manifest row, never editing a list here.
pub(super) static CODE_MODE_ALIASES: LazyLock<Vec<(&'static str, &'static str)>> =
    LazyLock::new(fallow_types::mcp_manifest::code_mode_allowlist);

/// Host-call aliases whose backing is [`CodeModeBacking::Subprocess`], so
/// `timeout_ms` kills them instead of asking them to stop. The `code_execute`
/// description names exactly this set, and a server test binds that prose to
/// this projection.
#[cfg(test)]
pub fn code_mode_subprocess_aliases() -> Vec<&'static str> {
    CODE_MODE_ALIASES
        .iter()
        .filter(|(_, name)| {
            CodeModeTool::all()
                .any(|tool| tool.name() == *name && tool.backing() == CodeModeBacking::Subprocess)
        })
        .map(|(alias, _)| *alias)
        .collect()
}

pub(super) fn merge_default_root(
    params_json: &str,
    default_root: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut params: serde_json::Value =
        serde_json::from_str(params_json).map_err(|err| format!("invalid params JSON: {err}"))?;
    if !params.is_object() {
        return Err("fallow host call params must be an object".to_string());
    }
    if let Some(root) = default_root
        && params
            .get("root")
            .is_none_or(|root| root.is_null() || crate::routes::is_blank(root))
        && let Some(object) = params.as_object_mut()
    {
        object.insert(
            "root".to_string(),
            serde_json::Value::String(root.to_string()),
        );
    }
    Ok(params)
}

pub(super) fn run_api_tool(
    tool: CodeModeTool,
    params: serde_json::Value,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    if cancellation
        .as_ref()
        .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed))
    {
        return Err(programmatic_error_body(
            &fallow_output::ProgrammaticError::new("Analysis cancelled.".to_owned(), 2)
                .with_code("FALLOW_CANCELLED"),
        ));
    }
    let mut params = params;
    if let Some(args) = params.as_object_mut()
        && let Some(group) = crate::routes::group(tool.name())
    {
        args.remove(group.key);
        if tool.name() != "security" {
            args.remove("summary");
        }
    }
    let max_output_bytes = params
        .get("max_output_bytes")
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| usize::try_from(n).ok());
    let Some(route) = api_route(tool) else {
        return Ok(None);
    };
    let result = route(params, cancellation)?;
    if let Some(limit) = max_output_bytes
        && let Some(ref value) = result
    {
        let limit = crate::tools::output_limit(Some(limit));
        let serialized = serde_json::to_string(value).unwrap_or_default();
        if serialized.len() > limit {
            return Err(format!(
                "host output exceeded max_output_bytes limit of {limit} bytes ({} returned)",
                serialized.len()
            ));
        }
    }
    Ok(result)
}

pub(super) fn cloud_args(
    tool: CodeModeTool,
    params: serde_json::Value,
) -> Result<Vec<String>, String> {
    use crate::tools::{cloud_reads, cloud_runtime_context};
    let mut params = params;
    if let Some(args) = params.as_object_mut()
        && let Some(group) = crate::routes::group(tool.name())
    {
        args.remove(group.key);
    }
    match tool {
        CodeModeTool::CloudContext => {
            cloud_runtime_context::build_get_cloud_runtime_context_args(&parse_params(params)?)
        }
        CodeModeTool::CloudReview => {
            cloud_reads::build_get_cloud_review_packet_args(&parse_params(params)?)
        }
        CodeModeTool::CloudChanges => {
            cloud_reads::build_get_cloud_deployment_changes_args(&parse_params(params)?)
        }
        _ => Err("Only cloud reads can use the coverage extension.".into()),
    }
}

fn run_combined_api_value(
    params: &CombinedParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    let options = combined_options_from_params(params, cancellation, EnvSnapshot::capture())?;
    typed_api_value(combined_typed_value(options))
}

fn combined_typed_value(
    mut options: CombinedOptions,
) -> Result<serde_json::Value, fallow_output::ProgrammaticError> {
    let explicit = CoverageInputs {
        coverage: options.health_options.coverage.take(),
        coverage_root: options.health_options.coverage_root.take(),
    };
    let resolved =
        resolve_typed_coverage_inputs(&options.analysis, explicit, None, "combined.coverage_root")?;
    options.health_options.coverage = resolved.coverage;
    options.health_options.coverage_root = resolved.coverage_root;
    run_combined(&options).and_then(serialize_combined_programmatic_json)
}

fn combined_options_from_params(
    params: &CombinedParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<CombinedOptions, String> {
    let call = typed_call(
        TypedTool::Combined,
        shared_params!(params),
        ToolProduction::global(params.production),
        env,
        cancellation,
    );
    let mut analysis = AnalysisOptions {
        type_aware_require_explicit: params.type_aware_require.is_some(),
        type_aware: typed_type_aware(
            params.type_aware,
            params.type_aware_projects.as_deref(),
            params.type_aware_require,
        ),
        changed_since: non_empty_string(params.changed_since.as_deref()),
        workspace: workspace_patterns_from_param(params.workspace.as_deref()),
        explain: true,
        no_baseline: params.no_baseline.unwrap_or(false),
        ..call.analysis
    };
    params.findings.apply(&mut analysis.gates);
    (analysis.gates.only_analyses, analysis.gates.skip_analyses) =
        fallow_types::mcp_manifest::analysis_selection(
            params.only_analyses.as_deref(),
            params.skip_analyses.as_deref(),
            false,
        )?;
    Ok(CombinedOptions {
        analysis,
        flags: CombinedFlags::ALL_DOMAINS.with(fallow_types::flag_set!(CombinedFlags {
            INCLUDE_ENTRY_EXPORTS: params.include_entry_exports.unwrap_or(false),
            SHOW_CASCADE: params.show_cascade.unwrap_or(false),
        })),
        duplication_options: DuplicationOptions {
            mode: combined_duplication_mode(params.duplication_mode.as_deref())?,
            near: params.duplication_near,
            min_tokens: super::super::min_tokens_from_param(params.duplication_min_tokens)?,
            min_lines: params.duplication_min_lines.map(|value| value as usize),
            min_occurrences: super::super::min_occurrences_from_param(
                params.duplication_min_occurrences,
            )?,
            threshold: duplication_threshold_from_param(params.duplication_threshold)?,
            skip_local: params.duplication_skip_local,
            ignore_symlinks: params.duplication_ignore_symlinks,
            cross_language: params.duplication_cross_language,
            ignore_imports: params.duplication_ignore_imports,
            ..DuplicationOptions::default()
        },
        health_options: ComplexityOptions {
            max_cyclomatic: params.max_cyclomatic,
            max_cognitive: params.max_cognitive,
            max_crap: super::super::max_crap_from_param(params.max_crap)?,
            max_file_lines: params.max_file_lines,
            coverage: non_empty_path(params.coverage.as_deref()),
            coverage_root: non_empty_path(params.coverage_root.as_deref()),
            flags: fallow_types::flag_set!(ComplexityFlags {
                COMPLEXITY: params.complexity.unwrap_or(true),
                FILE_SCORES: params.file_scores.unwrap_or(true),
                HOTSPOTS: params.hotspots.unwrap_or(true),
                TARGETS: params.targets.unwrap_or(true),
                SCORE: params.score.unwrap_or(false),
            }),
            ..ComplexityOptions::default()
        },
        companion: Some(fallow_type_aware::programmatic_coupling),
        ..CombinedOptions::default()
    })
}

fn combined_duplication_mode(value: Option<&str>) -> Result<Option<DuplicationMode>, String> {
    match value {
        None | Some("") => Ok(None),
        Some("exact") => Ok(Some(DuplicationMode::Exact)),
        Some("structural") => Ok(Some(DuplicationMode::Structural)),
        Some("loose") => Ok(Some(DuplicationMode::Loose)),
        Some(value) => {
            if let Some(replacement) = fallow_config::removed_v3_mode_replacement(value) {
                Err(format!(
                    "duplication_mode '{value}' was removed in v4. Use {replacement}."
                ))
            } else {
                Err(format!(
                    "Invalid duplication_mode '{value}'. Valid values: {}",
                    VALID_DUPLICATION_MODES.join(", ")
                ))
            }
        }
    }
}

fn parse_params<T>(params: serde_json::Value) -> Result<T, String>
where
    T: serde::de::DeserializeOwned,
{
    serde_json::from_value(params).map_err(|err| format!("invalid tool params: {err}"))
}

pub async fn run_combined_tool(
    args: crate::routes::Arguments,
) -> Result<rmcp::model::CallToolResult, rmcp::ErrorData> {
    use crate::tools::api_runtime::{call_cancellation, run_api_blocking, typed_tool_result};
    let value = serde_json::Value::Object(args);
    let params = match parse_params::<CombinedParams>(value.clone()) {
        Ok(params) => params,
        Err(error) => return Ok(crate::server::invalid_for_tool("analyze", error, "analyze")),
    };
    let token = call_cancellation();
    let options = match combined_options_from_params(
        &params,
        Some(Arc::clone(&token)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(error) => return Ok(crate::server::invalid_for_tool("analyze", error, "analyze")),
    };
    let result = run_api_blocking("analyze", token, move || combined_typed_value(options)).await?;
    Ok(typed_tool_result("analyze", result))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_manifest_calls_are_available() {
        for &(name, _) in crate::nearest::REMOVED {
            assert!(CodeModeTool::from_name(name).is_err(), "{name}");
        }
        for tool in CodeModeTool::all() {
            assert!(
                CODE_MODE_ALIASES
                    .iter()
                    .any(|(_, name)| *name == tool.name())
            );
        }
    }
    #[test]
    fn only_cloud_reads_use_a_subprocess() {
        for &tool in CodeModeTool::all() {
            let cloud = matches!(
                tool,
                CodeModeTool::CloudContext | CodeModeTool::CloudReview | CodeModeTool::CloudChanges
            );
            assert_eq!(
                tool.backing() == CodeModeBacking::Subprocess,
                cloud,
                "{tool:?}"
            );
            if !cloud {
                assert!(cloud_args(tool, serde_json::json!({})).is_err());
            }
        }
    }

    #[test]
    fn combined_params_default_to_cli_combined_health_sections() {
        let options =
            combined_options_from_params(&CombinedParams::default(), None, EnvSnapshot::capture())
                .expect("combined options");

        assert!(
            options
                .health_options
                .flags
                .contains(ComplexityFlags::COMPLEXITY)
        );
        assert!(
            options
                .health_options
                .flags
                .contains(ComplexityFlags::FILE_SCORES)
        );
        assert!(
            options
                .health_options
                .flags
                .contains(ComplexityFlags::HOTSPOTS)
        );
        assert!(
            options
                .health_options
                .flags
                .contains(ComplexityFlags::TARGETS)
        );
        assert!(
            !options
                .health_options
                .flags
                .contains(ComplexityFlags::SCORE)
        );
    }

    #[test]
    fn combined_params_forward_explicit_coverage_inputs() {
        let options = combined_options_from_params(
            &CombinedParams {
                coverage: Some("artifacts/coverage-final.json".to_string()),
                coverage_root: Some("/ci/workspace".to_string()),
                ..CombinedParams::default()
            },
            None,
            EnvSnapshot::capture(),
        )
        .expect("combined options");

        assert_eq!(
            options.health_options.coverage.as_deref(),
            Some(std::path::Path::new("artifacts/coverage-final.json"))
        );
        assert_eq!(
            options.health_options.coverage_root.as_deref(),
            Some(std::path::Path::new("/ci/workspace"))
        );
    }

    #[test]
    fn combined_forwards_max_file_lines() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","main":"index.ts"}"#,
        )
        .expect("write package");
        std::fs::write(
            project.path().join("index.ts"),
            "export const a = 1;\nexport const b = 2;\nexport const c = 3;\nexport const d = 4;\n",
        )
        .expect("write source");
        let params = CombinedParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            max_file_lines: Some(3),
            ..CombinedParams::default()
        };

        let json = run_combined_api_value(&params, None)
            .expect("combined run")
            .expect("in-process result");
        let findings = json["health"]["findings"]
            .as_array()
            .expect("health findings");
        let file_finding = findings
            .iter()
            .find(|finding| finding["rule"] == "long-file")
            .unwrap_or_else(|| panic!("file-length finding: {json}"));
        assert_eq!(file_finding["location"]["path"], "index.ts");
        assert_eq!(file_finding["details"]["line_count"], 4);
        assert_eq!(file_finding["details"]["max_file_lines"], 3);
    }

    /// An enabled `coverage-gaps` rule reports coverage gaps on the
    /// in-process route, as it does on bare `fallow`. Without the rule the
    /// section stays out.
    #[test]
    fn combined_reports_coverage_gaps_that_the_config_turns_on() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","main":"index.ts"}"#,
        )
        .expect("write package");
        std::fs::write(project.path().join("index.ts"), "export const a = 1;\n")
            .expect("write source");
        std::fs::write(
            project.path().join(".fallowrc.json"),
            r#"{"rules":{"coverage-gaps":"error"}}"#,
        )
        .expect("write config");
        let params = CombinedParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..CombinedParams::default()
        };

        let run = || {
            run_combined_api_value(&params, None)
                .expect("combined run")
                .expect("in-process result")
        };
        let json = run();
        assert_eq!(
            json["health"]["coverage_gaps"]["summary"]["untested_files"], 1,
            "{json}"
        );

        std::fs::write(project.path().join(".fallowrc.json"), "{}").expect("write config");
        let json = run();
        assert!(json["health"].get("coverage_gaps").is_none(), "{json}");
    }

    /// Combined analysis honors the project setting when the caller omits it.
    #[test]
    fn combined_runs_config_type_aware_analysis() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","main":"index.ts"}"#,
        )
        .expect("write package");
        std::fs::write(project.path().join("index.ts"), "export const a = 1;\n")
            .expect("write source");
        crate::tools::api_runtime::write_type_aware_config(
            project.path(),
            r#"{"typeAware":{"enabled":true}}"#,
        );
        let params = CombinedParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..CombinedParams::default()
        };
        assert_eq!(
            run_combined_api_value(&params, None).unwrap().unwrap()["kind"],
            "combined"
        );
    }

    #[test]
    fn combined_forwards_near_detection() {
        let params = CombinedParams {
            duplication_near: Some(true),
            ..CombinedParams::default()
        };
        let options = combined_options_from_params(&params, None, EnvSnapshot::capture())
            .expect("combined options");
        assert_eq!(options.duplication_options.near, Some(true));
    }

    #[test]
    fn combined_forwards_ignore_symlinks_in_both_directions() {
        for value in [true, false] {
            let params = CombinedParams {
                duplication_ignore_symlinks: Some(value),
                ..CombinedParams::default()
            };
            let options = combined_options_from_params(&params, None, EnvSnapshot::capture())
                .expect("combined options");
            assert_eq!(options.duplication_options.ignore_symlinks, Some(value));
        }
    }

    #[test]
    fn combined_forwards_no_baseline() {
        for (value, expected) in [(Some(true), true), (None, false)] {
            let params = CombinedParams {
                no_baseline: value,
                ..CombinedParams::default()
            };
            let options = combined_options_from_params(&params, None, EnvSnapshot::capture())
                .expect("combined options");
            assert_eq!(options.analysis.no_baseline, expected);
        }
    }

    /// The modelled backing and the dispatcher cannot disagree: every
    /// subprocess-backed tool must decline in-process execution rather than
    /// reach a route that does not exist.
    #[test]
    fn subprocess_backed_tools_decline_in_process_dispatch() {
        for tool in CodeModeTool::all().filter(|tool| tool.backing() == CodeModeBacking::Subprocess)
        {
            assert_eq!(
                run_api_tool(*tool, serde_json::json!({}), None).expect("fallback decision"),
                None,
                "{} must fall back to its subprocess",
                tool.name()
            );
        }
    }

    fn cancellation_fixture() -> tempfile::TempDir {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::create_dir(root.join("src")).expect("src dir");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"cancellation","main":"src/index.ts"}"#,
        )
        .expect("package.json");
        std::fs::write(
            root.join("src/index.ts"),
            "export const entry = 1;\nconsole.log(entry);\n",
        )
        .expect("entry");
        std::fs::write(root.join("src/orphan.ts"), "export const orphan = 1;\n").expect("orphan");
        project
    }

    /// Params that reach each route's analysis rather than being refused for a
    /// missing or invalid argument first.
    fn cancellation_params(tool: CodeModeTool, root: &str) -> serde_json::Value {
        match tool {
            CodeModeTool::ChangedDeadCode => {
                serde_json::json!({ "root": root, "changed_since": "HEAD" })
            }
            CodeModeTool::TraceExport | CodeModeTool::SymbolChain => {
                serde_json::json!({ "root": root, "file": "src/orphan.ts", "export_name": "orphan" })
            }
            CodeModeTool::ImportPath => {
                serde_json::json!({"root":root,"from":"src/index.ts","to":"src/feature.ts"})
            }
            CodeModeTool::ErrorTrace => {
                serde_json::json!({"root":root,"trace":"at fn (src/index.ts:1:1)"})
            }
            CodeModeTool::TraceFile => {
                serde_json::json!({ "root": root, "file": "src/orphan.ts" })
            }
            CodeModeTool::TraceDependency => {
                serde_json::json!({ "root": root, "package_name": "left-pad" })
            }
            CodeModeTool::TraceClone => {
                serde_json::json!({ "root": root, "file": "src/orphan.ts", "line": 1 })
            }
            _ => serde_json::json!({ "root": root }),
        }
    }

    /// A Code Mode deadline is only a stop signal for routes that read the
    /// token it sets. Every Api-backed tool must report `FALLOW_CANCELLED`
    /// rather than a report, so a route wired to accept a token but never read
    /// one fails here instead of quietly running to completion.
    ///
    /// `explain` is the single exemption: it reads a static rule table
    /// and never opens a project.
    #[test]
    fn api_backed_tools_stop_for_a_token_that_is_already_set() {
        let project = cancellation_fixture();
        let root = project.path().to_string_lossy().to_string();

        for tool in CodeModeTool::all().filter(|tool| tool.backing() == CodeModeBacking::Api) {
            if matches!(tool, CodeModeTool::FallowExplain) {
                continue;
            }
            let cancelled = Arc::new(AtomicBool::new(true));
            let error = run_api_tool(*tool, cancellation_params(*tool, &root), Some(cancelled))
                .err()
                .unwrap_or_else(|| {
                    panic!("{} returned a result for a cancelled call", tool.name())
                });
            assert!(
                error.contains("FALLOW_CANCELLED"),
                "{} did not stop for a token that was already set: {error}",
                tool.name()
            );
        }
    }

    #[tokio::test]
    async fn combined_tool_returns_typed_engine_errors_and_keeps_argument_errors_separate() {
        let missing_dir = tempfile::tempdir().expect("temp dir");
        let missing_root = missing_dir.path().join("does-not-exist");
        let missing_args = serde_json::json!({
            "root": missing_root.display().to_string(),
        })
        .as_object()
        .cloned()
        .expect("object");
        let missing_res = run_combined_tool(missing_args).await.expect("mcp result");
        assert_eq!(missing_res.is_error, Some(true));
        let missing_body: serde_json::Value =
            serde_json::from_str(&missing_res.content[0].as_text().expect("text").text)
                .expect("json body");
        assert_eq!(
            missing_body["code"], "FALLOW_INVALID_ROOT",
            "{missing_body}"
        );
        let missing_msg = missing_body["message"].as_str().expect("message");
        assert!(
            !missing_msg.trim_start().starts_with('{'),
            "message must be plain text, not nested JSON: {missing_msg}"
        );

        let bad_config = tempfile::tempdir().expect("bad config dir");
        std::fs::write(bad_config.path().join(".fallowrc.json"), "{ invalid json")
            .expect("write malformed config");
        let config_args = serde_json::json!({
            "root": bad_config.path().display().to_string(),
        })
        .as_object()
        .cloned()
        .expect("object");
        let config_res = run_combined_tool(config_args).await.expect("mcp result");
        assert_eq!(config_res.is_error, Some(true));
        let config_body: serde_json::Value =
            serde_json::from_str(&config_res.content[0].as_text().expect("text").text)
                .expect("json body");
        assert_eq!(
            config_body["code"], "FALLOW_CONFIG_LOAD_FAILED",
            "{config_body}"
        );
        let config_msg = config_body["message"].as_str().expect("message");
        assert!(
            !config_msg.trim_start().starts_with('{'),
            "message must be plain text, not nested JSON: {config_msg}"
        );

        let invalid_arg = serde_json::json!({
            "duplication_mode": "not-a-mode",
        })
        .as_object()
        .cloned()
        .expect("object");
        let invalid_res = run_combined_tool(invalid_arg).await.expect("mcp result");
        assert_eq!(invalid_res.is_error, Some(true));
        let invalid_body: serde_json::Value =
            serde_json::from_str(&invalid_res.content[0].as_text().expect("text").text)
                .expect("json body");
        assert_eq!(
            invalid_body["code"], "FALLOW_MCP_INVALID_ARGUMENT",
            "{invalid_body}"
        );
    }

    #[test]
    fn code_mode_rejects_empty_guard_files_before_and_during_execution() {
        let err = CodeModeTool::resolve("guard", &mut serde_json::json!({ "files": [] }))
            .expect_err("Code Mode must reject empty guard.files at resolve");
        assert!(err.contains("at least 1 item"), "{err}");

        let err = run_api_tool(
            CodeModeTool::Guard,
            serde_json::json!({ "files": [] }),
            None,
        )
        .expect_err("Code Mode guard execution must reject empty files");
        assert!(err.contains("at least one path"), "{err}");
    }
}

#[cfg(test)]
mod shared_settings_tests {
    use super::super::super::shared_settings::Scope;
    use super::*;

    #[test]
    fn every_shared_param_reaches_the_options() {
        super::super::super::shared_settings::assert_shared_settings(
            "combined",
            &serde_json::json!({ "coverage": "coverage-final.json", "coverage_root": "/parity/ci" }),
            Scope::ALL,
            |params: &CombinedParams| {
                combined_options_from_params(params, None, EnvSnapshot::capture())
                    .expect("options")
                    .analysis
            },
        );
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod merge_default_root_tests {
    use super::*;

    #[test]
    fn merge_default_root_no_default_leaves_params_unchanged() {
        let params = merge_default_root(r#"{"sections":["files"]}"#, None).unwrap();
        assert_eq!(params["sections"][0], "files");
        assert!(params.get("root").is_none());
    }

    #[test]
    fn merge_default_root_invalid_json_returns_error() {
        let err = merge_default_root("{invalid", Some("/tmp/p")).unwrap_err();
        assert!(err.contains("invalid params JSON"), "error was: {err}");
    }

    #[test]
    fn a_root_that_is_not_set_becomes_the_default_root() {
        for params in [
            "{}",
            r#"{"root":""}"#,
            r#"{"root":" "}"#,
            r#"{"root":null}"#,
        ] {
            let merged = merge_default_root(params, Some("/tmp/project")).unwrap();
            assert_eq!(merged["root"], "/tmp/project", "{params}");
        }
    }

    #[test]
    fn a_blank_scope_leaves_the_params_of_a_host_call() {
        for blank in ["", " "] {
            let mut params = serde_json::json!({
                "kind": "dead-code", "root": blank, "config": blank, "changed_since": blank,
            });
            let tool = CodeModeTool::resolve("analyze", &mut params).unwrap();
            assert_eq!(tool, CodeModeTool::Analyze);
            assert_eq!(params, serde_json::json!({ "kind": "dead-code" }));
        }
        let mut unknown = serde_json::json!({ "files": ["a.ts"], "workspace": "" });
        assert!(CodeModeTool::resolve("guard", &mut unknown).is_err());
    }
}
