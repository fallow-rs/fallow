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
    AnalyzeParams, ArchitectureParams, AuditParams, CheckChangedParams, CheckRuntimeCoverageParams,
    CloudDeploymentChangesParams, CloudReviewPacketParams, CloudRuntimeContextParams,
    CodeExecuteParams, DecisionSurfaceParams, ExplainParams, FeatureFlagsParams,
    FindDuplicationParams, FindSimilarCodeParams, FixParams, GetTokenBlastRadiusParams,
    GuardParams, HealthParams, ImpactAllParams, ImpactClosureParams, ImpactParams,
    InspectSimilarCodeParams, InspectTargetParams, ListBoundariesParams, ListSuppressionsParams,
    MutationInspectParams, MutationPlanParams, MutationTasksParams, ProjectInfoParams,
    RecommendParams, SecurityCandidatesParams, SemanticImpactParams, SemanticSymbolParams,
    TraceCloneParams, TraceDependencyParams, TraceErrorParams, TraceExportParams, TraceFileParams,
    TraceImportPathParams,
};
use crate::tools::{
    analyze_call, architecture_call, duplication_call, execute_code_mode_isolated, health_call,
    inspect_target, mutation_inspect_call, mutation_plan_call, request_cancellation,
    resolve_cargo_fallow, run_analyze, run_architecture, run_audit, run_check_changed,
    run_check_runtime_coverage, run_decision_surface, run_explain, run_feature_flags,
    run_find_duplication, run_find_similar_code, run_fix_apply_confirmed, run_fix_preview,
    run_get_blast_radius, run_get_cleanup_candidates, run_get_cloud_deployment_changes,
    run_get_cloud_review_packet, run_get_cloud_runtime_context, run_get_hot_paths,
    run_get_importance, run_get_token_blast_radius, run_guard, run_health, run_impact,
    run_impact_all, run_impact_closure, run_inspect_similar_code, run_list_boundaries,
    run_list_suppressions, run_mutation_inspect, run_mutation_plan, run_mutation_tasks,
    run_project_info, run_recommend, run_rust_call, run_security_candidates, run_submit_feedback,
    run_symbol_impact, run_symbol_trace, run_trace_clone_tool, run_trace_dependency_tool,
    run_trace_error_tool, run_trace_export_tool, run_trace_file_tool, run_trace_import_path_tool,
    rust_manifest, track_call, unsupported_tool_body, with_mixed_root_warning,
    with_request_cancellation,
};

#[cfg(test)]
mod tests;

/// The help of the `project_info` error on a Rust workspace.
const PROJECT_INFO_RUST_HELP: &str =
    "Call analyze for the dependency and visibility findings of the Rust workspace.";

const MUTATION_TASKS_RUST_HELP: &str =
    "Call mutation_inspect for one mutant of `cargo fallow mutants` instead.";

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
}

impl FallowMcp {
    pub fn new() -> Self {
        let binary = resolve_binary();
        Self {
            binary,
            cargo_fallow: resolve_cargo_fallow(),
            tool_router: Self::tool_router(),
            confirm_timeout: crate::tools::CONFIRM_TIMEOUT,
            tasks: crate::tasks::TaskStore::new(),
            code_mode_worker: crate::tools::CodeModeWorker::current(),
            roots: crate::root_scope::RootGuard::from_env(),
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
        let tool = request.name.to_string();
        let options = crate::tasks::task_options(&tool, pace);
        let server = self.clone();
        let task = self.tasks.spawn(options, move |task, cancellation| {
            Box::pin(async move {
                let call = ToolCallContext::new(&server, request, context);
                let work =
                    with_request_cancellation(cancellation.clone(), server.tool_router.call(call));
                let work = crate::root_scope::with_call_scope(scope, work);
                let work = track_call(&server.binary, &tool, work);
                crate::tasks::drive_task(task, &tool, cancellation, work).await
            })
        });
        CallToolResponse::Task(CreateTaskResult::new(task))
    }
}

impl FallowMcp {
    /// Check the root and the save paths of a call to a tool that takes a
    /// `root`, before the call runs on either route. The error is the
    /// response: a refusal, or the roots request of protocol `2026-07-28`.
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
        let arguments = request.arguments.clone().unwrap_or_default();
        let checked_scope = scope.clone();
        // The save check reads an existing target file from disk.
        let checked =
            tokio::task::spawn_blocking(move || checked_scope.check_arguments(&arguments, &cwd))
                .await
                .map_err(|error| {
                    CallToolResponse::Complete(CallToolResult::error(vec![ContentBlock::text(
                        crate::tools::validation_error_body(format!(
                            "the root check failed: {error}"
                        )),
                    )]))
                })?;
        checked.map_err(refuse)?;
        Ok(scope)
    }
}

/// Resolve the fallow binary path.
/// Priority: `FALLOW_BIN` env var > sibling binary next to fallow-mcp > PATH lookup.
fn resolve_binary() -> String {
    resolve_binary_from(std::env::var("FALLOW_BIN").ok())
}

/// [`resolve_binary`] over an injected override, so the resolution order is
/// testable without mutating the process environment that concurrent tests in
/// this binary read while spawning the real fallow executable.
fn resolve_binary_from(override_bin: Option<String>) -> String {
    if let Some(bin) = override_bin {
        return bin;
    }

    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name("fallow");
        if sibling.is_file()
            && let Some(path) = sibling.to_str()
        {
            return path.to_string();
        }
    }

    "fallow".to_string()
}

