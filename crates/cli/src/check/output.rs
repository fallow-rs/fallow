use crate::check::CheckFlags;
use std::io::BufWriter;
use std::process::ExitCode;

use fallow_config::{OutputFormat, ResolvedConfig};
use fallow_engine::module_graph::RetainedModuleGraph;
use fallow_output::SymbolReport;
use fallow_types::discover::DiscoveredFile;
use rustc_hash::FxHashSet;

use super::TraceOptions;
use crate::{error::emit_input_error, report};

/// What the plugin run knows beyond the graph, which a file or dependency trace
/// adds to its output.
pub(super) struct TraceFacts<'a> {
    /// Packages invoked from package.json scripts and CI configs.
    pub script_used_packages: &'a FxHashSet<String>,
    /// Which configs name which files and dependency names.
    pub provenance: &'a fallow_engine::trace::TraceProvenance,
    /// The workspaces of the project.
    pub workspaces: &'a [fallow_config::WorkspaceInfo],
    /// The findings of the analysis, which name the manifests that the
    /// unused-dependency check flags.
    pub results: &'a fallow_types::results::AnalysisResults,
    /// The configured `ignorePatterns`, so the dependency trace hides the same
    /// workspace manifests as the unused-dependency check.
    pub ignore_patterns: &'a fallow_config::IgnorePatternSet,
}

/// Handle `--trace`, `--trace-file`, and `--trace-dependency` early returns.
pub(super) fn handle_trace_output(
    graph: &RetainedModuleGraph,
    trace_opts: &TraceOptions,
    root: &std::path::Path,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
    facts: &TraceFacts<'_>,
) -> Option<ExitCode> {
    let request = TraceRequest {
        graph,
        trace_opts,
        root,
        output,
        json_style,
    };
    handle_trace_export(&request, facts.provenance)
        .or_else(|| handle_trace_file(&request, facts.provenance))
        .or_else(|| handle_trace_dependency(&request, facts))
        .or_else(|| handle_impact_closure_trace(graph, trace_opts, root, output, json_style))
}

