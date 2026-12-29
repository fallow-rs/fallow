//! `fallow security` command: opt-in local security-candidate surface.
//!
//! The report selects candidates for verification after scope and reachability
//! checks. All formats and exit codes use the same findings.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::ProgrammaticResult;
use crate::dead_code::{
    derive_security_severity, enable_security_rules, resolve_security_finding_severity,
};
use crate::programmatic::analysis_context::{
    changed_files_for_run, resolve_programmatic_analysis_context, workspace_roots_for_workspaces,
};
use crate::programmatic::{
    AnalysisOptions, ProgrammaticAnalysisContext, ProgrammaticError, SessionDeadCode, run,
    run_dead_code,
};
use crate::resolved_run::{ResolvedRun, SessionAdjustments};
use crate::workspace_scope::WorkspaceScope;
use fallow_config::{PlannedAnalysis, Severity};
use fallow_output::exit_code::status_of;
pub use fallow_output::security_output::SecurityGateMode;
use fallow_output::{DiffIndex, GateName, GateOutcome, GateOutcomes, GateStatus, RequestOutcomes};
use fallow_output::{
    RuntimeCoverageFinding, RuntimeCoverageHotPath, RuntimeCoverageReport, RuntimeCoverageVerdict,
};
use fallow_output::{
    SecurityBlindSpotFile, SecurityBlindSpotGroup, SecurityBlindSpotsOutput,
    SecurityBlindSpotsSchemaVersion, SecurityBlindSpotsSummary, SecurityGateVerdict,
    SecuritySchemaVersion, SecurityUnresolvedCalleeDiagnostics,
    SecurityUnresolvedCalleeReasonCount, SecurityUnresolvedCalleeSample,
    SecurityUnresolvedCalleeTopFile,
};
use fallow_types::discover::DiscoveredFile;
use fallow_types::envelope::{ElapsedMs, ToolVersion};
use fallow_types::extract::ModuleInfo;
use fallow_types::results::{
    AnalysisResults, SecurityAttackSurfaceEntry, SecurityFinding, SecurityFindingKind,
    SecurityRuntimeContext, SecurityRuntimeState, SecuritySeverity,
    SecurityUnresolvedCalleeDiagnostic, TaintConfidence,
};
use rustc_hash::FxHashSet;

const UNRESOLVED_CALLEE_SAMPLE_LIMIT: usize = 25;
const UNRESOLVED_CALLEE_TOP_FILES_LIMIT: usize = 10;

/// Verdict of a security comparison.
pub type SecurityGate = fallow_output::SecurityGate<SecurityGateMode>;

/// Configured and effective rule severities.
pub type SecurityOutputConfig = fallow_output::SecurityOutputConfig<Severity>;

/// Security rules in the report.
pub type SecurityOutputRulesConfig = fallow_output::SecurityOutputRulesConfig<Severity>;

/// Severity of one security rule.
pub type SecurityRuleSeverityConfig = fallow_output::SecurityRuleSeverityConfig<Severity>;

/// Security report with concrete rule and gate types.
pub type SecurityOutput = fallow_output::SecurityOutput<SecurityOutputConfig, SecurityGate>;

#[path = "security_base_cache.rs"]
mod base_cache;
#[path = "security_gate_new.rs"]
mod gate_new;
#[path = "security_runtime_health.rs"]
mod runtime_health;
#[path = "security_selection.rs"]
mod selection;
#[path = "security_survivors_input.rs"]
mod survivors_input;
#[path = "security_survivors_join.rs"]
mod survivors_join;

use base_cache::cached_or_computed_base;
pub use gate_new::retain_gate_new;
pub use survivors_join::{SecuritySurvivorsOptions, run_survivors};

fallow_types::flag_set! {
    /// Choices for a security report.
    pub struct SecurityFlags {
        /// Fail the advisory when the report has findings.
        FAIL_ON_FINDINGS,
        /// Report unverified matches from all enabled categories.
        CANDIDATES,
        /// Include the attack surface inventory.
        SURFACE,
        /// Keep verdicts and disable gate enforcement.
        REPORT_ONLY,
    }
}

/// A runtime capture and the host service that reads it.
pub struct SecurityRuntime<'a> {
    /// Capture settings for the health pass.
    pub coverage: crate::health::RuntimeCoverageOptions,
    /// The host owns the coverage extension.
    pub provider: &'a dyn crate::health::RuntimeCoverageProvider,
}

/// Options for an in-process security scan.
#[derive(Default)]
pub struct SecurityOptions<'a> {
    /// Rule codes selected before baselines and gates.
    pub selection: fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>,
    /// Project, configuration and change scope.
    pub analysis: AnalysisOptions,
    /// Optional file size limit in MB when resolving a new run.
    pub max_file_size_mb: Option<u32>,
    /// Selection and enforcement policy.
    pub flags: SecurityFlags,
    /// Include findings with an anchor or trace hop in these files.
    pub file: Vec<PathBuf>,
    /// Existing file or directory under the project root. Relative paths start
    /// at the project root. The root itself leaves the workspace scope intact.
    pub scope: Option<PathBuf>,
    /// Compare changed lines or runtime reachability with the base.
    pub gate: Option<SecurityGateMode>,
    /// Optional runtime evidence for ranking findings.
    pub runtime: Option<SecurityRuntime<'a>>,
}

/// The report and the exit status for this call.
pub struct SecurityRun {
    /// The same report that the CLI renders.
    pub output: SecurityOutput,
    /// Zero for a pass, one for an advisory failure, eight for a failed gate.
    pub exit_code: u8,
}

/// Convert the result to the same JSON report as the full CLI output.
///
/// # Errors
/// Returns a diagnostic if the report cannot be serialized.
pub fn serialize_security_programmatic_json(
    result: SecurityRun,
    analysis_run_id: Option<&str>,
) -> ProgrammaticResult<serde_json::Value> {
    fallow_output::serialize_security_json_output(result.output, analysis_run_id)
        .map(fallow_output::wire::into_report)
        .map_err(|error| {
            ProgrammaticError::new(format!("failed to serialize security output: {error}"), 2)
                .with_code("FALLOW_SERIALIZE_SECURITY_REPORT")
                .with_context("security")
        })
}

/// A checkout that remains valid until the base analysis finishes.
pub trait SecurityCheckout {
    /// Root of the checkout.
    fn path(&self) -> &Path;
}

impl SecurityCheckout for crate::repo_refs::TemporaryBaseWorktree {
    fn path(&self) -> &Path {
        self.path()
    }
}

/// Host services for an already resolved run.
pub trait SecurityHost {
    /// Resolve and record the changed files of this analysis.
    fn changed_files(
        &self,
        files: &[DiscoveredFile],
    ) -> ProgrammaticResult<Option<FxHashSet<PathBuf>>>;
    /// Resolve the workspace selection under either checkout.
    fn workspace_scope(
        &self,
        root: &Path,
        config: &fallow_config::ResolvedConfig,
        base: bool,
    ) -> ProgrammaticResult<Option<WorkspaceScope>>;
    /// Record the graph size when runtime coverage uses the health pipeline.
    fn note_graph_structure(&self, _modules: usize, _edges: usize) {}

