use fallow_engine::programmatic::CombinedFlags;
use fallow_engine::programmatic::ComplexityFlags;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use crate::params::{
    AnalyzeParams, ArchitectureParams, AuditParams, CheckRuntimeCoverageParams, CombinedParams,
    ExplainParams, FeatureFlagsParams, FindDuplicationParams, HealthParams, ImpactClosureParams,
    ListBoundariesParams, ProjectInfoParams, SecurityCandidatesParams, TraceCloneParams,
    TraceDependencyParams, TraceExportParams, TraceFileParams,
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
        shared_params, typed_api_value, workspace_patterns_from_param,
    },
    build_analyze_args, build_architecture_args, build_audit_args,
    build_check_runtime_coverage_args, build_explain_args, build_feature_flags_args,
    build_find_duplication_args, build_get_blast_radius_args, build_get_cleanup_candidates_args,
    build_get_hot_paths_args, build_get_importance_args, build_health_args,
    build_impact_closure_args, build_list_boundaries_args, build_project_info_args,
    build_security_candidates_args, build_trace_clone_args, build_trace_dependency_args,
    build_trace_export_args, build_trace_file_args,
    flags::run_feature_flags_api_value,
    list_boundaries::run_list_boundaries_api_value,
    project_info::run_project_info_api_value,
    push_global, push_production, push_remote_extends,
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

    pub(super) fn resolve(name: &str, params: &serde_json::Value) -> Result<Self, String> {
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
        let args = params.as_object().ok_or("Expected an object.")?;
        let kind = group
            .validate(args)
            .map_err(|error| format!("invalid tool params: {error}"))?;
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
            Self::TraceExport | Self::TraceFile | Self::ImpactClosure | Self::Target => "inspect",
            Self::TraceDependency
            | Self::TraceClone
            | Self::ImportPath
            | Self::ErrorTrace
            | Self::Symbol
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
        Self::resolve(name, &serde_json::json!({}))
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

/// How Code Mode executes one host call.
///
/// Standalone MCP tools always prefer `fallow-engine`. Code Mode is stricter,
/// because `timeout_ms` has to mean something inside a sandbox capped at 30
/// seconds, and `fallow-engine` cancellation is cooperative: the deadline asks an
/// in-process analysis to stop, and it stops at its next stage boundary rather
/// than immediately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CodeModeBacking {
    /// Runs in this process through `fallow-engine`. The deadline both answers the
    /// caller and sets the call's cancellation token.
    ///
    /// What that buys differs per route, and the difference is the reason this
    /// backing is not a promise of promptness:
    ///
    /// - `combined`, `checkChanged`, `featureFlags`, and the four trace routes
    ///   carry the token into the engine session. They stop inside the per-file
    ///   parse loop and at each pipeline stage boundary.
    /// - `projectInfo` and `listBoundaries` parse nothing. Config load and file
    ///   discovery are the whole call, so the token is read on either side of
    ///   that and nowhere within it.
    /// - `explain` reads a static table and never looks at the token.
    ///
    /// Even on the first group the stop is cooperative and unbounded: a token
    /// set inside duplication detection or the dead-code detectors is not seen
    /// until that stage ends, which on a large repository is seconds. This is
    /// why the abandoned-call accounting still exists rather than being
    /// replaced by cancellation.
    Api,
    /// Runs as a child `fallow` process that is killed when `timeout_ms`
    /// expires. Either `fallow-engine` has no programmatic route for the tool, or
    /// the route exists and Code Mode trades its speed for a stop that is
    /// bounded rather than cooperative.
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
    match tool {
        CodeModeTool::ImportPath => Some(import_path),
        CodeModeTool::ErrorTrace => Some(error_trace),
        CodeModeTool::Decision => Some(decision_surface),
        CodeModeTool::Combined => Some(|params, cancellation| {
            let params: CombinedParams = parse_params(params)?;
            run_combined_api_value(&params, cancellation)
        }),
        CodeModeTool::ChangedDeadCode => Some(|params, cancellation| {
            let params: AnalyzeParams = parse_params(params)?;
            run_changed_api_value(&params, cancellation)
        }),
        CodeModeTool::ProjectInfo => Some(|params, cancellation| {
            let params: ProjectInfoParams = parse_params(params)?;
            run_project_info_api_value(&params, cancellation)
        }),
        CodeModeTool::TraceExport => Some(|params, cancellation| {
            let params: TraceExportParams = parse_params(params)?;
            run_trace_export_api_value(&params, cancellation)
        }),
        CodeModeTool::TraceFile => Some(|params, cancellation| {
            let params: TraceFileParams = parse_params(params)?;
            run_trace_file_api_value(&params, cancellation).map(Some)
        }),
        CodeModeTool::TraceDependency => Some(|params, cancellation| {
            let params: TraceDependencyParams = parse_params(params)?;
            run_trace_dependency_api_value(&params, cancellation).map(Some)
        }),
        CodeModeTool::TraceClone => Some(|params, cancellation| {
            let params: TraceCloneParams = parse_params(params)?;
            run_trace_clone_api_value(&params, cancellation).map(Some)
        }),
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
        CodeModeTool::FeatureFlags => Some(|params, cancellation| {
            let params: FeatureFlagsParams = parse_params(params)?;
            run_feature_flags_api_value(&params, cancellation)
        }),
        CodeModeTool::ListBoundaries => Some(|params, cancellation| {
            let params: ListBoundariesParams = parse_params(params)?;
            run_list_boundaries_api_value(&params, cancellation)
        }),
        // `fallow-engine` can run the first four and `check_architecture` (their
        // standalone MCP tools do).
        // They stay on the subprocess because killing the child is the only
        // stop with an upper bound: cooperative cancellation unwinds at the
        // next stage boundary, and a detector or graph pass on a large
        // repository is not a bound `timeout_ms` can promise. `check_health`
        // additionally builds its own session below the API options, and
        // `audit` runs a second analysis in a temporary base worktree whose
        // cleanup under cancellation is unexamined. The rest have no
        // `fallow-engine` route at all.
        CodeModeTool::Analyze
        | CodeModeTool::CheckArchitecture
        | CodeModeTool::FindDuplication
        | CodeModeTool::CheckHealth
        | CodeModeTool::Audit
        | CodeModeTool::SecurityCandidates
        | CodeModeTool::ImpactClosure
        | CodeModeTool::CheckRuntimeCoverage
        | CodeModeTool::GetHotPaths
        | CodeModeTool::GetBlastRadius
        | CodeModeTool::GetImportance
        | CodeModeTool::Guard
        | CodeModeTool::Target
        | CodeModeTool::Symbol
        | CodeModeTool::SymbolImpact
        | CodeModeTool::CloudContext
        | CodeModeTool::CloudReview
        | CodeModeTool::CloudChanges
        | CodeModeTool::Brief
        | CodeModeTool::Suppressions
        | CodeModeTool::GetCleanupCandidates => None,
    }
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
        && params.get("root").is_none()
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
    api_route(tool).map_or(Ok(None), |route| route(params, cancellation))
}