/// Handle semantic trace and exact-symbol impact before the syntactic trace
/// fallback consumes the focused command.
#[expect(
    clippy::too_many_lines,
    reason = "the focused trace renderer preserves one shared output contract across formats"
)]
pub(super) fn handle_type_aware_trace_output(
    graph: &RetainedModuleGraph,
    opts: &super::CheckOptions<'_>,
    config: &ResolvedConfig,
    trace_provenance: &fallow_engine::trace::TraceProvenance,
) -> Option<ExitCode> {
    let (trace_opts, explain, json_style) = (
        opts.trace_opts,
        opts.flags.contains(CheckFlags::EXPLAIN),
        opts.json_style,
    );
    if !config.type_aware.enabled {
        return None;
    }
    let print =
        |report: SymbolReport<'_>| report::print_symbol_report(report, config, explain, json_style);
    let projects = config
        .type_aware
        .projects
        .iter()
        .map(std::path::PathBuf::from)
        .collect::<Vec<_>>();
    if let Some(trace_spec) = trace_opts.trace_export.as_ref() {
        let Some((file_path, export_name)) = parse_trace_spec(trace_spec) else {
            return Some(emit_input_error(
                "--trace requires FILE:EXPORT_NAME format (e.g., src/utils.ts:foo)",
                config.output,
            ));
        };
        if let Some(mut trace) =
            fallow_engine::trace::trace_export(graph, &config.root, file_path, export_name)
        {
            trace.apply_plugin_credits(trace_provenance);
            trace.apply_signature_backing(trace_provenance);
            let Some(symbol) = fallow_engine::trace::semantic_symbol_for_export(
                graph,
                &config.root,
                file_path,
                export_name,
            ) else {
                return Some(emit_input_error(
                    &format!("could not resolve semantic identity for '{trace_spec}'"),
                    config.output,
                ));
            };
            match fallow_type_aware::run_type_aware_symbol_trace(&config.root, &projects, symbol) {
                Ok(mut semantic) => {
                    fallow_engine::trace::reconcile_semantic_trace_reachability(
                        graph,
                        &config.root,
                        trace.file_reachable,
                        &mut semantic,
                    );
                    trace.semantic = Some(semantic);
                    fallow_engine::trace::credit_semantic_export_use(
                        graph,
                        &config.root,
                        &mut trace,
                    );
                    return Some(print(SymbolReport::Export(&trace)));
                }
                Err(error) => {
                    return Some(emit_input_error(
                        &format!("Type-aware trace failed: {error}"),
                        config.output,
                    ));
                }
            }
        }
        if let Some(mut trace) =
            fallow_engine::trace::trace_class_member(graph, &config.root, file_path, export_name)
        {
            let Some(symbol) = fallow_engine::trace::semantic_symbol_for_class_member(
                graph,
                &config.root,
                file_path,
                export_name,
            ) else {
                return Some(emit_input_error(
                    &format!("could not resolve semantic identity for '{trace_spec}'"),
                    config.output,
                ));
            };
            match fallow_type_aware::run_type_aware_symbol_trace(&config.root, &projects, symbol) {
                Ok(mut semantic) => {
                    fallow_engine::trace::reconcile_semantic_trace_reachability(
                        graph,
                        &config.root,
                        trace.owner_file_reachable,
                        &mut semantic,
                    );
                    trace.semantic = Some(semantic);
                    return Some(print(SymbolReport::Member(&trace)));
                }
                Err(error) => {
                    return Some(emit_input_error(
                        &format!("Type-aware trace failed: {error}"),
                        config.output,
                    ));
                }
            }
        }
        return Some(emit_input_error(
            &format!("export or member '{export_name}' not found in '{file_path}'"),
            config.output,
        ));
    }
    let impact_spec = trace_opts.symbol_impact.as_ref()?;
    let Some((file_path, target_name)) = parse_trace_spec(impact_spec) else {
        return Some(emit_input_error(
            "--symbol-impact requires FILE:EXPORT_NAME or FILE:CLASS.METHOD format",
            config.output,
        ));
    };
    let symbol = if let Some(symbol) = fallow_engine::trace::semantic_symbol_for_export(
        graph,
        &config.root,
        file_path,
        target_name,
    ) {
        symbol
    } else if let Some((owner_name, member_name)) = parse_class_method_target(target_name) {
        match fallow_engine::trace::semantic_symbol_for_exact_class_method(
            graph,
            &config.root,
            file_path,
            owner_name,
            member_name,
        ) {
            Ok(symbol) => symbol,
            Err(reason) => {
                return Some(emit_input_error(
                    &format!(
                        "class method '{target_name}' is unavailable for exact impact analysis: {reason}"
                    ),
                    config.output,
                ));
            }
        }
    } else {
        return Some(emit_input_error(
            &format!("export or class method '{target_name}' not found in '{file_path}'"),
            config.output,
        ));
    };
    match fallow_type_aware::run_type_aware_symbol_impact(&config.root, &projects, symbol) {
        Ok(impact) => Some(print(SymbolReport::Impact(&impact))),
        Err(error) => Some(emit_input_error(
            &format!("Type-aware symbol impact failed: {error}"),
            config.output,
        )),
    }
}

fn handle_trace_export(
    request: &TraceRequest<'_>,
    trace_provenance: &fallow_engine::trace::TraceProvenance,
) -> Option<ExitCode> {
    let TraceRequest {
        graph,
        trace_opts,
        root,
        output,
        json_style,
    } = *request;
    let trace_spec = trace_opts.trace_export.as_ref()?;
    let Some((file_path, export_name)) = parse_trace_spec(trace_spec) else {
        return Some(emit_input_error(
            "--trace requires FILE:EXPORT_NAME format (e.g., src/utils.ts:foo)",
            output,
        ));
    };
    if let Some(mut trace) = fallow_engine::trace::trace_export(graph, root, file_path, export_name)
    {
        trace.apply_plugin_credits(trace_provenance);
        trace.apply_signature_backing(trace_provenance);
        report::print_export_trace(&trace, output, json_style);
        return Some(ExitCode::SUCCESS);
    }
    // #1744: the name is not a top-level export. It may be a class / enum / store
    // MEMBER declared on one; fall back to a member trace so a class-member
    // finding can be debugged instead of erroring "export not found".
    if let Some(trace) =
        fallow_engine::trace::trace_class_member(graph, root, file_path, export_name)
    {
        report::print_class_member_trace(&trace, output, json_style);
        return Some(ExitCode::SUCCESS);
    }
    Some(emit_input_error(
        &format!("export or member '{export_name}' not found in '{file_path}'"),
        output,
    ))
}