    /// Record the health pass before the security report consumes its runtime data.
    fn note_health(&self, _report: &fallow_output::HealthReport, _coverage_gaps: bool) {}

    /// Requests recorded for this report.
    fn request_outcomes(&self) -> Option<RequestOutcomes>;
    /// Resolve the base configuration, with the head configuration as a fallback.
    fn resolve_base(
        &self,
        head: &ResolvedRun,
        base_side: crate::resolved_run::BaseSide,
    ) -> ProgrammaticResult<ResolvedRun> {
        match crate::resolved_run::resolve_base_run(head, base_side.clone()) {
            Ok(run) => Ok(run),
            Err(
                err @ crate::resolved_run::ResolveError::ConfigLoad(
                    crate::project_config::ConfigLoadError::Code { .. },
                ),
            ) => Err(run::programmatic_error(&err)),
            Err(_) => crate::resolved_run::resolve_base_run(
                head,
                crate::resolved_run::BaseSide {
                    config: crate::resolved_run::BaseConfig::Head,
                    ..base_side
                },
            )
            .map_err(|err| run::programmatic_error(&err)),
        }
    }

    /// Open the revision that identifies the base cache entry.
    fn checkout(
        &self,
        root: &Path,
        base_ref: &str,
        sha: &str,
        patterns: &[String],
    ) -> Option<Box<dyn SecurityCheckout>>;
}

impl SecurityHost for ProgrammaticAnalysisContext {
    fn changed_files(
        &self,
        files: &[DiscoveredFile],
    ) -> ProgrammaticResult<Option<FxHashSet<PathBuf>>> {
        let changed = changed_files_for_run(self)?;
        self.measure_changed_since_scope(files.iter().map(|file| file.path.as_path()));
        Ok(changed)
    }

    fn workspace_scope(
        &self,
        root: &Path,
        config: &fallow_config::ResolvedConfig,
        base: bool,
    ) -> ProgrammaticResult<Option<WorkspaceScope>> {
        if self.workspace().is_none() && (base || self.changed_workspaces().is_none()) {
            return Ok(None);
        }
        let workspaces = crate::discover::discover_workspace_packages_with_ignores(
            root,
            &config.workspace_patterns,
            &config.ignore_workspaces,
        );
        if base {
            return crate::workspace_scope::resolve_workspace_scope(
                root,
                self.workspace(),
                None,
                &workspaces,
                &config.ignore_workspaces,
            )
            .map_err(|_| {
                input_error("could not resolve the workspace selection in the base checkout")
            });
        }
        workspace_roots_for_workspaces(self, &workspaces, &config.ignore_workspaces)
    }

    fn request_outcomes(&self) -> Option<RequestOutcomes> {
        self.request_outcomes()
    }

    fn checkout(
        &self,
        root: &Path,
        _: &str,
        sha: &str,
        patterns: &[String],
    ) -> Option<Box<dyn SecurityCheckout>> {
        Some(Box::new(
            crate::repo_refs::TemporaryBaseWorktree::create(root, sha, patterns).ok()?,
        ))
    }
}

/// A host that has resolved configuration and read its diff, including stdin.
pub struct PreparedSecurity<'a> {
    /// Security report options.
    pub options: &'a SecurityOptions<'a>,
    /// Configuration and production mode for this call.
    pub run: &'a ResolvedRun,
    /// Effective change reference, after environment resolution.
    pub changed_since: Option<&'a str>,
    /// Placed diff for this call.
    pub diff: Option<&'a DiffIndex>,
    /// Scope and checkout services of the host.
    pub host: &'a dyn SecurityHost,
}

impl PreparedSecurity<'_> {
    fn root(&self) -> &Path {
        self.run.root().value()
    }
}

/// Either a one-shot request or a host's resolved run.
pub trait SecurityRequest {
    /// Run the scan with this request's configuration.
    fn execute(self) -> ProgrammaticResult<SecurityRun>;
}

/// Analyze security candidates, apply scopes and gates, and return a typed report.
///
/// # Errors
/// Returns a diagnostic for invalid inputs, an unavailable comparison or a failed analysis.
pub fn run_security(request: impl SecurityRequest) -> ProgrammaticResult<SecurityRun> {
    request.execute()
}

impl SecurityRequest for &SecurityOptions<'_> {
    fn execute(self) -> ProgrammaticResult<SecurityRun> {
        let context = resolve_programmatic_analysis_context(&self.analysis)?;
        context.install(|| {
            context.ensure_not_cancelled("security config load")?;
            let mut inputs = run::run_inputs(
                &self.analysis,
                &run::ProgrammaticEntry::Security,
                run::RouteSettings::default(),
            );
            inputs.max_file_size_mb =
                self.max_file_size_mb
                    .map(|value| fallow_types::sourced::Given {
                        value,
                        origin: fallow_types::sourced::Origin::ApiOption("max_file_size"),
                    });
            let resolved = crate::resolved_run::resolve_run(&inputs)
                .map_err(|error| run::programmatic_error(&error))?;
            PreparedSecurity {
                options: self,
                run: &resolved,
                changed_since: context.changed_since(),
                diff: context.diff_index(),
                host: &context,
            }
            .execute()
        })
    }
}

impl SecurityRequest for PreparedSecurity<'_> {
    fn execute(self) -> ProgrammaticResult<SecurityRun> {
        analyze(&self, Instant::now())
    }
}

fn input_error(message: impl Into<String>) -> ProgrammaticError {
    ProgrammaticError::new(message, 2)
        .with_code("FALLOW_SECURITY_INPUT")
        .with_context("security")
}