pub(super) fn build_tool_args(
    tool: CodeModeTool,
    params: serde_json::Value,
) -> Result<Vec<String>, String> {
    use crate::tools::{
        cloud_reads, cloud_runtime_context, guard, inspect_target, semantic, suppressions,
    };
    let mut params = params;
    if let Some(args) = params.as_object_mut()
        && let Some(group) = crate::routes::group(tool.name())
    {
        args.remove(group.key);
    }
    match tool {
        CodeModeTool::Guard => guard::build_guard_args(&parse_params(params)?),
        CodeModeTool::Suppressions => {
            suppressions::build_list_suppressions_args(&parse_params(params)?)
        }
        CodeModeTool::Target => inspect_target::build_inspect_args(&parse_params(params)?),
        CodeModeTool::Symbol => {
            semantic::build_semantic_symbol_args(&parse_params(params)?, "--trace")
        }
        CodeModeTool::SymbolImpact => semantic::build_symbol_impact_args(&parse_params(params)?),
        CodeModeTool::CloudContext => {
            cloud_runtime_context::build_get_cloud_runtime_context_args(&parse_params(params)?)
        }
        CodeModeTool::CloudReview => {
            cloud_reads::build_get_cloud_review_packet_args(&parse_params(params)?)
        }
        CodeModeTool::CloudChanges => {
            cloud_reads::build_get_cloud_deployment_changes_args(&parse_params(params)?)
        }
        CodeModeTool::ImportPath | CodeModeTool::ErrorTrace | CodeModeTool::Decision => {
            Err("The analysis queue is full. Retry this call.".into())
        }
        CodeModeTool::Brief => {
            let mut args = build_audit_args(&parse_params(params)?)?;
            args.push("--brief".into());
            Ok(args)
        }
        CodeModeTool::Analyze
        | CodeModeTool::CheckArchitecture
        | CodeModeTool::Combined
        | CodeModeTool::ChangedDeadCode
        | CodeModeTool::SecurityCandidates
        | CodeModeTool::FindDuplication
        | CodeModeTool::ProjectInfo => build_project_tool_args(tool, params),
        CodeModeTool::TraceExport
        | CodeModeTool::TraceFile
        | CodeModeTool::ImpactClosure
        | CodeModeTool::TraceDependency
        | CodeModeTool::TraceClone => build_trace_tool_args(tool, params),
        CodeModeTool::CheckHealth
        | CodeModeTool::Audit
        | CodeModeTool::FallowExplain
        | CodeModeTool::ListBoundaries
        | CodeModeTool::FeatureFlags => build_health_and_config_tool_args(tool, params),
        CodeModeTool::CheckRuntimeCoverage
        | CodeModeTool::GetHotPaths
        | CodeModeTool::GetBlastRadius
        | CodeModeTool::GetImportance
        | CodeModeTool::GetCleanupCandidates => build_runtime_coverage_tool_args(tool, params),
    }
}

