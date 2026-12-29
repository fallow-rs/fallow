//! Run each section with its own analysis settings and report envelope.

use super::super::{
    config_baselines::{BaselineLoad, BaselineReaders, load_run_baselines},
    dead_code, duplication, run_health_in_run,
};
use super::{
    AnalysisOptions, EvidenceSource, InspectHost, InspectOptions, NormalizedTarget,
    ProgrammaticError, ProgrammaticResult, Section, Traces, Value, section_threads,
};
use crate::programmatic::{
    self, ComplexityFlags, ComplexityOptions, DeadCodeOptions, DeadCodeRetention,
    DuplicationOptions, SessionDeadCode, resolve_programmatic_analysis_context,
    run::{self, ProgrammaticEntry, ResolvedRun},
};
use fallow_output::{
    GateName, GateOutcome, GateOutcomes, SymbolReport, runtime_output::TraceExportTargetOutput,
};
use fallow_types::sourced::{Given, Origin};
use fallow_types::trace_chain::{DEFAULT_TRACE_DEPTH, SymbolChainQuery, TraceDirections};

fn resolve(
    analysis: &AnalysisOptions,
    entry: &ProgrammaticEntry,
    max_file_size: Option<u32>,
) -> ProgrammaticResult<ResolvedRun> {
    let mut inputs = run::run_inputs(analysis, entry, run::RouteSettings::default());
    inputs.max_file_size_mb = max_file_size.map(|value| Given {
        value,
        origin: Origin::ApiOption("max_file_size"),
    });
    run::resolve_run(&inputs).map_err(|error| run::programmatic_error(&error))
}

fn trace_json(output: impl serde::Serialize, id: Option<&str>) -> ProgrammaticResult<Value> {
    let mut value = fallow_output::serialize_trace_json_output(output, id)
        .map_err(|error| ProgrammaticError::new(error.to_string(), 2))?;
    fallow_output::wire::read_report(&mut value)
        .map_err(|error| ProgrammaticError::new(error, 2))?;
    Ok(value)
}

fn missing_file(file: &str) -> ProgrammaticError {
    ProgrammaticError::new(format!("file '{file}' not found in module graph"), 2)
        .with_code("FALLOW_TRACE_TARGET_NOT_FOUND")
        .with_context("trace_file")
}