fn analyze(opts: &PreparedSecurity<'_>, started: Instant) -> ProgrammaticResult<SecurityRun> {
    let mut config = run::runnable(opts.run, PlannedAnalysis::DeadCode)?
        .config()
        .clone();

    let configured_severities = config.rules.security.clone();
    select_security_rules(&mut config, opts.options);
    let effective_severities = config.rules.security.clone();

    let path = resolve_scope(opts.root(), opts.options.scope.as_deref())?;
    let gate_new_diff = gate_new::resolve(opts)?;
    let mut analysis = analyze_security_candidates(
        opts.run,
        &config,
        opts.options,
        opts.changed_since.is_some(),
    )?;

    let scope = apply_security_scopes(opts, &config, &mut analysis, path)?;

    let gate_mode = apply_security_gate(opts, &config, &mut analysis.results, gate_new_diff)?;

    let matches_without_source_evidence = selection::select_findings(
        opts.options,
        &config,
        &mut analysis.results.security_findings,
    )?;
    let unresolved_edge_files = analysis.results.security_unresolved_edge_files;
    let unresolved_callee_sites = analysis.results.security_unresolved_callee_sites;
    let unresolved_callee_diagnostics = unresolved_callee_diagnostics(
        &analysis.results.security_unresolved_callee_diagnostics,
        &config.root,
    );
    let runtime_report = security_runtime_report(opts, &mut analysis, scope)?;
    let PreparedSecurityFindings {
        findings,
        attack_surface,
    } = prepare_security_findings(
        &mut analysis,
        runtime_report.as_ref(),
        &config.root,
        opts.options.flags.contains(SecurityFlags::SURFACE),
    );
    let workspace_diagnostics = analysis
        .workspace_diagnostics
        .into_iter()
        .map(|diagnostic| diagnostic.into_root_relative(&config.root))
        .chain(crate::requested_rule_off::requested_rule_off_diagnostics(
            &config,
            opts.options.selection.explicit(),
            analysis.run_by_overrides,
            true,
        ))
        .chain(crate::requested_rule_off::security_family_off_diagnostic(
            &config,
            opts.options.selection,
            analysis.run_by_overrides,
        ))
        .collect();

    let mut output = build_security_output(SecurityOutputInput {
        opts,
        started,
        config: &config,
        configured_severities,
        effective_severities,
        gate_mode,
        findings,
        attack_surface,
        matches_without_source_evidence,
        unresolved_edge_files,
        unresolved_callee_sites,
        unresolved_callee_diagnostics,
        workspace_diagnostics,
    });
    let advisory = security_advisory_rules(&config, &output);
    let gates = security_gate_outcomes(opts.options, &output, advisory);
    let exit_code = if gates.fails_run() {
        if output.gate.is_some() {
            GateName::Security
        } else {
            GateName::SecurityAdvisory
        }
        .failure_code()
    } else {
        0
    };
    output.gate_outcomes = gates.into_option();
    Ok(SecurityRun { output, exit_code })
}

/// The rule severities that decide the security advisory gate.
#[derive(Clone, Copy)]
struct SecurityAdvisoryRules {
    /// A security rule is `error` at the top level or in an override.
    can_error: bool,
    /// A reported finding resolves to `error` for its own path.
    has_error_finding: bool,
}

fn security_advisory_rules(
    config: &fallow_config::ResolvedConfig,
    output: &SecurityOutput,
) -> SecurityAdvisoryRules {
    let can_error = crate::dead_code::security_rules_can_error(config);
    SecurityAdvisoryRules {
        can_error,
        has_error_finding: can_error
            && output.security_findings.iter().any(|finding| {
                resolve_security_finding_severity(config, finding) == Severity::Error
            }),
    }
}

struct SecurityOutputInput<'a, 'b> {
    opts: &'a PreparedSecurity<'b>,
    started: Instant,
    config: &'a fallow_config::ResolvedConfig,
    configured_severities: fallow_config::SecurityLevels,
    effective_severities: fallow_config::SecurityLevels,
    gate_mode: Option<SecurityGateMode>,
    findings: Vec<SecurityFinding>,
    attack_surface: Option<Vec<SecurityAttackSurfaceEntry>>,
    matches_without_source_evidence: usize,
    unresolved_edge_files: usize,
    unresolved_callee_sites: usize,
    unresolved_callee_diagnostics: Option<SecurityUnresolvedCalleeDiagnostics>,
    workspace_diagnostics: Vec<fallow_config::WorkspaceDiagnostic>,
}

fn build_security_output(input: SecurityOutputInput<'_, '_>) -> SecurityOutput {
    SecurityOutput {
        gate_outcomes: None,
        request_outcomes: input.opts.host.request_outcomes(),
        schema_version: SecuritySchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_string()),
        elapsed_ms: ElapsedMs(input.started.elapsed().as_millis() as u64),
        config: security_output_config(
            input.config,
            &input.configured_severities,
            &input.effective_severities,
            &input.findings,
        ),
        meta: input
            .opts
            .options
            .analysis
            .explain
            .then(fallow_output::explain::security_meta),
        gate: input
            .gate_mode
            .map(|mode| security_gate_output(mode, input.findings.len())),
        workspace_diagnostics: input.workspace_diagnostics,
        security_findings: input.findings,
        attack_surface: input.attack_surface,
        matches_without_source_evidence: input.matches_without_source_evidence,
        unresolved_edge_files: input.unresolved_edge_files,
        unresolved_callee_sites: input.unresolved_callee_sites,
        unresolved_callee_diagnostics: input.unresolved_callee_diagnostics,
    }
}

fn security_gate_output(mode: SecurityGateMode, finding_count: usize) -> SecurityGate {
    // In gate mode the displayed set is the strict "new" set, so its length is
    // the new-candidate count. The gate block is emitted unconditionally when a
    // gate ran so consumers can distinguish pass from "gate did not run".
    SecurityGate {
        mode,
        verdict: if finding_count > 0 {
            SecurityGateVerdict::Fail
        } else {
            SecurityGateVerdict::Pass
        },
        new_count: finding_count,
    }
}

/// A comparison gate takes priority over the advisory. Report the skipped
/// advisory so a passing comparison does not hide a backlog.
fn security_gate_outcomes(
    opts: &SecurityOptions<'_>,
    output: &SecurityOutput,
    advisory: SecurityAdvisoryRules,
) -> GateOutcomes {
    let mut gates = GateOutcomes::new();
    if let Some(gate) = &output.gate {
        gates.insert(
            GateName::Security,
            GateOutcome::new(status_of(gate.verdict == SecurityGateVerdict::Fail), true),
        );
        gates.insert(
            GateName::SecurityAdvisory,
            GateOutcome::new(GateStatus::Skipped, false),
        );
    } else {
        let fail_on_findings = opts.flags.contains(SecurityFlags::FAIL_ON_FINDINGS);
        let failed = (fail_on_findings && !output.security_findings.is_empty())
            || advisory.has_error_finding;
        gates.insert(
            GateName::SecurityAdvisory,
            GateOutcome::new(status_of(failed), fail_on_findings || advisory.can_error),
        );
    }
    if opts.flags.contains(SecurityFlags::REPORT_ONLY) {
        gates.make_advisory();
    }
    gates
}

struct PreparedSecurityFindings {
    findings: Vec<SecurityFinding>,
    attack_surface: Option<Vec<SecurityAttackSurfaceEntry>>,
}