#[tool_router]
impl FallowMcp {
    /// Execute a bounded, read-only JavaScript Code Mode snippet against fallow's MCP host API. `code` must be a JavaScript function expression or function body that receives `{ fallow, root }` and returns a JSON-serializable value. The embedded sandbox exposes only a typed `fallow` object with read-only analysis calls: analyze, combined, checkChanged, checkArchitecture, securityCandidates, findDuplication, projectInfo, traceExport, traceFile, impactClosure, traceDependency, traceClone, checkHealth, audit, explain, listBoundaries, featureFlags, impact, checkRuntimeCoverage, getHotPaths, getBlastRadius, getImportance, getCleanupCandidates, plus `fallow.run(tool, params)` for the same allowlist. Similar-code (15-minute timeouts) and mutation are excluded; use the standalone find_similar_code, inspect_similar_code, mutation_plan, and mutation_inspect MCP tools. Mutating fix tools are intentionally not exposed. The sandbox has no filesystem, network, module imports, process, require, Deno, Bun, or shell access, and no dynamic code compilation: eval, Function, and the async and generator function constructors are removed, including the `constructor` route reachable through function prototypes. `root` is injected into host calls that omit params.root. `timeout_ms` caps JS execution and subprocess-backed host calls. In Code Mode, analyze, checkArchitecture, securityCandidates, findDuplication, impactClosure, checkHealth, audit, impact, checkRuntimeCoverage, getHotPaths, getBlastRadius, getImportance, and getCleanupCandidates stay subprocess-backed and are killed on timeout. Every other host call runs in this process, where `timeout_ms` both answers you on time and sets that call's cancellation token: the analysis is asked to stop rather than only abandoned. The stop is cooperative and has no upper bound, because a token set inside a long analysis stage is not read until that stage ends, so the work may still be winding down after the call returns, and while it is the next in-process call falls back to the killable subprocess. `max_output_bytes` caps the total fallow JSON read by host calls and, separately, the serialized snippet result: a larger result is refused with `ok:false`, `truncated:true`, `result_bytes`, and a short `result_preview` in place of the value, so return a projection rather than a whole report; an oversized thrown error message is clamped too, at `max_output_bytes` or 4096 bytes, whichever is larger, and reported with `truncated:true` and `error_bytes`. Host calls refused before dispatch (unknown tool name, malformed params, an output budget with nothing left) run nothing and do not spend the `max_host_calls` budget; `limits.max_rejected_host_calls` bounds how many of them `calls[]` records. Host calls are memoized for the duration of one snippet: repeating the same tool with the same params (key order does not matter) is served from that snippet's own cache, spends no `max_host_calls` slot and no output budget, and still appears in `calls[]` marked `cache_hit: true`; nothing is cached between invocations. The trace itself is bounded at `limits.max_recorded_calls` entries: beyond that the host calls still run and still return, only their trace entries are dropped, and `calls_omitted` reports how many, so a snippet looping one cached call cannot grow the response without limit. `fallow.all(requests)` fans out independent host calls in one go: `requests` is an array of `{ tool, params }` objects whose `tool` is the same wire name `fallow.run` takes, and the return value is an array positionally aligned with it whose elements are `{ ok: true, value }` or `{ ok: false, error }`, so one failing element never hides the others. Every batch element goes through the same tool validation, `root` injection, memoization, shared deadline, and output-byte accounting as a single call, and each element that actually dispatches spends one `max_host_calls` slot. The output budget is shared rather than per element: what is left of `max_output_bytes` is divided evenly across the dispatches a batch makes, so a fan-out reads at most `max_output_bytes` in total. A batch is refused whole, before anything runs, when an element is not an object carrying a `tool` string, when it holds more than `max_host_calls` elements, or when it needs more dispatches than the budget has left. The snippet stays synchronous, with no promises in the sandbox: `fallow.all` blocks until every element has resolved, overlapping the subprocess-backed elements while in-process ones run one at a time, so a fan-out cannot stack in-process analyses whose only stop is cooperative.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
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
        tokio::task::spawn_blocking(move || {
            execute_code_mode_isolated(worker.as_ref(), binary, params, request.as_ref(), &scope)
        })
        .await
        .map_err(|err| McpError::internal_error(format!("code mode task failed: {err}"), None))
        .map(|result| match result {
            Ok(output) => CallToolResult::success(vec![ContentBlock::text(output)]),
            Err(output) => CallToolResult::error(vec![ContentBlock::text(output)]),
        })
    }

    /// Analyze a TypeScript/JavaScript project for unused code and dependency cycles. On a Rust root, it runs `cargo fallow check` (deps, visibility; no score) and takes only root. Detects unused files, exports, types, dependencies, enum/class members, use of deprecated exports, unresolved imports, unlisted dependencies, duplicate exports, circular dependencies, re-export cycles (barrel files that form a structural loop, silently breaking re-exports), package cycles (workspace packages that import each other in a loop), boundary violations, policy violations (top-level bannedDependencies in manifests and source code, plus banned calls, imports, exports, and catalogue-derived effects declared via rulePacks), stale suppression comments, missing suppression reasons when rules.require-suppression-reason is enabled, unused pnpm catalog entries (entries in pnpm-workspace.yaml `catalog:` / `catalogs:` not referenced by any workspace package), empty pnpm catalog groups, unresolved catalog references (workspace package.json declares `catalog:` but the catalog has no entry), unused dependency overrides (entries in `pnpm-workspace.yaml#overrides`, `package.json#pnpm.overrides`, top-level `package.json#overrides`, or Bun `package.json#resolutions` whose target package no workspace package declares and the active readable lockfile does not resolve), and misconfigured dependency overrides (unparsable key or empty value). Opt-in only_rules: "private-type-leaks", "absent-component-props", "constant-parameters", "namespace-escapes", "test-only-exports", "low-signal-tests". Returns structured JSON with all findings found, grouped by rule. Each finding has a stable `finding_id`; an id absent from a scoped or differently configured run means unknown, not resolved. For code duplication use find_duplication, for complexity hotspots use check_health. Supports baselines, regression detection, performance tuning, boundary_violations, and group_by. Read the `fallow://tools/analyze` resource for the boundary_violations alias, the group_by modes, and how to dispatch the `next_steps[]` follow-up commands.
    #[tool(
        meta = large_result_meta(),
        annotations(
        read_only_hint = false,
        destructive_hint = false,
        open_world_hint = true
    )
    )]
    async fn analyze(&self, params: Parameters<AnalyzeParams>) -> Result<CallToolResult, McpError> {
        let root = params.0.root.clone();
        if let Some(manifest) = rust_manifest(root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, analyze_call(&params.0, &manifest)).await;
        }
        with_mixed_root_warning(root.as_deref(), run_analyze(&self.binary, params.0).await)
    }

    /// Analyze only files changed since a git ref. Useful for incremental CI checks on pull requests. Returns the same structured JSON as analyze, but scoped to the changed files. Project-level dependency findings and clone groups with one changed instance stay. Each finding keeps its `finding_id` from analyze; an id absent here means unknown, not resolved. Supports baseline comparisons (baseline/save_baseline), regression detection (fail_on_regression, tolerance, regression_baseline, save_regression_baseline), and performance tuning (no_cache, threads).
    #[tool(
        meta = large_result_meta(),
        annotations(
        read_only_hint = false,
        destructive_hint = false,
        open_world_hint = true
    )
    )]
    async fn check_changed(
        &self,
        params: Parameters<CheckChangedParams>,
    ) -> Result<CallToolResult, McpError> {
        run_check_changed(&self.binary, params.0).await
    }

    /// Check import cycles, boundary violations (with coverage and forbidden calls), and policy violations (bannedDependencies and rulePacks). Returns the `kind: "architecture"` envelope: the finding arrays, `finding_id` values and actions of `analyze` for these rules, with its own `schema_version`. Set `cycles`, `boundaries`, or `policy` to report one kind. Call `guard` before an edit and this tool after it. `baseline` takes a dead-code baseline. On a Rust root, it runs `cargo fallow boundaries`: `kind: "boundaries"`.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn check_architecture(
        &self,
        params: Parameters<ArchitectureParams>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(manifest) = rust_manifest(params.0.root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, architecture_call(&params.0, &manifest))
                .await;
        }
        let root = params.0.root.clone();
        with_mixed_root_warning(
            root.as_deref(),
            run_architecture(&self.binary, params.0).await,
        )
    }

    /// Returns unverified security candidates, not confirmed vulnerabilities. Runs `fallow security --candidates --format json`. The report has `kind: "security"`, blind-spot counts, and optional unresolved-callee diagnostics. Read category, CWE, severity, evidence, structural trace, and reachability from `findings[].details`. Each `candidate` records the `source_kind` or null, the `sink` with its callee and optional `url_shape`, and the `boundary`. Check `source_backed` for direct source evidence. A module path in `reachability.untrusted_source_trace` alone cannot prove value flow. Check `reachability.taint_confidence` for `arg-level` or `module-level` evidence and inspect `taint_flow` when present. Use `finding_id` for the SARIF fingerprint and `stable_finding_id` for verdicts across line moves. Verify trace, reachability context, severity, and evidence before editing code or reporting a vulnerability. Assess exploitability separately. Set `surface: true` for the `attack_surface` inventory. Set gate to `new` for changed lines or `newly-reachable` for new paths from entry points. The latter requires changed_since. Supports root, config, workspace, changed_since, paths, changed_workspaces, surface, gate, no_cache, and threads. Use paths to scope findings, trace hops, and diagnostics with `fallow security --file`. The CLI reads `FALLOW_DIFF_FILE` from the MCP server environment for line filters. Increase `FALLOW_TIMEOUT_SECS` if analysis needs more than 120 seconds.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn security_candidates(
        &self,
        params: Parameters<SecurityCandidatesParams>,
    ) -> Result<CallToolResult, McpError> {
        run_security_candidates(&self.binary, params.0).await
    }

    /// Find semantically similar functions with Fallow's exact pinned local model. Results are unverified candidates, not probabilities, duplication findings, refactor instructions, or CI gates. Source stays on the local machine. Each candidate carries stable candidate_id and review_key identities, exact locations, reproducible provider/model provenance, completion accounting, and read-only inspect/review actions. The command never downloads a model: if explicit setup has not happened, it returns structured guidance to run `fallow similar-code setup --local`. Use threshold only as a candidate-retrieval cutoff, then call inspect_similar_code before deciding whether two functions are behaviorally equivalent or safe to consolidate. Supports root, config, workspace, changed_since, changed_workspaces, paths, threshold, min_lines, top, no_cache, and threads. Cold local inference has a dedicated 15-minute subprocess window; FALLOW_TIMEOUT_SECS still overrides it when an operator needs a different bound.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn find_similar_code(
        &self,
        params: Parameters<FindSimilarCodeParams>,
    ) -> Result<CallToolResult, McpError> {
        run_find_similar_code(&self.binary, params.0).await
    }

    /// Inspect one exact unverified candidate from find_similar_code without rerunning provider retrieval or global ranking. Pass candidate_id plus a bounded snapshot containing the unchanged discovery schema_version, generation, selected candidate, completion, and diagnostics fields. Current source is re-extracted and both source_sha256 values must still match before bounded source windows, syntactic behavior hints, graph relationships, reachability, callers/callees, ownership, churn, tests, and deterministic clone overlap are returned. Stale source fails closed. Missing evidence is represented explicitly, never inferred. This remains read-only and never declares behavioral equivalence or refactor safety.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn inspect_similar_code(
        &self,
        params: Parameters<InspectSimilarCodeParams>,
    ) -> Result<CallToolResult, McpError> {
        run_inspect_similar_code(&self.binary, params.0).await
    }

    /// Plan mutation testing and return the plan envelope: each mutant's id, position, operator, disposition, and static test files, plus a source_sha256 per file. Scope: changed code by default, or `all`, or `paths`. This tool never runs tests. Running the mutants needs the CLI command `fallow mutation`, which executes the project's tests, so ask your host first. On a Rust root, it runs `cargo fallow mutants --list` for one `package`, by default all of it.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn mutation_plan(
        &self,
        params: Parameters<MutationPlanParams>,
    ) -> Result<CallToolResult, McpError> {
        let root = params.0.root.clone();
        if let Some(manifest) = rust_manifest(root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, mutation_plan_call(&params.0, &manifest))
                .await;
        }
        with_mixed_root_warning(
            root.as_deref(),
            run_mutation_plan(&self.binary, params.0).await,
        )
    }

    /// Inspect one mutant of a saved `fallow mutation` JSON report (default: the report that the last run saved in the Fallow cache): original and mutated code, covering tests, and the killing test. A source_sha256 mismatch with the current file gives a stale status, not a wrong answer. This tool never runs tests. A report needs the CLI command `fallow mutation`, which executes the project's tests, so ask your host first. On a Rust root, it reads only the cached map of `cargo fallow mutants`.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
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
        with_mixed_root_warning(
            root.as_deref(),
            run_mutation_inspect(&self.binary, params.0).await,
        )
    }

    /// List the open tasks of a saved `fallow mutation` JSON report as one batch (default: the report that the last run saved in the Fallow cache). A task is a survived or no_coverage mutant: a small change to the code that no test detected. Each task has the mutant_id, file, line, function, operator, status, the source lines before and after the change (original_lines, mutated_lines), and the covering test files. After `fallow mutation --record-args values`, a task can have witness; only witness.verdict witness gives a test input (args, original, mutant), and a verdict is never equivalent; see fallow://tools/mutation_tasks. Write tests that pass on the current code and fail on the changed code; one test can cover several tasks, and a task that no input can detect can be skipped. A task whose file changed after the report is stale and has no code. This tool never runs tests. A report needs the CLI command `fallow mutation`, which executes the project's tests, so ask your host first. A Rust root is not supported yet.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn mutation_tasks(
        &self,
        params: Parameters<MutationTasksParams>,
    ) -> Result<CallToolResult, McpError> {
        if rust_manifest(params.0.root.as_deref()).is_some() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                unsupported_tool_body("mutation_tasks", MUTATION_TASKS_RUST_HELP),
            )]));
        }
        let root = params.0.root.clone();
        with_mixed_root_warning(
            root.as_deref(),
            run_mutation_tasks(&self.binary, params.0).await,
        )
    }

    /// Inspect one file or exported symbol and return one typed evidence bundle. Address a file with target={type:"file", file:"src/a.ts"}; address a symbol with target={type:"symbol", file:"src/a.ts", export_name:"foo"}. Composes existing read-only analysis systems only: trace_file, trace_export for symbols, file-scoped dead-code actions, duplication groups filtered to the file, complexity findings filtered to the file, security candidates scoped to the file, and the impact closure for the file (the transitive affected-but-not-in-diff set plus the coordination gap: modules that consume this file's contract but are not shown alongside it; a syntactic attention pointer, not a correctness proof). Set include_churn=true to attach target-level git churn from the in-process health hotspot subsystem; it is off by default, and missing git history is reported explicitly. Set cloud=true on a file target to attach the `cloud` evidence section of `fallow inspect --cloud` (Fallow Cloud production data per local function); repo selects the `owner/repo`. The key comes from the server environment or `fallow cloud login`, never from the call. The section status is ok, no_key, plan_required, unavailable, or untracked, and a status other than ok does not fail the call; see fallow://tools/inspect_target. Set format="compact" to get the plain text of `fallow inspect --format compact` (about 1 KB, no JSON) instead of the bundle. production is forwarded only to child analyses that support it: trace, dead-code, and health. Symbol targets include file-scoped evidence with explicit scope fields because file:line enclosing-symbol mapping is a follow-up. This bundled query runs independent evidence analyses in parallel; large repositories can exceed the default 120s subprocess timeout, so raise FALLOW_TIMEOUT_SECS when needed.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn inspect_target(
        &self,
        params: Parameters<InspectTargetParams>,
    ) -> Result<CallToolResult, McpError> {
        inspect_target(&self.binary, &params.0).await
    }

    /// Report the architecture rules that apply to specific files (including `package.json` manifests) before editing them: the file's boundary zone, which zones it may import from (same-zone imports are always allowed), forbidden call patterns, and every rule-pack or `bannedDependencies` policy in scope with its severity and suppression token. Works for files that do not exist yet, so it can be called before writing new code. A path that matches no configured zone returns an empty rule set rather than an error. It reads config only and runs no analysis; to find existing violations use `analyze` or `list_boundaries`.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn guard(&self, params: Parameters<GuardParams>) -> Result<CallToolResult, McpError> {
        run_guard(&self.binary, params.0).await
    }

    /// Find code duplication across the project. Detects clone groups (identical or similar code blocks) with configurable detection modes and thresholds. Returns clone families with refactoring suggestions. On a Rust root, it runs `cargo fallow dupes` (mode, min_tokens, min_lines, threshold). Each clone_groups[] entry carries a stable `fingerprint` (dup:<id>); pass it to the trace_clone tool to deep-dive that group (locations, an extract-function suggestion with estimated savings, and a best-effort suggested name). Set top=N to show only the N highest-ranked clone groups. Ranking combines token count, occurrence count, and a capped spread boost for distant files or same-file locations. Set group_by to "owner" (CODEOWNERS), "directory", "package" (workspace), or "section" (GitLab CODEOWNERS `[Section]` headers, with `owners` metadata per group) to partition results. Import declarations are excluded from clone detection by default (sorted import blocks are a formatting artifact, not copy-paste); pass ignore_imports=false to count them again. Clone instances omit their verbatim `fragment` text over MCP (it was most of the payload, and `file` plus the line/column range addresses the same code); set include_fragments=true to get it back. explain_skipped only changes the human-format skipped-default-ignores note (human/markdown CLI output); MCP JSON responses stay clean. Supports config, workspace scoping, baseline comparisons, and performance tuning (no_cache, threads).
    #[cfg_attr(
        doc,
        allow(
            rustdoc::invalid_html_tags,
            reason = "The MCP description uses <id> as a literal placeholder. Only private docs check it."
        )
    )]
    #[tool(
        meta = large_result_meta(),
        annotations(
        read_only_hint = false,
        destructive_hint = false,
        open_world_hint = true
    )
    )]
    async fn find_duplication(
        &self,
        params: Parameters<FindDuplicationParams>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(manifest) = rust_manifest(params.0.root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, duplication_call(&params.0, &manifest)).await;
        }
        let root = params.0.root.clone();
        with_mixed_root_warning(
            root.as_deref(),
            run_find_duplication(&self.binary, params.0).await,
        )
    }

    /// File feedback about Fallow (a false positive, false negative, bug, dead end, docs gap or missing feature) as a public GitHub issue on fallow-rs/fallow. The first line of `message` is the issue title. By default it sends nothing and returns `feedback.status: "preview"` with the issue `title`, `body`, `digest` and a prefilled `new_issue_url`. Show the preview to the user. Only after the user approves, call again with `submit: true` and `confirm` set to the preview `digest`. Then `gh` creates the issue under the user's account, and `issue_url` is the receipt to give the user. An error result with `status: "manual"` means `gh` is missing or signed out; give the user `new_issue_url`. Never put source code, secrets or private names in the text.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    async fn submit_feedback(
        &self,
        params: Parameters<crate::params::SubmitFeedbackParams>,
    ) -> Result<CallToolResult, McpError> {
        run_submit_feedback(&self.binary, params.0).await
    }

    /// Preview auto-fixes without modifying any files. Shows what would be changed: which unused exports would be removed, which unused dependencies would be deleted from package.json, which unused enum members would be removed, which unused pnpm catalog entries would be cleaned up, and which duplicate-export `ignoreExports` rules would be added to the fallow config file. For `add-to-config` actions, each fix entry carries a `proposed_diff` field with the unified-diff preview of the proposed config write. When no fallow config exists outside a monorepo subpackage, fix_apply would CREATE `.fallowrc.json` using `fallow init`'s framework-aware scaffolding (`$schema`, `entry`, `ignorePatterns`, etc.) and layer the `ignoreExports` rules on top; preview entries on that path carry `created_files: [".fallowrc.json"]`. Set `no_create_config: true` to skip the config-creation path with `skip_reason: "no_create_config"`; source-file previews are unaffected. When a source file's xxh3 content hash at preview time differs from the hash captured during the in-process analysis (a concurrent source edit), the per-file entry is emitted with `skip_reason: "content_changed"` and the envelope's top-level `skipped_content_changed` count is incremented; re-run after refreshing analysis. When a source file mixes CRLF and bare-LF line endings, the per-file entry is emitted with `skip_reason: "mixed_line_endings"` and the envelope's top-level `skipped_mixed_line_endings` count is incremented; this skip is NOT self-healing because re-running fallow alone does not normalize the file. The agent must run `dos2unix <path>` (or instruct the user to set `git config core.autocrlf input` and re-checkout) before re-running. When an unused export lives in a test, mock, or fixture directory, or in a file that itself has an unresolved import, its removal is withheld as low confidence because the consumer may be invisible to static analysis: the per-file entry carries `skip_reason: "low_confidence_off_graph"` or `"low_confidence_unresolved_imports"` and the envelope's top-level `skipped_low_confidence_exports` count is incremented. A finding carrying `reachability_caveats` (a file the run did not fully analyze may hold the crediting reference) is withheld the same way, `remove-dependency`, `remove-enum-member` and `remove-class-member` too, under `skip_reason: "low_confidence_incomplete_analysis"`, counted by `skipped_low_confidence_dependencies` and `skipped_low_confidence_members` (which counts both member kinds). Unlike the two skips above these are INTENTIONAL and do NOT change the exit code; the finding stays reported by `fallow dead-code` for manual confirmation. Supports workspace scoping and performance tuning (no_cache, threads).
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn fix_preview(&self, params: Parameters<FixParams>) -> Result<CallToolResult, McpError> {
        run_fix_preview(&self.binary, params.0).await
    }

    /// Apply auto-fixes to the project. When the client declares form elicitation, fix_apply first shows the dry-run plan in one confirmation form and writes only on a yes; on a decline, cancel or timeout it changes no file and returns `applied: false` with `confirmation` set to `declined`, `cancelled`, `timed_out`, `failed` or `plan_changed`; do not apply those fixes another way. A session with no person to answer, such as `claude -p`, cancels the form. Removes unused exports from the public API, may delete dead exported enum declarations, deletes unused dependencies from package.json, removes unused enum members, removes unused pnpm catalog entries (rewriting empty groups to `{}` so pnpm install does not reject null), and appends duplicate-export `ignoreExports` rules to the fallow config file. When no fallow config exists outside a monorepo subpackage, this CREATES `.fallowrc.json` using `fallow init`'s framework-aware scaffolding (`$schema`, `entry`, `ignorePatterns`, framework defaults) and layers the `ignoreExports` rules on top. Inside a monorepo subpackage (workspace marker `pnpm-workspace.yaml` / `package.json#workspaces` / `turbo.json` / `lerna.json` / `rush.json` above the invocation directory) the create-fallback refuses and emits `skip_reason: "monorepo_subpackage"` with a relative `workspace_root` path; the agent should re-run `fallow init` at the workspace root or invoke from there. Set `no_create_config: true` to opt out of the create-fallback entirely (recommended for CI and unattended use); the duplicate-export path is skipped with `skip_reason: "no_create_config"` and source-file edits proceed normally. When a source file's xxh3 content hash at fix time differs from the hash captured during the in-process analysis, the per-file fix is skipped with `skip_reason: "content_changed"`; the envelope's top-level `skipped_content_changed` count is incremented and the run exits with code 2 so CI surfaces the mismatch instead of treating the partial run as a clean no-op. When a source file mixes CRLF and bare-LF line endings, the per-file fix is skipped with `skip_reason: "mixed_line_endings"`; the envelope's top-level `skipped_mixed_line_endings` count is incremented and the run exits with code 2. This skip is NOT self-healing: re-running fallow alone does not normalize the file and will loop. The agent must run `dos2unix <path>` (or instruct the user to set `git config core.autocrlf input` and re-checkout) before re-running. When an unused export lives in a test, mock, or fixture directory, or in a file that itself has an unresolved import, its removal is withheld as low confidence because the consumer may be invisible to static analysis: the per-file fix carries `skip_reason: "low_confidence_off_graph"` or `"low_confidence_unresolved_imports"` and the envelope's top-level `skipped_low_confidence_exports` count is incremented. A finding carrying `reachability_caveats` (a source file was skipped, unreadable, or unparseable, so the reference that would credit it may never have been seen) is withheld the same way, `remove-dependency`, `remove-enum-member` and `remove-class-member` included, under `skip_reason: "low_confidence_incomplete_analysis"` and the counts `skipped_low_confidence_dependencies` and `skipped_low_confidence_members` (the member count covers both kinds; a class-member removal is only ever opened by the type-aware pass, so only members it had approved can be withheld here); apply the `action` of each `incomplete_analysis_diagnostics[]` entry, and re-run. Unlike the two skips above these are INTENTIONAL: they do NOT change the exit code, and the finding stays reported by `fallow dead-code` for manual confirmation. Writes are staged and promoted as one batch, so a failed stage leaves the project untouched. A UTF-8 BOM is kept as it is. This modifies files on disk. Use fix_preview first to review planned changes including any `proposed_diff` and `created_files` fields. Supports workspace scoping and performance tuning (no_cache, threads).
    #[tool(annotations(destructive_hint = true, read_only_hint = false))]
    async fn fix_apply(
        &self,
        params: Parameters<FixParams>,
        context: RequestContext<RoleServer>,
        InputResponses(responses): InputResponses,
        RequestState(state): RequestState,
    ) -> Result<CallToolResponse, McpError> {
        run_fix_apply_confirmed(
            &self.binary,
            params.0,
            &context,
            responses.as_ref(),
            state.as_deref(),
            self.confirm_timeout,
        )
        .await
    }

    /// Get project metadata: active framework plugins, discovered source files, and detected entry points. Useful for understanding how fallow sees the project before running analysis. Supports performance tuning (no_cache, threads).
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn project_info(
        &self,
        params: Parameters<ProjectInfoParams>,
    ) -> Result<CallToolResult, McpError> {
        if rust_manifest(params.0.root.as_deref()).is_some() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                unsupported_tool_body("project_info", PROJECT_INFO_RUST_HELP),
            )]));
        }
        run_project_info(&self.binary, params.0).await
    }

    /// Recommend a project-tailored fallow config for an agent to author (`fallow recommend --format json`). Read-only: runs project detection (frameworks, workspace layout, tooling) but not the analysis pipeline, and always exits 0. Returns `{detected, proposed_config, decisions[]}`. `detected` is what fallow saw; `proposed_config` is a safe starting config that both validates against config-schema and loads through fallow's real config loader; `decisions[]` has three tiers: `auto` (decided from unambiguous detection and applied silently), `default` (a disclosed, overridable default carrying a quantified `rationale`), and `taste` (a genuinely subjective choice surfaced as an open multiple-choice `question` with 2-4 options and no baked-in recommended answer, per fallow's taste-ownership principle). Framework rules are never uniformly auto-enabled on a heterogeneous monorepo; entry points beyond the obvious fall back to fallow's own defaults rather than a baked-in guess. Zero-config is a valid stop: the proposed config is an optional refinement over already-strong defaults, not a requirement. Pair with `fallow schema` (the capability manifest carrying per-rule default severity + opt-in) for the full cold-start discover -> recommend -> ask-taste -> author sequence. Honors `root`.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn recommend(
        &self,
        params: Parameters<RecommendParams>,
    ) -> Result<CallToolResult, McpError> {
        run_recommend(&self.binary, params.0).await
    }

    /// Trace why an export is considered used or unused. Returns file reachability, entry-point status, direct references, re-export chains, the framework plugin rules that mark the export as used (`plugin_credits`), and a concise reason string. If export_name is a class / enum / store MEMBER rather than a top-level export, returns a member trace instead (carrying member_name, member_kind, owner_export, owner_is_used) that reports the owning class's reachability and usage plus a pointer to the matching --unused-<kind>-members command, so a class-member finding can be debugged too. Use this when an agent needs evidence before deleting or rewriting a supposedly unused export or class member. References carry `search_visibility`; see fallow://tools/trace_export. When the config or FALLOW_TYPE_AWARE turns type-aware analysis on, the trace also carries a `semantic` block with checker-backed evidence, as `fallow dead-code --trace` does.
    #[cfg_attr(
        doc,
        allow(
            rustdoc::invalid_html_tags,
            reason = "The MCP description uses <kind> as a literal placeholder. Only private docs check it."
        )
    )]
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn trace_export(
        &self,
        params: Parameters<TraceExportParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_export_tool(&self.binary, params.0).await
    }

    /// Trace an exact TypeScript symbol with checker-backed references, namespace identity, aliases, and re-export hops. Root trace fields preserve syntactic context; treat `semantic.references`, `semantic.status`, and `semantic.identity` as the authoritative exact evidence. The proof covers only the lane named by `semantic.target.namespace`, so a root trace that lists a reference the proof does not is wider evidence rather than stale. This is project-wide evidence for Fallow decisions, not a compiler-diagnostic or lint-rule surface.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn trace_symbol(
        &self,
        params: Parameters<SemanticSymbolParams>,
    ) -> Result<CallToolResult, McpError> {
        run_symbol_trace(&self.binary, params.0).await
    }

    /// Return exact-symbol consumers, transitive affected files, and targeted tests for a TypeScript export or exported class method. Select either export_name, or both class_name and member_name. The result is advisory project-impact evidence and does not duplicate tsc or Oxlint diagnostics.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn symbol_impact(
        &self,
        params: Parameters<SemanticImpactParams>,
    ) -> Result<CallToolResult, McpError> {
        run_symbol_impact(&self.binary, params.0).await
    }

    /// Trace a file's graph context. Returns whether the file is reachable or an entry point, what it exports, what it imports, what imports it, and which re-exports it declares. Use this to understand whether a file is isolated, barrel-only, or imported by live entry points.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn trace_file(
        &self,
        params: Parameters<TraceFileParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_file_tool(params.0).await
    }

    /// Shortest import path from one module to another, hop by hop with each hop's import line and whether the hop is type-only. Unreachable answers `reachable: false`; the same module answers `reachable: true`. Both report `hops: 0`, so branch on `reachable`, not the count. Exact project paths take priority; ambiguous abbreviations are refused. Use trace_file for one file's direct neighbours.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn trace_import_path(
        &self,
        params: Parameters<TraceImportPathParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_import_path_tool(params.0).await
    }

    /// Resolve a runtime stack trace against the project graph: paste the trace text in `trace` and get, per frame, which definitions in THIS project the frame's identifier names. The verb for "my service threw this in production, what code is that". Returns `kind: "trace-error"` with retained frames in input order, each carrying an `origin` (`in_project`, `node_modules`, `out_of_corpus`) and a `resolution` (`resolved`, `ambiguous`, `not_found`, `not_attempted`), plus `candidates[]` naming the file, symbol, member and declaration line. It is built to refuse overclaiming: a frame matching several definitions is `ambiguous`, with bounded candidates and `candidates_omitted` instead of a preferred match, a frame the graph was never asked about is `not_attempted` rather than a softer `not_found`, and `line_mismatch` marks a resolved frame whose own line sits at a different declaration, so a name-only match is visible instead of implied. `counts` closes over the reported frames and publishes `frames_omitted` and `unparsed_lines`, so a capped or unreadable input cannot look complete. No source maps are read: a frame inside built output says so instead of being rebound through a map that may be stale, so give it a trace from unbundled source or the source paths a map already resolved. The RESOLUTION outcome never fails the call: a trace in which nothing resolves is an ANSWER, and exits 0. A refused input still is a refusal: an empty or oversized `trace` returns `isError` with `FALLOW_INVALID_TRACE_OPTIONS`.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn trace_error(
        &self,
        params: Parameters<TraceErrorParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_error_tool(params.0).await
    }

    /// Trace a file's impact closure. Runs `fallow dead-code --impact-closure <path> --format json --quiet` and returns the transitive affected-but-not-in-diff set plus coordination gaps for file-contract consumers. Evidence for review planning, not proof that affected files are wrong. Gaps carry `search_visibility`; see fallow://tools/impact_closure. Supports root, config, production, workspace, no_cache, and threads.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn impact_closure(
        &self,
        params: Parameters<ImpactClosureParams>,
    ) -> Result<CallToolResult, McpError> {
        run_impact_closure(&self.binary, params.0).await
    }

    /// Trace where a dependency is used. Returns which files import the package, which imports are type-only, whether the package is referenced from package.json scripts or CI configs (`used_in_scripts`), and whether the dependency is used at all (`is_used` accounts for imports, script usage, and the used packages that list it as a peer (`peer_of`), matching the unused-deps detector). `unused_in` names each manifest that the detector still flags, because an import credits only the nearest manifest that installs the package. Set `usage`, `specifiers`, `sites` (paged with `limit` and `cursor`) or `closure_depth` to add a `usage` object: per imported name, the file, call and unresolved counts, one hop through project wrappers, and the usage sites. Useful before removing a dependency, moving it between dependencies and devDependencies, or migrating its API.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn trace_dependency(
        &self,
        params: Parameters<TraceDependencyParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_dependency_tool(params.0).await
    }

    /// Deep-dive a duplicate-code clone group. Address it either by a source location (file + line) or by a stable fingerprint (fingerprint="dup:<id>" from a find_duplication clone_groups[].fingerprint, dup:<16hex> with an optional collision suffix). Returns the matched clone instance, every sibling clone group / location, plus per group an extract-function suggestion with estimated line savings and a best-effort suggested_name (the field is omitted, not null, when there is no confident name, so branch on key presence; advisory, verify before applying, never auto-apply). Provide exactly one addressing form. Import declarations are excluded from clone detection by default; pass ignore_imports=false to count them again. Use after find_duplication when consolidating duplication and you need exact sibling locations and a refactor target.
    #[cfg_attr(
        doc,
        allow(
            rustdoc::invalid_html_tags,
            reason = "The MCP description uses <id> as a literal placeholder. Only private docs check it."
        )
    )]
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn trace_clone(
        &self,
        params: Parameters<TraceCloneParams>,
    ) -> Result<CallToolResult, McpError> {
        run_trace_clone_tool(params.0).await
    }

    /// Check code health metrics (cyclomatic and cognitive complexity) for functions in the project. Returns structured JSON with complexity scores per function, sorted by severity. On a Rust root, it runs `cargo fallow complexity` (max_cyclomatic, max_cognitive; no score). Set score=true for a single 0-100 health score with letter grade (A/B/C/D/F); runs duplication analysis automatically, but the churn-backed hotspot penalty requires hotspots=true (or targets=true). Set min_score=N to fail only when the score drops below a threshold (CI quality gate); min_score is authoritative, so complexity findings become informational and min_score=0 never fails. Read `exit_code` for the result. A gated run publishes `gate_outcomes`, where `health-min-score` and `health-min-severity` carry a status, whether it was enforced, and the numbers compared. min_severity composes with min_score. Set file_scores=true for per-file health scores (maintainability index, fan-in, fan-out, dead code ratio, complexity density, CRAP risk), sorted in risk-aware triage order so lower MI and higher CRAP risk appear first. Set css=true to add a `css_analytics` section (specificity hotspots, `!important` density, over-complex selectors, deep nesting, design-token sprawl, unreferenced custom properties and `@keyframes`); opt-in because it parses every project stylesheet. Set complexity_breakdown=true to add a per-decision-point `contributions[]` array to each complexity finding, so you can explain WHY a function scored high and which lines to refactor. Set coverage_gaps=true to explicitly include static test coverage gaps: runtime files and exports with no test dependency path (not line-level coverage). A provided config file may also enable coverage gaps via rules.coverage-gaps when no health sections are explicitly selected. Set hotspots=true to identify files that are both complex and frequently changing (combines git churn with complexity). Set churn_file to a `fallow-churn/v1` JSON path to power the churn-backed signals (hotspots, ownership, refactoring targets) from imported VCS history instead of git. Set ownership=true (implies hotspots) to attach per-file ownership signals: bus factor, contributor count, declared CODEOWNERS owner, ownership_state, drift, and unowned-hotspot flag. Use ownership_email_mode=raw|handle|anonymized|hash for author email privacy (default handle; hash is the legacy spelling for anonymized output). Set targets=true for ranked refactoring recommendations sorted by efficiency (quick wins first), with confidence scores and adaptive percentile-based thresholds. Set trend=true to compare current metrics against the most recent saved snapshot and show per-metric deltas with directional indicators (improving/declining/stable). Implies --score. Requires prior snapshots saved with save_snapshot. Set effort to control analysis depth: 'low' (fast, surface-level), 'medium' (balanced, default), or 'high' (thorough, all heuristics). Set summary=true to include a natural-language summary of findings alongside the structured JSON. Set coverage to a path to Istanbul-format coverage data (coverage-final.json from Jest, Vitest, c8, nyc) for accurate per-function CRAP scores instead of the default estimated coverage. CRAP findings carry a `coverage_source` discriminator and the summary reports whether emitted sources are uniform or mixed. Besides real functions, health scores synthetic `<template>`, `<snippet:NAME>`, `<module>`, and Angular `<component>` rollup units, each with its own suppression placement and dimension rules. Set runtime_coverage to a path (V8 coverage directory, V8 JSON file, or Istanbul JSON file) for merged runtime-coverage findings (a single local capture is free; continuous or multi-capture runtime monitoring requires an active license via `fallow license activate`). Runtime-coverage tuning: set min_invocations_hot=N to tune the hot-path threshold (default 100), min_observation_volume=N to tune the high-confidence verdict floor (default 5000), and low_traffic_threshold=RATIO to tune the active/low-traffic split (default 0.001). Set group_by to "owner" (CODEOWNERS), "directory", "package" (workspace), or "section" (GitLab CODEOWNERS `[Section]` headers, with `owners` metadata per group) to partition results. Each group recomputes its own metrics against its files. When config health.thresholdOverrides is set, health findings use the resolved local thresholds and JSON includes threshold_overrides state so agents can see active, stale, and full-run no-match exceptions. For code duplication use find_duplication, for changed-file review use audit, and for execution-backed dead-or-hot verdicts use check_runtime_coverage. Read the `fallow://tools/check_health` resource for the per-flag detail this summary omits: the per-group metrics, `css_analytics` contents, `contributions[]` entries, the React `react_hook_profile` and render-fan-in vital signs, churn-file import, `coverage_source` values, the synthetic `<template>` / `<snippet:NAME>` / `<module>` / `<component>` units and their suppression placements, and the `threshold_overrides` row semantics. Supports config, baseline comparisons, and performance tuning (no_cache, threads). Useful for identifying hard-to-maintain code and prioritizing refactoring.
    #[tool(
        meta = large_result_meta(),
        annotations(
        read_only_hint = false,
        destructive_hint = false,
        open_world_hint = true
    )
    )]
    async fn check_health(
        &self,
        params: Parameters<HealthParams>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(manifest) = rust_manifest(params.0.root.as_deref()) {
            return run_rust_call(&self.cargo_fallow, health_call(&params.0, &manifest)).await;
        }
        let root = params.0.root.clone();
        with_mixed_root_warning(root.as_deref(), run_health(&self.binary, params.0).await)
    }

    /// Audit changed files for dead code, complexity, duplication, styling, and diff risk. Purpose-built for reviewing AI-generated code. Combines the analyses scoped to changed files and returns a verdict (pass/warn/fail). Auto-detects the base branch if not specified. By default, audit runs the base ref too and gates only findings introduced by the changeset; inherited findings are annotated with introduced=false and counted under attribution. Set gate="all" or audit.gate="all" in config to gate every finding. Returns JSON with verdict, summary counts per category, attribution counts, and full finding details with actions array for remediation guidance. Per-analysis payloads nest under `dead_code`, `duplication`, and `complexity`; the `complexity` block carries the health sub-analysis output (audit JSON has no `health` key). The `diff_risk` section reports facts about the change itself, such as weakened tests, added suppressions, and a clone copy edited without its siblings. Styling analytics are on by default. Read the fallow://tools/audit guide for the diff-risk rules, styling, coverage, synthetic complexity units, grouping, baselines, runtime coverage, and `FALLOW_DIFF_FILE` scoping. Use this after generating code to verify quality before committing.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn audit(&self, params: Parameters<AuditParams>) -> Result<CallToolResult, McpError> {
        run_audit(&self.binary, params.0).await
    }

    /// Surface the consequential structural decisions a change embeds, each framed as a judgment question for a human with taste (`fallow decision-surface --format json`). The apex of the review brief and the single call that puts taste-decisions in front of a reviewer; separable and cheap, it runs the same changed-code analysis as the brief, not the full project pipeline. Returns `kind: "decision-surface"` with `schema_version`, a ranked `decisions[]` list, an optional `truncated` note, and `signal_count`. Each decision carries a `signal_id` (a deterministic anchor to the fallow-emitted candidate it frames; an agent decision whose `signal_id` fallow did not emit must be rejected, so a decision cannot name a signal that fallow did not find), a `category` (exactly one of `coupling-boundary`, `public-api-contract` and `dependency`), the framed `question`, the `anchor_file`/`anchor_line`, the `blast` (modules affected beyond the diff) and `consequence` rank, the routed `expert[]` (who to ask) with a `bus_factor_one` flag, and structured `actions[]` (`ask-expert`, `suppress`). The surface is capped to a small number of decisions (default 4, configurable via `max_decisions`, clamped to 3-5); decisions beyond the cap collapse into `truncated`. Every `coupling-boundary` and `public-api-contract` decision is suppressible with a `// fallow-ignore` comment on the anchor file (the `suppress` action carries the paste-ready comment); a `dependency` decision anchors on a `package.json`, which cannot carry a comment, so it has no `suppress` action. Always exits 0 (advisory, never a gate). Use `base` to pick the comparison point (defaults to the git merge-base). Use this to answer "what are the few decisions in this change that actually need human judgment?" rather than scanning the whole diff.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn decision_surface(
        &self,
        params: Parameters<DecisionSurfaceParams>,
    ) -> Result<CallToolResult, McpError> {
        run_decision_surface(&self.binary, params.0).await
    }

    /// Explain one fallow rule without running analysis. Returns the rule id, name, rationale, worked example, fix guidance, and docs URL as JSON. Use this before applying fixes when an agent or reviewer needs to understand what a finding means. If your client exposes MCP resources, `fallow://explain/{rule}` serves the same document as a cacheable resource read.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn fallow_explain(
        &self,
        params: Parameters<ExplainParams>,
    ) -> Result<CallToolResult, McpError> {
        run_explain(&self.binary, params.0).await
    }

    /// List architecture boundary zones and access rules configured for the project. Returns zone definitions (name, glob patterns, matched file count), access rules (which zones may import from which), and `logical_groups[]` (one entry per pre-expansion `autoDiscover` zone, surfacing the user-authored parent name, verbatim `auto_discover` paths, discovered `children`, `status` (`ok` / `empty` / `invalid_path`), `source_zone_index`, summed `file_count`, optional `authored_rule`, optional `fallback_zone` cross-reference for the Bulletproof case, optional `merged_from` when the parent name was declared multiple times, optional `original_zone_root` echo for monorepo subtree scopes, and optional `child_source_indices` attribution when multiple paths were authored). If boundaries are not configured, returns {"configured": false}; in that case, boundary violation checks will find no findings and can be skipped. Use this to understand the project's architecture constraints before running analysis.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn list_boundaries(
        &self,
        params: Parameters<ListBoundariesParams>,
    ) -> Result<CallToolResult, McpError> {
        run_list_boundaries(&self.binary, params.0).await
    }

    /// Detect feature flag patterns in a TypeScript/JavaScript project. Identifies environment variable flags (process.env.FEATURE_*), SDK calls from common providers, and config object patterns. Returns flag locations, detection confidence, and cross-reference with dead code findings. `retirement: true` adds advisory retirement rows (reasons, git age, evidence).
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn feature_flags(
        &self,
        params: Parameters<FeatureFlagsParams>,
    ) -> Result<CallToolResult, McpError> {
        run_feature_flags(&self.binary, params.0).await
    }

    /// List active fallow-ignore suppression markers grouped per file with line, kind, level, reason, and a stale cross-reference. Runs `fallow suppressions --format json` and returns the `kind: "suppression-inventory"` envelope verbatim (a `summary` roll-up plus `files[]`); a governance surface for distrusting a clean verdict by seeing what is suppressed, not a gate, so it always exits 0 even when suppressions exist. Scope with `workspace`, `changed_since` (the natural pull-request review scope), or repeated `file` entries. Read-only. It runs a full analysis to populate the inventory, so on large repos raise `FALLOW_TIMEOUT_SECS` above the default 120s if it times out.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn list_suppressions(
        &self,
        params: Parameters<ListSuppressionsParams>,
    ) -> Result<CallToolResult, McpError> {
        run_list_suppressions(&self.binary, params.0).await
    }

    /// Read fallow's local value-tracking report. Runs NO analysis: it reads a per-project history file from the user's private config dir (never inside the repo), answering "what has fallow done for me over time" rather than "what is wrong now" (for live findings use analyze / audit / check_health). LOCAL-DEV ONLY: history accrues only on a developer's machine (local dev, or a persistent pre-commit gate); fallow never records in CI, so in CI / ephemeral runners this returns an empty report (enabled:false) and must NOT be used as a CI metric. Always returns a populated JSON object (never {}): branch on `enabled` and `enabled_source` (`project` = an explicit per-repo enable/disable, `user` = the user-global default, `default` = off). When `enabled:false`, use `explicit_decision` to decide what to say: `explicit_decision:false` means tracking was never set up here, so recommend the user run `fallow impact enable` (do not run it yourself); `explicit_decision:true` means the user deliberately disabled it here, so do NOT nag. Also branch on `record_count` (0 with enabled:true = set up but awaiting gate runs). When enabled with history it returns `surfacing` (finding counts from the most recent recorded run), `trend` (count delta vs the previous run; improving/declining/stable on the wire), `containment_count` + `recent_containment` (pre-commit gate runs that blocked a commit then later cleared), and a short-SHA `latest_git_sha` for correlation. On fallow with impact v1.5+ the report also carries `resolved_total` / `suppressed_total` / `recent_resolved` / `attribution_active`, crediting findings fallow saw genuinely fixed (code removed or refactored) and never counting a fallow-ignore suppression as a win; older fallow binaries omit these fields. On fallow with impact v1.6+ the report also carries `project_surfacing` / `project_trend`: a WHOLE-PROJECT view from the last full `fallow` run (additive optional under the same `schema_version`, omitted by older binaries). Treat changed-file `surfacing` as the actionable count for the current change and `project_surfacing` as whole-repo context, not a to-do list. Read-only; the mutating `fallow impact enable` / `disable` / `default` lifecycle is intentionally not exposed over MCP.
    #[tool(annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false))]
    async fn impact(&self, params: Parameters<ImpactParams>) -> Result<CallToolResult, McpError> {
        run_impact(&self.binary, params.0).await
    }

    /// Roll EVERY tracked fallow project on this machine into one cross-repo value report (`fallow impact --all --format json`). Runs NO analysis: it reads the per-project history files in the user's private config dir, answering "what has fallow done for me across all my repos". Use this instead of `impact` when the agent wants a portfolio view rather than one repo; use `impact` (with `root`) for a single project. Returns `kind: "impact-cross-repo"` with `schema_version` "2", `project_count` (stores enumerated), `tracked_count` (projects with recorded history shown as rows), `unreadable_count` (corrupt/newer-schema stores skipped), a `totals` roll-up (resolved/contained/surfacing summed over ALL tracked projects, including repos since deleted from disk), and a `projects[]` array. Each project row carries a hashed `project_key` (never a filesystem path, and the only always-present identifier), an optional human `label` (the repo's directory basename; omitted on rows recorded by older fallow binaries, so fall back to `project_key` when `label` is null/absent), `last_recorded`, and a nested per-project `report`. Privacy: the aggregate exposes NO absolute paths, only the hash key plus the basename label. Projects that are enabled but have no recorded history yet are counted in `project_count` but excluded from `projects[]` rows. `sort` orders rows (`recent` default / `resolved` / `contained` / `name`); `limit` caps the rows returned while `totals` still reflect every tracked project. LOCAL-DEV ONLY: history accrues only on developer machines (fallow never records in CI), so in CI / ephemeral runners this returns zero tracked projects and must NOT be used as a CI metric. When `project_count` is 0, no project on this machine has tracking enabled yet: in a local dev session suggest the user run `fallow impact enable` in a repo they care about (do not run it yourself), but in CI stay silent because zero is the expected, non-actionable result. Read-only; the mutating enable / disable / default / reset lifecycle is intentionally not exposed over MCP.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = true)
    )]
    async fn impact_all(
        &self,
        params: Parameters<ImpactAllParams>,
    ) -> Result<CallToolResult, McpError> {
        run_impact_all(&self.binary, params.0).await
    }

    /// Merge runtime-coverage data into the health report. Focused entry point for the runtime-coverage pipeline: pass a V8 coverage directory (`NODE_V8_COVERAGE=<dir>`), a single V8 coverage JSON file, or an Istanbul `coverage-final.json` via the required `coverage` field. A single local capture is free and runs without a license; continuous or multi-capture runtime monitoring (multiple JSON files in a V8 directory) requires an active license JWT (start a 30-day trial with `fallow license activate --trial --email <addr>`; check state with `fallow license status`). Returns structured JSON with a `runtime_coverage` block containing surfaced `findings` verdicts (`safe_to_delete` / `review_required` / `low_traffic` / `coverage_unavailable`), stable content-hash IDs (`fallow:prod:<hash>`), evidence, percentile-ranked hot paths (each with `start_line` and `end_line` so consumers can match against a PR diff), and on protocol-0.3+ sidecars a `summary.capture_quality` block that flags short-window captures. The sidecar may still classify other functions as `active`, but the CLI omits those from `runtime_coverage.findings` to keep the surfaced list actionable. Tunable via `min_invocations_hot` (hot-path threshold, default 100), `min_observation_volume` (high-confidence verdict floor, default 5000), and `low_traffic_threshold` (active/low_traffic split, default 0.001). `group_by` partitions results by CODEOWNERS / directory / package / section. PR-context behavior: when `FALLOW_DIFF_FILE` (path to a unified diff) is set in the agent's process environment, the top-level `runtime_coverage.verdict` promotes `hot-path-touched` over `cold-code-detected` so reviewers see the diff-tied signal first, AND every hot path is narrowed to functions whose `[start_line, end_line]` overlaps an added hunk. `FALLOW_CHANGED_SINCE` (git ref) also scopes (file-level). Without a change scope the verdict stays cold-code-primary and all hot paths are returned. The full unprioritized list is always in `runtime_coverage.signals[]` (kebab-case strings, severity-descending). Runtime coverage can exceed the default 120s MCP subprocess timeout on multi-megabyte dumps; raise `FALLOW_TIMEOUT_SECS` accordingly. For general complexity / hotspot / CRAP analysis without a production dump, use `check_health` instead.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn check_runtime_coverage(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_check_runtime_coverage(&self.binary, params.0).await
    }

    /// Return production hot paths from a local V8 or Istanbul runtime coverage dump. Pass `coverage` as a V8 coverage directory, single V8 JSON file, or Istanbul `coverage-final.json`. A single local capture is free and runs without a license; continuous or multi-capture runtime monitoring requires an active license. Returns the standard health JSON; agents should read `runtime_coverage.hot_paths`, which is sorted by percentile and invocation count. Each entry carries `start_line` and `end_line` so agents can match the function's full body against a PR diff. Use `top` to cap the returned hot paths. Each hot path with a static counterpart also carries `optimization_target`: `cost_score` (invocations multiplied by the per-call cost), `cost_basis` (`inner_iterations` from V8 block counts, else `cognitive`), `cognitive`, `cyclomatic`, `line_count`, and `inner_iterations_per_call`. To pick speed work, sort by `cost_basis` (`inner_iterations` first), then by `cost_score` descending: scores on different bases do not compare. The hot paths are selected and capped by invocations, so a function with fewer calls but more work per call can be absent. Use `get_importance` to judge the risk of a change. Environment-driven scoping: if `FALLOW_DIFF_FILE` (path to a unified diff) is set in the agent's process env, hot paths are narrowed to functions whose `[start_line, end_line]` overlaps an added hunk; a file the diff touched but with no added lines (deletion-only / pure-rename) drops its hot paths rather than falling through to changed-since file-level matching. `FALLOW_CHANGED_SINCE` (git ref) covers the fallback case (file-level match for files NOT in the diff at all). Unset both for project-wide hot paths.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn get_hot_paths(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_hot_paths(&self.binary, params.0).await
    }

    /// Return first-class blast-radius context alongside local runtime coverage. Pass `coverage` as a V8 coverage directory, single V8 JSON file, or Istanbul `coverage-final.json`. A single local capture is free and runs without a license; continuous or multi-capture runtime monitoring requires an active license. Returns the standard health JSON; agents should read `runtime_coverage.blast_radius`, which contains stable `fallow:blast:<hash>` IDs, caller counts, and risk bands from the importer count alone (low/medium/high, or unknown). The importer traffic field is null in a local run. This blast-radius signal augments context only: it scores the RISK of changing a function. It MUST NOT gate `safe_to_delete` or a confidence score (a function having callers does not make it 'keep'); only the three-state runtime tracking signal (called / never_called / untracked) can issue a deletion verdict.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn get_blast_radius(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_blast_radius(&self.binary, params.0).await
    }

    /// Return first-class production-importance context from local runtime coverage plus static health signals. Pass `coverage` as a V8 coverage directory, single V8 JSON file, or Istanbul `coverage-final.json`. A single local capture is free and runs without a license; continuous or multi-capture runtime monitoring requires an active license. Returns the standard health JSON; agents should read `runtime_coverage.importance`, which contains stable `fallow:importance:<hash>` IDs, invocations, cyclomatic complexity, owner count, a 0-100 score, and a templated reason. This importance signal augments context only. It MUST NOT gate `safe_to_delete` or a confidence score (a high or low score never decides deletion); only the three-state runtime tracking signal (called / never_called / untracked) can issue a deletion verdict.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn get_importance(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_importance(&self.binary, params.0).await
    }

    /// Return cleanup candidates grounded in local runtime coverage. Pass `coverage` as a V8 coverage directory, single V8 JSON file, or Istanbul `coverage-final.json`. A single local capture is free and runs without a license; continuous or multi-capture runtime monitoring requires an active license. Returns the standard health JSON; agents should read `runtime_coverage.findings` for `safe_to_delete`, `review_required`, `low_traffic`, and `coverage_unavailable` verdicts.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn get_cleanup_candidates(
        &self,
        params: Parameters<CheckRuntimeCoverageParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_cleanup_candidates(&self.binary, params.0).await
    }

    /// Pull runtime coverage for a repository from Fallow Cloud instead of a local V8 or Istanbul dump, and return the same `runtime_coverage` block the local runtime-coverage tools return. Backed by `fallow coverage analyze --cloud --format json`: Fallow Cloud is asked for the repository's runtime facts over the requested window, and the answer is joined against this project's static analysis, so `root` must be a checkout of the same repository. It makes a network call and needs a Fallow Cloud account (for a scoped question, get_cloud_review_packet is smaller); cloud pull is a Team-tier feature, and a repository your org cannot see is refused by the cloud rather than returned empty. The API key is never a parameter: the CLI reads `FALLOW_API_KEY` in the server's own environment, else the key that `fallow cloud login` stored. A call without a key stops before the analysis, with `isError`, `exit_code: 2`, and `code: "cloud_api_key_missing"`. `repo` (`owner/repo`) is required. `project_id`, `period_days` (1-90, default 30), and `commit_sha` narrow what the cloud returns (`environment` is refused: the cloud stores no environment label); `production`, `top`, and `min_invocations_hot` behave as they do on check_runtime_coverage. Read `runtime_coverage.findings` for `safe_to_delete` / `review_required` / `low_traffic` / `coverage_unavailable` verdicts, `runtime_coverage.hot_paths` for production hot paths, `runtime_coverage.blast_radius` and `runtime_coverage.importance` for review context that never gates a deletion verdict, `runtime_coverage.summary.data_source` to confirm the evidence is `cloud`, and `runtime_coverage.warnings` for the codes that explain a thin answer (`no_runtime_data`, `cloud_functions_unmatched`).
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn get_cloud_runtime_context(
        &self,
        params: Parameters<CloudRuntimeContextParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_cloud_runtime_context(&self.binary, params.0).await
    }

    /// Read production facts for a few changed files or functions from Fallow Cloud, with no full pull and no local analysis. Backed by `fallow coverage review-packet --format json`. `repo` is required; pass `files` and/or `functions` (`{file, name, line?}`), or neither to send the files changed against `base`. Rows carry `repo_path`, `tracking_state` (current deployment) and `period_tracking_state` (whole period); `evidence_window` is the real evidence span. A current `never_called` with `period_tracking_state: called` is not dead code. Needs `FALLOW_API_KEY` in the server environment; see `fallow://tools/get_cloud_review_packet`.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn get_cloud_review_packet(
        &self,
        params: Parameters<CloudReviewPacketParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_cloud_review_packet(&self.binary, params.0).await
    }

    /// Read how production behavior changed between two deployments from Fallow Cloud. Backed by `fallow coverage deployment-changes --format json`. `repo` is required; `sha` defaults to `HEAD` of `root`, `base` to the previous deployment with production runtime. Each function has a change kind (`new_called`, `new_not_called`, `heated_up`, `cooled_down`, `stopped`, `unchanged`); `change`, `limit` and `cursor` filter and page. Read `comparable` first. Context only, never a deletion verdict. Needs `FALLOW_API_KEY` in the server environment.
    #[tool(annotations(read_only_hint = true, open_world_hint = true))]
    async fn get_cloud_deployment_changes(
        &self,
        params: Parameters<CloudDeploymentChangesParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_cloud_deployment_changes(&self.binary, params.0).await
    }

    /// Return design-token blast radius from static analysis. Runs `fallow health --css --format json`; agents should read `css_analytics.token_consumers`, a reverse index keyed by each token of its defining site plus a `consumer_count` and a capped located `consumers[]` sample of `{path,line,kind}`. Covers TWO token origins, disambiguated by token shape and consumer `kind`: Tailwind v4 `@theme` tokens (`token` is the `--`-prefixed custom property like `--color-brand`; `kind` in `theme-var` / `css-var` / `utility` / `apply`) AND CSS-in-JS token definitions (StyleX `defineVars` / `unstable_defineVarsNested`, vanilla-extract `createTheme` / `createThemeContract` / `createGlobalTheme`; `token` is the binding-qualified dotted access path like `vars.color.primary`, `namespace` is the defining binding, member reads use `js-member`, and StyleX theme-group calls use `js-call`). StyleX theme-group calls credit the complete resolved contract, including partial overrides and empty reset themes. The index is empty or absent on projects using neither. `consumer_count` is a static lower bound because computed class names, dynamic token structures, unresolved imports, and computed token access cannot always be counted. For Tailwind a `consumer_count` of 0 mirrors the unused-theme-token population (the dead-token verdict stays on `unused_theme_tokens` via check_health); CSS-in-JS tokens have no corroborating dead-token finding, so treat a CSS-in-JS 0 as weaker. Use this tool to scope the impact of editing or renaming a token, not to decide deletion.
    #[tool(
        meta = large_result_meta(),
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    async fn get_token_blast_radius(
        &self,
        params: Parameters<GetTokenBlastRadiusParams>,
    ) -> Result<CallToolResult, McpError> {
        run_get_token_blast_radius(&self.binary, params.0).await
    }
}

