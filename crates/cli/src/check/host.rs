//! CLI companion and baseline IO for a dead-code report.
use super::*;

pub(super) struct CheckHost<'a> {
    opts: &'a CheckOptions<'a>,
    session: &'a fallow_engine::programmatic::AnalysisSession,
    pub(super) degraded_config: Option<Box<ResolvedConfig>>,
    pub(super) timer: process_clock::SpanTimer,
    change_scope: &'a fallow_engine::change_scope::ChangeScope,
    start: Instant,
    pub(super) elapsed: Duration,
    pub(super) type_aware: Option<fallow_type_aware::TypeAwareOutcome>,
    pub(super) type_coupling: Option<fallow_types::semantic::TypeCouplingReport>,
    pub(super) public_api_signatures: PublicApiSignatures,
    pub(super) syntactic_dead_code_keys: Option<rustc_hash::FxHashSet<String>>,
    pub(super) hidden_findings: Option<AnalysisResults>,
    pub(super) baseline_staleness: Option<LoadedBaselineStaleness>,
    pub(super) analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity,
}

impl<'a> CheckHost<'a> {
    pub(super) fn new(
        opts: &'a CheckOptions<'a>,
        session: &'a fallow_engine::programmatic::AnalysisSession,
        change_scope: &'a fallow_engine::change_scope::ChangeScope,
        start: Instant,
        timer: process_clock::SpanTimer,
    ) -> Self {
        Self {
            opts,
            session,
            timer,
            degraded_config: None,
            change_scope,
            start,
            elapsed: Duration::ZERO,
            type_aware: None,
            type_coupling: None,
            public_api_signatures: PublicApiSignatures::Absent,
            syntactic_dead_code_keys: None,
            hidden_findings: None,
            baseline_staleness: None,
            analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
        }
    }
}