fn prepare_security_findings(
    analysis: &mut SecurityAnalysisState,
    runtime_report: Option<&RuntimeCoverageReport>,
    root: &Path,
    include_surface: bool,
) -> PreparedSecurityFindings {
    let mut findings: Vec<SecurityFinding> =
        std::mem::take(&mut analysis.results.security_findings)
            .into_iter()
            .map(|f| relativize_finding(f, root))
            .collect();
    if let (Some(report), Some(modules), Some(files)) = (
        runtime_report,
        analysis.modules.as_ref(),
        analysis.files.as_ref(),
    ) {
        apply_runtime_context(&mut findings, modules, files, root, report);
    }
    apply_security_severity(&mut findings);
    sort_by_security_severity(&mut findings);
    // The shared analysis pipeline already set each `finding_id`. JSON and
    // SARIF both read that field, so an empty id is a pipeline bug.
    let (findings, attack_surface) = prepare_findings(findings, root, include_surface);
    debug_assert!(
        findings
            .iter()
            .all(|finding| !finding.finding_id.is_empty()),
        "every security finding must carry the finding_id that the pipeline set"
    );
    PreparedSecurityFindings {
        findings,
        attack_surface,
    }
}

fn select_security_rules(
    config: &mut fallow_config::ResolvedConfig,
    options: &SecurityOptions<'_>,
) {
    enable_security_rules(config);
    let selected = options.selection.selected();
    for rule in fallow_types::rules::RuleSurface::Security
        .rules()
        .difference(selected)
        .iter()
    {
        config.rules.security.set(rule, Severity::Off);
        for entry in &mut config.overrides {
            entry.rules.security.set(rule, Severity::Off);
        }
    }
}

fn security_output_config(
    config: &fallow_config::ResolvedConfig,
    configured: &fallow_config::SecurityLevels,
    effective: &fallow_config::SecurityLevels,
    findings: &[SecurityFinding],
) -> SecurityOutputConfig {
    let mut severity_overrides = std::collections::BTreeMap::new();
    if !config.overrides.is_empty() {
        for finding in findings {
            let Some(rule) = finding
                .category
                .as_deref()
                .and_then(fallow_types::rules::Rule::from_code)
            else {
                continue;
            };
            let severity = resolve_security_finding_severity(config, finding);
            if effective.get(rule) != Some(severity) {
                severity_overrides.insert(finding.finding_id.clone(), severity);
            }
        }
    }
    SecurityOutputConfig {
        severity_overrides,
        rules: fallow_types::rules::RuleSurface::Security
            .rules()
            .iter()
            .map(|rule| {
                (
                    rule.descriptor().code.to_owned(),
                    SecurityRuleSeverityConfig {
                        configured: configured.get(rule),
                        effective: effective.get(rule).unwrap_or(Severity::Off),
                        opt_in: rule.requires_explicit_enable(),
                    },
                )
            })
            .collect(),
        candidates: config.security.candidates.clone(),
    }
}

// A missing scope must not turn a failing comparison into an empty pass.
fn resolve_scope(root: &Path, scope: Option<&Path>) -> ProgrammaticResult<Option<PathBuf>> {
    let Some(path) = scope else {
        return Ok(None);
    };
    if path.as_os_str().is_empty() {
        return Err(input_error("PATH must not be empty"));
    }
    let canonical = dunce::canonicalize(root.join(path)).map_err(|error| {
        input_error(format!("cannot resolve PATH '{}': {error}", path.display()))
    })?;
    let relative = canonical.strip_prefix(root).map_err(|_| {
        input_error(format!(
            "PATH '{}' is outside the project root '{}'",
            path.display(),
            root.display()
        ))
    })?;
    if relative.as_os_str().is_empty() {
        return Ok(None);
    }
    Ok(Some(canonical))
}

struct SecurityScope {
    path: Option<PathBuf>,
    roots: Option<WorkspaceScope>,
    changed: Option<FxHashSet<PathBuf>>,
}

fn apply_security_scopes(
    opts: &PreparedSecurity<'_>,
    config: &fallow_config::ResolvedConfig,
    analysis: &mut SecurityAnalysisState,
    path: Option<PathBuf>,
) -> ProgrammaticResult<SecurityScope> {
    let roots = opts.host.workspace_scope(opts.root(), config, false)?;
    let roots = WorkspaceScope::with_root(roots, path.as_ref());
    if let Some(roots) = &roots {
        crate::dead_code::filter_to_workspaces(&mut analysis.results, roots);
    }
    // A reachability change can affect an unchanged file. Only runtime coverage
    // needs the changed files when this gate compares the two graphs.
    let compare_graphs = opts.options.gate == Some(SecurityGateMode::NewlyReachable);
    let changed = if !compare_graphs || opts.options.runtime.is_some() {
        opts.host.changed_files(&analysis.changed_since_files)?
    } else {
        None
    };
    if !compare_graphs {
        if let Some(files) = &changed {
            crate::changed_files::filter_results_by_changed_files(&mut analysis.results, files);
        }
        if let Some(diff) = opts.diff {
            crate::diff_scope::filter_dead_code_by_diff(&mut analysis.results, diff, opts.root());
        }
    }
    filter_to_files(&mut analysis.results, opts.root(), &opts.options.file);
    Ok(SecurityScope {
        path,
        roots,
        changed,
    })
}

fn apply_security_gate(
    opts: &PreparedSecurity<'_>,
    config: &fallow_config::ResolvedConfig,
    results: &mut AnalysisResults,
    gate_new_diff: Option<gate_new::GateNewDiff>,
) -> Result<Option<SecurityGateMode>, ProgrammaticError> {
    let Some(mode) = opts.options.gate else {
        return Ok(None);
    };

    if matches!(mode, SecurityGateMode::NewlyReachable) {
        retain_gate_newly_reachable(opts, config, results)?;
        return Ok(Some(mode));
    }

    gate_new::retain(opts, results, gate_new_diff)?;
    Ok(Some(mode))
}

/// Version 4001 reads installed packages from the checkout (#6984). A version-4000
/// snapshot can miss a module that an unread installed tsconfig preset resolves.
/// Version 4002 covers the installed packages of the base run (#7016): the key
/// has the dependency context, and the entry has the installed files that the
/// run read.
/// Version 4003 adds the request reads behind `?.` (#7334). A snapshot of the
/// default report can miss their candidates, so each one would count as new.
/// Version 4004 adds tainted locals, destructured request properties, and nested
/// request chains behind `?.` (#7334).
/// Version 4005 tracks tRPC parameter-object input sources (#7315). A snapshot
/// from an earlier version can miss those candidates and report them as new.
/// Version 4006 adds `@orpc/server` procedure input sources and validation
/// controls (#6751). A snapshot without them misses oRPC tainted sinks.
/// Version 4007 tracks optional-chained parameter-object input reads (#7334).
/// Version 4008 tracks named oRPC procedure handlers and oRPC middleware inputs (#7315).
const SECURITY_BASE_SNAPSHOT_CACHE_VERSION: u32 = 4008;

#[derive(Debug, Clone, Default)]
struct SecurityKeySnapshot {
    reachable: FxHashSet<String>,
}

