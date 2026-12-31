use std::fmt::Write as _;

use rmcp::handler::server::tool::{InputResponses, RequestState, ToolCallContext, ToolRouter};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, CancelTaskParams, ContentBlock,
    CreateTaskResult, GetSkillRequestParams, GetSkillResult, GetTaskParams, GetTaskResult,
    Implementation, ListResourceTemplatesResult, ListResourcesResult, ListSkillsResult, MetaObject,
    PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse, ServerCapabilities,
    ServerConfig, UpdateTaskParams,
};
use rmcp::service::{NotificationContext, RequestContext, RoleServer};
use rmcp::{ErrorData as McpError, ServerHandler, tool, tool_router};

use crate::params::{
    AnalyzeParams, ArchitectureParams, AuditParams, CheckRuntimeCoverageParams,
    CloudDeploymentChangesParams, CloudReviewPacketParams, CloudRuntimeContextParams,
    CodeExecuteParams, DecisionSurfaceParams, ExplainParams, FeatureFlagsParams,
    FindDuplicationParams, FindSimilarCodeParams, FixParams, GraphQueryParams, GuardParams,
    HealthParams, ImpactClosureParams, InspectSimilarCodeParams, InspectTargetParams,
    ListBoundariesParams, ListSuppressionsParams, MutationInspectParams, MutationPlanParams,
    MutationTasksParams, ProjectInfoParams, SecurityCandidatesParams, SemanticImpactParams,
    SemanticSymbolParams, TraceChainParams, TraceCloneParams, TraceDependencyParams,
    TraceErrorParams, TraceExportParams, TraceFileParams, TraceImportPathParams,
};
use crate::routes::{Arguments, GROUPS, group};
use crate::tools::{
    ANALYSIS_CONCURRENCY, CodeModeRun, FeedbackConfirmContext, PendingFeedbackConfirmations,
    analyze_call, architecture_call, duplication_call, health_call, inspect_target,
    mutation_inspect_call, mutation_plan_call, request_cancellation, resolve_cargo_fallow,
    run_analyze, run_architecture, run_audit, run_check_runtime_coverage,
    run_code_mode_isolated_limited, run_decision_surface, run_explain, run_feature_flags,
    run_find_duplication, run_find_similar_code, run_fix_apply_confirmed, run_fix_preview,
    run_get_cloud_deployment_changes, run_get_cloud_review_packet, run_get_cloud_runtime_context,
    run_graph_query, run_guard, run_health, run_impact_closure, run_inspect_similar_code,
    run_list_boundaries, run_list_suppressions, run_mutation_inspect, run_mutation_plan,
    run_mutation_tasks, run_project_info, run_rust_call, run_security_candidates,
    run_submit_feedback_confirmed, run_symbol_impact, run_symbol_trace, run_trace_chain_tool,
    run_trace_clone_tool, run_trace_dependency_tool, run_trace_error_tool, run_trace_export_tool,
    run_trace_file_tool, run_trace_import_path_tool, rust_manifest, track_call,
    unsupported_tool_body, with_call_concurrency, with_mixed_root_warning,
    with_request_cancellation,
};

mod rust_dispatch;
#[cfg(test)]
mod tests;

const PROJECT_INFO_RUST_HELP: &str =
    "Call analyze with kind = dead-code for dependency and visibility findings.";

const MUTATION_TASKS_RUST_HELP: &str = "Call mutation with kind = inspect for one mutant.";

/// Result size, in characters, that a large-result tool asks the host to
/// keep in the conversation.
///
/// Claude Code saves a text result over 50,000 characters to a file unless
/// the tool declares `anthropic/maxResultSizeChars`, with a ceiling of
/// 500,000. The value (about 50,000 tokens) keeps a filtered or a small
/// report inline. A whole report of a mid-size project is often larger and
/// still goes to a file, where the agent can filter it. The server cap
/// (`FALLOW_MCP_MAX_OUTPUT_BYTES`, default 1,000,000 bytes) is a separate,
/// higher limit that refuses a result.
const LARGE_RESULT_MAX_CHARS: u32 = 200_000;

fn large_result_meta() -> MetaObject {
    let mut meta = MetaObject::new();
    meta.0.insert(
        "anthropic/maxResultSizeChars".to_owned(),
        LARGE_RESULT_MAX_CHARS.into(),
    );
    meta
}

#[derive(Clone)]
pub struct FallowMcp {
    /// An injected stand-in for signed extensions in unit tests.
    binary: String,
    /// The `cargo-fallow` binary for a call on a Rust workspace.
    cargo_fallow: String,
    tool_router: ToolRouter<Self>,
    /// How long `fix_apply` waits for an answer to its confirmation form.
    confirm_timeout: std::time::Duration,
    /// The MCP tasks of this server. All clones share one store.
    tasks: crate::tasks::TaskStore,
    /// The process that runs each Code Mode snippet: this server binary.
    code_mode_worker: Option<crate::tools::CodeModeWorker>,
    /// Where a tool call may name its `root`.
    roots: crate::root_scope::RootGuard,
    /// The tools that the server configuration enables.
    scope: crate::scope::ServerScope,
    /// Shared concurrency limiter across direct typed calls and `code_execute`.
    concurrency: std::sync::Arc<tokio::sync::Semaphore>,
    /// Single-use confirmation tokens for `feedback` on protocol `2026-07-28`.
    feedback_confirmations: PendingFeedbackConfirmations,
    /// Whether the server environment permits `allow_remote_extends: true`.
    allow_remote_extends: bool,
}