/// The inputs every focused trace handler shares.
struct TraceRequest<'a> {
    graph: &'a RetainedModuleGraph,
    trace_opts: &'a TraceOptions,
    root: &'a std::path::Path,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
}

fn handle_trace_file(
    request: &TraceRequest<'_>,
    trace_provenance: &fallow_engine::trace::TraceProvenance,
) -> Option<ExitCode> {
    let file_path = request.trace_opts.trace_file.as_ref()?;
    match fallow_engine::trace::trace_file(request.graph, request.root, file_path) {
        Some(mut trace) => {
            trace.sources = trace_provenance.file_sources(&trace.file);
            trace.apply_plugin_credits(trace_provenance);
            trace.apply_entry_script(trace_provenance);
            report::print_file_trace(&trace, request.output, request.json_style);
            Some(ExitCode::SUCCESS)
        }
        None => Some(emit_input_error(
            &format!("file '{file_path}' not found in module graph"),
            request.output,
        )),
    }
}

fn handle_trace_dependency(request: &TraceRequest<'_>, facts: &TraceFacts<'_>) -> Option<ExitCode> {
    let pkg_name = request.trace_opts.trace_dependency.as_ref()?;
    let workspace_roots: Vec<&std::path::Path> = facts
        .workspaces
        .iter()
        .map(|ws| ws.root.as_path())
        .collect();
    let trace = fallow_engine::trace::build_dependency_trace(
        &fallow_engine::trace::DependencyTraceInputs {
            graph: request.graph,
            root: request.root,
            workspace_roots: &workspace_roots,
            ignore_patterns: facts.ignore_patterns,
            script_used_packages: facts.script_used_packages,
            provenance: facts.provenance,
            results: facts.results,
        },
        pkg_name,
    );
    report::print_dependency_trace(&trace, request.output, request.json_style);
    Some(ExitCode::SUCCESS)
}

fn handle_impact_closure_trace(
    graph: &RetainedModuleGraph,
    trace_opts: &TraceOptions,
    root: &std::path::Path,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> Option<ExitCode> {
    let file_path = trace_opts.impact_closure.as_ref()?;
    match fallow_engine::trace::trace_impact_closure(graph, root, file_path) {
        Some(trace) => {
            report::print_impact_closure_trace(&trace, output, json_style);
            Some(ExitCode::SUCCESS)
        }
        None => Some(emit_input_error(
            &format!("file '{file_path}' not found in module graph"),
            output,
        )),
    }
}

/// Write the `--sarif-file` report when the run requested one. See
/// [`write_sarif_file`].
pub fn write_requested_sarif_file(
    opts: &super::CheckOptions<'_>,
    config: &ResolvedConfig,
    results: &fallow_types::results::AnalysisResults,
    type_aware: Option<&fallow_types::envelope::TypeAwareMeta>,
    workspace_diagnostics: &[fallow_config::WorkspaceDiagnostic],
) {
    let Some(sarif_path) = opts.sarif_file else {
        return;
    };
    write_sarif_file(&SarifFileInput {
        results,
        config,
        sarif_path,
        quiet: opts.flags.contains(CheckFlags::QUIET),
        type_aware,
        workspace_diagnostics,
    });
}

/// What `--sarif-file` writes, and where.
pub struct SarifFileInput<'a> {
    pub results: &'a fallow_types::results::AnalysisResults,
    pub config: &'a ResolvedConfig,
    pub sarif_path: &'a std::path::Path,
    pub quiet: bool,
    pub type_aware: Option<&'a fallow_types::envelope::TypeAwareMeta>,
    /// The run diagnostics. The unmatched config patterns among them become
    /// configuration notifications, as in the SARIF on stdout.
    pub workspace_diagnostics: &'a [fallow_config::WorkspaceDiagnostic],
}