fn retain_gate_newly_reachable(
    opts: &PreparedSecurity<'_>,
    config: &fallow_config::ResolvedConfig,
    results: &mut AnalysisResults,
) -> Result<(), ProgrammaticError> {
    let Some(base_ref) = opts.changed_since else {
        return Err(input_error(
            "fallow security --gate newly-reachable requires --changed-since <ref>; \
             --diff-file and --diff-stdin do not identify a base tree.",
        ));
    };
    let Some(tip) = resolve_base_sha(opts.root(), base_ref) else {
        return Err(input_error(format!(
            "fallow security --gate newly-reachable could not resolve base ref '{base_ref}'."
        )));
    };
    // The tip of a base branch can miss an import that the branch still has.
    // A shallow clone can have the base commit without a merge base. GitLab
    // names the merge base itself there, so the gate compares with the ref.
    let merge_base = crate::resolved_audit_base::compare_commit(opts.root(), base_ref);
    let base_sha = merge_base.unwrap_or_else(|| {
        tracing::warn!(
            "fallow security --gate newly-reachable found no merge base of '{base_ref}' and HEAD, \
             so it compares with commit {tip}. In a shallow clone, fetch more history \
             (`fetch-depth: 0` in GitHub Actions, `GIT_DEPTH: 0` in GitLab CI)."
        );
        tip
    });
    let base = cached_or_computed_base(opts, config, &base_sha, || {
        compute_base_security_snapshot(opts, config, base_ref, &base_sha)
    })?;
    results.security_findings.retain(|finding| {
        security_reachability_key(finding, opts.root())
            .is_some_and(|key| !base.reachable.contains(&key))
    });
    Ok(())
}

fn compute_base_security_snapshot(
    opts: &PreparedSecurity<'_>,
    config: &fallow_config::ResolvedConfig,
    base_ref: &str,
    base_sha: &str,
) -> Result<SecurityKeySnapshot, ProgrammaticError> {
    let Some(worktree) =
        opts.host
            .checkout(opts.root(), base_ref, base_sha, &config.workspace_patterns)
    else {
        return Err(input_error(format!(
            "could not create a temporary worktree for base ref '{base_ref}'"
        )));
    };
    let crate::repo_refs::BaseAnalysisRoot::Present(base_root) =
        crate::repo_refs::resolve_base_analysis_root(opts.root(), worktree.path())
    else {
        // A root that the base commit does not contain, or that a link in the
        // base commit moves out of the base worktree, has no base findings.
        return Ok(SecurityKeySnapshot::default());
    };
    let given = |value| fallow_types::sourced::Given {
        value,
        origin: fallow_types::sourced::Origin::Flag("--changed-since"),
    };
    let base_side = crate::resolved_run::BaseSide::base(
        given(base_root.clone()),
        crate::resolved_run::BaseConfig::BaseCopy,
        Some(given(crate::repo_refs::remap_cache_dir_for_base_worktree(
            opts.root(),
            &base_root,
            &config.cache_dir,
        ))),
    );
    let base_run = opts.host.resolve_base(opts.run, base_side)?;
    // The findings of the base run name files under its canonical root.
    let base_root = base_run.root().value().clone();

    let mut base_config = run::runnable(&base_run, PlannedAnalysis::DeadCode)?
        .config()
        .clone();
    select_security_rules(&mut base_config, opts.options);
    let mut base_analysis =
        analyze_security_candidates(&base_run, &base_config, opts.options, false)?;
    if let Some(roots) = opts.host.workspace_scope(&base_root, &base_config, true)? {
        crate::dead_code::filter_to_workspaces(&mut base_analysis.results, &roots);
    }
    Ok(SecurityKeySnapshot {
        reachable: security_reachable_keys(&base_analysis.results.security_findings, &base_root),
    })
}

fn resolve_base_sha(root: &Path, base: &str) -> Option<String> {
    let result = crate::changed_files::git_command_in(root)
        .args(["rev-parse", "--verify", "--end-of-options"])
        .arg(format!("{base}^{{commit}}"))
        .output()
        .ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).trim().to_owned())
}

fn security_reachable_keys(findings: &[SecurityFinding], root: &Path) -> FxHashSet<String> {
    findings
        .iter()
        .filter_map(|finding| security_reachability_key(finding, root))
        .collect()
}

fn security_reachability_key(finding: &SecurityFinding, root: &Path) -> Option<String> {
    if !finding
        .reachability
        .as_ref()
        .is_some_and(|reachability| reachability.reachable_from_entry)
    {
        return None;
    }
    let category = finding.category.as_deref().unwrap_or("none");
    Some(format!(
        "security-reach:{}:{}:{}",
        relative_key(&finding.path, root),
        security_kind_key(finding.kind),
        category,
    ))
}

/// Stable finding kind for comparison keys and report labels.
#[must_use]
pub fn security_kind_key(kind: SecurityFindingKind) -> &'static str {
    match kind {
        SecurityFindingKind::ClientServerLeak => "client-server-leak",
        SecurityFindingKind::TaintedSink => "tainted-sink",
    }
}

struct SecurityAnalysisState {
    results: AnalysisResults,
    workspace_diagnostics: Vec<fallow_config::WorkspaceDiagnostic>,
    modules: Option<Vec<ModuleInfo>>,
    files: Option<Vec<DiscoveredFile>>,
    analysis_output: Option<crate::dead_code::DeadCodeAnalysisArtifacts>,
    /// The analyzed set, kept only for a `--changed-since` run: the ref
    /// resolves after the analysis, and this set sizes the scope it leaves.
    changed_since_files: Vec<DiscoveredFile>,
    /// The rules that `overrides` turns on for an analyzed file.
    run_by_overrides: fallow_types::rules::RuleSet,
}

fn analyze_security_candidates(
    run: &ResolvedRun,
    config: &fallow_config::ResolvedConfig,
    options: &SecurityOptions<'_>,
    measure_changed: bool,
) -> Result<SecurityAnalysisState, ProgrammaticError> {
    let mut session = run::runnable(run, PlannedAnalysis::DeadCode)?
        .open_session_adjusted(SessionAdjustments::with_rules(config.rules.clone()));
    if let Some(token) = &options.analysis.cancellation {
        session.set_cancellation(std::sync::Arc::clone(token));
    }
    let changed_since_files = if measure_changed {
        session.files().to_vec()
    } else {
        Vec::new()
    };
    let run_by_overrides =
        crate::requested_rule_off::rules_run_by_overrides(config, session.files());

    if options.runtime.is_none()
        || config.analysis_snapshot == fallow_config::AnalysisSnapshot::Base
    {
        return run_dead_code(SessionDeadCode::findings(&session))
            .map(|output| SecurityAnalysisState {
                results: output.results,
                workspace_diagnostics: session.current_workspace_diagnostics(),
                modules: None,
                files: None,
                analysis_output: None,
                changed_since_files,
                run_by_overrides,
            })
            .map_err(|err| {
                super::dead_code::map_engine_error(
                    &err,
                    "Analysis error",
                    "FALLOW_SECURITY_ANALYSIS_FAILED",
                    "security",
                )
            });
    }

    run_dead_code(SessionDeadCode::health(&session))
        .map(|output| {
            let mut output = output.into_owned();
            let modules = output.modules.take();
            let files = output.files.take();
            let results = output.results.clone();
            SecurityAnalysisState {
                results,
                workspace_diagnostics: session.current_workspace_diagnostics(),
                modules,
                files,
                analysis_output: Some(output),
                changed_since_files,
                run_by_overrides,
            }
        })
        .map_err(|err| {
            super::dead_code::map_engine_error(
                &err,
                "Analysis error",
                "FALLOW_SECURITY_ANALYSIS_FAILED",
                "security",
            )
        })
}

