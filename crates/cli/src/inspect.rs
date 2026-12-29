use crate::error::emit_input_error;
use crate::exit_codes::exit_gate_failed;
use crate::report;
use crate::report::sink::outln;
use fallow_config::{OutputFormat, PlannedAnalysis};
pub use fallow_engine::programmatic::InspectTarget;
pub use fallow_engine::programmatic::inspect::{
    InspectBenchmarkCorpus, create_inspect_benchmark_corpus,
};
use fallow_engine::programmatic::{self, AnalysisOptions, InspectHost};
use fallow_engine::resolved_run::ResolvedRun;
use fallow_output::inspect_compact as compact;
use fallow_output::{
    InspectEvidenceScope, InspectEvidenceSection, InspectOutput, InspectSectionStatus,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Error text for an output format that inspect does not support.
const UNSUPPORTED_FORMAT_MESSAGE: &str = "inspect supports --format json, human or compact";

fallow_types::flag_set! {
    /// Flags for [`InspectOptions`].
    pub(crate) struct InspectFlags {
        NO_CACHE,
        /// `--allow-remote-extends`, applies to each analysis.
        ALLOW_REMOTE_EXTENDS,
        CODE_CONFIG_ALLOW,
        CODE_CONFIG_DENY,
        QUIET,
        /// OPT-IN: also run the best-effort symbol-level call chain
        /// (`fallow trace`) and attach it as the `symbol_chain` evidence section.
        /// Only meaningful for a SYMBOL target. Default off (best-effort, off the
        /// ranked path).
        SYMBOL_CHAIN,
        /// OPT-IN: include the Git history of the target. Without it, no
        /// history analysis runs.
        CHURN,
    }
}

pub struct InspectOptions<'a> {
    pub root: &'a Path,
    pub config_path: Option<&'a PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: InspectFlags,
    /// Resolve the CLI run to report config and workspace errors in CLI terms.
    pub resolve: Option<&'a (dyn Fn() -> Result<ResolvedRun, ExitCode> + Sync)>,
    pub max_file_size: Option<u32>,
    pub threads: usize,
    pub production: crate::dispatch::FlagOverride,
    pub workspace: Option<&'a Vec<String>>,
    pub target: InspectTarget,
    /// OPT-IN Fallow Cloud production evidence for a file target. `None`
    /// keeps the network entirely off the default path.
    pub cloud: Option<InspectCloudOptions>,
    /// Enable or disable semantic evidence for the entire inspection.
    pub type_aware: Option<bool>,
    /// Explicit TypeScript project configs for semantic analysis.
    pub type_aware_projects: &'a [PathBuf],
    /// Whether incomplete semantic evidence is advisory or gating.
    pub type_aware_require: Option<fallow_config::TypeAwareRequire>,
}

/// Options of the OPT-IN `cloud` evidence section.
#[derive(Debug, Clone, Default)]
pub struct InspectCloudOptions {
    /// `--repo`; `None` falls back to `$FALLOW_REPO`, then the git remote.
    pub repo: Option<String>,
}

pub fn run_inspect(opts: &InspectOptions<'_>) -> ExitCode {
    if !matches!(
        opts.output,
        OutputFormat::Json | OutputFormat::Human | OutputFormat::Compact
    ) {
        return emit_input_error(UNSUPPORTED_FORMAT_MESSAGE, opts.output);
    }

    let run_id = crate::output_runtime::telemetry_analysis_run_id();
    let options = programmatic::InspectOptions {
        analysis: opts.analysis(),
        target: opts.target.clone(),
        max_file_size: opts.max_file_size,
        include_churn: opts.flags.contains(InspectFlags::CHURN),
        symbol_chain: opts.flags.contains(InspectFlags::SYMBOL_CHAIN),
        cloud: opts.cloud.is_some(),
        analysis_run_id: run_id.as_deref(),
    };
    let host = CliInspectHost {
        analysis: &options.analysis,
        opts,
    };
    let result = match programmatic::inspect::run_inspect(&options, &host) {
        Ok(result) => result,
        Err(error) => return opts.emit_analysis_error(&error),
    };
    let completeness_failed = result.completeness_failed;
    let emitted = emit_inspect_bundle(result.output, opts);
    if emitted == ExitCode::SUCCESS && completeness_failed {
        exit_gate_failed()
    } else {
        emitted
    }
}

