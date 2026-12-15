use crate::error::emit_input_error;
use crate::exit_codes::exit_gate_failed;
use crate::report;
use crate::report::sink::outln;
use fallow_config::{OutputFormat, PlannedAnalysis};
pub use fallow_engine::programmatic::InspectTarget;
pub use fallow_engine::programmatic::runtime::inspect::{
    InspectBenchmarkCorpus, create_inspect_benchmark_corpus,
};
use fallow_engine::programmatic::{
    self, AnalysisOptions, InspectHost, InspectSemanticEvidence, InspectSymbol,
};
use fallow_engine::programmatic::{inspect_symbol, semantic_error_sections};
use fallow_engine::resolved_run::ResolvedRun;
use fallow_engine::resolved_run::SessionAdjustmentsFlags;
use fallow_output::{
    InspectEvidenceScope, InspectEvidenceSection, InspectOutput, InspectSectionStatus,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
#[path = "inspect_compact.rs"]
mod compact;

/// Error text for an output format that inspect does not support.
const UNSUPPORTED_FORMAT_MESSAGE: &str = "inspect supports --format json, human or compact";

fallow_types::flag_set! {
    /// Flags for [`InspectOptions`].
    pub(crate) struct InspectFlags {
        NO_CACHE,
        /// `--allow-remote-extends`, applies to each analysis.
        ALLOW_REMOTE_EXTENDS,
        QUIET,
        /// OPT-IN: also run the best-effort symbol-level call chain
        /// (`fallow trace`) and attach it as the `symbol_chain` evidence section.
        /// Only meaningful for a SYMBOL target. Default off (best-effort, off the
        /// ranked path).
        SYMBOL_CHAIN,
    }
}

pub struct InspectOptions<'a> {
    pub root: &'a Path,
    pub config_path: Option<&'a PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: InspectFlags,
    /// Resolves the run of the command line for the in-process semantic
    /// evidence. `None` gives no semantic evidence. The evidence collectors run
    /// on other threads, so the resolver is `Sync`.
    pub resolve: Option<&'a (dyn Fn() -> Result<ResolvedRun, ExitCode> + Sync)>,
    pub max_file_size: Option<u32>,
    pub threads: usize,
    pub production: crate::dispatch::FlagOverride,
    pub workspace: Option<&'a Vec<String>>,
    pub target: InspectTarget,
    /// OPT-IN cache location for in-process target churn evidence. `None`
    /// keeps git-history analysis entirely off the default path.
    pub churn_cache_dir: Option<&'a Path>,
    /// OPT-IN Fallow Cloud production evidence for a file target. `None`
    /// keeps the network entirely off the default path.
    pub cloud: Option<InspectCloudOptions>,
    /// Include project-wide TypeScript semantic evidence for symbol targets.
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
        churn_cache_dir: opts.churn_cache_dir,
        symbol_chain: opts.flags.contains(InspectFlags::SYMBOL_CHAIN),
        cloud: opts.cloud.is_some(),
        analysis_run_id: run_id.as_deref(),
    };
    let result = match programmatic::run_inspect(&options, opts) {
        Ok(result) => result,
        Err(error) => return opts.emit_analysis_error(&error),
    };
    let completeness_failed = !crate::gates::report_only() && result.completeness_failed;
    let emitted = emit_inspect_bundle(result.output, opts, completeness_failed);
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
            no_cache: self.flags.contains(InspectFlags::NO_CACHE),
            threads: Some(self.threads),
            production_override: match self.production {
                FlagOverride::Inherit => None,
                FlagOverride::Enable => Some(true),
                FlagOverride::Disable => Some(false),
            },
            workspace: self.workspace.cloned(),
            host: Some(crate::run_inputs::cli_host(None)),
            semantic_refinement: Some(fallow_type_aware::refine_programmatic_dead_code),
            ..Default::default()
        }
    }
}