fn security_runtime_report(
    opts: &PreparedSecurity<'_>,
    analysis: &mut SecurityAnalysisState,
    scope: SecurityScope,
) -> Result<Option<RuntimeCoverageReport>, ProgrammaticError> {
    let Some(runtime) = &opts.options.runtime else {
        return Ok(None);
    };
    let (Some(modules), Some(files), Some(analysis_output)) = (
        analysis.modules.as_ref(),
        analysis.files.as_ref(),
        analysis.analysis_output.take(),
    ) else {
        return Ok(None);
    };
    runtime_health::analyze_security_runtime(
        opts,
        runtime,
        modules.clone(),
        files.clone(),
        analysis_output,
        scope,
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RuntimeFunctionKey {
    path: String,
    function: String,
    line: u32,
}

#[derive(Debug, Clone)]
struct FunctionSpan {
    key: RuntimeFunctionKey,
    end_line: u32,
}

fn apply_runtime_context(
    findings: &mut Vec<SecurityFinding>,
    modules: &[ModuleInfo],
    files: &[fallow_types::discover::DiscoveredFile],
    root: &Path,
    report: &RuntimeCoverageReport,
) {
    let spans = function_spans(modules, files, root);
    let runtime = SecurityRuntimeIndex::new(report);
    let mut indexed = findings.drain(..).enumerate().collect::<Vec<_>>();
    for (_, finding) in &mut indexed {
        if !matches!(finding.kind, SecurityFindingKind::TaintedSink) {
            continue;
        }
        finding.runtime = runtime_context_for_finding(finding, &spans, &runtime);
    }
    indexed.sort_by(|(left_index, left), (right_index, right)| {
        runtime_rank(left)
            .cmp(&runtime_rank(right))
            .then_with(|| left_index.cmp(right_index))
    });
    findings.extend(indexed.into_iter().map(|(_, finding)| finding));
}

fn function_spans(
    modules: &[ModuleInfo],
    files: &[fallow_types::discover::DiscoveredFile],
    root: &Path,
) -> Vec<FunctionSpan> {
    let paths_by_id = files
        .iter()
        .map(|file| (file.id, &file.path))
        .collect::<rustc_hash::FxHashMap<_, _>>();
    let mut spans = Vec::new();
    for module in modules {
        let Some(path) = paths_by_id.get(&module.file_id) else {
            continue;
        };
        let path = relative_key(path, root);
        for function in &module.complexity {
            // A module-scope security finding would otherwise be attributed to
            // the synthetic `<module>` unit and reported under that name, and
            // no runtime sample can ever carry it.
            if fallow_types::extract::is_synthetic_module_unit(&function.name) {
                continue;
            }
            spans.push(FunctionSpan {
                key: RuntimeFunctionKey {
                    path: path.clone(),
                    function: function.identity_name().to_owned(),
                    line: function.line,
                },
                end_line: function.line.saturating_add(function.line_count),
            });
        }
    }
    spans
}

struct SecurityRuntimeIndex {
    hot_paths: Vec<(RuntimeFunctionKey, u32, SecurityRuntimeContext)>,
    findings: rustc_hash::FxHashMap<RuntimeFunctionKey, SecurityRuntimeContext>,
}

impl SecurityRuntimeIndex {
    fn new(report: &RuntimeCoverageReport) -> Self {
        let hot_paths = report
            .hot_paths
            .iter()
            .map(|hot| {
                (
                    runtime_hot_key(hot),
                    hot.end_line.max(hot.line),
                    SecurityRuntimeContext {
                        state: SecurityRuntimeState::RuntimeHot,
                        function: hot.function.clone(),
                        line: hot.line,
                        invocations: Some(hot.invocations),
                        stable_id: hot.stable_id.clone(),
                        evidence: Some(format!(
                            "production hot path observed with {} invocation{}",
                            hot.invocations,
                            if hot.invocations == 1 { "" } else { "s" }
                        )),
                    },
                )
            })
            .collect();
        let findings = report
            .findings
            .iter()
            .map(runtime_finding_context)
            .collect();
        Self {
            hot_paths,
            findings,
        }
    }
}

fn runtime_context_for_finding(
    finding: &SecurityFinding,
    spans: &[FunctionSpan],
    runtime: &SecurityRuntimeIndex,
) -> Option<SecurityRuntimeContext> {
    let path = path_key(&finding.path);
    let span = spans
        .iter()
        .filter(|span| {
            span.key.path == path && span.key.line <= finding.line && finding.line <= span.end_line
        })
        .min_by_key(|span| span.end_line.saturating_sub(span.key.line))?;
    if let Some((_, _, context)) = runtime.hot_paths.iter().find(|(key, end_line, _)| {
        key == &span.key && key.line <= finding.line && finding.line <= *end_line
    }) {
        return Some(context.clone());
    }
    runtime.findings.get(&span.key).cloned().or_else(|| {
        Some(SecurityRuntimeContext {
            state: SecurityRuntimeState::RuntimeUnknown,
            function: span.key.function.clone(),
            line: span.key.line,
            invocations: None,
            stable_id: None,
            evidence: Some("runtime coverage carried no matching function evidence".to_owned()),
        })
    })
}

fn runtime_rank(finding: &SecurityFinding) -> u8 {
    match finding.runtime.as_ref().map(|runtime| runtime.state) {
        Some(SecurityRuntimeState::RuntimeHot) => 0,
        Some(SecurityRuntimeState::LowTraffic) => 1,
        None | Some(SecurityRuntimeState::RuntimeUnknown) => 2,
        Some(SecurityRuntimeState::CoverageUnavailable) => 3,
        Some(SecurityRuntimeState::RuntimeCold) => 4,
        Some(SecurityRuntimeState::NeverExecuted) => 5,
    }
}

fn apply_security_severity(findings: &mut [SecurityFinding]) {
    for finding in findings {
        finding.severity = derive_security_severity(finding);
    }
}

fn sort_by_security_severity(findings: &mut [SecurityFinding]) {
    findings.sort_by(compare_security_priority);
}

fn compare_security_priority(left: &SecurityFinding, right: &SecurityFinding) -> Ordering {
    security_severity_rank(left.severity)
        .cmp(&security_severity_rank(right.severity))
        .then_with(|| runtime_rank(left).cmp(&runtime_rank(right)))
        .then_with(|| {
            right
                .reachability
                .as_ref()
                .is_some_and(|reach| reach.reachable_from_entry)
                .cmp(
                    &left
                        .reachability
                        .as_ref()
                        .is_some_and(|reach| reach.reachable_from_entry),
                )
        })
        .then_with(|| taint_rank(left).cmp(&taint_rank(right)))
        .then_with(|| security_blast_radius(right).cmp(&security_blast_radius(left)))
        .then_with(|| security_crosses_boundary(right).cmp(&security_crosses_boundary(left)))
        .then_with(|| left.dead_code.is_some().cmp(&right.dead_code.is_some()))
        .then_with(|| left.path.cmp(&right.path))
        .then_with(|| left.line.cmp(&right.line))
        .then_with(|| left.col.cmp(&right.col))
        .then_with(|| left.category.cmp(&right.category))
}

fn taint_rank(finding: &SecurityFinding) -> u8 {
    match finding
        .reachability
        .as_ref()
        .and_then(|reach| reach.taint_confidence)
    {
        Some(TaintConfidence::ArgLevel) => 0,
        Some(TaintConfidence::ModuleLevel) => 1,
        None if finding.source_backed => 0,
        None if finding
            .reachability
            .as_ref()
            .is_some_and(|reach| reach.reachable_from_untrusted_source) =>
        {
            1
        }
        None => 2,
    }
}

fn security_blast_radius(finding: &SecurityFinding) -> u32 {
    finding
        .reachability
        .as_ref()
        .map_or(0, |reach| reach.blast_radius)
}

fn security_crosses_boundary(finding: &SecurityFinding) -> bool {
    finding
        .reachability
        .as_ref()
        .is_some_and(|reach| reach.crosses_boundary)
}

const fn security_severity_rank(severity: SecuritySeverity) -> u8 {
    match severity {
        SecuritySeverity::High => 0,
        SecuritySeverity::Medium => 1,
        SecuritySeverity::Low => 2,
    }
}

fn runtime_hot_key(hot: &RuntimeCoverageHotPath) -> RuntimeFunctionKey {
    RuntimeFunctionKey {
        path: path_key(&hot.path),
        function: hot.function.clone(),
        line: hot.line,
    }
}

fn runtime_finding_context(
    finding: &RuntimeCoverageFinding,
) -> (RuntimeFunctionKey, SecurityRuntimeContext) {
    let state = match finding.verdict {
        RuntimeCoverageVerdict::SafeToDelete => SecurityRuntimeState::NeverExecuted,
        RuntimeCoverageVerdict::ReviewRequired if finding.invocations.unwrap_or(0) == 0 => {
            SecurityRuntimeState::RuntimeCold
        }
        RuntimeCoverageVerdict::LowTraffic => SecurityRuntimeState::LowTraffic,
        RuntimeCoverageVerdict::CoverageUnavailable | RuntimeCoverageVerdict::Unknown => {
            SecurityRuntimeState::CoverageUnavailable
        }
        RuntimeCoverageVerdict::ReviewRequired | RuntimeCoverageVerdict::Active => {
            SecurityRuntimeState::RuntimeUnknown
        }
    };
    (
        RuntimeFunctionKey {
            path: path_key(&finding.path),
            function: finding.function.clone(),
            line: finding.line,
        },
        SecurityRuntimeContext {
            state,
            function: finding.function.clone(),
            line: finding.line,
            invocations: finding.invocations,
            stable_id: finding.stable_id.clone(),
            evidence: Some(format!("runtime coverage verdict: {}", finding.verdict)),
        },
    )
}

fn relative_key(path: &Path, root: &Path) -> String {
    path_key(path.strip_prefix(root).unwrap_or(path))
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Summarize unresolved callees and select a bounded sample.
pub fn unresolved_callee_diagnostics(
    diagnostics: &[SecurityUnresolvedCalleeDiagnostic],
    root: &Path,
) -> Option<SecurityUnresolvedCalleeDiagnostics> {
    if diagnostics.is_empty() {
        return None;
    }

    let mut sorted = diagnostics.to_vec();
    sorted.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.col.cmp(&b.col))
            .then(a.reason.cmp(&b.reason))
            .then(a.expression_kind.cmp(&b.expression_kind))
    });

    let sampled = sorted
        .iter()
        .take(UNRESOLVED_CALLEE_SAMPLE_LIMIT)
        .map(|diagnostic| SecurityUnresolvedCalleeSample {
            path: relative_key(&diagnostic.path, root),
            line: diagnostic.line,
            col: diagnostic.col,
            reason: diagnostic.reason,
            expression_kind: diagnostic.expression_kind,
        })
        .collect();

    let mut by_file: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_reason: BTreeMap<fallow_types::extract::SkippedSecurityCalleeReason, usize> =
        BTreeMap::new();
    for diagnostic in &sorted {
        *by_file
            .entry(relative_key(&diagnostic.path, root))
            .or_insert(0) += 1;
        *by_reason.entry(diagnostic.reason).or_insert(0) += 1;
    }

    let mut top_files: Vec<_> = by_file
        .into_iter()
        .map(|(path, count)| SecurityUnresolvedCalleeTopFile { path, count })
        .collect();
    top_files.sort_by(|a, b| b.count.cmp(&a.count).then(a.path.cmp(&b.path)));
    top_files.truncate(UNRESOLVED_CALLEE_TOP_FILES_LIMIT);

    let mut by_reason: Vec<_> = by_reason
        .into_iter()
        .map(|(reason, count)| SecurityUnresolvedCalleeReasonCount { reason, count })
        .collect();
    by_reason.sort_by(|a, b| b.count.cmp(&a.count).then(a.reason.cmp(&b.reason)));

    Some(SecurityUnresolvedCalleeDiagnostics {
        sampled,
        top_files,
        by_reason,
        sample_limit: UNRESOLVED_CALLEE_SAMPLE_LIMIT,
        top_files_limit: UNRESOLVED_CALLEE_TOP_FILES_LIMIT,
    })
}