fn operation(request: &CallToolRequestParams) -> &'static str {
    let empty = Arguments::new();
    group(&request.name)
        .and_then(|group| {
            group
                .validate(request.arguments.as_ref().unwrap_or(&empty))
                .ok()
        })
        .unwrap_or_default()
}

fn config_argument(
    request: &CallToolRequestParams,
) -> Option<crate::outside_config::ConfigArgument> {
    crate::outside_config::ConfigArgument::of(request.arguments.as_ref()?)
}

impl FallowMcp {
    /// A server with every tool enabled.
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_scope(crate::scope::ServerScope::all())
    }

    /// A server that advertises and runs only the tools of `scope`.
    pub fn with_scope(scope: crate::scope::ServerScope) -> Self {
        Self {
            binary: String::new(),
            cargo_fallow: resolve_cargo_fallow(),
            tool_router: Self::public_router_for_scope(&scope),
            confirm_timeout: crate::tools::CONFIRM_TIMEOUT,
            tasks: crate::tasks::TaskStore::new(),
            code_mode_worker: crate::tools::CodeModeWorker::current(),
            roots: crate::root_scope::RootGuard::from_env(),
            scope,
            concurrency: std::sync::Arc::clone(&ANALYSIS_CONCURRENCY),
            feedback_confirmations: PendingFeedbackConfirmations::new(),
            allow_remote_extends: crate::root_scope::allows_remote_extends(
                std::env::var(crate::root_scope::ALLOW_REMOTE_EXTENDS_ENV)
                    .ok()
                    .as_deref(),
            ),
        }
    }

    /// The task store, which the stdio loop shuts down when the client leaves.
    pub fn task_store(&self) -> crate::tasks::TaskStore {
        self.tasks.clone()
    }

    /// Start `request` as an MCP task and return its handle.
    fn start_task(
        &self,
        pace: crate::tasks::TaskPace,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
        scope: crate::root_scope::RootScope,
    ) -> CallToolResponse {
        let operation = operation(&request);
        let tool = request.name.to_string();
        let options = crate::tasks::task_options(&tool, pace);
        let server = self.clone();
        let task = self.tasks.spawn(options, move |task, cancellation| {
            Box::pin(async move {
                let config = config_argument(&request);
                let work = Box::pin(with_request_cancellation(
                    cancellation.clone(),
                    server
                        .tool_router
                        .call(ToolCallContext::new(&server, request, context)),
                ));
                let work = with_call_concurrency(std::sync::Arc::clone(&server.concurrency), work);
                let work = crate::root_scope::with_call_scope(scope.clone(), work);
                let work = crate::outside_config::with_redacted_config(config, &scope, work);
                let work = track_call(&server.binary, &tool, operation, work);
                Box::pin(crate::tasks::drive_task(task, &tool, cancellation, work)).await
            })
        });
        CallToolResponse::Task(CreateTaskResult::new(task))
    }
}

impl FallowMcp {
    /// Check the root and input files before a tool runs on either route.
    /// Return a refusal or the roots request for protocol `2026-07-28`.
    async fn check_project_paths(
        &self,
        request: &CallToolRequestParams,
        context: &RequestContext<RoleServer>,
    ) -> Result<crate::root_scope::RootScope, Box<CallToolResponse>> {
        let takes_root = self.tool_router.get(&request.name).is_some_and(|tool| {
            tool.input_schema
                .get("properties")
                .and_then(serde_json::Value::as_object)
                .is_some_and(|properties| properties.contains_key("root"))
        });
        if !takes_root {
            return Ok(crate::root_scope::RootScope::Any);
        }
        let refuse = |refusal: crate::root_scope::Refusal| {
            Box::new(CallToolResponse::Complete(CallToolResult::error(vec![
                ContentBlock::text(refusal.body()),
            ])))
        };
        let cwd = std::env::current_dir().unwrap_or_default();
        let scope = match self
            .roots
            .lookup(context, request.input_responses.as_ref(), &cwd)
            .await
        {
            crate::root_scope::Lookup::Scope(scope) => scope,
            crate::root_scope::Lookup::Ask(input) => {
                return Err(Box::new(CallToolResponse::InputRequired(input)));
            }
            crate::root_scope::Lookup::Refuse(refusal) => return Err(refuse(refusal)),
        };
        let tool = request.name.clone();
        let arguments = request.arguments.clone().unwrap_or_default();
        let checked_scope = scope.clone();
        // Config discovery and file metadata checks use the file system.
        let checked = tokio::task::spawn_blocking(move || {
            checked_scope.check_arguments(&tool, &arguments, &cwd)
        })
        .await
        .map_err(|error| {
            CallToolResponse::Complete(CallToolResult::error(vec![ContentBlock::text(
                crate::tools::validation_error_body(format!("the root check failed: {error}")),
            )]))
        })?;
        checked.map_err(refuse)?;
        Ok(scope)
    }
}