impl InspectHost for InspectOptions<'_> {
    fn cloud(&self, root: &Path, file: &str) -> Option<fallow_output::InspectCloudEvidence> {
        self.cloud.as_ref().map(|cloud| {
            crate::ext_dispatch::collect_cloud_section(root, file, cloud.repo.as_deref())
        })
    }
    fn trace(
        &self,
        config: &fallow_config::ResolvedConfig,
        symbol: fallow_types::semantic::SemanticSymbol,
    ) -> Result<fallow_types::semantic::SemanticSymbolTrace, programmatic::ProgrammaticError> {
        let projects = config
            .type_aware
            .projects
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        fallow_type_aware::run_type_aware_symbol_trace(&config.root, &projects, symbol).map_err(
            |error| {
                programmatic::ProgrammaticError::new(format!("Type-aware trace failed: {error}"), 2)
                    .with_code("FALLOW_TRACE_FAILED")
                    .with_context("inspect.trace_export")
            },
        )
    }
    fn security(&self, analysis: &AnalysisOptions, file: &str) -> Result<Value, String> {
        let binary = std::env::current_exe()
            .map_err(|err| format!("failed to locate current fallow binary: {err}"))?;
        let mut command = std::process::Command::new(binary);
        command
            .arg("--root")
            .arg(self.root)
            .args(["--format", "json", "--quiet"]);
        if let Some(config) = self.config_path {
            command.arg("--config").arg(config);
        }
        if analysis.no_cache {
            command.arg("--no-cache");
        }
        if analysis.allow_remote_extends {
            command.arg("--allow-remote-extends");
        }
        if let Some(limit) = self.max_file_size {
            command.arg("--max-file-size").arg(limit.to_string());
        }
        if let Some(threads) = analysis.threads {
            command.arg("--threads").arg(threads.to_string());
        }
        if let Some(workspace) = &analysis.workspace {
            command.arg("--workspace").arg(workspace.join(","));
        }
        let output = command
            .args(["security", "--file", file])
            .output()
            .map_err(|err| format!("failed to run child analysis: {err}"))?;
        let code = output.status.code().unwrap_or(2);
        let stdout = String::from_utf8_lossy(&output.stdout);
        if code > 1 {
            return Err(child_error_message(
                code,
                &stdout,
                &String::from_utf8_lossy(&output.stderr),
            ));
        }
        if stdout.trim().is_empty() {
            return Err("child analysis returned no JSON".to_owned());
        }
        serde_json::from_str(&stdout)
            .map_err(|err| format!("child analysis returned invalid JSON: {err}"))
    }
    fn semantic(&self, file: &str, export_name: &str) -> InspectSemanticEvidence {
        let opts = self;
        let run = opts.resolve.and_then(|resolve| resolve().ok());
        let Some(dead_code) = run
            .as_ref()
            .and_then(|run| crate::cli_production::runnable(run, PlannedAnalysis::DeadCode))
        else {
            return semantic_error_sections(
                "could not load type-aware inspect config",
                opts.type_aware_require.map(Into::into),
            );
        };
        let config = dead_code.config();
        let values = crate::check::type_aware_values(
            Some(dead_code.run()),
            &crate::check::TypeAwareRequest {
                enabled: opts.type_aware,
                config_override: None,
                projects: opts.type_aware_projects,
                require: opts.type_aware_require,
                finding_filters_active: false,
            },
            &config.type_aware,
            &config.root,
        );
        let values = match values {
            Ok(values) => values,
            Err(message) => {
                let _ = crate::error::emit_input_error(&message, opts.output);
                return semantic_error_sections(
                    "invalid type-aware inspect options",
                    Some(config.type_aware.require.into()),
                );
            }
        };
        if !values.enabled {
            return InspectSemanticEvidence::default();
        }
        let session =
            dead_code.open_session_adjusted(fallow_engine::resolved_run::SessionAdjustments {
                type_aware: Some(values.into_section(&config.type_aware)),
                flags: SessionAdjustmentsFlags::APPLY_TYPE_AWARE_DEFAULTS,
                ..Default::default()
            });

        let config = session.config();
        let projects = config
            .type_aware
            .projects
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        inspect_symbol(&session, file, export_name, |symbol, entry_points| {
            let outcome = fallow_type_aware::inspect_type_aware_symbol(
                &config.root,
                &projects,
                symbol,
                entry_points,
            )
            .map_err(|error| error.to_string())?;
            Ok(InspectSymbol {
                trace: outcome.trace,
                api_surface: outcome.api_surface,
                impact: outcome.impact,
                meta: outcome.type_aware.meta,
                warnings: outcome.type_aware.warnings,
            })
        })
    }
}
/// Serialize and emit the inspect bundle in the requested output format.
fn emit_inspect_bundle(bundle: InspectOutput, opts: &InspectOptions<'_>, failed: bool) -> ExitCode {
    match opts.output {
        OutputFormat::Json => {
            let mut value = match fallow_output::serialize_inspect_json_output(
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
            if failed {
                value["exit_code"] = fallow_output::exit_code::EXIT_GATE_FAILED.into();
            }
            report::emit_report_json(&value, "inspect", opts.json_style)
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
    if !bundle.warnings.is_empty() && !quiet {
        outln!();
        for warning in &bundle.warnings {
            outln!("  warning: {warning}");
        }
    }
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
    outln!("  cloud: {} [file]{detail}", cloud.status.as_str());
}

/// Print a serialized block as a `label:` heading with one `key: value` line
/// per field. A field with no value (`null`) prints as `unknown`, because the
/// analysis that sets it did not run.
fn print_fields(label: &str, value: &impl serde::Serialize) {
    outln!("  {label}:");
    match serde_json::to_value(value) {
        Ok(serde_json::Value::Object(fields)) => {
            for (key, field) in &fields {
                outln!("    {key}: {}", field_display(field));
            }
        }
        Ok(other) => outln!("    {}", field_display(&other)),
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
    let detail = evidence_detail(section)
        .map(|detail| format!(" ({detail})"))
        .unwrap_or_default();
    outln!(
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
    programmatic::runtime::inspect::benchmark_inspect_file_evidence_bundle_json(
        root,
        threads,
        corpus,
        crate::output_runtime::telemetry_analysis_run_id().as_deref(),
    )
}
fn child_error_message(code: i32, stdout: &str, stderr: &str) -> String {
    structured_child_message(stdout)
        .or_else(|| {
            let trimmed = strip_ansi(stderr.trim());
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        })
        .unwrap_or_else(|| format!("child analysis exited with code {code}"))
}

fn structured_child_message(stdout: &str) -> Option<String> {
    let value = serde_json::from_str::<Value>(stdout.trim()).ok()?;
    value
        .get("message")
        .or_else(|| value.get("error_message"))
        .and_then(Value::as_str)
        .map(strip_ansi)
        .filter(|message| !message.is_empty())
}

fn strip_ansi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        if ch.is_control() && ch != '\n' && ch != '\t' {
            continue;
        }
        output.push(ch);
    }
    output.trim().to_string()
}