fn filter_to_files(results: &mut AnalysisResults, root: &Path, files: &[PathBuf]) {
    if files.is_empty() {
        return;
    }

    let resolved_files = files.iter().map(|file| {
        if fallow_types::path_util::is_absolute_path_any_platform(file) {
            file.clone()
        } else {
            root.join(file)
        }
    });
    let file_set: rustc_hash::FxHashSet<PathBuf> = resolved_files.collect();
    crate::changed_files::filter_results_by_changed_files(results, &file_set);
}

fn prepare_findings(
    findings: Vec<SecurityFinding>,
    root: &Path,
    include_surface: bool,
) -> (
    Vec<SecurityFinding>,
    Option<Vec<SecurityAttackSurfaceEntry>>,
) {
    let mut findings: Vec<SecurityFinding> = findings
        .into_iter()
        .map(|f| relativize_finding(f, root))
        .collect();
    let attack_surface = include_surface.then(|| {
        findings
            .iter()
            .filter_map(|finding| finding.attack_surface.clone())
            .collect()
    });
    for finding in &mut findings {
        finding.attack_surface = None;
    }
    (findings, attack_surface)
}

/// Rewrite a finding's anchor + every trace hop path to be project-root-relative
/// (forward-slash normalization happens at serialize time via `serde_path`).
fn relativize_finding(mut finding: SecurityFinding, root: &Path) -> SecurityFinding {
    finding.path = relativize(&finding.path, root);
    for hop in &mut finding.trace {
        hop.path = relativize(&hop.path, root);
    }
    if let Some(reachability) = &mut finding.reachability {
        for hop in &mut reachability.untrusted_source_trace {
            hop.path = relativize(&hop.path, root);
        }
    }
    finding.candidate.sink.path = relativize(&finding.candidate.sink.path, root);
    if let Some(flow) = &mut finding.taint_flow {
        flow.source.path = relativize(&flow.source.path, root);
        flow.sink.path = relativize(&flow.sink.path, root);
    }
    if let Some(surface) = &mut finding.attack_surface {
        surface.source.path = relativize(&surface.source.path, root);
        surface.sink.path = relativize(&surface.sink.path, root);
        for hop in &mut surface.path {
            hop.path = relativize(&hop.path, root);
        }
        for control in &mut surface.defensive_boundary.controls {
            control.path = relativize(&control.path, root);
        }
    }
    finding
}