impl FallowMcp {
    #[cfg(test)]
    fn public_router() -> ToolRouter<Self> {
        Self::public_router_for_scope(&crate::scope::ServerScope::all())
    }

    /// The routes of the tools that `scope` enables. A disabled tool has no
    /// route, so `tools/list` does not show it.
    fn public_router_for_scope(scope: &crate::scope::ServerScope) -> ToolRouter<Self> {
        let mut router = Self::tool_router();
        router.map.retain(|name, _| scope.allows(name));
        for group in GROUPS.iter() {
            if let Some(route) = router.map.get_mut(group.name) {
                route.attr.input_schema = std::sync::Arc::new(group.schema());
            }
        }
        router
    }
    async fn dispatch(&self, name: &str, mut args: Arguments) -> Result<CallToolResult, McpError> {
        let group = group(name).ok_or_else(|| {
            McpError::invalid_params(crate::routes::unknown_tool_message(name), None)
        })?;
        let kind = match group.validate_detailed(&args) {
            Ok(kind) => kind,
            Err(error) => return Ok(invalid_for_tool(name, error.message, error.context)),
        };
        if !group.key.is_empty() {
            args.remove(group.key);
        }
        let root = args
            .get("root")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        if let Some(error) = rust_dispatch::unsupported_rust_dispatch(name, kind, root.as_deref()) {
            return Ok(error);
        }
        if name == "explain"
            && let Some(result) = dispatch_explain(&mut args)
        {
            return Ok(result);
        }
        macro_rules! invoke {
            ($handler:ident) => {{
                let params = match serde_json::from_value(serde_json::Value::Object(args)) {
                    Ok(params) => params,
                    Err(error) => return Ok(invalid_for_tool(name, error.to_string(), name)),
                };
                self.$handler(Parameters(params)).await
            }};
        }
        let presentation = crate::tools::Presentation::from_args(&args);
        args.remove("report_only");
        if name != "security" {
            args.remove("summary");
        }
        crate::tools::PRESENTATION
            .scope(
                presentation,
                Box::pin(async move {
                    match (name, kind) {
                        ("analyze", "combined") => with_mixed_root_warning(
                            root.as_deref(),
                            crate::tools::run_combined_tool(args).await,
                        ),
                        ("analyze", "dead-code") => invoke!(run_analyze),
                        ("analyze", "architecture") => invoke!(check_architecture),
                        ("analyze", "duplication") => invoke!(find_duplication),
                        ("analyze", "health") => invoke!(check_health),
                        ("analyze", "flags") => invoke!(feature_flags),
                        ("audit", "report") => invoke!(run_audit),
                        ("audit", "brief") => invoke!(audit_brief),
                        ("audit", "decision-surface") => invoke!(decision_surface),
                        ("inspect", "target") => invoke!(inspect_target),
                        ("inspect", "file") => invoke!(trace_file),
                        ("inspect", "export") => invoke!(trace_export),
                        ("inspect", "impact-closure") => invoke!(impact_closure),
                        ("inspect", "query") => invoke!(graph_query),
                        ("trace", "symbol") => invoke!(trace_symbol),
                        ("trace", "symbol-chain") => invoke!(trace_chain),
                        ("trace", "import-path") => invoke!(trace_import_path),
                        ("trace", "dependency") => invoke!(trace_dependency),
                        ("trace", "clone") => invoke!(trace_clone),
                        ("trace", "error") => invoke!(trace_error),
                        ("trace", "symbol-impact") => invoke!(symbol_impact),
                        ("explain", "") => invoke!(fallow_explain),
                        ("security", "") => invoke!(security_candidates),
                        ("mutation", "plan") => invoke!(mutation_plan),
                        ("mutation", "inspect") => invoke!(mutation_inspect),
                        ("mutation", "tasks") => invoke!(mutation_tasks),
                        ("similar_code", "find") => invoke!(find_similar_code),
                        ("similar_code", "inspect") => invoke!(inspect_similar_code),
                        ("coverage", "summary") => invoke!(check_runtime_coverage),
                        ("coverage", "hot-paths") => invoke!(get_hot_paths),
                        ("coverage", "blast-radius") => invoke!(get_blast_radius),
                        ("coverage", "importance") => invoke!(get_importance),
                        ("coverage", "cleanup-candidates") => invoke!(get_cleanup_candidates),
                        ("coverage", "cloud-context") => invoke!(get_cloud_runtime_context),
                        ("coverage", "cloud-review-packet") => invoke!(get_cloud_review_packet),
                        ("coverage", "cloud-deployment-changes") => {
                            invoke!(get_cloud_deployment_changes)
                        }
                        ("project", "info") => invoke!(project_info),
                        ("project", "boundaries") => invoke!(list_boundaries),
                        ("project", "suppressions") => invoke!(list_suppressions),
                        _ => Ok(invalid("Unknown operation.")),
                    }
                }),
            )
            .await
    }
    async fn audit_brief(
        &self,
        params: Parameters<AuditParams>,
    ) -> Result<CallToolResult, McpError> {
        crate::tools::run_brief(params.0).await
    }
    async fn run_analyze(
        &self,
        params: Parameters<AnalyzeParams>,
    ) -> Result<CallToolResult, McpError> {
        let root = params.0.root.clone();
        if let Some(manifest) = rust_manifest(root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, analyze_call(&params.0, &manifest)).await;
        }
        with_mixed_root_warning(root.as_deref(), run_analyze(params.0).await)
    }
    async fn check_architecture(
        &self,
        params: Parameters<ArchitectureParams>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(manifest) = rust_manifest(params.0.root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, architecture_call(&params.0, &manifest))
                .await;
        }
        let root = params.0.root.clone();
        with_mixed_root_warning(root.as_deref(), run_architecture(params.0).await)
    }
    async fn find_duplication(
        &self,
        params: Parameters<FindDuplicationParams>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(manifest) = rust_manifest(params.0.root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, duplication_call(&params.0, &manifest)).await;
        }
        let root = params.0.root.clone();
        with_mixed_root_warning(root.as_deref(), run_find_duplication(params.0).await)
    }
    async fn check_health(
        &self,
        params: Parameters<HealthParams>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(manifest) = rust_manifest(params.0.root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, health_call(&params.0, &manifest)).await;
        }
        let root = params.0.root.clone();
        with_mixed_root_warning(root.as_deref(), run_health(params.0).await)
    }
    async fn feature_flags(
        &self,
        params: Parameters<FeatureFlagsParams>,
    ) -> Result<CallToolResult, McpError> {
        run_feature_flags(params.0).await
    }
    async fn run_audit(&self, params: Parameters<AuditParams>) -> Result<CallToolResult, McpError> {
        run_audit(params.0).await
    }
    async fn decision_surface(
        &self,
        params: Parameters<DecisionSurfaceParams>,
    ) -> Result<CallToolResult, McpError> {
        run_decision_surface(params.0).await
    }
    async fn inspect_target(
        &self,
        params: Parameters<InspectTargetParams>,
    ) -> Result<CallToolResult, McpError> {
        inspect_target(&params.0).await
    }
    async fn trace_file(
        &self,
        params: Parameters<TraceFileParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_file_tool(params.0).await
    }
    async fn trace_export(
        &self,
        params: Parameters<TraceExportParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_export_tool(params.0).await
    }
    async fn impact_closure(
        &self,
        params: Parameters<ImpactClosureParams>,
    ) -> Result<CallToolResult, McpError> {
        run_impact_closure(params.0).await
    }
    async fn graph_query(
        &self,
        params: Parameters<GraphQueryParams>,
    ) -> Result<CallToolResult, McpError> {
        run_graph_query(params.0).await
    }
    async fn trace_symbol(
        &self,
        params: Parameters<SemanticSymbolParams>,
    ) -> Result<CallToolResult, McpError> {
        run_symbol_trace(params.0).await
    }
    async fn trace_chain(
        &self,
        params: Parameters<TraceChainParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_chain_tool(params.0).await
    }
    async fn trace_import_path(
        &self,
        params: Parameters<TraceImportPathParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_import_path_tool(params.0).await
    }
    async fn trace_dependency(
        &self,
        params: Parameters<TraceDependencyParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_dependency_tool(params.0).await
    }
    async fn trace_clone(
        &self,
        params: Parameters<TraceCloneParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_clone_tool(params.0).await
    }
    async fn trace_error(
        &self,
        params: Parameters<TraceErrorParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_error_tool(params.0).await
    }
    async fn symbol_impact(
        &self,
        params: Parameters<SemanticImpactParams>,
    ) -> Result<CallToolResult, McpError> {
        run_symbol_impact(params.0).await
    }
    async fn fallow_explain(
        &self,
        params: Parameters<ExplainParams>,
    ) -> Result<CallToolResult, McpError> {
        run_explain(params.0).await
    }
    async fn security_candidates(
        &self,
        params: Parameters<SecurityCandidatesParams>,
    ) -> Result<CallToolResult, McpError> {
        run_security_candidates(params.0).await
    }
    async fn mutation_plan(
        &self,
        params: Parameters<MutationPlanParams>,
    ) -> Result<CallToolResult, McpError> {
        let root = params.0.root.clone();
        if let Some(manifest) = rust_manifest(root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, mutation_plan_call(&params.0, &manifest))
                .await;
        }
        with_mixed_root_warning(root.as_deref(), run_mutation_plan(params.0).await)
    }
    async fn mutation_inspect(
        &self,
        params: Parameters<MutationInspectParams>,
    ) -> Result<CallToolResult, McpError> {
        let root = params.0.root.clone();
        if let Some(manifest) = rust_manifest(root.as_deref()) {
            return run_rust_call(
                &self.cargo_fallow,
                mutation_inspect_call(&params.0, &manifest),
            )
            .await;
        }
        with_mixed_root_warning(root.as_deref(), run_mutation_inspect(params.0).await)
    }
    async fn mutation_tasks(
        &self,
        params: Parameters<MutationTasksParams>,
    ) -> Result<CallToolResult, McpError> {
        if rust_manifest(params.0.root.as_deref()).is_some() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                unsupported_tool_body("mutation with kind = tasks", MUTATION_TASKS_RUST_HELP),
            )]));
        }
        let root = params.0.root.clone();
        with_mixed_root_warning(root.as_deref(), run_mutation_tasks(params.0).await)
    }
    async fn find_similar_code(
        &self,
        params: Parameters<FindSimilarCodeParams>,
    ) -> Result<CallToolResult, McpError> {
        run_find_similar_code(params.0).await
    }
    async fn inspect_similar_code(
        &self,
        params: Parameters<InspectSimilarCodeParams>,
    ) -> Result<CallToolResult, McpError> {
        run_inspect_similar_code(params.0).await
    }
    async fn check_runtime_coverage(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_check_runtime_coverage(params.0).await
    }
    async fn get_hot_paths(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_check_runtime_coverage(params.0).await
    }
    async fn get_blast_radius(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_check_runtime_coverage(params.0).await
    }
    async fn get_importance(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_check_runtime_coverage(params.0).await
    }
    async fn get_cleanup_candidates(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_check_runtime_coverage(params.0).await
    }
    async fn get_cloud_runtime_context(
        &self,
        params: Parameters<CloudRuntimeContextParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_cloud_runtime_context(&self.binary, params.0).await
    }
    async fn get_cloud_review_packet(
        &self,
        params: Parameters<CloudReviewPacketParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_cloud_review_packet(&self.binary, params.0).await
    }
    async fn get_cloud_deployment_changes(
        &self,
        params: Parameters<CloudDeploymentChangesParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_cloud_deployment_changes(&self.binary, params.0).await
    }
    async fn project_info(
        &self,
        params: Parameters<ProjectInfoParams>,
    ) -> Result<CallToolResult, McpError> {
        if rust_manifest(params.0.root.as_deref()).is_some() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                unsupported_tool_body("project with kind = info", PROJECT_INFO_RUST_HELP),
            )]));
        }
        run_project_info(params.0).await
    }
    async fn list_boundaries(
        &self,
        params: Parameters<ListBoundariesParams>,
    ) -> Result<CallToolResult, McpError> {
        run_list_boundaries(params.0).await
    }
    async fn list_suppressions(
        &self,
        params: Parameters<ListSuppressionsParams>,
    ) -> Result<CallToolResult, McpError> {
        run_list_suppressions(params.0).await
    }
}
fn dispatch_explain(args: &mut Arguments) -> Option<CallToolResult> {
    match (args.contains_key("rule"), args.remove("tool")) {
        (true, None) => None,
        (false, Some(serde_json::Value::String(tool))) => {
            Some(match crate::tool_guides::tool_guide(&tool) {
                Some(guide) => {
                    CallToolResult::structured(crate::resources::tool_guide_payload(guide))
                }
                None => invalid_for_tool(
                    "explain",
                    crate::routes::unknown_tool_message(&tool),
                    "tool",
                ),
            })
        }
        _ => Some(invalid_for_tool(
            "explain",
            "Set exactly one of rule or tool.",
            "rule, tool",
        )),
    }
}