/// Write SARIF output to a file if `--sarif-file` was specified, and record
/// what became of that request either way.
///
/// The secondary artefact's fate reaches no other surface: the document on
/// stdout is complete whether or not the file was written, and the exit code
/// stays the one the findings produced. A consumer that uploads the file to
/// code scanning would otherwise see a green step and no alerts (issue #2690).
///
/// The asymmetry is deliberate and preserved: a failure is printed whether or
/// not `--quiet` was passed, the success line only without it.
pub fn write_sarif_file(input: &SarifFileInput<'_>) {
    let sarif_path = input.sarif_path;
    let quiet = input.quiet;
    match write_sarif_document(input) {
        Ok(()) => {
            if !quiet {
                eprintln!("SARIF output written to {}", sarif_path.display());
            }
            crate::requests::record_sarif_file_applied(sarif_path);
        }
        Err(failure) => {
            let message = failure.message(sarif_path);
            eprintln!("Warning: {message}");
            crate::requests::record_sarif_file_failure(sarif_path, failure.reason(), message);
        }
    }
}

/// Why a `--sarif-file` write did not happen, with the prose each case needs.
///
/// One source for the stderr line and the envelope message, so a log a human
/// read and a report a script read cannot state different remedies.
enum SarifWriteFailure {
    /// The target file could not be created, with the directory-creation error
    /// when that is what stopped it.
    Create {
        error: String,
        directory_failed: bool,
    },
    /// The document could not be serialized into the created file.
    Serialize { error: String },
    /// The created file did not take all bytes of the document.
    Write { error: String },
}

impl From<serde_json::Error> for SarifWriteFailure {
    /// The document streams to its target, so a write can fail in the middle
    /// of the serialization.
    fn from(error: serde_json::Error) -> Self {
        if error.is_io() {
            return Self::write(&error.into());
        }
        Self::Serialize {
            error: error.to_string(),
        }
    }
}

impl SarifWriteFailure {
    fn write(error: &std::io::Error) -> Self {
        Self::Write {
            error: error.to_string(),
        }
    }

    fn reason(&self) -> &'static str {
        match self {
            Self::Create {
                directory_failed: true,
                ..
            } => "directory-create-failed",
            Self::Create { .. } | Self::Write { .. } => "write-failed",
            Self::Serialize { .. } => "serialize-failed",
        }
    }

    fn message(&self, sarif_path: &std::path::Path) -> String {
        let path = sarif_path.display();
        match self {
            Self::Create {
                error,
                directory_failed: true,
            } => format!(
                "failed to create the directory for SARIF file '{path}' ({error}), so nothing \
                 was written there. Anything reading that path, including code scanning, \
                 receives no findings from this run. Create the directory first, or point \
                 --sarif-file at a writable location."
            ),
            Self::Create {
                error,
                directory_failed: false,
            } => format!(
                "failed to write SARIF file '{path}': {error}. Anything reading that path, \
                 including code scanning, receives no findings from this run. Check the \
                 directory exists and is writable."
            ),
            Self::Serialize { error } => format!(
                "failed to serialize SARIF output for '{path}': {error}. The report \
                 is not in that file, so anything reading that path receives no findings from \
                 this run. Rerun, and report this if it persists."
            ),
            Self::Write { error } => format!(
                "failed to write SARIF file '{path}': {error}. The report is not in that \
                 file, so anything reading that path, including code scanning, receives no \
                 findings from this run. Check the available disk space and the directory permissions."
            ),
        }
    }
}

fn write_sarif_document(input: &SarifFileInput<'_>) -> Result<(), SarifWriteFailure> {
    let mut sarif =
        report::dead_code_sarif_document(input.results, &input.config.root, &input.config.rules);
    crate::report::sarif::annotate_type_aware_sarif(sarif.envelope_mut(), input.type_aware);
    crate::report::sarif::annotate_config_pattern_sarif(
        sarif.envelope_mut(),
        input.workspace_diagnostics,
    );
    let file = fallow_engine::write_guard::stage_file(
        input.sarif_path,
        fallow_engine::write_guard::WriteTarget::Path,
    )
    .map_err(|e| SarifWriteFailure::Create {
        directory_failed: e.is_directory(),
        error: e.to_string(),
    })?;
    // The document reads source lines while it is written, and the file can
    // be one of those sources. The file gets its new content at the commit.
    stream_sarif(file, &sarif)?
        .commit()
        .map_err(|error| SarifWriteFailure::write(&error))
}