impl fallow_engine::programmatic::DeadCodeHost for CheckHost<'_> {
    type Error = ExitCode;
    fn config(&self) -> &ResolvedConfig {
        self.degraded_config
            .as_deref()
            .unwrap_or_else(|| self.session.config())
    }

    fn analysis_error(&self, error: &fallow_engine::EngineError) -> ExitCode {
        if let Some(code) = error.code() {
            return crate::error::emit_coded_error_with_style(
                error.message(),
                Some(code),
                crate::exit_codes::INVALID_INPUT,
                self.opts.output,
                self.opts.json_style,
            );
        }
        emit_input_error(&format!("Analysis error: {error}"), self.opts.output)
    }

    fn analyzed(
        &mut self,
        analysis: &fallow_engine::dead_code::SharedDeadCodeAnalysisArtifacts,
    ) -> Result<(), ExitCode> {
        crate::requests::measure_changed_since_scope(self.session.files());
        self.timer = process_clock::start(ProcessSpan::PostAnalysis);
        if let Err(code) = handle_trace_side_effects(
            self.opts,
            self.config(),
            analysis,
            self.session.workspaces(),
        ) {
            // A partial trace can fail the completeness gate before the
            // report is built. Keep its finding count for telemetry (#6557).
            if code == ExitCode::SUCCESS || code == crate::exit_codes::exit_gate_failed() {
                crate::run_facts::observe(|facts| {
                    facts.note_result_count(analysis.results.total_findings());
                });
            }
            return Err(code);
        }
        crate::requests::warn_if_package_baselines_stood_down(self.change_scope);
        Ok(())
    }

    fn selected(&mut self, results: &AnalysisResults) {
        self.syntactic_dead_code_keys = self.config().type_aware.enabled.then(|| {
            fallow_engine::audit::audit_keys::dead_code_keys(results, &self.config().root)
        });
        let opts = self.opts;
        if let Some(hidden) = results.misplaced_dependencies_hidden
            && (hidden > 0 || opts.regression_opts.fail_on_regression)
        {
            errln!(
                "Note: This selection excludes misplaced dependencies ({hidden} before baseline comparison). Use --only-rules unused-deps,misplaced-deps to keep the v3 selection."
            );
        }
    }
    fn refine(
        &mut self,
        results: &mut AnalysisResults,
        graph: Option<&fallow_engine::module_graph::RetainedModuleGraph>,
    ) -> Result<bool, ExitCode> {
        let opts = self.opts;
        let config = self.session.config();
        (
            self.type_aware,
            self.type_coupling,
            self.public_api_signatures,
        ) = {
            let include_symbol_use = if opts.filters.any_active() {
                let selected = opts.filters.selection.selected();
                [
                    Selector::UnusedExports,
                    Selector::UnusedTypes,
                    Selector::UnusedClassMembers,
                    Selector::TestOnlyExports,
                    Selector::StaleSuppressions,
                ]
                .into_iter()
                .any(|selector| selected.includes(selector))
            } else {
                fallow_config::any_symbol_use_rule_active(&config.rules)
            };
            let type_aware_projects = config
                .type_aware
                .projects
                .iter()
                .map(std::path::PathBuf::from)
                .collect::<Vec<_>>();
            let entry_points = graph.map_or_else(Default::default, |graph| {
                fallow_engine::programmatic::public_api_entry_points_for_graph(
                    graph,
                    config,
                    self.session.workspaces(),
                )
            });
            let signature_paths = public_signatures::query_paths(
                opts.flags.contains(CheckFlags::PUBLIC_API_SIGNATURES),
                &entry_points,
            );
            let outcome = fallow_type_aware::refine_type_aware_results_with_signatures(
                config,
                results,
                &type_aware_projects,
                &entry_points.paths,
                include_symbol_use,
                config.rules.private_type_leaks != Severity::Off,
                opts.flags.contains(CheckFlags::RETAIN_MODULES_FOR_HEALTH),
                signature_paths.as_deref(),
            );
            let signature_root = config.root.clone();
            let signatures = |outcome: Option<&mut fallow_type_aware::SemanticDeadCodeOutcome>| {
                let paths = signature_paths.as_deref();
                PublicApiSignatures::from_outcome(outcome, paths, &entry_points, &signature_root)
            };

            match outcome {
                Ok(outcome) => outcome.map_or_else(
                    || (None, None, signatures(None)),
                    |mut outcome| {
                        let signatures = signatures(Some(&mut outcome));
                        (Some(outcome.type_aware), outcome.type_coupling, signatures)
                    },
                ),
                Err(error) => {
                    let meta = crate::type_aware_degrade::degrade_dead_code(
                        &error,
                        self.degraded_config.insert(Box::new(config.clone())),
                        opts.flags.contains(CheckFlags::QUIET),
                        opts.output,
                    )?;
                    // `degrade_or_fail` already put this on stderr, honoring
                    // `--quiet`. Copying it into the outcome would print the same
                    // sentence a second time from `print_type_aware_warnings`,
                    // which has no quiet or format guard. The warning still travels
                    // in `meta` for `_meta.type_aware.warnings`.
                    (
                        Some(fallow_type_aware::TypeAwareOutcome {
                            meta,
                            warnings: Vec::new(),
                        }),
                        None,
                        PublicApiSignatures::from_degraded(
                            signature_paths.as_deref(),
                            &entry_points,
                            &signature_root,
                        ),
                    )
                }
            }
        };
        Ok(true)
    }
    fn baseline(&mut self, results: &mut AnalysisResults) -> Result<(), ExitCode> {
        let opts = self.opts;
        self.elapsed = self.start.elapsed();
        self.analysis_identity = self
            .type_aware
            .as_ref()
            .and_then(|outcome| outcome.meta.identity.clone())
            .unwrap_or_default();
        refuse_degraded_baseline_saves(opts, self.type_aware.as_ref())?;

        let config = self.config();
        let io = BaselineIo {
            save_path: opts.save_baseline,
            load_path: opts.baseline,
            config_path: opts.config_path.as_deref(),
            command: opts.surface.command(),
            config,
            quiet: opts.flags.contains(CheckFlags::QUIET),
            output: opts.output,
            analysis_identity: &self.analysis_identity,
            scope_reasons: baseline_scope_reasons(opts, config, self.change_scope),
            filters: opts.filters,
            selectors: &opts.surface.replay_selectors(opts.filters),
            production: opts.run.production(),
        };
        let compares_with_base = opts.change_scope_owner
            == fallow_engine::change_scope::ChangeScopeOwner::CallerComparingWithBase;
        if compares_with_base && opts.baseline.is_some() {
            let (staleness, hidden) = fallow_engine::audit::audit_keys::hiding_compared_findings(
                results,
                &config.root,
                |results| handle_baseline(results, &io),
            );
            self.baseline_staleness = staleness?;
            self.hidden_findings = Some(hidden);
        } else {
            self.baseline_staleness = handle_baseline(results, &io)?;
        }
        Ok(())
    }
}