fn build_project_tool_args(
    tool: CodeModeTool,
    params: serde_json::Value,
) -> Result<Vec<String>, String> {
    match tool {
        CodeModeTool::Analyze | CodeModeTool::ChangedDeadCode => {
            let params: AnalyzeParams = parse_params(params)?;
            build_analyze_args(&params)
        }
        CodeModeTool::CheckArchitecture => {
            let params: ArchitectureParams = parse_params(params)?;
            build_architecture_args(&params)
        }
        CodeModeTool::Combined => {
            let params: CombinedParams = parse_params(params)?;
            if params.duplication_mode.is_some()
                || params.duplication_near.is_some()
                || params.duplication_min_tokens.is_some()
                || params.duplication_min_lines.is_some()
                || params.duplication_min_occurrences.is_some()
                || params.duplication_threshold.is_some()
                || params.duplication_skip_local.is_some()
                || params.duplication_cross_language.is_some()
                || params.duplication_ignore_imports.is_some()
                || params.duplication_ignore_symlinks.is_some()
                || params.score == Some(true)
            {
                return Err("The combined CLI cannot apply these overrides. Use analyze with kind = duplication or health, or set the options in your config.".into());
            }
            Ok(build_combined_args(&params))
        }
        CodeModeTool::SecurityCandidates => {
            let params: SecurityCandidatesParams = parse_params(params)?;
            build_security_candidates_args(&params)
        }
        CodeModeTool::FindDuplication => {
            let params: FindDuplicationParams = parse_params(params)?;
            build_find_duplication_args(&params)
        }
        CodeModeTool::ProjectInfo => {
            let params: ProjectInfoParams = parse_params(params)?;
            Ok(build_project_info_args(&params))
        }
        _ => unreachable!("project tool helper called with non-project tool"),
    }
}

fn build_trace_tool_args(
    tool: CodeModeTool,
    params: serde_json::Value,
) -> Result<Vec<String>, String> {
    match tool {
        CodeModeTool::TraceExport => {
            let params: TraceExportParams = parse_params(params)?;
            build_trace_export_args(&params)
        }
        CodeModeTool::TraceFile => {
            let params: TraceFileParams = parse_params(params)?;
            build_trace_file_args(&params)
        }
        CodeModeTool::ImpactClosure => {
            let params: ImpactClosureParams = parse_params(params)?;
            build_impact_closure_args(&params)
        }
        CodeModeTool::TraceDependency => {
            let params: TraceDependencyParams = parse_params(params)?;
            build_trace_dependency_args(&params)
        }
        CodeModeTool::TraceClone => {
            let params: TraceCloneParams = parse_params(params)?;
            build_trace_clone_args(&params)
        }
        _ => unreachable!("trace tool helper called with non-trace tool"),
    }
}

fn build_health_and_config_tool_args(
    tool: CodeModeTool,
    params: serde_json::Value,
) -> Result<Vec<String>, String> {
    match tool {
        CodeModeTool::CheckHealth => {
            let params: HealthParams = parse_params(params)?;
            Ok(build_health_args(&params))
        }
        CodeModeTool::Audit => {
            let params: AuditParams = parse_params(params)?;
            build_audit_args(&params)
        }
        CodeModeTool::FallowExplain => {
            let params: ExplainParams = parse_params(params)?;
            Ok(build_explain_args(&params))
        }
        CodeModeTool::ListBoundaries => {
            let params: ListBoundariesParams = parse_params(params)?;
            Ok(build_list_boundaries_args(&params))
        }
        CodeModeTool::FeatureFlags => {
            let params: FeatureFlagsParams = parse_params(params)?;
            Ok(build_feature_flags_args(&params))
        }
        _ => unreachable!("health/config helper called with unrelated tool"),
    }
}