/// Write the document to `target` and return the target when it has all bytes.
fn stream_sarif<W: std::io::Write>(
    target: W,
    document: &impl serde::Serialize,
) -> Result<W, SarifWriteFailure> {
    let mut writer = BufWriter::new(target);
    fallow_output::write_json(&mut writer, document, true)?;
    writer
        .into_inner()
        .map_err(|error| SarifWriteFailure::write(error.error()))
}

/// Run duplication cross-reference and print combined findings.
pub fn run_cross_reference(
    config: &ResolvedConfig,
    unfiltered_results: &fallow_types::results::AnalysisResults,
    files: &[DiscoveredFile],
    quiet: bool,
) {
    let mut dupe_report = fallow_engine::programmatic::run_duplication(
        fallow_engine::programmatic::CrossReferenceDuplication { config, files },
    );
    fallow_engine::duplication::apply_clone_severities(
        &mut dupe_report,
        config,
        fallow_config::CommandKind::DeadCode,
    );
    let cross_ref =
        fallow_engine::cross_reference::cross_reference(&dupe_report, unfiltered_results);

    if cross_ref.has_findings() {
        report::print_cross_reference_findings(&cross_ref, &config.root, quiet, config.output);
    }
}

/// Parse a `--trace` or `--symbol-impact` spec into `(file_path, export_name)`,
/// on the shared selector contract in [`crate::selector`].
fn parse_trace_spec(spec: &str) -> Option<(&str, &str)> {
    crate::selector::parse_file_symbol_selector(spec)
}