impl InspectOptions<'_> {
    fn emit_analysis_error(&self, error: &programmatic::ProgrammaticError) -> ExitCode {
        // The CLI names the original flag and config path in input errors.
        if matches!(
            error.context.as_deref(),
            Some("analysis.configPath" | "analysis.workspace")
        ) && let Some(resolve) = self.resolve
        {
            let run = match resolve() {
                Ok(run) => run,
                Err(code) => return code,
            };
            if let Some(dead_code) =
                crate::cli_production::runnable(&run, PlannedAnalysis::DeadCode)
                && let Err(code) = crate::check::resolve_workspace_scope(
                    self.root,
                    self.workspace.map(Vec::as_slice),
                    None,
                    &dead_code.config().workspace_patterns,
                    &dead_code.config().ignore_workspaces,
                    self.output,
                )
            {
                return code;
            }
        }
        emit_input_error(&error.message, self.output)
    }

    fn analysis(&self) -> AnalysisOptions {
        use crate::dispatch::FlagOverride;
        AnalysisOptions {
            root: Some(self.root.to_owned()),
            config_path: self.config_path.cloned(),
            allow_remote_extends: self.flags.contains(InspectFlags::ALLOW_REMOTE_EXTENDS),
            code_config: if self.flags.contains(InspectFlags::CODE_CONFIG_ALLOW) {
                Some(fallow_config::CodeConfigTrust::Allow)
            } else if self.flags.contains(InspectFlags::CODE_CONFIG_DENY) {
                Some(fallow_config::CodeConfigTrust::Deny)
            } else {
                None
            },
            no_cache: self.flags.contains(InspectFlags::NO_CACHE),
            threads: Some(self.threads),
            production_override: match self.production {
                FlagOverride::Inherit => None,
                FlagOverride::Enable => Some(true),
                FlagOverride::Disable => Some(false),
            },
            workspace: self.workspace.cloned(),
            host: Some(crate::run_inputs::cli_host(None)),
            gates: programmatic::GateOptions {
                report_only: crate::gates::report_only(),
                ..Default::default()
            },
            type_aware_require_explicit: self.type_aware_require.is_some(),
            type_aware: programmatic::TypeAwareOptions {
                enabled: self.type_aware,
                projects: self.type_aware_projects.to_vec(),
                require: self.type_aware_require.unwrap_or_default(),
            },
            semantic_refinement: Some(fallow_type_aware::refine_programmatic_dead_code),
            ..Default::default()
        }
    }
}

struct CliInspectHost<'a> {
    analysis: &'a AnalysisOptions,
    opts: &'a InspectOptions<'a>,
}

impl InspectHost for CliInspectHost<'_> {
    fn cloud(&self, root: &Path, file: &str) -> Option<fallow_output::InspectCloudEvidence> {
        self.opts.cloud.as_ref().map(|cloud| {
            crate::ext_dispatch::collect_cloud_section(root, file, cloud.repo.as_deref())
        })
    }
    fn trace(
        &self,
        config: &fallow_config::ResolvedConfig,
        symbol: fallow_types::semantic::SemanticSymbol,
    ) -> Result<fallow_types::semantic::SemanticSymbolTrace, programmatic::ProgrammaticError> {
        fallow_type_aware::InspectCompanion(self.analysis, None).trace(config, symbol)
    }
    fn semantic(
        &self,
        session: &programmatic::AnalysisSession,
        file: &str,
        export_name: &str,
    ) -> programmatic::InspectSemanticEvidence {
        fallow_type_aware::InspectCompanion(self.analysis, None).semantic(
            session,
            file,
            export_name,
        )
    }
}

/// Serialize and emit the inspect bundle in the requested output format.
fn emit_inspect_bundle(bundle: InspectOutput, opts: &InspectOptions<'_>) -> ExitCode {
    match opts.output {
        OutputFormat::Json => {
            let value = match fallow_output::serialize_inspect_json_output(
                bundle,
                crate::output_runtime::telemetry_analysis_run_id().as_deref(),
            ) {
                Ok(value) => value,
                Err(err) => {
                    return emit_input_error(
                        &format!("failed to serialize inspect output: {err}"),
                        opts.output,
                    );
                }
            };
            report::emit_report_json(value, "inspect", opts.json_style)
        }
        OutputFormat::Human => {
            print_human(&bundle, opts.flags.contains(InspectFlags::QUIET));
            ExitCode::SUCCESS
        }
        OutputFormat::Compact => {
            outln!("{}", compact::render(&bundle).trim_end());
            ExitCode::SUCCESS
        }
        _ => emit_input_error(UNSUPPORTED_FORMAT_MESSAGE, opts.output),
    }
}