fn build_runtime_coverage_tool_args(
    tool: CodeModeTool,
    params: serde_json::Value,
) -> Result<Vec<String>, String> {
    match tool {
        CodeModeTool::CheckRuntimeCoverage => {
            let params: CheckRuntimeCoverageParams = parse_params(params)?;
            Ok(build_check_runtime_coverage_args(&params))
        }
        CodeModeTool::GetHotPaths => {
            let params: CheckRuntimeCoverageParams = parse_params(params)?;
            Ok(build_get_hot_paths_args(&params))
        }
        CodeModeTool::GetBlastRadius => {
            let params: CheckRuntimeCoverageParams = parse_params(params)?;
            Ok(build_get_blast_radius_args(&params))
        }
        CodeModeTool::GetImportance => {
            let params: CheckRuntimeCoverageParams = parse_params(params)?;
            Ok(build_get_importance_args(&params))
        }
        CodeModeTool::GetCleanupCandidates => {
            let params: CheckRuntimeCoverageParams = parse_params(params)?;
            Ok(build_get_cleanup_candidates_args(&params))
        }
        _ => unreachable!("runtime coverage helper called with unrelated tool"),
    }
}

/// Only the CLI can split the two reports of the shared graph pass.
fn needs_separate_graph_reports(params: &CombinedParams) -> bool {
    params
        .only_analyses
        .as_ref()
        .or(params.skip_analyses.as_ref())
        .is_some_and(|names| {
            names.iter().any(|name| name == "dead-code")
                != names.iter().any(|name| name == "architecture")
        })
}

fn run_combined_api_value(
    params: &CombinedParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    if needs_separate_graph_reports(params) {
        return Ok(None);
    }
    let options = combined_options_from_params(params, cancellation, EnvSnapshot::capture())?;
    typed_api_value(run_combined(&options).and_then(serialize_combined_programmatic_json))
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
    let analysis = AnalysisOptions {
        changed_since: non_empty_string(params.changed_since.as_deref()),
        workspace: workspace_patterns_from_param(params.workspace.as_deref()),
        explain: true,
        no_baseline: params.no_baseline.unwrap_or(false),
        ..call.analysis
    };
    let coverage = resolve_typed_coverage_inputs(
        &analysis,
        CoverageInputs {
            coverage: non_empty_path(params.coverage.as_deref()),
            coverage_root: non_empty_path(params.coverage_root.as_deref()),
        },
        None,
        "combined.coverage_root",
    )
    .map_err(|error| programmatic_error_body(&error))?;
    let [dead_code, duplication, health] = fallow_types::mcp_manifest::analysis_selection(
        params.only_analyses.as_deref(),
        params.skip_analyses.as_deref(),
        false,
    )?;
    Ok(CombinedOptions {
        analysis,
        flags: fallow_types::flag_set!(CombinedFlags {
            DEAD_CODE: dead_code.unwrap_or(true),
            DUPLICATION: duplication.unwrap_or(true),
            HEALTH: health.unwrap_or(true),
            INCLUDE_ENTRY_EXPORTS: params.include_entry_exports.unwrap_or(false),
            SHOW_CASCADE: params.show_cascade.unwrap_or(false),
        }),
        duplication_options: DuplicationOptions {
            mode: combined_duplication_mode(params.duplication_mode.as_deref())?,
            near: params.duplication_near,
            min_tokens: params.duplication_min_tokens.map(|value| value as usize),
            min_lines: params.duplication_min_lines.map(|value| value as usize),
            min_occurrences: params
                .duplication_min_occurrences
                .map(|value| value as usize),
            threshold: params.duplication_threshold,
            skip_local: params.duplication_skip_local,
            ignore_symlinks: params.duplication_ignore_symlinks,
            cross_language: params.duplication_cross_language,
            ignore_imports: params.duplication_ignore_imports,
            ..DuplicationOptions::default()
        },
        health_options: ComplexityOptions {
            max_cyclomatic: params.max_cyclomatic,
            max_cognitive: params.max_cognitive,
            max_crap: params.max_crap,
            max_file_lines: params.max_file_lines,
            coverage: coverage.coverage,
            coverage_root: coverage.coverage_root,
            flags: fallow_types::flag_set!(ComplexityFlags {
                COMPLEXITY: params.complexity.unwrap_or(true),
                FILE_SCORES: params.file_scores.unwrap_or(true),
                HOTSPOTS: params.hotspots.unwrap_or(true),
                TARGETS: params.targets.unwrap_or(true),
                SCORE: params.score.unwrap_or(false),
            }),
            ..ComplexityOptions::default()
        },
        ..CombinedOptions::default()
    })
}