pub fn invalid(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(
        crate::tools::typed_validation_error_body(
            message,
            "FALLOW_MCP_INVALID_ARGUMENT",
            "Call explain with a tool name to inspect valid parameters.",
            "arguments",
        ),
    )])
}

pub fn invalid_for_tool(
    tool: &str,
    message: impl Into<String>,
    context: impl AsRef<str>,
) -> CallToolResult {
    let hint = crate::tool_guides::validation_hint(tool);
    let guide =
        format!("Call explain with tool = \"{tool}\" to see valid parameters and examples.");
    let help = if hint.is_empty() {
        guide
    } else {
        format!("{hint} {guide}")
    };
    CallToolResult::error(vec![ContentBlock::text(
        crate::tools::typed_validation_error_body(
            message,
            "FALLOW_MCP_INVALID_ARGUMENT",
            &help,
            context.as_ref(),
        ),
    )])
}
#[tool_router]
impl FallowMcp {
    /// Find unused code, duplicates, cycles, complexity or feature flags. For a diff, use audit. Default kind combined omits flags. For unused exports: `{kind:"dead-code",only_rules:["unused-export"]}`. See fallow://tools/analyze.
    #[tool(
        meta = large_result_meta(),
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn analyze(&self, params: Parameters<Arguments>) -> Result<CallToolResult, McpError> {
        self.dispatch("analyze", params.0).await
    }

