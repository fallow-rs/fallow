//! Ordering of a dead-code run, including reports built from a shared parse.

use super::{ResultFamily, SessionDeadCode, run_dead_code, unscoped_keys};
use crate::audit::audit_run::UnscopedKeys;
use crate::dead_code::SharedDeadCodeAnalysisArtifacts;
use crate::dead_code::{self, DeadCodeScope, FindingIdFilter, FindingIdTrace};
use crate::module_graph::RetainedModuleGraph;
use crate::programmatic::ArchitectureSelection;
use fallow_config::ResolvedConfig;
use fallow_types::{finding_filter_set::Selection, results::AnalysisResults, rules::RuleSet};

/// Host services that need access to the semantic companion or baseline storage.
pub trait DeadCodeHost {
    /// A host error stops the pass before any later stage runs.
    type Error;

    /// Effective rules, including any downgrade after semantic analysis.
    fn config(&self) -> &ResolvedConfig;

    /// Translate a detector failure to a host diagnostic.
    fn analysis_error(&self, error: &crate::EngineError) -> Self::Error;

    /// Read raw trace data before filtering or semantic reconciliation.
    ///
    /// # Errors
    ///
    /// A focused trace can end the command here with its own status.
    fn analyzed(&mut self, _analysis: &SharedDeadCodeAnalysisArtifacts) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Record the syntactic selection before semantic changes.
    fn selected(&mut self, _results: &AnalysisResults) {}

    /// Whether reconciliation needs the full list of unused files.
    fn needs_refinement(&self) -> bool {
        self.config().type_aware.enabled
    }

    /// Reconcile findings with the semantic companion. Return whether the
    /// refined findings need to be scoped again.
    ///
    /// # Errors
    ///
    /// Returns the host error if semantic analysis cannot proceed.
    fn refine(
        &mut self,
        results: &mut AnalysisResults,
        graph: Option<&RetainedModuleGraph>,
    ) -> Result<bool, Self::Error>;

    /// Compare or save the selected findings with their analysis identity.
    ///
    /// # Errors
    ///
    /// Returns the host error if baseline validation or IO fails.
    fn baseline(&mut self, results: &mut AnalysisResults) -> Result<(), Self::Error>;
}

/// Inputs shared by standalone checks and sections of combined reports.
pub struct DeadCodePipeline<'a> {
    /// Which paths can contribute findings.
    pub scope: DeadCodeScope<'a>,
    /// Requested rules, before the baseline.
    pub selection: &'a Selection<RuleSet>,
    /// Narrow the report only after the baseline.
    pub architecture: ArchitectureSelection,
    /// Track which filter hid a requested finding.
    pub finding_ids: Option<FindingIdFilter>,
    /// Apply strict severity promotion after each severity pass.
    pub strict: bool,
    /// Keep a copy for health only when the report drops a domain.
    pub retain_for_health: bool,
}

/// Evidence for report assembly after a dead-code pass.
pub struct DeadCodeEvidence {
    /// The caller finishes the query with its scope reasons.
    pub finding_id_trace: Option<FindingIdTrace>,
    /// Findings before the report-only architecture filter.
    pub health_results: Option<AnalysisResults>,
    pub(super) unscoped_keys: Option<UnscopedKeys>,
}

impl DeadCodePipeline<'_> {
    /// Run detection, offer the raw trace to the host, then build the report.
    ///
    /// # Errors
    ///
    /// Returns the first detector, trace, semantic or baseline failure.
    pub fn run<H: DeadCodeHost>(
        self,
        request: SessionDeadCode<'_>,
        host: &mut H,
    ) -> Result<(SharedDeadCodeAnalysisArtifacts, DeadCodeEvidence), H::Error> {
        self.run_session(request, host, ResultFamily::All, None)
    }

    pub(super) fn run_session<H: DeadCodeHost>(
        self,
        request: SessionDeadCode<'_>,
        host: &mut H,
        family: ResultFamily,
        capture: Option<ArchitectureSelection>,
    ) -> Result<(SharedDeadCodeAnalysisArtifacts, DeadCodeEvidence), H::Error> {
        let mut analysis = run_dead_code(request).map_err(|error| host.analysis_error(&error))?;
        host.analyzed(&analysis)?;
        let evidence = self.run_family(
            &mut analysis.results,
            analysis.graph.as_ref(),
            host,
            family,
            capture,
        )?;
        Ok((analysis, evidence))
    }

    pub(super) fn run_family<H: DeadCodeHost>(
        mut self,
        results: &mut AnalysisResults,
        graph: Option<&RetainedModuleGraph>,
        host: &mut H,
        family: ResultFamily,
        capture: Option<ArchitectureSelection>,
    ) -> Result<DeadCodeEvidence, H::Error> {
        let mut trace = self
            .finding_ids
            .take()
            .map(|ids| FindingIdTrace::start(ids, results));
        let unused_files = host
            .needs_refinement()
            .then(|| results.unused_files.clone());
        let config = host.config();
        if capture.is_some() {
            if self.scope.workspace_roots.is_some() {
                dead_code::apply_scope(
                    results,
                    &DeadCodeScope {
                        workspace_roots: self.scope.workspace_roots,
                        changes: None,
                        diff: None,
                        files: None,
                    },
                    config,
                );
            }
        } else {
            dead_code::apply_scope(results, &self.scope, config);
        }
        self.selection.apply(results);
        self.apply_rules(results, config);
        family.keep(results);
        let unscoped_keys = capture.map(|selection| {
            let keys = unscoped_keys(selection, results, &config.root);
            dead_code::apply_scope(
                results,
                &DeadCodeScope {
                    workspace_roots: None,
                    ..self.scope
                },
                config,
            );
            keys
        });
        if let Some(trace) = trace.as_mut() {
            trace.end_stage(results);
        }

        host.selected(results);
        // The companion needs every unused file to determine reachability.
        // Only the scoped files belong in the report, including on failure.
        if let Some(unused_files) = unused_files {
            let reported = std::mem::replace(&mut results.unused_files, unused_files);
            let refined = host.refine(results, graph);
            results.unused_files = reported;
            if refined? {
                dead_code::apply_scope(results, &self.scope, host.config());
                self.selection.retain_rules(results);
            }
            self.apply_rules(results, host.config());
        }
        // Reconciliation removes findings. Only the baseline hides them.
        if let Some(trace) = trace.as_mut() {
            trace.start_stage(results);
        }
        host.baseline(results)?;
        let health_results = (self.retain_for_health
            && self.architecture != ArchitectureSelection::All)
            .then(|| results.clone());
        self.architecture.apply(results);
        if let Some(trace) = trace.as_mut() {
            trace.end_stage(results);
        }
        Ok(DeadCodeEvidence {
            finding_id_trace: trace,
            health_results,
            unscoped_keys,
        })
    }

    fn apply_rules(&self, results: &mut AnalysisResults, config: &ResolvedConfig) {
        dead_code::apply_rule_severities(results, config);
        if self.strict {
            crate::error_severity::promote_policy_finding_warns(results);
            dead_code::promote_effective_warns(results, config);
        }
    }
}