/// A focused trace that uses the retained graph of the inspected project.
#[derive(Clone, Copy)]
pub enum FocusedTrace<'a> {
    /// Files that depend on the target file.
    Closure,
    /// Use sites of an export or member.
    Export(&'a str),
    /// Exact checker impact of an export or class method.
    SymbolImpact(&'a str),
}

fn inspect_session(
    run: &ResolvedRun,
    type_aware: &programmatic::TypeAwareOptions,
) -> ProgrammaticResult<programmatic::AnalysisSession> {
    let slot = run::runnable(run, fallow_config::PlannedAnalysis::DeadCode)?;
    let mut section = slot.config().type_aware.clone();
    section.enabled = type_aware.requested();
    section.require = type_aware.require;
    section.projects = type_aware
        .projects
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let session = slot.open_session_adjusted(crate::resolved_run::SessionAdjustments {
        type_aware: Some(section),
        flags: crate::resolved_run::SessionAdjustmentsFlags::APPLY_TYPE_AWARE_DEFAULTS,
        ..Default::default()
    });
    Ok(session)
}

/// Run one trace without collecting the other sections of an inspection.
pub fn run_focused_trace(
    analysis: &AnalysisOptions,
    file: &str,
    query: FocusedTrace<'_>,
    host: &dyn InspectHost,
) -> ProgrammaticResult<Value> {
    let context = resolve_programmatic_analysis_context(analysis)?;
    context.install(|| {
        context.ensure_not_cancelled("trace")?;
        let run = resolve(analysis, &ProgrammaticEntry::DeadCode, None)?;
        let session = match query {
            FocusedTrace::Closure => dead_code::load_dead_code_session(
                &dead_code::default_dead_code_options(analysis),
                &context,
                &run,
            )?,
            FocusedTrace::Export(_) | FocusedTrace::SymbolImpact(_) => {
                let options = super::super::type_aware_config::resolved_options(&run)?;
                dead_code::attach_cancellation(inspect_session(&run, &options)?, &context)
            }
        };
        programmatic::analysis_context::validate_workspace_selection(&context, &session)?;
        let artifacts = programmatic::run_dead_code(SessionDeadCode {
            session: &session,
            retention: DeadCodeRetention::Trace,
        })
        .map_err(|error| {
            dead_code::map_engine_error(
                &error,
                "trace analysis failed",
                "FALLOW_TRACE_FAILED",
                "inspect",
            )
        })?;
        let graph = artifacts.graph.as_ref().ok_or_else(|| missing_file(file))?;
        let config = session.config();
        let root = session.root();
        let require = config.type_aware.require;
        let render = |report: SymbolReport<'_>| {
            let gates = report.gate_outcomes(require, analysis.gates.report_only);
            report.to_json(gates.as_ref(), analysis.explain, None)
        };
        match query {
            FocusedTrace::Closure => {
                let mut closure = crate::trace::trace_impact_closure(graph, root, file)
                    .ok_or_else(|| missing_file(file))?;
                closure.apply_provenance(&artifacts.trace_provenance);
                fallow_output::serialize_trace_json_output(closure, None)
            }
            FocusedTrace::Export(name) => {
                let output = ExportTrace {
                    graph,
                    config,
                    file,
                    name,
                    host,
                }
                .collect(&artifacts.trace_provenance, config.type_aware.enabled)?;
                render(match &output {
                    TraceExportTargetOutput::Export(trace) => SymbolReport::Export(trace),
                    TraceExportTargetOutput::Member(trace) => SymbolReport::Member(trace),
                })
            }
            FocusedTrace::SymbolImpact(name) => {
                let symbol = if let Some(symbol) =
                    crate::trace::semantic_symbol_for_export(graph, root, file, name)
                {
                    symbol
                } else if let Some((owner, method)) = name.split_once('.') {
                    crate::trace::semantic_symbol_for_exact_class_method(
                        graph, root, file, owner, method,
                    )
                    .map_err(|error| ProgrammaticError::new(error.to_string(), 2))?
                } else {
                    return Err(ProgrammaticError::new(
                        format!("export or class method '{name}' not found in '{file}'"),
                        2,
                    ));
                };
                render(SymbolReport::Impact(&host.impact(config, symbol)?))
            }
        }
        .map_err(|error| ProgrammaticError::new(error.to_string(), 2))
    })
}

/// The file trace, export trace and impact closure use the same graph.
pub(super) fn trace_target(
    opts: &InspectOptions<'_>,
    target: &NormalizedTarget,
    host: &dyn InspectHost,
) -> ProgrammaticResult<(Traces, usize, programmatic::AnalysisSession)> {
    let analysis = &opts.analysis;
    let context = resolve_programmatic_analysis_context(analysis)?;
    let threads = section_threads(context.threads());
    let (traces, session) = context.install(|| {
        // Subreports must not send their diagnostics to the outer command.
        let _quiet = tracing::dispatcher::set_default(&tracing::Dispatch::none());
        context.ensure_not_cancelled("inspect")?;
        let run = resolve(analysis, &ProgrammaticEntry::DeadCode, opts.max_file_size)?;
        let type_aware = super::super::type_aware_config::resolved_options(&run)?;
        let session = inspect_session(&run, &type_aware)?;
        let session = dead_code::attach_cancellation(session, &context);
        programmatic::analysis_context::validate_workspace_selection(&context, &session)?;
        let artifacts = programmatic::run_dead_code(SessionDeadCode {
            session: &session,
            retention: DeadCodeRetention::Trace,
        })
        .map_err(|error| {
            dead_code::map_engine_error(
                &error,
                "trace analysis failed",
                "FALLOW_TRACE_FAILED",
                "inspect",
            )
        })?;
        let graph = artifacts.graph.as_ref().ok_or_else(|| {
            ProgrammaticError::new("trace requires a retained module graph", 2)
                .with_code("FALLOW_TRACE_GRAPH_UNAVAILABLE")
        })?;
        let root = session.root();
        let file = &target.file;
        let mut trace =
            crate::trace::trace_file(graph, root, file).ok_or_else(|| missing_file(file))?;
        let provenance = &artifacts.trace_provenance;
        trace.apply_provenance(provenance);
        let file_trace = trace_json(trace, opts.analysis_run_id)?;
        let export = target
            .export_name
            .as_deref()
            .map(|name| {
                let query = ExportTrace {
                    graph,
                    config: session.config(),
                    file,
                    name,
                    host,
                };
                query.inspect(provenance, &type_aware, opts.analysis_run_id)
            })
            .transpose()?;
        let impact = crate::trace::trace_impact_closure(graph, root, file)
            .ok_or_else(|| missing_file(file))
            .and_then(|mut closure| {
                closure.apply_provenance(provenance);
                trace_json(closure, opts.analysis_run_id)
            })
            .map_err(|error| error.message);
        Ok::<_, ProgrammaticError>((
            Traces {
                type_aware,
                file: file_trace,
                export,
                impact,
                churn_cache_dir: opts
                    .include_churn
                    .then(|| session.config().cache_dir.clone()),
            },
            session,
        ))
    })?;
    Ok((traces, threads, session))
}