fn print_human(bundle: &InspectOutput, quiet: bool) {
    outln!("Inspect target");
    outln!();
    print_fields("target", &bundle.target);
    print_fields("identity", &bundle.identity);
    outln!();
    outln!("Evidence");
    print_evidence_summary("trace_file", &bundle.evidence.trace_file);
    if let Some(section) = bundle.evidence.trace_export.as_ref() {
        print_evidence_summary("trace_export", section);
    }
    print_evidence_summary("dead_code", &bundle.evidence.dead_code);
    print_evidence_summary("duplication", &bundle.evidence.duplication);
    print_evidence_summary("complexity", &bundle.evidence.complexity);
    print_evidence_summary("security", &bundle.evidence.security);
    print_evidence_summary("impact_closure", &bundle.evidence.impact_closure);
    if let Some(section) = bundle.evidence.churn.as_ref() {
        print_evidence_summary("churn", section);
    }
    if let Some(section) = bundle.evidence.symbol_chain.as_ref() {
        print_evidence_summary("symbol_chain", section);
    }
    if let Some(cloud) = bundle.evidence.cloud.as_ref() {
        print_cloud_summary(cloud);
    }
    if let Some(section) = bundle.evidence.semantic_trace.as_ref() {
        print_evidence_summary("semantic_trace", section);
    }
    if let Some(section) = bundle.evidence.api_surface.as_ref() {
        print_evidence_summary("api_surface", section);
    }
    if let Some(section) = bundle.evidence.symbol_impact.as_ref() {
        print_evidence_summary("symbol_impact", section);
    }
    if let Some(section) = bundle.evidence.targeted_tests.as_ref() {
        print_evidence_summary("targeted_tests", section);
    }
    if let Some(line) = inspect_caveat_line(bundle) {
        report::sink::textln!("{line}");
    }
    if !bundle.warnings.is_empty() && !quiet {
        outln!();
        for warning in &bundle.warnings {
            crate::report::sink::textln!("  warning: {warning}");
        }
    }
}

fn inspect_caveat_line(bundle: &InspectOutput) -> Option<String> {
    let evidence = &bundle.evidence;
    let sections = [
        Some(&evidence.trace_file),
        evidence.trace_export.as_ref(),
        Some(&evidence.impact_closure),
        evidence.symbol_chain.as_ref(),
    ];
    let values = |key: &str| {
        let mut unique = Vec::new();
        for value in sections
            .into_iter()
            .flatten()
            .filter_map(|section| section.data.as_ref()?[key].as_array())
            .flatten()
            .filter_map(Value::as_str)
        {
            if !unique.contains(&value) {
                unique.push(value);
            }
        }
        unique
    };
    let labels =
        fallow_types::output_dead_code::caveat_labels_for_tokens(values("reachability_caveats"))?;
    Some(report::format_trace_caveat(
        &labels,
        &values("unread_sources"),
    ))
}

fn print_cloud_summary(cloud: &fallow_output::InspectCloudEvidence) {
    let detail = match (cloud.message.as_deref(), cloud.summary.as_ref()) {
        (Some(message), _) => format!(" ({message})"),
        (None, Some(summary)) => format!(
            " (paired: {}, unpaired local: {}; {})",
            cloud.functions.len(),
            cloud.unpaired_local.len(),
            summary.text
        ),
        (None, None) => String::new(),
    };
    crate::report::sink::textln!("  cloud: {} [file]{detail}", cloud.status.as_str());
}

/// Print a serialized block as a `label:` heading with one `key: value` line
/// per field. A field with no value (`null`) prints as `unknown`, because the
/// analysis that sets it did not run.
fn print_fields(label: &str, value: &impl serde::Serialize) {
    outln!("  {label}:");
    match serde_json::to_value(value) {
        Ok(serde_json::Value::Object(fields)) => {
            for (key, field) in &fields {
                crate::report::sink::textln!("    {key}: {}", field_display(field));
            }
        }
        Ok(other) => crate::report::sink::textln!("    {}", field_display(&other)),
        Err(_) => outln!("    <unprintable>"),
    }
}

fn field_display(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "unknown".to_owned(),
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn print_evidence_summary(name: &str, section: &InspectEvidenceSection) {
    let status = match section.status {
        InspectSectionStatus::Ok => "ok",
        InspectSectionStatus::Partial => "partial",
        InspectSectionStatus::Unavailable => "unavailable",
        InspectSectionStatus::Error => "error",
    };
    let detail = evidence_detail(section).map_or_default(|detail| format!(" ({detail})"));
    crate::report::sink::textln!(
        "  {name}: {status} [{}]{detail}",
        evidence_scope_label(section.scope)
    );
}

fn evidence_scope_label(scope: InspectEvidenceScope) -> &'static str {
    match scope {
        InspectEvidenceScope::Symbol => "symbol",
        InspectEvidenceScope::File => "file",
        InspectEvidenceScope::ProjectFilteredToFile => "project filtered to file",
    }
}

fn evidence_detail(section: &InspectEvidenceSection) -> Option<String> {
    if let Some(message) = section.message.as_deref() {
        return Some(message.to_string());
    }
    let data = section.data.as_ref()?;
    if let Some(count) = data.get("matched_count").and_then(Value::as_u64) {
        return Some(format!("matches: {count}"));
    }
    if let Some(exports) = data.get("exports").and_then(Value::as_array) {
        return Some(format!("exports: {}", exports.len()));
    }
    None
}

#[doc(hidden)]
pub fn benchmark_inspect_file_evidence_bundle_json(
    root: &Path,
    threads: usize,
    corpus: &InspectBenchmarkCorpus,
) -> Result<(usize, usize), String> {
    programmatic::inspect::benchmark_inspect_file_evidence_bundle_json(
        root,
        threads,
        corpus,
        crate::output_runtime::telemetry_analysis_run_id().as_deref(),
    )
}