/// Routing text for the `instructions` field. Claude Code cuts this text
/// at 4,096 characters, and the budget test in `tests/tool_descriptions.rs`
/// pins its size.
const INSTRUCTIONS: &str = "Fallow MCP server: deterministic codebase analysis for TypeScript and JavaScript projects. \
                 Every tool description states what it returns and when to use it; read tools/list rather than guessing from names. \
                 On a root with Cargo.toml and no package.json (a Rust root), analyze, find_duplication, check_health, check_architecture, mutation_plan and mutation_inspect run cargo fallow and return language: \"rust\" reports; project_info, mutation_tasks and code_execute refuse it with FALLOW_RUST_UNSUPPORTED_TOOL. \
                 Two routing rules: use check_runtime_coverage when you have a V8 or Istanbul coverage dump and want dead-in-production verdicts, and check_health for complexity, hotspot, and CRAP analysis without one; read a fallow:// resource instead of calling fallow_explain when you only need reference material. \
                 Resources are read-only, run no analysis, and are safe to cache per server version: fallow://tools, fallow://rules, fallow://explain and fallow://explain/{rule}, fallow://task-matrix, and fallow://schema/config, fallow://schema/plugin, fallow://schema/rule-pack, fallow://schema/similar-code-snapshot (JSON Schemas). \
                 Every analysis result is JSON in a single text block: parse it. The root warnings array restates this run's verdicts with their remedy: gate_outcomes entries, baseline staleness, and a degraded analysis. Read exit_code for the result. Use gate_outcomes to see which gates failed and whether the run enforced them.";

