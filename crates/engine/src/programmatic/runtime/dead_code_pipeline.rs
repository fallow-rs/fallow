//! Ordering of a dead-code run, including reports built from a shared parse.

use super::{ResultFamily, SessionDeadCode, run_dead_code, unscoped_keys};
use crate::audit::audit_run::UnscopedKeys;
use crate::dead_code::SharedDeadCodeAnalysisArtifacts;
use crate::dead_code::{self, DeadCodeScope, FindingIdFilter, FindingIdTrace};
use crate::module_graph::RetainedModuleGraph;
use crate::programmatic::ArchitectureSelection;
use fallow_config::ResolvedConfig;
use fallow_types::{
    finding_filter_set::Selection,
    results::{AnalysisResults, UnusedExport},
    rules::RuleSet,
};
use rustc_hash::FxHashSet;
use std::path::PathBuf;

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
    /// Keep a pre-filter copy of the findings for the health section.
    pub retain_for_health: bool,
}

/// Evidence for report assembly after a dead-code pass.
pub struct DeadCodeEvidence {
    /// The caller finishes the query with its scope reasons.
    pub finding_id_trace: Option<FindingIdTrace>,
    /// Findings before scope, rule, baseline, and architecture filters.
    pub health_results: Option<AnalysisResults>,
    /// Audit evidence from outside the report selection.
    pub unscoped_keys: Option<UnscopedKeys>,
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

    pub(in crate::programmatic::runtime) fn run_session<H: DeadCodeHost>(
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
        let mut health_results = self.retain_for_health.then(|| results.clone());
        let mut trace = self
            .finding_ids
            .take()
            .map(|ids| FindingIdTrace::start(ids, results));
        let unused_files = host
            .needs_refinement()
            .then(|| results.unused_files.clone());
        let config = host.config();
        let move_scope = self.scope.workspace_roots.filter(|_| {
            self.scope
                .changes
                .is_some_and(|changes| changes.keeps_unused_code)
        });
        self.apply_initial_scope(results, config, capture.is_some(), move_scope.is_some());
        self.selection.apply(results);
        self.apply_rules(results, config);
        family.keep(results);
        let mut unscoped_keys = capture.map(|selection| {
            let keys = unscoped_keys(selection, results, &config.root);
            let deferred_diff = move_scope.is_none();
            dead_code::apply_scope(
                results,
                &DeadCodeScope {
                    workspace_roots: None,
                    diff: deferred_diff.then_some(self.scope.diff).flatten(),
                    files: deferred_diff.then_some(self.scope.files).flatten(),
                    ..self.scope
                },
                config,
            );
            keys
        });
        self.collect_outside_moves(results, config, move_scope, &mut unscoped_keys);
        if let Some(trace) = trace.as_mut() {
            trace.end_stage(results);
        }

        host.selected(results);
        // The companion needs every unused file to determine reachability.
        // Only the scoped files belong in the report, including on failure.
        if let Some(unused_files) = unused_files {
            let pre_refine_exports = health_results
                .as_ref()
                .map(|_| export_keys(&results.unused_exports, |item| &item.export));
            let pre_refine_types = health_results
                .as_ref()
                .map(|_| export_keys(&results.unused_types, |item| &item.export));
            let reported = std::mem::replace(&mut results.unused_files, unused_files);
            let refined = host.refine(results, graph);
            results.unused_files = reported;
            if refined? {
                if let Some(health) = health_results.as_mut() {
                    if let Some(before) = pre_refine_exports {
                        sync_refined_exports(
                            &mut health.unused_exports,
                            before,
                            &results.unused_exports,
                            |item| &item.export,
                        );
                    }
                    if let Some(before) = pre_refine_types {
                        sync_refined_exports(
                            &mut health.unused_types,
                            before,
                            &results.unused_types,
                            |item| &item.export,
                        );
                    }
                }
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

    fn collect_outside_moves(
        &self,
        results: &mut AnalysisResults,
        config: &ResolvedConfig,
        move_scope: Option<&crate::workspace_scope::WorkspaceScope>,
        unscoped_keys: &mut Option<UnscopedKeys>,
    ) {
        let Some(scope) = move_scope else {
            return;
        };
        let root = &config.root;
        let moves = UnscopedKeys::take_outside_moves(results, root, scope);
        if self.scope.diff.is_some() || self.scope.files.is_some() {
            dead_code::apply_scope(
                results,
                &DeadCodeScope {
                    workspace_roots: None,
                    changes: None,
                    diff: self.scope.diff,
                    files: self.scope.files,
                },
                config,
            );
        }
        unscoped_keys
            .get_or_insert_with(|| UnscopedKeys::from_results(results, root))
            .other_workspace_moves = moves;
    }

    fn apply_initial_scope(
        &self,
        results: &mut AnalysisResults,
        config: &ResolvedConfig,
        capture: bool,
        keep_moves: bool,
    ) {
        if capture {
            if self.scope.workspace_roots.is_some() {
                dead_code::apply_scope_with_moves(
                    results,
                    &DeadCodeScope {
                        workspace_roots: self.scope.workspace_roots,
                        changes: None,
                        diff: None,
                        files: None,
                    },
                    config,
                    keep_moves,
                );
            }
        } else if keep_moves {
            dead_code::apply_scope_with_moves(
                results,
                &DeadCodeScope {
                    diff: None,
                    files: None,
                    ..self.scope
                },
                config,
                true,
            );
        } else {
            dead_code::apply_scope(results, &self.scope, config);
        }
    }

    fn apply_rules(&self, results: &mut AnalysisResults, config: &ResolvedConfig) {
        dead_code::apply_rule_severities(results, config);
        if self.strict {
            crate::error_severity::promote_policy_finding_warns(results);
            dead_code::promote_effective_warns(results, config);
        }
    }
}

type ExportKey = (PathBuf, String, u32, u32);

fn export_keys<T>(exports: &[T], as_export: impl Fn(&T) -> &UnusedExport) -> FxHashSet<ExportKey> {
    exports
        .iter()
        .map(|item| {
            let export = as_export(item);
            (
                export.path.clone(),
                export.export_name.clone(),
                export.line,
                export.col,
            )
        })
        .collect()
}

fn sync_refined_exports<T>(
    health_exports: &mut Vec<T>,
    before: FxHashSet<ExportKey>,
    after: &[T],
    as_export: impl Fn(&T) -> &UnusedExport,
) {
    let after_keys: FxHashSet<_> = after
        .iter()
        .map(|item| {
            let export = as_export(item);
            (
                &export.path,
                export.export_name.as_str(),
                export.line,
                export.col,
            )
        })
        .collect();
    let removed: FxHashSet<ExportKey> = before
        .into_iter()
        .filter(|(path, name, line, col)| !after_keys.contains(&(path, name.as_str(), *line, *col)))
        .collect();
    if removed.is_empty() {
        return;
    }
    health_exports.retain(|item| {
        let export = as_export(item);
        !removed.contains(&(
            export.path.clone(),
            export.export_name.clone(),
            export.line,
            export.col,
        ))
    });
}