fn combined_duplication_mode(value: Option<&str>) -> Result<Option<DuplicationMode>, String> {
    match value {
        None | Some("") => Ok(None),
        Some("exact" | "strict" | "mild") => Ok(Some(DuplicationMode::Exact)),
        Some("structural") => Ok(Some(DuplicationMode::Structural)),
        Some("weak") => Ok(Some(DuplicationMode::Weak)),
        Some("loose" | "semantic") => Ok(Some(DuplicationMode::Loose)),
        Some(value) => Err(format!(
            "Invalid duplication_mode '{value}'. Valid values: {}",
            VALID_DUPLICATION_MODES.join(", ")
        )),
    }
}

fn build_combined_args(params: &CombinedParams) -> Vec<String> {
    let mut args = vec![
        "--format".to_string(),
        "json".to_string(),
        "--quiet".to_string(),
        "--explain".to_string(),
    ];
    push_global(
        &mut args,
        params.root.as_deref(),
        params.config.as_deref(),
        params.no_cache,
        params.threads,
    );
    push_remote_extends(&mut args, params.allow_remote_extends);
    push_production(&mut args, params.production);
    for (flag, names) in [
        ("--only-analyses", &params.only_analyses),
        ("--skip-analyses", &params.skip_analyses),
    ] {
        if let Some(names) = names {
            args.extend([flag.into(), names.join(",")]);
        }
    }
    push_opt_arg(&mut args, "--workspace", params.workspace.as_deref());
    push_opt_arg(
        &mut args,
        "--changed-since",
        params.changed_since.as_deref(),
    );
    if params.include_entry_exports == Some(true) {
        args.push("--include-entry-exports".to_string());
    }
    if params.show_cascade == Some(true) {
        args.push("--show-cascade".to_string());
    }
    if params.no_baseline == Some(true) {
        args.push("--no-baseline".to_string());
    }
    args
}

fn push_opt_arg(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        args.extend([flag.to_string(), value.to_string()]);
    }
}

fn parse_params<T>(params: serde_json::Value) -> Result<T, String>
where
    T: serde::de::DeserializeOwned,
{
    serde_json::from_value(params).map_err(|err| format!("invalid tool params: {err}"))
}

