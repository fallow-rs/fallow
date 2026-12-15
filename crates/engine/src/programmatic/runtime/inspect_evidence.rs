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
use fallow_output::{SymbolReport, runtime_output::TraceExportTargetOutput};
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
        let session = dead_code::load_dead_code_session(
            &dead_code::default_dead_code_options(analysis),
            &context,
            &run,
        )?;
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
        // The session config carries the project default. The run also knows
        // about an explicit completeness requirement from the caller.
        let require = match query {
            FocusedTrace::Closure => fallow_config::TypeAwareRequire::BestEffort,
            FocusedTrace::Export(_) if !config.type_aware.enabled => {
                fallow_config::TypeAwareRequire::BestEffort
            }
            _ => *run
                .type_aware()
                .map_err(|error| run::programmatic_error(&error))?
                .require
                .value(),
        };
        let render = |report: SymbolReport<'_>| {
            let gates = report.gate_outcomes(require, analysis.gates.report_only);
            report.to_json(gates.as_ref(), analysis.explain, None)
        };
        match query {
            FocusedTrace::Closure => fallow_output::serialize_trace_json_output(
                crate::trace::trace_impact_closure(graph, root, file)
                    .ok_or_else(|| missing_file(file))?,
                None,
            ),
            FocusedTrace::Export(name) => {
                let output = ExportTrace {
                    graph,
                    config,
                    file,
                    name,
                    host,
                }
                .collect(&artifacts.trace_provenance)?;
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
) -> ProgrammaticResult<(Traces, usize)> {
    let analysis = &opts.analysis;
    let context = resolve_programmatic_analysis_context(analysis)?;
    let threads = section_threads(context.threads());
    let traces = context.install(|| {
        // Subreports must not send their diagnostics to the outer command.
        let _quiet = tracing::dispatcher::set_default(&tracing::Dispatch::none());
        context.ensure_not_cancelled("inspect")?;
        let run = resolve(analysis, &ProgrammaticEntry::DeadCode, opts.max_file_size)?;
        let session = dead_code::load_dead_code_session(
            &dead_code::default_dead_code_options(analysis),
            &context,
            &run,
        )?;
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
        trace.sources = provenance.file_sources(&trace.file);
        trace.apply_plugin_credits(provenance);
        trace.apply_entry_script(provenance);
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
                let output = query.collect(provenance)?;
                trace_json(output, opts.analysis_run_id)
            })
            .transpose()?;
        let impact = crate::trace::trace_impact_closure(graph, root, file)
            .ok_or_else(|| missing_file(file))
            .and_then(|closure| trace_json(closure, opts.analysis_run_id))
            .map_err(|error| error.message);
        Ok::<_, ProgrammaticError>(Traces {
            file: file_trace,
            export,
            impact,
        })
    })?;
    Ok((traces, threads))
}

struct ExportTrace<'a> {
    graph: &'a crate::module_graph::RetainedModuleGraph,
    config: &'a fallow_config::ResolvedConfig,
    file: &'a str,
    name: &'a str,
    host: &'a dyn InspectHost,
}

impl ExportTrace<'_> {
    fn collect(
        &self,
        provenance: &crate::trace::TraceProvenance,
    ) -> ProgrammaticResult<TraceExportTargetOutput> {
        let root = &self.config.root;
        if let Some(mut trace) = crate::trace::trace_export(self.graph, root, self.file, self.name)
        {
            trace.apply_plugin_credits(provenance);
            trace.apply_signature_backing(provenance);
            if self.config.type_aware.enabled {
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
            if self.config.type_aware.enabled {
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

    fn section(&self, section: Section) -> Result<Value, String> {
        let mut analysis = self.opts.analysis.clone();
        analysis.threads = Some(self.threads);
        let mut value = match section {
            Section::Security => {
                analysis.production_override = None;
                analysis.production = false;
                self.security(analysis).map_err(|error| error.message)?
            }
            Section::SymbolChain => {
                return self.symbol_chain(&analysis).map_err(|error| error.message);
            }
            _ => self
                .analyze(analysis, section)
                .map_err(|error| error.message)?,
        };
        fallow_output::wire::read_report(&mut value)?;
        Ok(value)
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

    fn analyze(&self, analysis: AnalysisOptions, section: Section) -> ProgrammaticResult<Value> {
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
                let config = &run::runnable(&run, fallow_config::PlannedAnalysis::DeadCode)?
                    .config()
                    .type_aware;
                if config.enabled {
                    options.analysis.type_aware.enabled = Some(true);
                    options.analysis.type_aware.projects =
                        config.projects.iter().map(Into::into).collect();
                    options.analysis.type_aware.require = config.require;
                }
                let mut output = dead_code::run_dead_code_in_context(&options, &context, &run)?;
                output.telemetry_analysis_run_id = self.opts.analysis_run_id.map(str::to_owned);
                programmatic::serialize_dead_code_programmatic_json(output)
            }
            Section::Duplication => {
                let options = DuplicationOptions {
                    analysis,
                    ..Default::default()
                };
                let output = duplication::run_duplication_in_context(&options, &context, &run)?;
                programmatic::serialize_duplication_programmatic_json(output)
            }
            Section::Complexity => {
                let options = ComplexityOptions {
                    analysis,
                    flags: ComplexityFlags::COMPLEXITY,
                    ..Default::default()
                };
                let output = run_health_in_run(&options, &context, &run)?;
                programmatic::serialize_health_programmatic_json(output)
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