pub(super) struct SectionData {
    pub value: Value,
    pub gates: GateOutcomes,
    pub warning: Option<String>,
}

impl SectionData {
    pub(super) const fn plain(value: Value) -> Self {
        Self {
            value,
            gates: GateOutcomes::new(),
            warning: None,
        }
    }
}

pub(super) struct DeadCodeSection {
    pub section: fallow_output::InspectEvidenceSection,
    pub gates: GateOutcomes,
}

pub(super) fn dead_code_section(
    source: &dyn EvidenceSource,
) -> ProgrammaticResult<DeadCodeSection> {
    use fallow_output::{InspectEvidenceScope::File, InspectEvidenceSection, InspectSectionStatus};
    let result =
        std::thread::scope(|scope| scope.spawn(|| source.section(Section::DeadCode)).join());
    let error = match result {
        Ok(Ok(data)) => {
            let mut section = InspectEvidenceSection::ok(File, data.value);
            if let Some(message) = data.warning {
                section.status = InspectSectionStatus::Unavailable;
                section.message = Some(message);
            }
            return Ok(DeadCodeSection {
                section,
                gates: data.gates,
            });
        }
        Ok(Err(error))
            if matches!(
                error.code.as_deref(),
                Some("FALLOW_TYPE_AWARE_FAILED" | super::super::gates::semantic::SIDECAR_NOT_FOUND)
            ) =>
        {
            return Err(companion_error(&error.message));
        }
        Ok(Err(error)) => error.message,
        Err(_) => "inspect evidence worker panicked".to_owned(),
    };
    Ok(DeadCodeSection {
        section: InspectEvidenceSection::error(File, error),
        gates: GateOutcomes::new(),
    })
}

pub(super) fn gates(
    settings: &programmatic::TypeAwareOptions,
    evidence: &fallow_output::InspectEvidence,
    meta: Option<&fallow_types::envelope::TypeAwareMeta>,
    mut gates: GateOutcomes,
    report_only: bool,
) -> Option<fallow_output::GateOutcomes> {
    // A symbol can be incomplete even when the file query succeeded.
    // Only the dead-code analysis knows whether it lowered finding severities.
    if settings.requested()
        && settings.require == fallow_config::TypeAwareRequire::Complete
        && (gates.get(&GateName::TypeAwareRequire).is_none()
            || super::inspect_semantic_incomplete(evidence)
            || super::super::gates::required_type_aware_incomplete(meta))
    {
        gates.insert(
            GateName::TypeAwareRequire,
            GateOutcome::new(fallow_output::GateStatus::Fail, !report_only),
        );
    }
    gates.into_option()
}

pub(super) fn companion_error(message: &str) -> ProgrammaticError {
    let detail = message
        .strip_prefix("Type-aware trace failed: ")
        .unwrap_or(message);
    ProgrammaticError::new(format!("Type-aware analysis failed: {detail}"), 2)
        .with_code("FALLOW_TYPE_AWARE_FAILED")
        .with_context("inspect")
}

struct ExportTrace<'a> {
    graph: &'a crate::module_graph::RetainedModuleGraph,
    config: &'a fallow_config::ResolvedConfig,
    file: &'a str,
    name: &'a str,
    host: &'a dyn InspectHost,
}