/// Added to [`INSTRUCTIONS`] when the build serves skills, so a host that
/// loads skills by URI finds them.
const SKILLS_INSTRUCTION: &str = " For a workflow playbook, load the skills skill://fallow/SKILL.md (analysis, cleanup, review) and skill://fallow-setup/SKILL.md (tooling setup).";

fn server_instructions() -> String {
    if crate::skills::available() {
        format!("{INSTRUCTIONS}{SKILLS_INSTRUCTION}")
    } else {
        INSTRUCTIONS.to_string()
    }
}

#[rmcp::tool_handler]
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
            .with_instructions(server_instructions())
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
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        if let Some(hint) = request
            .arguments
            .as_ref()
            .and_then(crate::params::removed_parameter)
        {
            return Err(McpError::invalid_params(hint, None));
        }
        if request.name == "find_dupes" {
            return Err(McpError::invalid_params(
                "Use find_duplication instead of find_dupes",
                None,
            ));
        }
        let scope = match self.check_project_paths(&request, &context).await {
            Ok(scope) => scope,
            Err(response) => return Ok(*response),
        };
        if crate::tasks::request_declares_tasks(&context)
            && let Some(pace) = crate::tasks::task_pace(&request).await
        {
            return Ok(self.start_task(pace, request, context, scope));
        }
        let cancellation = context.ct.clone();
        let tool = request.name.clone();
        let route = crate::tools::confirm_route(
            context.protocol_version().as_ref(),
            context.client_capabilities().as_ref(),
        );
        let peer = context.peer.clone();
        let call = ToolCallContext::new(self, request, context);
        let work = with_request_cancellation(cancellation, self.tool_router.call(call));
        let work = crate::root_scope::with_call_scope(scope, work);
        let result = track_call(&self.binary, &tool, work).await;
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