    /// Check a Git diff and gates. Choose report (default), brief or decision-surface. See fallow://tools/audit for diff_risk.
    #[tool(
        meta = large_result_meta(),
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn audit(&self, params: Parameters<Arguments>) -> Result<CallToolResult, McpError> {
        self.dispatch("audit", params.0).await
    }

    /// Inspect a target (default), file or export consumers, impact closure or graph queries. Use trace for call chains.
    #[tool(
        meta = large_result_meta(),
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn inspect(&self, params: Parameters<Arguments>) -> Result<CallToolResult, McpError> {
        self.dispatch("inspect", params.0).await
    }

    /// Use symbol-chain for callers and imports. Trace TypeScript symbols, impact, paths, packages, clones or errors.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        open_world_hint = true
    ))]
    async fn trace(&self, params: Parameters<Arguments>) -> Result<CallToolResult, McpError> {
        self.dispatch("trace", params.0).await
    }

    /// Check architecture rules before you edit files. Pass the proposed project paths in files.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        open_world_hint = true
    ))]
    async fn guard(&self, params: Parameters<GuardParams>) -> Result<CallToolResult, McpError> {
        run_guard(params.0).await
    }
    /// Preview fixes without writing. After approval, pass the full report as plan to fix_apply with the same root and scope. The server disables the cache for apply.
    #[tool(
        meta = large_result_meta(),
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn fix_preview(&self, params: Parameters<FixParams>) -> Result<CallToolResult, McpError> {
        if let Some(error) =
            rust_dispatch::unsupported_rust_tool("fix_preview", params.0.root.as_deref())
        {
            return Ok(error);
        }
        run_fix_preview(params.0).await
    }
    /// Apply approved fixes. The server sets `no_cache: true` automatically. Pass the entire fix_preview report as plan, including fixes and protocol_version. Match the root and scope.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        open_world_hint = true
    ))]
    async fn fix_apply(
        &self,
        params: Parameters<crate::params::FixApplyParams>,
        context: RequestContext<RoleServer>,
        InputResponses(responses): InputResponses,
        RequestState(state): RequestState,
    ) -> Result<CallToolResponse, McpError> {
        if let Some(error) =
            rust_dispatch::unsupported_rust_tool("fix_apply", params.0.options.root.as_deref())
        {
            return Ok(CallToolResponse::Complete(error));
        }
        run_fix_apply_confirmed(
            params.0,
            &context,
            responses.as_ref(),
            state.as_deref(),
            self.confirm_timeout,
        )
        .await
    }
    /// Look up a rule or read a tool guide. Set rule to a rule ID or tool to a tool name. Use exactly one.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        open_world_hint = false
    ))]
    async fn explain(&self, params: Parameters<Arguments>) -> Result<CallToolResult, McpError> {
        self.dispatch("explain", params.0).await
    }

    /// Find security findings for review. Use files to list individual files. Directories do not match. Set candidates to true for all unverified matches. Check the evidence before you report a vulnerability.
    #[tool(
        meta = large_result_meta(),
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn security(&self, params: Parameters<Arguments>) -> Result<CallToolResult, McpError> {
        self.dispatch("security", params.0).await
    }

    /// Use kind "plan" to list mutants without tests. The paths list accepts files and directories. "inspect" needs mutant_id and a saved report or plan file. "tasks" needs a completed run. None runs tests.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        open_world_hint = true
    ))]
    async fn mutation(&self, params: Parameters<Arguments>) -> Result<CallToolResult, McpError> {
        self.dispatch("mutation", params.0).await
    }

    /// Use kind "find" for similar code or "inspect" for one candidate. Use files to list individual files. Directories do not match. The local model must be ready. Verify each candidate before you edit code.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        open_world_hint = true
    ))]
    async fn similar_code(
        &self,
        params: Parameters<Arguments>,
    ) -> Result<CallToolResult, McpError> {
        self.dispatch("similar_code", params.0).await
    }

    /// Check runtime coverage, hot paths, blast radius, importance and cleanup candidates. The default kind is summary. Local reports use a coverage capture. Cloud reports require a key.
    #[tool(
        meta = large_result_meta(),
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn coverage(&self, params: Parameters<Arguments>) -> Result<CallToolResult, McpError> {
        self.dispatch("coverage", params.0).await
    }

    /// List entry points, plugins, boundaries or suppressions (default info). Set production to exclude tests and dev files. For violations use analyze. See fallow://tools/project.
    #[tool(
        meta = large_result_meta(),
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn project(&self, params: Parameters<Arguments>) -> Result<CallToolResult, McpError> {
        self.dispatch("project", params.0).await
    }

    /// Use JavaScript to combine or filter read-only calls into one small result. For one full report, use its tool. Set code to `({ fallow }) => fallow.analyze({kind:"dead-code",only_rules:["unused-export"]}).findings.map(f => f.details.export_name)`.
    #[tool(
        meta = large_result_meta(),
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn code_execute(
        &self,
        params: Parameters<CodeExecuteParams>,
    ) -> Result<CallToolResult, McpError> {
        let binary = self.binary.clone();
        let params = params.0;
        let scope = crate::root_scope::call_scope();
        // The blocking thread is outside the task-local request scope, so the
        // token goes to the snippet as an argument.
        let request = request_cancellation();
        let worker = self.code_mode_worker.clone();
        let tools = self.scope.clone();
        let concurrency = std::sync::Arc::clone(&self.concurrency);
        let allow_remote_extends = self.allow_remote_extends;
        Box::pin(run_code_mode_isolated_limited(CodeModeRun {
            concurrency,
            worker,
            binary,
            params,
            request,
            roots: scope,
            tools,
            allow_remote_extends,
        }))
        .await
        .map(|result| match result {
            Ok(output) => CallToolResult::success(vec![ContentBlock::text(output)]),
            Err(output) => CallToolResult::error(vec![ContentBlock::text(output)]),
        })
    }
    /// Prepare feedback or submit a GitHub issue. Review the preview first. Submission requires explicit confirmation and network access.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        open_world_hint = true
    ))]
    async fn feedback(
        &self,
        params: Parameters<crate::params::SubmitFeedbackParams>,
        context: RequestContext<RoleServer>,
        InputResponses(responses): InputResponses,
        RequestState(state): RequestState,
    ) -> Result<CallToolResponse, McpError> {
        Box::pin(run_submit_feedback_confirmed(
            &self.binary,
            params.0,
            FeedbackConfirmContext {
                context: &context,
                responses: responses.as_ref(),
                state: state.as_deref(),
                confirm_timeout: self.confirm_timeout,
                confirmations: &self.feedback_confirmations,
            },
        ))
        .await
    }
}