fn relativize(path: &Path, root: &Path) -> PathBuf {
    path.strip_prefix(root)
        .map_or_else(|_| path.to_path_buf(), Path::to_path_buf)
}

/// Group the unresolved callees in a security report by file and reason.
pub fn build_blind_spots_output(output: &SecurityOutput) -> SecurityBlindSpotsOutput {
    let diagnostics = output.unresolved_callee_diagnostics.as_ref();
    let groups = diagnostics.map_or_default(group_blind_spot_samples);
    let sampled_callee_sites = diagnostics.map_or(0, |diagnostics| diagnostics.sampled.len());
    let unresolved_callee_sites =
        diagnostics.map_or(output.unresolved_callee_sites, |diagnostics| {
            diagnostics
                .by_reason
                .iter()
                .map(|reason| reason.count)
                .sum()
        });

    SecurityBlindSpotsOutput {
        schema_version: SecurityBlindSpotsSchemaVersion::V1,
        version: output.version.clone(),
        elapsed_ms: output.elapsed_ms,
        workspace_diagnostics: output.workspace_diagnostics.clone(),
        summary: SecurityBlindSpotsSummary {
            unresolved_edge_files: output.unresolved_edge_files,
            unresolved_callee_sites,
            sampled_callee_sites,
        },
        groups,
    }
}

fn group_blind_spot_samples(
    diagnostics: &SecurityUnresolvedCalleeDiagnostics,
) -> Vec<SecurityBlindSpotGroup> {
    let mut groups: BTreeMap<
        (
            fallow_types::extract::SkippedSecurityCalleeReason,
            fallow_types::extract::SkippedSecurityCalleeExpressionKind,
        ),
        BTreeMap<String, usize>,
    > = BTreeMap::new();

    for sample in &diagnostics.sampled {
        let files = groups
            .entry((sample.reason, sample.expression_kind))
            .or_default();
        *files.entry(sample.path.clone()).or_insert(0) += 1;
    }

    let mut groups: Vec<SecurityBlindSpotGroup> = groups
        .into_iter()
        .map(|((reason, expression_kind), files)| {
            let sampled_count = files.values().sum();
            let mut files: Vec<SecurityBlindSpotFile> = files
                .into_iter()
                .map(|(path, sampled_count)| SecurityBlindSpotFile {
                    path,
                    sampled_count,
                })
                .collect();
            files.sort_by(|a, b| {
                b.sampled_count
                    .cmp(&a.sampled_count)
                    .then_with(|| a.path.cmp(&b.path))
            });
            SecurityBlindSpotGroup {
                reason,
                expression_kind,
                sampled_count,
                files,
                suggestion: blind_spot_suggestion(reason).to_owned(),
            }
        })
        .collect();

    groups.sort_by(|a, b| {
        b.sampled_count
            .cmp(&a.sampled_count)
            .then_with(|| {
                unresolved_callee_reason_label(a.reason)
                    .cmp(unresolved_callee_reason_label(b.reason))
            })
            .then_with(|| {
                unresolved_callee_expression_label(a.expression_kind)
                    .cmp(unresolved_callee_expression_label(b.expression_kind))
            })
    });
    groups
}

/// Stable expression label for sorting and display.
pub fn unresolved_callee_expression_label(
    expression_kind: fallow_types::extract::SkippedSecurityCalleeExpressionKind,
) -> &'static str {
    match expression_kind {
        fallow_types::extract::SkippedSecurityCalleeExpressionKind::ComputedMemberExpression => {
            "computed-member"
        }
        fallow_types::extract::SkippedSecurityCalleeExpressionKind::Identifier => "identifier",
        fallow_types::extract::SkippedSecurityCalleeExpressionKind::StaticMemberExpression => {
            "member-expression"
        }
        fallow_types::extract::SkippedSecurityCalleeExpressionKind::Other => "other",
    }
}

fn blind_spot_suggestion(
    reason: fallow_types::extract::SkippedSecurityCalleeReason,
) -> &'static str {
    match reason {
        fallow_types::extract::SkippedSecurityCalleeReason::ComputedMember => {
            "inspect computed property names or convert hot sinks to explicit calls."
        }
        fallow_types::extract::SkippedSecurityCalleeReason::DynamicDispatch => {
            "inspect dynamic dispatch targets and add a narrow wrapper or catalogue shape if the sink is real."
        }
        fallow_types::extract::SkippedSecurityCalleeReason::UnsupportedAssignmentObject => {
            "inspect assignment targets and simplify the object shape if security sink calls are hidden there."
        }
    }
}

/// Stable reason label for sorting and display.
pub fn unresolved_callee_reason_label(
    reason: fallow_types::extract::SkippedSecurityCalleeReason,
) -> &'static str {
    match reason {
        fallow_types::extract::SkippedSecurityCalleeReason::ComputedMember => "computed-member",
        fallow_types::extract::SkippedSecurityCalleeReason::DynamicDispatch => "dynamic-dispatch",
        fallow_types::extract::SkippedSecurityCalleeReason::UnsupportedAssignmentObject => {
            "unsupported-assignment-object"
        }
    }
}

#[cfg(test)]
#[path = "security_overlap_tests.rs"]
mod overlap_tests;
#[cfg(any(test, feature = "testing"))]
#[path = "security_testing.rs"]
pub mod testing;
#[cfg(test)]
#[path = "security_tests.rs"]
mod tests;
