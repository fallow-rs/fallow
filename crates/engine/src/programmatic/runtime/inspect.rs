//! Collect file and symbol evidence in process.

use super::ProgrammaticResult;
use crate::programmatic::{
    AnalysisOptions, AnalysisSession, DeadCodeRetention, SessionDeadCode, run_dead_code,
};
use fallow_output::{
    InspectCloudEvidence, InspectEvidence, InspectEvidenceScope, InspectEvidenceSection,
    InspectFileIdentity, InspectIdentity, InspectSectionStatus, InspectSymbolIdentity,
    ProgrammaticError,
};
pub use fallow_output::{InspectOutput, InspectTargetDescriptor as InspectTarget};
use fallow_types::envelope::Meta;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
#[path = "inspect_benchmark.rs"]
mod benchmark;
#[path = "inspect_evidence.rs"]
mod evidence;
pub use benchmark::{
    InspectBenchmarkCorpus, benchmark_inspect_file_evidence_bundle_json,
    create_inspect_benchmark_corpus,
};
pub use evidence::{FocusedTrace, run_focused_trace};

/// Host services for evidence that needs a companion or a network client.
pub trait InspectHost: Sync {
    /// Trace one symbol when the project enables semantic traces.
    fn trace(
        &self,
        _config: &fallow_config::ResolvedConfig,
        _symbol: fallow_types::semantic::SemanticSymbol,
    ) -> ProgrammaticResult<fallow_types::semantic::SemanticSymbolTrace> {
        Err(
            ProgrammaticError::new("Type-aware analysis requires a semantic companion", 2)
                .with_code(crate::programmatic::run::TYPE_AWARE_CONFIG_UNSUPPORTED)
                .with_context("inspect.trace_export"),
        )
    }

    /// Ask the companion for the exact impact of one symbol.
    fn impact(
        &self,
        _config: &fallow_config::ResolvedConfig,
        _symbol: fallow_types::semantic::SemanticSymbol,
    ) -> ProgrammaticResult<fallow_types::semantic::SemanticSymbolImpact> {
        Err(ProgrammaticError::new(
            "Symbol impact requires a semantic companion.",
            2,
        ))
    }

    /// Collect the optional cloud section for a file.
    fn cloud(&self, _root: &Path, _file: &str) -> Option<InspectCloudEvidence> {
        None
    }

    /// Ask the companion for symbol evidence when the project enables it.
    fn semantic(
        &self,
        _session: &AnalysisSession,
        _file: &str,
        _export_name: &str,
    ) -> InspectSemanticEvidence {
        InspectSemanticEvidence::default()
    }
}

/// A file or symbol inspection. Optional sections are off by default.
pub struct InspectOptions<'a> {
    /// Shared project settings.
    pub analysis: AnalysisOptions,
    /// File or exported symbol to inspect.
    pub target: InspectTarget,
    /// File size limit in MiB for each analysis.
    pub max_file_size: Option<u32>,
    /// Include the Git history of the target. The run settings choose the
    /// cache folder.
    pub include_churn: bool,
    /// Include callers and callees for a symbol.
    pub symbol_chain: bool,
    /// Request cloud evidence for a file.
    pub cloud: bool,
    /// Host telemetry for the trace, security and dead-code reports.
    pub analysis_run_id: Option<&'a str>,
}

/// The inspection report and its completeness verdict before host exit policy.
#[derive(Debug)]
pub struct InspectRun {
    /// Evidence and warnings for the selected target.
    pub output: InspectOutput,
    /// Required type-aware evidence is incomplete.
    pub completeness_failed: bool,
}