/// The task that each tool solves, as `(tool, task)`. The server instructions
/// hold one `<task> -> <tool>` line for each enabled tool, in this order.
const TOOL_INSTRUCTIONS: &[(&str, &str)] = &[
    (
        "analyze",
        "Find unused code, duplicate code, import cycles, boundary violations, complexity hotspots, health scores or feature flags",
    ),
    ("audit", "Review a diff and check gates against a Git base"),
    (
        "inspect",
        "Trace file or export consumers before deletion with kind file or export",
    ),
    (
        "trace",
        "Trace symbol chains, type-aware symbols, import paths, dependencies, clones or errors",
    ),
    ("guard", "Check architecture rules before you edit files"),
    (
        "fix_preview",
        "Preview safe fixes for unused code without changing files",
    ),
    ("fix_apply", "Apply approved fixes to source files"),
    ("explain", "Look up a rule or read a tool guide"),
    ("security", "Find security findings for review"),
    (
        "mutation",
        "Plan mutation tests, inspect one mutant or list test tasks",
    ),
    (
        "similar_code",
        "Find semantically similar code or inspect one candidate",
    ),
    (
        "coverage",
        "Check runtime coverage, hot paths, blast radius, importance and cleanup candidates",
    ),
    (
        "project",
        "List project entry points, plugins, architecture boundaries or suppressions",
    ),
    (
        "code_execute",
        "Combine read-only analyses with sandboxed JavaScript",
    ),
    ("feedback", "Prepare feedback or submit a GitHub issue"),
];