impl ExportTrace<'_> {
    fn inspect(
        &self,
        provenance: &crate::trace::TraceProvenance,
        settings: &programmatic::TypeAwareOptions,
        run_id: Option<&str>,
    ) -> ProgrammaticResult<fallow_output::InspectEvidenceSection> {
        use fallow_output::{
            InspectEvidenceScope::Symbol, InspectEvidenceSection, InspectSectionStatus,
        };
        match self.collect(provenance, settings.requested()) {
            Ok(output) => Ok(InspectEvidenceSection::ok(
                Symbol,
                trace_json(output, run_id)?,
            )),
            Err(error) if error.context.as_deref() == Some("inspect.trace_export") => {
                if settings.require == fallow_config::TypeAwareRequire::Complete {
                    return Err(companion_error(&error.message));
                }
                let syntactic = self.collect(provenance, false)?;
                Ok(InspectEvidenceSection {
                    status: InspectSectionStatus::Unavailable,
                    scope: Symbol,
                    message: Some(error.message),
                    data: Some(trace_json(syntactic, run_id)?),
                })
            }
            Err(error) => Err(error),
        }
    }

    fn collect(
        &self,
        provenance: &crate::trace::TraceProvenance,
        semantic: bool,
    ) -> ProgrammaticResult<TraceExportTargetOutput> {
        let root = &self.config.root;
        if let Some(mut trace) = crate::trace::trace_export(self.graph, root, self.file, self.name)
        {
            trace.apply_provenance(provenance);
            if semantic {
                let symbol = crate::trace::semantic_symbol_for_export(
                    self.graph, root, self.file, self.name,
                );
                trace.semantic = Some(self.semantic(symbol, trace.file_reachable)?);
                crate::trace::credit_semantic_export_use(self.graph, root, &mut trace);
            }
            return Ok(TraceExportTargetOutput::Export(trace));
        }
        if let Some(mut trace) =
            crate::trace::trace_class_member(self.graph, root, self.file, self.name)
        {
            trace.apply_provenance(provenance);
            if semantic {
                let symbol = crate::trace::semantic_symbol_for_class_member(
                    self.graph, root, self.file, self.name,
                );
                trace.semantic = Some(self.semantic(symbol, trace.owner_file_reachable)?);
            }
            return Ok(TraceExportTargetOutput::Member(trace));
        }
        Err(ProgrammaticError::new(
            format!(
                "export or member '{}' not found in '{}'",
                self.name, self.file
            ),
            2,
        )
        .with_code("FALLOW_TRACE_TARGET_NOT_FOUND")
        .with_context("trace_export"))
    }

    fn semantic(
        &self,
        symbol: Option<fallow_types::semantic::SemanticSymbol>,
        reachable: bool,
    ) -> ProgrammaticResult<fallow_types::semantic::SemanticSymbolTrace> {
        let symbol = symbol.ok_or_else(|| {
            ProgrammaticError::new(
                format!(
                    "could not resolve semantic identity for '{}:{}'",
                    self.file, self.name
                ),
                2,
            )
        })?;
        let mut trace = self.host.trace(self.config, symbol)?;
        crate::trace::reconcile_semantic_trace_reachability(
            self.graph,
            &self.config.root,
            reachable,
            &mut trace,
        );
        Ok(trace)
    }
}

pub(super) struct Analyses<'a> {
    pub opts: &'a InspectOptions<'a>,
    pub target: &'a NormalizedTarget,
    pub traces: Traces,
    pub threads: usize,
}

impl EvidenceSource for Analyses<'_> {
    fn traces(&self) -> &Traces {
        &self.traces
    }

    fn section(&self, section: Section) -> ProgrammaticResult<SectionData> {
        let mut analysis = self.opts.analysis.clone();
        analysis.threads = Some(self.threads);
        let mut data = match section {
            Section::Security => {
                analysis.production_override = None;
                analysis.production = false;
                SectionData::plain(self.security(analysis)?)
            }
            Section::SymbolChain => {
                return self.symbol_chain(&analysis).map(SectionData::plain);
            }
            _ => self.analyze(analysis, section)?,
        };
        fallow_output::wire::read_report(&mut data.value)
            .map_err(|msg| ProgrammaticError::new(msg, 2))?;
        Ok(data)
    }
}