pub async fn run_combined_tool(
    binary: &str,
    args: crate::routes::Arguments,
) -> Result<rmcp::model::CallToolResult, rmcp::ErrorData> {
    use crate::tools::api_runtime::{call_cancellation, run_api_blocking, typed_tool_result};
    let value = serde_json::Value::Object(args);
    let params = match parse_params::<CombinedParams>(value.clone()) {
        Ok(params) => params,
        Err(error) => return Ok(crate::server::invalid(error)),
    };
    if needs_separate_graph_reports(&params) {
        return crate::tools::run_tool(binary, "analyze", &build_combined_args(&params)).await;
    }
    let token = call_cancellation();
    let options = match combined_options_from_params(
        &params,
        Some(Arc::clone(&token)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(error) => return Ok(crate::server::invalid(error)),
    };
    let result = run_api_blocking("analyze", token, move || {
        run_combined(&options).and_then(serialize_combined_programmatic_json)
    })
    .await?;
    if let Some(result) = typed_tool_result("analyze", result) {
        return Ok(result);
    }
    match build_tool_args(CodeModeTool::Combined, value) {
        Ok(args) => crate::tools::run_tool(binary, "analyze", &args).await,
        Err(error) => Ok(crate::server::invalid(error)),
    }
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
    fn symbol_impact_forwards_the_target_without_the_tool_discriminator() {
        let params = serde_json::json!({"kind":"symbol-impact","file":"src/lib.ts","export_name":"parse","max_output_bytes":4000});
        let tool = CodeModeTool::resolve("trace", &params).unwrap();
        let args = build_tool_args(tool, params).unwrap();
        assert!(args.iter().any(|arg| arg.contains("parse")));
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
            .find(|finding| finding["rule"] == "file-lines")
            .unwrap_or_else(|| panic!("file-length finding: {json}"));
        assert_eq!(file_finding["location"]["path"], "index.ts");
        assert_eq!(file_finding["details"]["line_count"], 4);
        assert_eq!(file_finding["details"]["max_file_lines"], 3);
    }

    /// An enabled `coverage-gap` rule reports coverage gaps on the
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
            r#"{"rules":{"coverage-gap":"error"}}"#,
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

    /// Bare `fallow` runs type-aware analysis when the config turns it on.
    /// The in-process route declines the call, so Code Mode runs the
    /// subprocess.
    #[test]
    fn combined_declines_config_type_aware_analysis() {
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
        assert_eq!(run_combined_api_value(&params, None), Ok(None));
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
    fn combined_args_forward_no_baseline() {
        let args = build_combined_args(&CombinedParams {
            no_baseline: Some(true),
            ..CombinedParams::default()
        });
        assert!(args.contains(&"--no-baseline".to_string()), "{args:?}");

        let args = build_combined_args(&CombinedParams::default());
        assert!(!args.contains(&"--no-baseline".to_string()), "{args:?}");
    }

    #[test]
    fn combined_fallback_explains_how_to_apply_overrides() {
        let params = serde_json::json!({"duplication_mode": "semantic"});
        let error = build_tool_args(CodeModeTool::Combined, params).unwrap_err();
        assert!(error.contains("duplication"));
    }

    #[test]
    fn subprocess_tools_forward_remote_extends_only_when_explicitly_enabled() {
        for tool in [
            CodeModeTool::Analyze,
            CodeModeTool::Combined,
            CodeModeTool::FindDuplication,
            CodeModeTool::CheckHealth,
            CodeModeTool::Audit,
        ] {
            for (value, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
                let params = value.map_or_else(
                    || serde_json::json!({}),
                    |value| serde_json::json!({ "allow_remote_extends": value }),
                );
                let args = build_tool_args(tool, params).expect("subprocess arguments");

                assert_eq!(
                    args.contains(&"--allow-remote-extends".to_string()),
                    expected,
                    "{} with allow_remote_extends={value:?}",
                    tool.name()
                );
            }
        }
    }

    #[test]
    fn changed_dead_code_builder_forwards_remote_extends_only_when_explicitly_enabled() {
        for (value, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
            let mut params = serde_json::json!({ "changed_since": "main" });
            if let Some(value) = value {
                params["allow_remote_extends"] = serde_json::json!(value);
            }
            let args = build_tool_args(CodeModeTool::ChangedDeadCode, params)
                .expect("changed_dead_code arguments");

            assert_eq!(
                args.contains(&"--allow-remote-extends".to_string()),
                expected,
                "allow_remote_extends={value:?}"
            );
        }
    }

    #[test]
    fn config_listing_builders_forward_remote_extends_only_when_explicitly_enabled() {
        for tool in [
            CodeModeTool::ProjectInfo,
            CodeModeTool::ListBoundaries,
            CodeModeTool::FeatureFlags,
        ] {
            for (value, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
                let params = value.map_or_else(
                    || serde_json::json!({}),
                    |value| serde_json::json!({ "allow_remote_extends": value }),
                );
                let args = build_tool_args(tool, params).expect("config listing arguments");

                assert_eq!(
                    args.contains(&"--allow-remote-extends".to_string()),
                    expected,
                    "{} with allow_remote_extends={value:?}",
                    tool.name()
                );
            }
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
            CodeModeTool::TraceExport => {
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
}

#[cfg(test)]
mod route_parity_tests {
    use super::*;

    /// Both routes of the `combined` host call express the same shared settings.
    #[test]
    fn typed_and_cli_routes_agree_on_shared_settings() {
        super::super::super::route_parity::assert_routes_agree(
            "combined",
            &serde_json::json!({ "coverage": "coverage-final.json", "coverage_root": "/parity/ci" }),
            |params: CombinedParams| build_combined_args(&params),
            |params: CombinedParams| {
                combined_options_from_params(&params, None, EnvSnapshot::capture())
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
        let params = merge_default_root(r#"{"files":true}"#, None).unwrap();
        assert_eq!(params["files"], true);
        assert!(params.get("root").is_none());
    }

    #[test]
    fn merge_default_root_invalid_json_returns_error() {
        let err = merge_default_root("{invalid", Some("/tmp/p")).unwrap_err();
        assert!(err.contains("invalid params JSON"), "error was: {err}");
    }
}