/// The last line of the tool part of the server instructions.
const TASK_MATRIX_INSTRUCTION: &str = "For the task matrix, read fallow://task-matrix.\n";

/// Added to the instructions when the build serves skills, so a host that
/// loads skills by URI finds them.
const SKILLS_INSTRUCTION: &str = " For a workflow playbook, load the skills skill://fallow/SKILL.md (analysis, cleanup, review) and skill://fallow-setup/SKILL.md (tooling setup).";

impl FallowMcp {
    /// The instructions for the tools that this server advertises. They name
    /// no disabled tool.
    fn server_instructions(&self) -> String {
        let mut instructions = String::new();
        for (tool, task) in TOOL_INSTRUCTIONS {
            if self.tool_router.map.contains_key(*tool) {
                let _ = writeln!(instructions, "{task} -> {tool}");
            }
        }
        instructions.push_str(TASK_MATRIX_INSTRUCTION);
        if crate::skills::available() {
            instructions.push_str(SKILLS_INSTRUCTION);
        }
        instructions
    }
}

#[rmcp::tool_handler(router = self.tool_router)]
impl ServerHandler for FallowMcp {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .enable_tasks();
        let capabilities = if crate::skills::available() {
            capabilities.enable_skills()
        } else {
            capabilities
        };
        ServerConfig::new(capabilities.build())
            .with_server_info(
                Implementation::new("fallow-mcp", env!("CARGO_PKG_VERSION"))
                    .with_description("Codebase analysis for TypeScript/JavaScript projects"),
            )
            .with_instructions(self.server_instructions())
    }

    /// Dispatch one tool call inside the cancellation scope of its request,
    /// and record it when it ran in this process and telemetry is on. After
    /// the first call, the server may ask once for telemetry consent.
    ///
    /// A long call runs as an MCP task when the request declares the tasks
    /// extension: the response is the task handle, and the work gets its own
    /// token, which `tasks/cancel` sets.
    ///
    /// rmcp answers `notifications/cancelled` by cancelling `context.ct` only;
    /// it keeps polling this future. The scope makes the token visible to the
    /// work of the call, so the subprocess route kills its process tree and
    /// the typed route sets the analysis cancellation flag.
    async fn call_tool(
        &self,
        mut request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        if let Some(message) = crate::nearest::removed_tool(&request.name) {
            let error = McpError::invalid_params(format!("tool not found. {message}"), None);
            if let Some((replacement_tool, replacement_op)) =
                crate::nearest::removed_tool_replacement(&request.name)
            {
                return track_call(
                    &self.binary,
                    replacement_tool,
                    replacement_op,
                    std::future::ready(Err(error)),
                )
                .await;
            }
            return Err(error);
        }
        let tool = request.name.clone();
        let Some(group) = group(&request.name) else {
            return Err(McpError::invalid_params(
                format!(
                    "tool not found. {}",
                    crate::routes::unknown_tool_message(&request.name)
                ),
                None,
            ));
        };
        if !self.scope.allows(&request.name) {
            return Err(McpError::invalid_params(
                crate::scope::disabled_message(&request.name),
                None,
            ));
        }
        let empty = Arguments::new();
        let args = request.arguments.as_ref().unwrap_or(&empty);
        if let Err(error) = group.validate_detailed(args) {
            let op = group.requested_kind(args);
            return track_call(
                &self.binary,
                &tool,
                op,
                std::future::ready(Ok(
                    invalid_for_tool(&tool, error.message, error.context).into()
                )),
            )
            .await;
        }
        if let Some(args) = request.arguments.as_mut() {
            crate::routes::drop_blank_scopes(args);
        }
        let operation = operation(&request);
        if let Some(args) = request.arguments.as_ref()
            && let Err(refusal) =
                crate::root_scope::check_remote_extends(args, self.allow_remote_extends)
        {
            return track_call(
                &self.binary,
                &tool,
                operation,
                std::future::ready(Ok(CallToolResponse::Complete(CallToolResult::error(vec![
                    ContentBlock::text(refusal.body()),
                ])))),
            )
            .await;
        }
        let scope = match self.check_project_paths(&request, &context).await {
            Ok(scope) => scope,
            Err(response) => {
                return track_call(
                    &self.binary,
                    &tool,
                    operation,
                    std::future::ready(Ok(*response)),
                )
                .await;
            }
        };
        if crate::tasks::request_declares_tasks(&context)
            && let Some(pace) = crate::tasks::task_pace(&request).await
        {
            return Ok(self.start_task(pace, request, context, scope));
        }
        let cancellation = context.ct.clone();
        let route = crate::tools::confirm_route(
            context.protocol_version().as_ref(),
            context.client_capabilities().as_ref(),
        );
        let peer = context.peer.clone();
        let config = config_argument(&request);
        let work = Box::pin(with_request_cancellation(
            cancellation,
            self.tool_router
                .call(ToolCallContext::new(self, request, context)),
        ));
        let work = with_call_concurrency(std::sync::Arc::clone(&self.concurrency), work);
        let work = crate::root_scope::with_call_scope(scope.clone(), work);
        let work = crate::outside_config::with_redacted_config(config, &scope, work);
        let result = track_call(&self.binary, &tool, operation, work).await;
        crate::tools::offer_telemetry_consent(&self.binary, peer, route);
        result
    }

    async fn on_roots_list_changed(&self, _context: NotificationContext<RoleServer>) {
        self.roots.forget_client_roots().await;
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(ListResourcesResult::with_all_items(
            crate::resources::list_resources(),
        ))
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        Ok(ListResourceTemplatesResult::with_all_items(
            crate::resources::list_resource_templates(),
        ))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        crate::resources::read_resource(&request.uri).map(ReadResourceResponse::from)
    }

    async fn get_task(
        &self,
        request: GetTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetTaskResult, McpError> {
        self.tasks
            .manager()
            .get_task(&request.task_id)
            .map(GetTaskResult::new)
    }

    async fn update_task(
        &self,
        request: UpdateTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        self.tasks
            .manager()
            .update_task(&request.task_id, request.input_responses)
    }

    async fn cancel_task(
        &self,
        request: CancelTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        self.tasks.manager().cancel_task(&request.task_id)
    }

    async fn list_skills(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, McpError> {
        Ok(crate::skills::list_skills())
    }

    async fn get_skill(
        &self,
        request: GetSkillRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, McpError> {
        crate::skills::get_skill(&request.uri)
    }
}