impl Analyses<'_> {
    fn security(&self, analysis: AnalysisOptions) -> ProgrammaticResult<Value> {
        use programmatic::{
            SecurityOptions, security::run_security, serialize_security_programmatic_json,
        };
        let result = run_security(&SecurityOptions {
            analysis,
            max_file_size_mb: self.opts.max_file_size,
            file: vec![self.target.file.clone().into()],
            ..Default::default()
        })?;
        serialize_security_programmatic_json(result, self.opts.analysis_run_id)
    }

    fn analyze(
        &self,
        analysis: AnalysisOptions,
        section: Section,
    ) -> ProgrammaticResult<SectionData> {
        let entry = match section {
            Section::DeadCode => ProgrammaticEntry::DeadCode,
            Section::Duplication => ProgrammaticEntry::Duplication,
            Section::Complexity => ProgrammaticEntry::Health,
            _ => unreachable!(),
        };
        let context = resolve_programmatic_analysis_context(&analysis)?;
        let run = resolve(&analysis, &entry, self.opts.max_file_size)?;
        load_run_baselines(
            &context,
            run.config(),
            BaselineLoad {
                readers: BaselineReaders {
                    dead_code: section == Section::DeadCode,
                    duplication: section == Section::Duplication,
                    health: section == Section::Complexity,
                },
                explicit_dead_code: None,
            },
        )?;
        match section {
            Section::DeadCode => {
                let mut options = DeadCodeOptions {
                    analysis,
                    files: vec![self.target.file.clone().into()],
                    ..Default::default()
                };
                options
                    .analysis
                    .type_aware
                    .clone_from(&self.traces.type_aware);
                let mut output = dead_code::run_dead_code_in_context(&options, &context, &run)?;
                output.telemetry_analysis_run_id = self.opts.analysis_run_id.map(str::to_owned);
                let meta = output
                    .output
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.type_aware.as_ref());
                let mut gates = GateOutcomes::new();
                if let Some(outcomes) = &output.output.gate_outcomes {
                    for name in [
                        GateName::TypeAwareRequire,
                        GateName::TypeAwareFallback,
                        GateName::TypeAwareUnresolvedTypes,
                    ] {
                        gates.insert_if(name, outcomes.get(&name).cloned());
                    }
                }
                let warning = meta
                    .filter(|meta| !meta.executed)
                    .and_then(|meta| meta.warnings.first())
                    .cloned();
                Ok(SectionData {
                    value: programmatic::serialize_dead_code_programmatic_json(output)?,
                    gates,
                    warning,
                })
            }
            Section::Duplication => {
                let options = DuplicationOptions {
                    analysis,
                    ..Default::default()
                };
                let output = duplication::run_duplication_in_context(&options, &context, &run)?;
                programmatic::serialize_duplication_programmatic_json(output)
                    .map(SectionData::plain)
            }
            Section::Complexity => {
                let options = ComplexityOptions {
                    analysis,
                    flags: ComplexityFlags::COMPLEXITY,
                    ..Default::default()
                };
                let output = run_health_in_run(&options, &context, &run, None)?;
                programmatic::serialize_health_programmatic_json(output).map(SectionData::plain)
            }
            _ => unreachable!(),
        }
    }

    fn symbol_chain(&self, analysis: &AnalysisOptions) -> ProgrammaticResult<Value> {
        let context = resolve_programmatic_analysis_context(analysis)?;
        context.install(|| {
            let run = resolve(
                analysis,
                &ProgrammaticEntry::TraceChain,
                self.opts.max_file_size,
            )?;
            let session =
                run::runnable(&run, fallow_config::PlannedAnalysis::DeadCode)?.open_session();
            let query = SymbolChainQuery {
                file: &self.target.file,
                symbol: self.target.export_name.as_deref().unwrap_or_default(),
                depth: DEFAULT_TRACE_DEPTH,
                directions: TraceDirections {
                    callers: true,
                    callees: true,
                },
            };
            let trace = crate::trace_chain::trace_symbol_chain_with_session(&session, query)
                .map_err(|error| ProgrammaticError::new(error.to_string(), 2))?
                .ok_or_else(|| missing_file(&self.target.file))?;
            trace_json(trace, self.opts.analysis_run_id)
        })
    }
}