fn parse_class_method_target(target: &str) -> Option<(&str, &str)> {
    let (owner, member) = target.split_once('.')?;
    if owner.is_empty() || member.is_empty() || member.contains('.') {
        return None;
    }
    Some((owner, member))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::ResolvedConfigFlags;

    #[test]
    fn parse_trace_spec_simple() {
        let result = parse_trace_spec("src/utils.ts:foo");
        assert_eq!(result, Some(("src/utils.ts", "foo")));
    }

    #[test]
    fn parse_class_method_target_requires_exact_owner_and_member() {
        assert_eq!(
            parse_class_method_target("UserRepository.save"),
            Some(("UserRepository", "save"))
        );
        assert_eq!(parse_class_method_target("save"), None);
        assert_eq!(parse_class_method_target("A.B.save"), None);
        assert_eq!(parse_class_method_target(".save"), None);
        assert_eq!(parse_class_method_target("Repository."), None);
    }

    fn make_resolved_config() -> fallow_config::ResolvedConfig {
        fallow_config::ResolvedConfig {
            extraction_mode: fallow_types::shared_state::ExtractionMode::Standard,
            runtime: ResolvedConfigFlags::NO_CACHE.with(ResolvedConfigFlags::QUIET),
            shared_state_allowlist: Vec::new(),
            detection_config_digest: String::new(),
            root: std::path::PathBuf::from("/project"),
            config_root: None,
            entry_patterns: vec![],
            support_entry_patterns: vec![],
            workspace_settings: fallow_config::ResolvedWorkspaceSettings::default(),
            entry_pattern_effect: fallow_config::EntryEffectRecord::default(),
            circular_dependencies_allow_effect: fallow_config::EntryEffectRecord::default(),
            diagnostics: fallow_config::RunDiagnostics::default(),
            ignore_list_effect: fallow_config::IgnoreListEffect::default(),
            ignore_patterns: fallow_config::IgnorePatternSet::empty(),
            ignore_workspaces: fallow_config::IgnoreWorkspacesMatcher::empty(),
            user_ignore_pattern_count: 0,
            ignore_findings: fallow_config::FindingIgnoreMatcher::default(),
            output: OutputFormat::Json,
            cache_dir: std::path::PathBuf::from("/tmp/cache"),
            threads: 1,
            ignore_dependencies: fallow_config::IgnoreDependencyMatcher::default(),
            ignore_binaries: fallow_config::IgnoreDependencyMatcher::default(),
            ignore_command_entries: vec![],
            ignore_unresolved_imports: vec![],
            ignore_export_rules: vec![],
            compiled_ignore_exports: vec![],
            compiled_ignore_catalog_references: vec![],
            compiled_ignore_dependency_overrides: vec![],
            ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
            keep_export_tags: fallow_config::KeepExportTags::default(),
            used_class_members: vec![],
            ignore_decorators: vec![],
            unused_component_props_ignore: None,
            tailwind_ignore_patterns: vec![],
            circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
            effect: fallow_config::EffectConfig::default(),
            test_only_exports: fallow_config::TestOnlyExportsConfig::default(),
            low_signal_tests: fallow_config::LowSignalTestsConfig::default(),
            duplication: fallow_config::DuplicationConfig::default(),
            similar_code: fallow_config::SimilarCodeConfig::default(),
            mutation: fallow_config::MutationConfig::default(),
            health: fallow_config::HealthConfig::default(),
            type_aware: fallow_config::TypeAwareConfig::default(),
            rules: fallow_config::RulesConfig::default(),
            boundaries: fallow_config::ResolvedBoundaryConfig::default(),
            production_ignore: Vec::new(),
            production_excluded_files: fallow_config::ProductionExcludedFiles::default(),
            external_plugins: vec![],
            rule_packs: vec![],
            banned_dependencies: fallow_config::BannedDependenciesConfig::default(),
            rule_pack_sources: vec![],
            dynamically_loaded: vec![],
            markup_extensions: vec![],
            overrides: vec![],
            workspace_changed_since: std::collections::BTreeMap::default(),
            workspace_patterns: Vec::new(),
            audit: fallow_config::AuditConfig::default(),
            codeowners: None,
            public_packages: vec![],
            flags: fallow_config::FlagsConfig::default(),
            security: fallow_config::SecurityConfig::default(),
            fix: fallow_config::FixConfig::default(),
            resolve: fallow_config::ResolveConfig::default(),
            cache_max_size_mb: None,
            cache_config_hash: 0,
            max_file_size_bytes: None,
            analysis_snapshot: fallow_config::AnalysisSnapshot::Current,
        }
    }

    #[test]
    fn write_sarif_file_creates_output() {
        let results = fallow_types::results::AnalysisResults::default();
        let config = make_resolved_config();

        let dir = tempfile::tempdir().expect("create temp dir");
        let sarif_path = dir.path().join("output.sarif");

        write_sarif_file(&SarifFileInput {
            results: &results,
            config: &config,
            sarif_path: &sarif_path,
            quiet: true,
            type_aware: None,
            workspace_diagnostics: &[],
        });

        assert!(sarif_path.exists());
        let content = std::fs::read_to_string(&sarif_path).expect("read sarif");
        let parsed: serde_json::Value =
            serde_json::from_str(&content).expect("parse sarif as json");
        assert!(parsed.get("$schema").is_some() || parsed.get("version").is_some());
    }

    #[test]
    fn write_sarif_file_creates_parent_directories() {
        let results = fallow_types::results::AnalysisResults::default();
        let config = make_resolved_config();

        let dir = tempfile::tempdir().expect("create temp dir");
        let sarif_path = dir.path().join("nested").join("dir").join("output.sarif");

        write_sarif_file(&SarifFileInput {
            results: &results,
            config: &config,
            sarif_path: &sarif_path,
            quiet: true,
            type_aware: None,
            workspace_diagnostics: &[],
        });

        assert!(sarif_path.exists());
    }

    /// Takes a number of bytes and then fails, as a pipe with a closed reader.
    struct ClosingPipe {
        left: usize,
    }

    impl std::io::Write for ClosingPipe {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if self.left == 0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            let taken = data.len().min(self.left);
            self.left -= taken;
            Ok(taken)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The class of a failure must not depend on the buffer that holds the
    /// bytes at that moment. The short document leaves the serializer in one
    /// write, the long one in several.
    #[test]
    fn a_sarif_write_that_fails_early_or_late_is_a_write_failure() {
        let path = std::path::Path::new("out.sarif");
        let expected = SarifWriteFailure::write(&std::io::ErrorKind::BrokenPipe.into());
        for entries in [3_000, 20_000] {
            let document = vec!["finding"; entries];
            let size = stream_sarif(Vec::new(), &document)
                .ok()
                .expect("write to memory")
                .len();
            for left in [size - 1, size / 2, 0] {
                let failure = stream_sarif(ClosingPipe { left }, &document)
                    .err()
                    .expect("the pipe closes before the end");
                assert_eq!(failure.reason(), "write-failed", "{left} of {size} bytes");
                assert_eq!(failure.message(path), expected.message(path));
            }
        }
    }
}