/// Inspect one target. Required traces must succeed. Optional failures stay
/// in their own evidence sections.
///
/// # Errors
///
/// Returns an input or analysis error if the required target cannot be traced.
pub fn run_inspect(
    opts: &InspectOptions<'_>,
    host: &dyn InspectHost,
) -> ProgrammaticResult<InspectRun> {
    let root = crate::programmatic::context::resolve_analysis_root(opts.analysis.root.as_deref())?;
    let target = NormalizedTarget::new(&root, &opts.target).map_err(|message| {
        ProgrammaticError::new(message, 2)
            .with_code("FALLOW_INVALID_INSPECT_TARGET")
            .with_context("inspect.target")
    })?;
    let (traces, threads, session) = evidence::trace_target(opts, &target, host)?;
    let mut semantic = target
        .export_name
        .as_deref()
        .map(|name| host.semantic(&session, &target.file, name))
        .unwrap_or_default();
    if let Some(error) = semantic.companion_error.take() {
        return Err(error);
    }
    let source = evidence::Analyses {
        opts,
        target: &target,
        threads,
        traces,
    };
    let output = build_inspect_bundle(&source, &target, opts, &root, host, semantic)?;
    Ok(InspectRun {
        completeness_failed: output
            .gate_outcomes
            .as_ref()
            .is_some_and(fallow_output::GateOutcomes::fails_run),
        output,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    DeadCode,
    Duplication,
    Complexity,
    Security,
    SymbolChain,
}

struct Traces {
    type_aware: crate::programmatic::TypeAwareOptions,
    file: Value,
    export: Option<InspectEvidenceSection>,
    impact: Result<Value, String>,
    /// Cache folder of the resolved run. None skips Git history.
    churn_cache_dir: Option<PathBuf>,
}

trait EvidenceSource: Sync {
    fn traces(&self) -> &Traces;
    fn section(&self, section: Section) -> ProgrammaticResult<evidence::SectionData>;
}
fn build_inspect_bundle(
    source: &dyn EvidenceSource,
    target: &NormalizedTarget,
    opts: &InspectOptions<'_>,
    root: &Path,
    host: &dyn InspectHost,
    semantic: InspectSemanticEvidence,
) -> ProgrammaticResult<InspectOutput> {
    let traces = source.traces();
    let identity = build_inspect_identity(
        target,
        &traces.file,
        traces
            .export
            .as_ref()
            .and_then(|section| section.data.as_ref()),
    );
    let mut warnings = Vec::new();
    if target.export_name.is_some() {
        warnings.push(
            "dead_code, duplication, complexity, and security evidence is file-scoped in v1; file:line symbol narrowing is a follow-up"
                .to_string(),
        );
    }

    let dead = evidence::dead_code_section(source)?;
    let (evidence, type_aware, semantic_warnings) = std::thread::scope(|scope| {
        let cloud = (opts.cloud && target.export_name.is_none())
            .then(|| scope.spawn(|| host.cloud(root, &target.file)));
        let (mut evidence, type_aware, warnings) =
            build_inspect_evidence(source, target, opts, root, semantic, dead.section);
        evidence.cloud = cloud.and_then(|handle| {
            handle.join().unwrap_or_else(|_| {
                Some(fallow_output::InspectCloudEvidence::status_only(
                    fallow_output::InspectCloudStatus::Unavailable,
                    "cloud evidence worker panicked".to_owned(),
                    None,
                ))
            })
        });
        (evidence, type_aware, warnings)
    });
    warnings.extend(semantic_warnings);
    push_inspect_warnings(&mut warnings, &evidence);

    let gate_outcomes = evidence::gates(
        &traces.type_aware,
        &evidence,
        type_aware.as_ref(),
        dead.gates,
        opts.analysis.gates.report_only,
    );
    Ok(InspectOutput {
        gate_outcomes,
        target: target.target_descriptor(),
        identity,
        evidence,
        warnings,
        meta: type_aware.map(|type_aware| Meta {
            type_aware: Some(type_aware),
            ..Meta::default()
        }),
    })
}

fn build_inspect_evidence(
    source: &dyn EvidenceSource,
    target: &NormalizedTarget,
    opts: &InspectOptions<'_>,
    root: &Path,
    semantic: InspectSemanticEvidence,
    dead_code: InspectEvidenceSection,
) -> (
    InspectEvidence,
    Option<fallow_types::envelope::TypeAwareMeta>,
    Vec<String>,
) {
    let sections = collect_sections(source, target, opts, root);
    let trace_file = &source.traces().file;
    let trace_export = source.traces().export.clone();
    let evidence = InspectEvidence {
        trace_file: InspectEvidenceSection::ok(InspectEvidenceScope::File, trace_file.clone()),
        trace_export,
        dead_code,
        duplication: sections.duplication,
        complexity: sections.complexity,
        security: sections.security,
        impact_closure: sections.impact_closure,
        churn: sections.churn,
        symbol_chain: (opts.symbol_chain && target.export_name.is_some()).then(|| {
            optional_section(
                source,
                Section::SymbolChain,
                InspectEvidenceScope::Symbol,
                &target.file,
            )
        }),
        semantic_trace: semantic.semantic_trace,
        api_surface: semantic.api_surface,
        symbol_impact: semantic.symbol_impact,
        targeted_tests: semantic.targeted_tests,
        cloud: None,
    };
    (evidence, semantic.type_aware, semantic.warnings)
}

fn collect_sections(
    source: &dyn EvidenceSource,
    target: &NormalizedTarget,
    opts: &InspectOptions<'_>,
    root: &Path,
) -> FileEvidence {
    let file = &target.file;
    std::thread::scope(|scope| {
        let run = |kind, level| scope.spawn(move || optional_section(source, kind, level, file));
        // Discovery replaces the diagnostics for a root. Finish each report
        // that reads them before the next section starts discovery.
        let security = join_inspect_section(
            run(Section::Security, InspectEvidenceScope::File),
            InspectEvidenceScope::File,
        );
        let duplication = run(
            Section::Duplication,
            InspectEvidenceScope::ProjectFilteredToFile,
        );
        let complexity = run(
            Section::Complexity,
            InspectEvidenceScope::ProjectFilteredToFile,
        );
        let churn = source.traces().churn_cache_dir.as_deref().map(|dir| {
            scope.spawn(move || {
                collect_target_churn_section(root, file, dir, opts.analysis.no_cache)
            })
        });
        join_file_evidence(
            duplication,
            complexity,
            security,
            &source.traces().impact,
            churn,
        )
    })
}

fn optional_section(
    source: &dyn EvidenceSource,
    section: Section,
    scope: InspectEvidenceScope,
    file: &str,
) -> InspectEvidenceSection {
    match source.section(section) {
        Ok(evidence::SectionData { value, .. }) => InspectEvidenceSection::ok(
            scope,
            match section {
                Section::Duplication => filter_path_array(&value, file, "clone_groups"),
                Section::Complexity => filter_path_array(&value, file, "findings"),
                _ => value,
            },
        ),
        Err(error) => InspectEvidenceSection::error(scope, error.message),
    }
}
fn collect_target_churn_section(
    root: &Path,
    target_file: &str,
    cache_dir: &Path,
    no_cache: bool,
) -> InspectEvidenceSection {
    let options = crate::health::TargetChurnOptions {
        root,
        target: Path::new(target_file),
        cache_dir: cache_dir.to_path_buf(),
        no_cache,
        since: None,
        min_commits: None,
    };
    churn_section_from_result(target_file, crate::health::analyze_target_churn(&options))
}

/// Results of one symbol query to the semantic companion.
pub struct InspectSymbol {
    /// References to this symbol.
    pub trace: fallow_types::semantic::SemanticSymbolTrace,
    /// Public API and private leaks.
    pub api_surface: fallow_types::semantic::ApiSurfaceResult,
    /// Affected files and tests.
    pub impact: fallow_types::semantic::SemanticSymbolImpact,
    /// Query completeness and identity.
    pub meta: fallow_types::envelope::TypeAwareMeta,
    /// Warnings from the companion.
    pub warnings: Vec<String>,
}

/// Resolve an exact symbol and collect its semantic sections in one request.
#[must_use]
pub fn inspect_symbol(
    session: &AnalysisSession,
    file: &str,
    export_name: &str,
    inspect: impl FnOnce(
        fallow_types::semantic::SemanticSymbol,
        &[PathBuf],
    ) -> Result<InspectSymbol, String>,
) -> InspectSemanticEvidence {
    let config = session.config();
    let analysis = match run_dead_code(SessionDeadCode {
        session,
        retention: DeadCodeRetention::Trace,
    }) {
        Ok(analysis) => analysis,
        Err(error) => {
            return semantic_error_sections(
                &format!("analysis failed: {error}"),
                Some(config.type_aware.require.into()),
            );
        }
    };
    let Some(graph) = analysis.graph.as_ref() else {
        return semantic_error_sections(
            "semantic inspect graph was unavailable",
            Some(config.type_aware.require.into()),
        );
    };
    let Some(symbol) =
        crate::trace::semantic_symbol_for_export(graph, &config.root, file, export_name)
    else {
        return semantic_error_sections(
            "could not resolve the exact exported symbol",
            Some(config.type_aware.require.into()),
        );
    };
    let entry_points =
        crate::programmatic::public_api_entry_paths_for_graph(graph, config, session.workspaces());

    let outcome = match inspect(symbol, &entry_points) {
        Ok(outcome) => outcome,
        Err(error) => {
            let mut failed =
                semantic_error_sections(&error, Some(config.type_aware.require.into()));
            if config.type_aware.require == fallow_config::TypeAwareRequire::Complete {
                failed.companion_error = Some(evidence::companion_error(&error));
            }
            return failed;
        }
    };
    semantic_sections(outcome, config.type_aware.require)
}

fn semantic_sections(
    outcome: InspectSymbol,
    require: fallow_config::TypeAwareRequire,
) -> InspectSemanticEvidence {
    let trace = InspectEvidenceSection::semantic(
        InspectEvidenceScope::Symbol,
        outcome.trace.status,
        serde_json::to_value(&outcome.trace).unwrap_or(Value::Null),
    );
    let api_surface = InspectEvidenceSection::semantic(
        InspectEvidenceScope::Symbol,
        outcome.api_surface.status,
        serde_json::to_value(&outcome.api_surface).unwrap_or(Value::Null),
    );
    let impact_value = serde_json::to_value(&outcome.impact).unwrap_or(Value::Null);
    let impact = InspectEvidenceSection::semantic(
        InspectEvidenceScope::Symbol,
        outcome.impact.status,
        impact_value.clone(),
    );
    let targeted_tests = InspectEvidenceSection::semantic(
        InspectEvidenceScope::Symbol,
        outcome.impact.status,
        json!({
            "tests": impact_value.get("targeted_tests").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
            "total_test_count": impact_value.get("total_targeted_test_count").cloned().unwrap_or_else(|| Value::from(0)),
            "confidence": impact_value.get("confidence").cloned(),
            "status": impact_value.get("status").cloned(),
            "identity": impact_value.get("identity").cloned(),
        }),
    );

    let mut type_aware_meta = outcome.meta;
    type_aware_meta.required_completeness = Some(require.into());
    InspectSemanticEvidence {
        companion_error: None,
        semantic_trace: Some(trace),
        api_surface: Some(api_surface),
        symbol_impact: Some(impact),
        targeted_tests: Some(targeted_tests),
        type_aware: Some(type_aware_meta),
        warnings: outcome.warnings,
    }
}

#[derive(Debug)]
struct NormalizedTarget {
    file: String,
    export_name: Option<String>,
}

impl NormalizedTarget {
    fn new(root: &Path, target: &InspectTarget) -> Result<Self, String> {
        match target {
            InspectTarget::File { file } => {
                require_non_empty("file", file)?;
                let file = normalize_target_file(root, file)?;
                Ok(Self {
                    file,
                    export_name: None,
                })
            }
            InspectTarget::Symbol { file, export_name } => {
                require_non_empty("symbol file", file)?;
                require_non_empty("symbol export", export_name)?;
                let file = normalize_target_file(root, file)?;
                Ok(Self {
                    file,
                    export_name: Some(export_name.clone()),
                })
            }
        }
    }

    fn target_descriptor(&self) -> InspectTarget {
        match self.export_name.as_deref() {
            Some(export_name) => InspectTarget::Symbol {
                file: self.file.clone(),
                export_name: export_name.to_string(),
            },
            None => InspectTarget::File {
                file: self.file.clone(),
            },
        }
    }
}

fn inspect_semantic_incomplete(evidence: &InspectEvidence) -> bool {
    [
        evidence.semantic_trace.as_ref(),
        evidence.api_surface.as_ref(),
        evidence.symbol_impact.as_ref(),
    ]
    .into_iter()
    .flatten()
    .any(|section| {
        section.status != InspectSectionStatus::Ok
            || section
                .data
                .as_ref()
                .and_then(|value| value.get("status"))
                .and_then(Value::as_str)
                .is_some_and(|status| status != "complete")
    })
}

/// Optional semantic sections with their completeness metadata.
#[derive(Default)]
pub struct InspectSemanticEvidence {
    companion_error: Option<ProgrammaticError>,
    semantic_trace: Option<InspectEvidenceSection>,
    api_surface: Option<InspectEvidenceSection>,
    symbol_impact: Option<InspectEvidenceSection>,
    targeted_tests: Option<InspectEvidenceSection>,
    type_aware: Option<fallow_types::envelope::TypeAwareMeta>,
    warnings: Vec<String>,
}

/// Keep the completeness requirement when a symbol query fails.
#[must_use]
pub fn semantic_error_sections(
    message: &str,
    required_completeness: Option<fallow_types::semantic::SemanticCompletenessRequirement>,
) -> InspectSemanticEvidence {
    let section =
        || InspectEvidenceSection::error(InspectEvidenceScope::Symbol, message.to_string());
    InspectSemanticEvidence {
        companion_error: None,
        semantic_trace: Some(section()),
        api_surface: Some(section()),
        symbol_impact: Some(section()),
        targeted_tests: Some(section()),
        type_aware: Some(fallow_types::envelope::TypeAwareMeta {
            required_completeness,
            ..Default::default()
        }),
        warnings: Vec::new(),
    }
}

struct FileEvidence {
    duplication: InspectEvidenceSection,
    complexity: InspectEvidenceSection,
    security: InspectEvidenceSection,
    impact_closure: InspectEvidenceSection,
    churn: Option<InspectEvidenceSection>,
}

const fn section_threads(parent_threads: usize) -> usize {
    let threads = parent_threads / 4;
    if threads == 0 { 1 } else { threads }
}

fn join_file_evidence(
    duplication: std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>,
    complexity: std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>,
    security: InspectEvidenceSection,
    impact_closure: &Result<Value, String>,
    churn: Option<std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>>,
) -> FileEvidence {
    FileEvidence {
        duplication: join_inspect_section(duplication, InspectEvidenceScope::ProjectFilteredToFile),
        complexity: join_inspect_section(complexity, InspectEvidenceScope::ProjectFilteredToFile),
        security,
        impact_closure: match impact_closure {
            Ok(value) => InspectEvidenceSection::ok(
                InspectEvidenceScope::ProjectFilteredToFile,
                value.clone(),
            ),
            Err(message) => InspectEvidenceSection::error(
                InspectEvidenceScope::ProjectFilteredToFile,
                message.clone(),
            ),
        },
        churn: join_optional_inspect_section(churn, InspectEvidenceScope::ProjectFilteredToFile),
    }
}

fn join_optional_inspect_section(
    handle: Option<std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>>,
    scope: InspectEvidenceScope,
) -> Option<InspectEvidenceSection> {
    handle.map(|handle| join_inspect_section(handle, scope))
}

fn join_inspect_section(
    handle: std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>,
    scope: InspectEvidenceScope,
) -> InspectEvidenceSection {
    match handle.join() {
        Ok(section) => section,
        Err(_) => {
            InspectEvidenceSection::error(scope, "inspect evidence worker panicked".to_string())
        }
    }
}

fn churn_section_from_result(
    target_file: &str,
    result: Result<crate::health::TargetChurnOutcome, String>,
) -> InspectEvidenceSection {
    let scope = InspectEvidenceScope::ProjectFilteredToFile;
    match result {
        Ok(crate::health::TargetChurnOutcome::Found(evidence)) => InspectEvidenceSection::ok(
            scope,
            json!({
                "file": target_file,
                "matched_count": 1,
                "commits": evidence.file.commits,
                "weighted_commits": evidence.file.weighted_commits,
                "lines_added": evidence.file.lines_added,
                "lines_deleted": evidence.file.lines_deleted,
                "trend": evidence.file.trend,
                "window": evidence.since.display,
                "minimum_commits": evidence.min_commits,
                "shallow_clone": evidence.shallow_clone,
            }),
        ),
        Ok(crate::health::TargetChurnOutcome::NoQualifyingChurn {
            observed_commits,
            since,
            min_commits,
            shallow_clone,
        }) => InspectEvidenceSection::ok(
            scope,
            json!({
                "file": target_file,
                "matched_count": 0,
                "observed_commits": observed_commits,
                "window": since.display,
                "minimum_commits": min_commits,
                "shallow_clone": shallow_clone,
            }),
        ),
        Ok(crate::health::TargetChurnOutcome::Unavailable { message }) => {
            InspectEvidenceSection::unavailable(scope, message)
        }
        Err(message) => InspectEvidenceSection::error(scope, message),
    }
}

/// Derive the identity summary from the trace evidence (symbol when an export
/// trace is present, file otherwise).
fn build_inspect_identity(
    target: &NormalizedTarget,
    trace_file: &Value,
    trace_export: Option<&Value>,
) -> InspectIdentity {
    match trace_export {
        Some(export) => InspectIdentity::Symbol(InspectSymbolIdentity {
            file: target.file.clone(),
            export_name: target.export_name.clone().unwrap_or_default(),
            file_reachable: export.get("file_reachable").cloned(),
            is_entry_point: export.get("is_entry_point").cloned(),
            is_used: export.get("is_used").cloned(),
            reason: export.get("reason").cloned(),
        }),
        None => InspectIdentity::File(InspectFileIdentity {
            file: target.file.clone(),
            is_reachable: trace_file.get("is_reachable").cloned(),
            is_entry_point: trace_file.get("is_entry_point").cloned(),
            export_count: trace_file
                .get("exports")
                .and_then(Value::as_array)
                .map(Vec::len),
            import_count: trace_file
                .get("imports_from")
                .and_then(Value::as_array)
                .map(Vec::len),
            imported_by_count: trace_file
                .get("imported_by")
                .and_then(Value::as_array)
                .map(Vec::len),
        }),
    }
}

fn filter_path_array(value: &Value, file: &str, key: &str) -> Value {
    let matched = value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| value_mentions_file(item, file))
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let matched_count = matched.len();

    json!({
        key: matched,
        "matched_count": matched_count,
        "summary": value.get("summary").cloned(),
        "stats": value.get("stats").cloned(),
    })
}

fn value_mentions_file(value: &Value, file: &str) -> bool {
    match value {
        Value::String(s) => path_eq(s, file),
        Value::Array(items) => items.iter().any(|item| value_mentions_file(item, file)),
        Value::Object(map) => map.values().any(|item| value_mentions_file(item, file)),
        _ => false,
    }
}

fn path_eq(left: &str, right: &str) -> bool {
    left.replace('\\', "/") == right.replace('\\', "/")
}

fn normalize_target_file(root: &Path, file: &str) -> Result<String, String> {
    let raw = file.trim();
    let normalized_raw = raw.replace('\\', "/");
    let path = Path::new(&normalized_raw);
    let relative = if path.is_absolute() {
        let absolute = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        absolute
            .strip_prefix(root)
            .map_err(|_| {
                format!(
                    "inspect target must be inside the project root: {}",
                    absolute.display()
                )
            })?
            .to_path_buf()
    } else {
        path.to_path_buf()
    };
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "inspect target must be a root-relative path inside the project: {raw}"
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err("inspect target file must not be empty".to_string());
    }
    Ok(parts.join("/"))
}

fn push_inspect_warnings(warnings: &mut Vec<String>, evidence: &InspectEvidence) {
    push_warning(warnings, "dead_code", &evidence.dead_code);
    push_warning(warnings, "duplication", &evidence.duplication);
    push_warning(warnings, "complexity", &evidence.complexity);
    push_warning(warnings, "security", &evidence.security);
    push_warning(warnings, "impact_closure", &evidence.impact_closure);
    if let Some(churn) = evidence.churn.as_ref() {
        push_warning(warnings, "churn", churn);
    }
}

fn push_warning(warnings: &mut Vec<String>, section: &str, evidence: &InspectEvidenceSection) {
    if !matches!(evidence.status, InspectSectionStatus::Ok)
        && let Some(message) = evidence.message.as_ref()
    {
        warnings.push(format!("{section} evidence unavailable: {message}"));
    }
}

fn require_non_empty(field: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    Ok(())
}

/// Serialize a completed inspection with the required-completeness verdict.
pub fn report(opts: &InspectOptions<'_>, host: &dyn InspectHost) -> ProgrammaticResult<Value> {
    let run = run_inspect(opts, host)?;
    fallow_output::serialize_inspect_json_output(run.output, opts.analysis_run_id)
        .map_err(|error| ProgrammaticError::new(error.to_string(), 2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    #[test]
    fn normalized_target_uses_root_relative_posix_path() {
        let root = std::env::current_dir().unwrap();
        let file = root
            .join("src")
            .join("api.ts")
            .to_string_lossy()
            .to_string();

        let target = NormalizedTarget::new(&root, &InspectTarget::File { file }).unwrap();

        assert_eq!(target.file, "src/api.ts");
    }

    #[test]
    fn normalized_target_rejects_parent_paths() {
        let root = PathBuf::from("/repo");
        let file = "../other.ts".to_string();

        let err = NormalizedTarget::new(&root, &InspectTarget::File { file }).unwrap_err();

        assert!(err.contains("inside the project"));
    }

    #[test]
    fn completeness_gate_uses_effective_metadata_requirement() {
        use crate::programmatic::gates::required_type_aware_incomplete;
        let mut meta = fallow_types::envelope::TypeAwareMeta {
            identity: Some(fallow_types::semantic::SemanticAnalysisIdentity {
                completeness: fallow_types::semantic::SemanticCompleteness::Complete,
                ..Default::default()
            }),
            required_completeness: Some(
                fallow_types::semantic::SemanticCompletenessRequirement::Complete,
            ),
            ..Default::default()
        };

        assert!(!required_type_aware_incomplete(Some(&meta)));
        meta.queries
            .push(fallow_types::semantic::SemanticQuerySummary {
                query_id: 0,
                capability: fallow_types::semantic::SemanticCapability::SymbolTrace,
                assertion: "exact symbol trace".to_string(),
                status: fallow_types::semantic::SemanticCompleteness::Partial,
                reason_code: None,
                total_evidence_count: 0,
                truncated: false,
                input_gaps: Vec::new(),
                omissions: Vec::new(),
                actions: Vec::new(),
            });
        assert!(required_type_aware_incomplete(Some(&meta)));
    }

    #[test]
    fn semantic_error_preserves_effective_completeness_policy() {
        let evidence = semantic_error_sections(
            "sidecar unavailable",
            Some(fallow_types::semantic::SemanticCompletenessRequirement::Complete),
        );

        assert!(crate::programmatic::gates::required_type_aware_incomplete(
            evidence.type_aware.as_ref()
        ));
        assert_eq!(
            evidence
                .semantic_trace
                .as_ref()
                .map(|section| section.status),
            Some(InspectSectionStatus::Error)
        );
    }

    #[test]
    fn section_threads_caps_optional_evidence_workers() {
        assert_eq!(section_threads(1), 1);
        assert_eq!(section_threads(4), 1);
        assert_eq!(section_threads(8), 2);
    }

    #[test]
    fn churn_section_distinguishes_no_history_unavailable_and_failure() {
        let since = crate::churn::parse_since("6m").unwrap();
        let no_history = churn_section_from_result(
            "src/api.ts",
            Ok(crate::health::TargetChurnOutcome::NoQualifyingChurn {
                observed_commits: Some(2),
                since,
                min_commits: 3,
                shallow_clone: false,
            }),
        );
        let unavailable = churn_section_from_result(
            "src/api.ts",
            Ok(crate::health::TargetChurnOutcome::Unavailable {
                message: "git repository unavailable".to_string(),
            }),
        );
        let failed =
            churn_section_from_result("src/api.ts", Err("git churn analysis failed".to_string()));

        assert_eq!(no_history.status, InspectSectionStatus::Ok);
        assert_eq!(no_history.data.unwrap()["matched_count"], 0);
        assert_eq!(unavailable.status, InspectSectionStatus::Unavailable);
        assert_eq!(failed.status, InspectSectionStatus::Error);
    }

    #[test]
    fn churn_worker_failure_remains_a_partial_evidence_section() {
        std::thread::scope(|scope| {
            let churn = scope
                .spawn(|| -> InspectEvidenceSection { panic!("simulated churn worker failure") });
            let section = join_optional_inspect_section(
                Some(churn),
                InspectEvidenceScope::ProjectFilteredToFile,
            )
            .expect("requested churn must retain a section");

            assert_eq!(section.status, InspectSectionStatus::Error);
            assert_eq!(
                section.message.as_deref(),
                Some("inspect evidence worker panicked")
            );
        });
    }
    struct Host {
        calls: std::sync::atomic::AtomicUsize,
    }

    impl InspectHost for Host {
        fn semantic(
            &self,
            _session: &AnalysisSession,
            _file: &str,
            _name: &str,
        ) -> InspectSemanticEvidence {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            semantic_error_sections("companion unavailable", None)
        }
    }

    #[test]
    fn required_traces_precede_optional_file_evidence() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"inspect","main":"index.js"}"#,
        )
        .unwrap();
        std::fs::write(root.join("index.js"), "export const value = 42;").unwrap();
        let host = Host {
            calls: std::sync::atomic::AtomicUsize::new(0),
        };
        let mut options = InspectOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_owned()),
                threads: Some(2),
                no_cache: true,
                production_override: Some(true),
                ..Default::default()
            },
            target: InspectTarget::Symbol {
                file: "index.js".to_owned(),
                export_name: "missing".to_owned(),
            },
            max_file_size: None,
            include_churn: false,
            cloud: false,
            symbol_chain: true,
            analysis_run_id: None,
        };
        let error = run_inspect(&options, &host).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("FALLOW_TRACE_TARGET_NOT_FOUND"));
        assert_eq!(host.calls.load(std::sync::atomic::Ordering::Relaxed), 0);
        options.target = InspectTarget::Symbol {
            file: "index.js".to_owned(),
            export_name: "value".to_owned(),
        };
        let result = run_inspect(&options, &host).unwrap();
        let evidence = &result.output.evidence;
        assert_eq!(host.calls.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(evidence.security.status, InspectSectionStatus::Ok);
        assert_eq!(
            evidence.semantic_trace.as_ref().unwrap().message.as_deref(),
            Some("companion unavailable")
        );
        assert_eq!(
            evidence.trace_export.as_ref().unwrap().status,
            InspectSectionStatus::Ok
        );
        assert!(evidence.symbol_chain.is_some());
        assert!(!result.completeness_failed);
    }
}
