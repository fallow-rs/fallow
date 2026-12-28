//! Plan edits from a full analysis, validate approval, write and recheck.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::change_scope::PackageBaselineCache;
use crate::fix_plan::{
    self, ConfigHost, FixSelection, PlanRequest, SkipReason, SkippedFile,
    catalog::CatalogFixSummary, confidence::*,
};
use crate::programmatic::analysis_context::cancelled_error_message;
use crate::resolved_run::{ResolvedRun, Runnable, SessionAdjustments, SessionAdjustmentsFlags};
use crate::workspace_scope::WorkspaceScope;
use fallow_config::{OutputFormat, ResolvedConfig, ResolvedConfigFlags};
use fallow_output::{FixEditPlan, FixRecheck, IncompleteAnalysisDiagnostic, ProgrammaticError};
use fallow_types::output_dead_code::ReachabilityCaveat;
use fallow_types::results::AnalysisResults;

use super::{DeadCodeRetention, SessionDeadCode, run_dead_code};
#[path = "fix_approval.rs"]
mod approval;
#[path = "fix_commit.rs"]
mod commit;
#[path = "fix_journal.rs"]
pub mod journal;
use approval::AnalyzedProject;
pub use approval::FixApproval;
use commit::{commit_fix_plan, strip_target_sidechannel};

/// How the host authorizes the run.
pub enum FixMode<'a> {
    /// Return proposed edits without building an approval document.
    Preview,
    /// Bind the edits for a saved preview or interactive confirmation.
    PreviewForApproval,
    /// Compare a saved approval with the current plan before writing.
    Apply(&'a FixApproval),
}

impl FixMode<'_> {
    const fn is_preview(&self) -> bool {
        matches!(self, Self::Preview | Self::PreviewForApproval)
    }
    const fn is_approved(&self) -> bool {
        matches!(self, Self::Apply(_))
    }
}

const GATE_OPEN: u8 = 0;
const GATE_WRITING: u8 = 1;
const GATE_STOPPED: u8 = 2;

/// Decides one time whether a fix run writes its files or the host stops it.
///
/// A cancellation flag alone cannot tell the host whether files changed: the
/// host can set it after the last check of the run and before the first
/// write. Here the first caller of [`Self::begin_writes`] and [`Self::stop`]
/// wins, and the other one gets `false`.
#[derive(Debug, Default)]
pub struct WriteGate(AtomicU8);

impl WriteGate {
    /// Claim the writes. `false` when the host stopped the run before.
    pub fn begin_writes(&self) -> bool {
        self.claim(GATE_WRITING)
    }

    /// Stop the run before its first write. Return `false` if another call
    /// already stopped the run or claimed the writes.
    #[must_use]
    pub fn stop(&self) -> bool {
        self.claim(GATE_STOPPED)
    }

    fn claim(&self, state: u8) -> bool {
        self.0
            .compare_exchange(GATE_OPEN, state, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}

/// How a host stops a fix run. The command line has no such stop.
#[derive(Clone, Copy, Default)]
pub struct FixStop<'a> {
    /// Stops the analysis at its next stage boundary.
    pub cancellation: Option<&'a Arc<AtomicBool>>,
    /// Stops the run before its first write.
    pub write_gate: Option<&'a WriteGate>,
}

impl FixStop<'_> {
    fn is_cancelled(&self) -> bool {
        self.cancellation
            .is_some_and(|cancelled| cancelled.load(Ordering::SeqCst))
    }
}

/// Inputs for a project fix. The host resolves command options and supplies
/// the config template and semantic companion.
pub struct FixRequest<'a> {
    /// Dead-code analysis selected by the run.
    pub run: Runnable<'a>,
    /// Config with the host's type-aware and cascade options.
    pub config: &'a ResolvedConfig,
    /// Explicit config path, if any.
    pub config_path: Option<&'a PathBuf>,
    /// Requested operation.
    pub mode: FixMode<'a>,
    /// Format of the preview records.
    pub output: OutputFormat,
    /// Keep a missing config absent.
    pub no_create_config: bool,
    /// Filters included in the approval.
    pub scope: &'a FixScope<'a>,
    /// Workspace selection before the positional path filter.
    pub workspace: Option<WorkspaceScope>,
    /// Parsed patch and the source text committed to the approval.
    pub diff: Option<(&'a fallow_output::DiffIndex, &'a str)>,
    /// Resolve a Git ref and record the result for the host's scope diagnostics.
    pub changed_since: fn(&Path, &str) -> Option<rustc_hash::FxHashSet<PathBuf>>,
    /// Report a package baseline that could not be applied.
    pub report_baselines: fn(&crate::change_scope::ChangeScope),
    /// Package baselines shared with the recheck.
    pub baselines: &'a PackageBaselineCache,
    /// Generate a missing config with the same defaults as project setup.
    pub seed: fn(&Path) -> String,
    /// Resolve the run again after an edit to the config.
    pub reload: &'a dyn Fn() -> Result<(ResolvedRun, ResolvedConfig), ProgrammaticError>,
    /// Verify candidates with the semantic companion when enabled.
    pub refine: fn(&ResolvedConfig, &mut AnalysisResults, bool) -> Result<(), ProgrammaticError>,
    /// How the host stops the run.
    pub stop: FixStop<'a>,
}

/// Owned records and counts for a fix report.
pub struct FixOutput {
    /// Exit status, including a failure to plan or write any target.
    pub exit_code: u8,
    /// Whether the analysis returned any findings in scope.
    pub has_findings: bool,
    /// Preview or apply records, including skips and recheck errors.
    pub fixes: Vec<serde_json::Value>,
    /// The bound JSON preview.
    pub plan: Option<FixEditPlan>,
    /// Finding identities after a write.
    pub recheck: Option<FixRecheck>,
    /// Catalog counts for the human summary.
    pub catalog: CatalogFixSummary,
    /// Messages for the host to display.
    pub messages: Vec<String>,
    dry_run: bool,
    skip_counts: FixSkipCounts,
    blocking: Vec<IncompleteAnalysisDiagnostic>,
}

impl FixOutput {
    /// Build the same report for every host.
    #[must_use]
    pub fn report(&self) -> fallow_output::FixJsonOutput<'_> {
        let fixes = &self.fixes;
        let mut report = fallow_output::build_fix_json_output(fallow_output::FixJsonOutputInput {
            dry_run: self.dry_run,
            fixes,
            skipped_content_changed: self.skip_counts.content_changed,
            skipped_mixed_line_endings: self.skip_counts.mixed_line_endings,
            skipped_low_confidence_exports: self.skip_counts.low_confidence,
            skipped_low_confidence_dependencies: count_withheld_dependency_fixes(fixes),
            skipped_low_confidence_members: count_withheld_member_fixes(fixes),
            skipped_kept_re_exports: count_withheld_export_fixes(fixes, SkipReason::KeptReExport),
            skipped_shared_declarations: count_withheld_export_fixes(
                fixes,
                SkipReason::SharedDeclarationInUse,
            ),
            skipped_test_importers: count_withheld_export_fixes(fixes, SkipReason::TestImporters),
            skipped_kept_imports: count_withheld_export_fixes(fixes, SkipReason::KeptImport),
            incomplete_analysis_diagnostics: &self.blocking,
        });
        report.plan = self.plan.as_ref();
        report.recheck = self.recheck.as_ref();
        report
    }
}

impl FixRequest<'_> {
    fn root(&self) -> &Path {
        &self.config.root
    }
}

fn run_analyze(
    opts: &FixRequest<'_>,
    run: Runnable<'_>,
    config: &ResolvedConfig,
    quiet: bool,
) -> Result<AnalyzedProject, ProgrammaticError> {
    // The session walks the project before it gets the cancellation token.
    if opts.stop.is_cancelled() {
        return Err(cancelled_error_message(
            "Fix cancelled before the analysis.",
        ));
    }
    let mut session = run.open_session_adjusted(SessionAdjustments {
        rules: Some(config.rules.clone()),
        type_aware: Some(config.type_aware.clone()),
        flags: fallow_types::flag_set!(SessionAdjustmentsFlags {
            SHOW_CASCADE: config.show_cascade(),
            QUIET: config.quiet(),
            FEATURE_FLAGS_REQUESTED: config
                .runtime
                .contains(ResolvedConfigFlags::FEATURE_FLAGS_REQUESTED),
            HUMAN_OUTPUT: matches!(config.output, OutputFormat::Human),
        }),
        ..Default::default()
    });
    if let Some(cancellation) = opts.stop.cancellation {
        session = session.with_cancellation(Arc::clone(cancellation));
    }
    let output_struct = run_dead_code(SessionDeadCode {
        session: &session,
        retention: DeadCodeRetention::Graph,
    })
    .map_err(|error| {
        if error.is_cancelled() {
            cancelled_error_message(error.message())
        } else {
            let mut err = ProgrammaticError::new(format!("Analysis error: {error}"), 2);
            if let Some(code) = error.code() {
                err = err.with_code(code);
            }
            err
        }
    })?;
    let diagnostics = session.current_workspace_diagnostics();
    let file_hashes = output_struct.file_hashes;
    let (results, graph_facts) = approval::checked_results(
        output_struct.results,
        output_struct.graph.as_ref(),
        config,
        opts,
        quiet,
    )?;
    Ok(AnalyzedProject {
        results,
        file_hashes,
        graph_facts,
        diagnostics,
        workspaces: session.workspaces().to_vec(),
    })
}

fn plan_edits(
    opts: &FixRequest<'_>,
    project: &AnalyzedProject,
) -> Result<(commit::DiskReader, fix_plan::EditPlan), ProgrammaticError> {
    let config_target = (!project.results.duplicate_exports.is_empty()).then(|| {
        fallow_config::classify_config_fix_plan(
            opts.root(),
            opts.config_path,
            opts.no_create_config,
        )
    });
    let config_file = match &config_target {
        Some(fallow_config::ConfigFixPlan::Edit { config_path }) => Some(config_path.clone()),
        _ => None,
    };
    let reader = commit::DiskReader::new(opts.root(), config_file).map_err(|error| {
        ProgrammaticError::new(format!("Failed to resolve fix root: {error}"), 2)
    })?;
    let edits = fix_plan::plan(&PlanRequest {
        root: opts.root(),
        results: &project.results,
        config: Some(opts.config),
        scope: None,
        captured_hashes: &project.file_hashes,
        reader: &reader,
        graph: &project.graph_facts,
        selection: FixSelection::Project(ConfigHost {
            seed: opts.seed,
            diff: approval::render_unified_diff,
        }),
        config_target: config_target.as_ref(),
        dry_run: true,
        output: if opts.mode.is_approved() {
            OutputFormat::Json
        } else {
            opts.output
        },
    });

    Ok((reader, edits))
}

/// A file outside the edit plan can start to use an export after analysis.
fn sources_match_analysis(hashes: &fix_plan::CapturedHashes) -> bool {
    hashes.iter().all(|(path, &expected)| {
        crate::project_text::read_regular_text(path)
            .is_ok_and(|source| crate::source::source_content_hash(&source) == expected)
    })
}

/// Recompute the local edits and check approval before staging any write.
///
/// # Errors
/// Returns an error if analysis, approval or cancellation prevents the write.
/// The report includes write failures and recheck failures.
pub fn run(opts: &FixRequest<'_>) -> Result<FixOutput, ProgrammaticError> {
    if opts.mode.is_approved() {
        if !*opts.run.run().settings().no_cache.value() {
            return Err(ProgrammaticError::new(
                "Applying fixes requires an analysis with the cache disabled.",
                2,
            ));
        }
        journal::ensure_no_pending(&opts.config.cache_dir, opts.root())?;
    }
    let config = opts.config;
    let run = opts.run;
    let mut project = run_analyze(opts, run, config, config.quiet())?;
    approval::narrow_to_report(opts, config, &project.workspaces, &mut project.results)?;
    let has_findings = project.results.total_findings() != 0;
    let (reader, mut edits) = plan_edits(opts, &project)?;
    let mut failed = edits.had_error;
    let catalog = std::mem::take(&mut edits.catalog);
    let mut fixes = std::mem::take(&mut edits.records);
    let mut messages = std::mem::take(&mut edits.previews);
    let plan = reader.bind(edits);
    let ids = fallow_types::identity::dead_code_finding_ids(&mut project.results);
    let skip_records =
        build_skipped_records(opts.root(), &plan.skipped, opts.output, &mut messages);
    let skip_counts = count_fix_skips(&skip_records);
    fixes.extend(skip_records);
    failed |= plan
        .skipped
        .iter()
        .any(|skip| !skip.reason.is_intentional());
    let blocking = blocking_diagnostics(config, &project.diagnostics, &fixes);
    name_blocking_diagnostics_in_help(&mut fixes, &blocking);

    let preview = if matches!(opts.mode, FixMode::Preview) {
        None
    } else {
        let current =
            approval::build(opts, run, config, ids.clone(), &plan).map_err(approval::error)?;
        if let FixMode::Apply(approved) = opts.mode {
            if failed
                || !sources_match_analysis(&project.file_hashes)
                || run.run().sources_changed()
            {
                return Err(approval::error(
                    "The analysis inputs changed or planning failed",
                ));
            }
            approval::validate(approved, &current, &fixes).map_err(approval::error)?;
            None
        } else {
            Some(current)
        }
    };

    let Some(outcome) = commit_fix_plan(opts, plan, &mut fixes) else {
        return Err(cancelled_error_message(
            "Fix cancelled before the first write. No file was changed.",
        ));
    };
    if opts.mode.is_approved() && matches!(opts.output, OutputFormat::Human) {
        append_apply_messages(&fixes, &mut messages);
    }
    strip_target_sidechannel(&mut fixes);
    failed |= outcome.had_failures();
    for (path, err) in &outcome.failed {
        let relative = path.strip_prefix(opts.root()).unwrap_or(path);
        messages.push(
            fallow_types::display_text::display_text(&format!(
                "Error: failed to write {}: {err}",
                relative.to_string_lossy().replace('\\', "/")
            ))
            .into_owned(),
        );
    }
    let recheck = if outcome.written.is_empty() {
        None
    } else {
        match approval::recheck(opts, &ids, &fixes) {
            Ok(recheck) => Some(recheck),
            Err(error) => {
                failed = true;
                record_recheck_error(error, &mut fixes, &mut messages);
                None
            }
        }
    };
    Ok(FixOutput {
        exit_code: if failed { 2 } else { 0 },
        has_findings,
        dry_run: opts.mode.is_preview(),
        fixes,
        plan: preview,
        recheck,
        catalog,
        messages,
        skip_counts,
        blocking,
    })
}

fn record_recheck_error(
    error: ProgrammaticError,
    fixes: &mut Vec<serde_json::Value>,
    messages: &mut Vec<String>,
) {
    let message = format!("Fallow wrote the fixes. The recheck failed. {error}");
    messages.push(fallow_types::display_text::display_text(&message).into_owned());
    // JSON reports omit host messages. Record the error once, without
    // the flags that count an applied or skipped edit.
    let mut diagnostic = serde_json::json!({
        "type": "recheck_error",
        "message": message,
    });
    if let Some(code) = error.code {
        diagnostic["code"] = code.into();
    }
    if let Some(help) = error.help {
        diagnostic["help"] = help.into();
    }
    fixes.push(diagnostic);
}

/// Approved plans use JSON records. Restore human explanations for withheld
/// edits and report each module marker only after its file was written.
fn append_apply_messages(fixes: &[serde_json::Value], messages: &mut Vec<String>) {
    let mut marked = rustc_hash::FxHashSet::default();
    for fix in fixes {
        if fix["type"] == "add_ignore_exports" && fix["skipped"] == true {
            if let Some(message) = fix["description"].as_str() {
                messages.push(fallow_types::display_text::display_text(message).into_owned());
            }
            continue;
        }
        let Some(path) = fix["path"].as_str() else {
            // The record of a dependency names its manifest in `file`.
            if fix["type"] == "remove_dependency"
                && fix["skipped"] == true
                && let (Some(package), Some(file), Some(help)) = (
                    fix["package"].as_str(),
                    fix["file"].as_str(),
                    fix["help"].as_str(),
                )
            {
                messages.push(
                    fallow_types::display_text::display_text(&format!(
                        "Kept `{package}` in {file}. {help}"
                    ))
                    .into_owned(),
                );
            }
            continue;
        };
        if fix["applied"] == true && fix["adds_module_marker"] == true && marked.insert(path) {
            messages.push(
                fallow_types::display_text::display_text(&format!(
                    "Added `export {{}};` at the end of {path} to keep the file a module."
                ))
                .into_owned(),
            );
        }
        if matches!(
            fix["skip_reason"].as_str(),
            Some("post_edit_check" | "no_safe_edit")
        ) && let Some(help) = fix["help"].as_str()
        {
            messages.push(
                fallow_types::display_text::display_text(&format!(
                    "Kept {path}:{} as it is. {help}",
                    fix["line"]
                ))
                .into_owned(),
            );
        }
    }
}

/// Build JSON entries for files the CommitBatch decided to skip during the
/// hash-precondition check. One entry per skipped file; the orchestrator
/// surfaces them in the same `fixes` array used for applied fixes so
/// the JSON report and the human summary show
/// the diagnostic in one stream.
///
/// The per-file stderr diagnostic is gated on format, never on `--quiet`: a
/// JSON consumer reads the same records off the returned vec, and a human
/// caller must see every mutation fallow refused even when it asked for quiet
/// output. The `Would remove` lines it sits beside are gated the same way.
fn build_skipped_records(
    root: &Path,
    skipped: &[SkippedFile],
    output: OutputFormat,
    messages: &mut Vec<String>,
) -> Vec<serde_json::Value> {
    skipped
        .iter()
        .map(|skip| {
            let relative = skip.path.strip_prefix(root).unwrap_or(&skip.path);
            if !matches!(output, OutputFormat::Json) {
                messages.push(skip.reason.human_message(relative));
            }
            let mut record = serde_json::json!({
                "type": "skipped",
                "path": relative.to_string_lossy().replace('\\', "/"),
                "skipped": true,
                "skip_reason": skip.reason.as_wire_str(),
                "help": skip.reason.help(),
            });
            if !skip.caveats.is_empty() {
                let tokens: Vec<&str> = skip
                    .caveats
                    .iter()
                    .map(|caveat| ReachabilityCaveat::token(*caveat))
                    .collect();
                record["reachability_caveats"] = serde_json::json!(tokens);
            }
            record
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::{
        CommandKind, EnvSnapshot, PlannedAnalysis, RunInputs, SelectionInput, Surface,
    };
    use fallow_types::sourced::{Given, Origin};
    use std::fs;

    const LIB: &str = "export const live = 1;\nexport const gone = 2;\n";

    fn project_with_unused_export(root: &Path) -> ResolvedRun {
        let root = dunce::canonicalize(root).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"name":"app","main":"consumer.js"}"#,
        )
        .unwrap();
        fs::write(root.join("lib.js"), LIB).unwrap();
        fs::write(
            root.join("consumer.js"),
            "\u{feff}import { live } from './lib.js';\r\nconsole.log(live);\r\n",
        )
        .unwrap();
        let mut inputs = RunInputs::new(
            Surface::Cli,
            EnvSnapshot::none().with_cwd(root.clone()),
            CommandKind::Fix,
            SelectionInput::Single(PlannedAnalysis::DeadCode),
        );
        inputs.root = Some(Given {
            value: root,
            origin: Origin::Flag("--root"),
        });
        inputs.no_cache = Some(Given {
            value: true,
            origin: Origin::Flag("--no-cache"),
        });
        crate::resolved_run::resolve_run(&inputs).unwrap()
    }

    fn apply(
        root: &Path,
        gate: &WriteGate,
        refine: fn(&ResolvedConfig, &mut AnalysisResults, bool) -> Result<(), ProgrammaticError>,
    ) -> Result<FixOutput, ProgrammaticError> {
        let resolved = project_with_unused_export(root);
        let runnable = crate::programmatic::run::runnable(&resolved, PlannedAnalysis::DeadCode)?;
        let mut config = runnable.config().clone();
        config.type_aware.enabled = true;
        let request = FixRequest {
            run: runnable,
            config: &config,
            config_path: None,
            mode: FixMode::PreviewForApproval,
            output: OutputFormat::Json,
            no_create_config: true,
            scope: &FixScope::default(),
            workspace: None,
            diff: None,
            changed_since: |_, _| unreachable!(),
            report_baselines: |_| {},
            baselines: &PackageBaselineCache::default(),
            seed: |_| unreachable!(),
            reload: &|| unreachable!(),
            refine: |_, _, _| Ok(()),
            stop: FixStop {
                write_gate: Some(gate),
                cancellation: None,
            },
        };
        let preview = run(&request)?.plan.expect("preview for approval");
        assert_eq!(preview.files.len(), 1);
        assert_eq!(preview.files[0].path, "lib.js");
        run(&FixRequest {
            mode: FixMode::Apply(&FixApproval::Plan(preview)),
            refine,
            ..request
        })
    }

    #[test]
    fn apply_rejects_use_added_after_analysis() {
        let dir = tempfile::tempdir().unwrap();
        let gate = WriteGate::default();
        let result = apply(dir.path(), &gate, |config, _, _| {
            fs::write(
                config.root.join("consumer.js"),
                "import { live, gone } from './lib.js';\nconsole.log(live, gone);\n",
            )
            .unwrap();
            Ok(())
        });
        assert_eq!(fs::read_to_string(dir.path().join("lib.js")).unwrap(), LIB);
        assert!(gate.stop());
        let error = result.err().expect("apply must refuse the stale plan");
        assert_eq!(error.exit_code, 2);
        assert!(error.message.contains("analysis inputs changed"), "{error}");
    }

    #[test]
    fn apply_rejects_missing_source_after_analysis() {
        let dir = tempfile::tempdir().unwrap();
        let gate = WriteGate::default();
        let result = apply(dir.path(), &gate, |config, _, _| {
            let consumer = config.root.join("consumer.js");
            if consumer.exists() {
                fs::remove_file(consumer).unwrap();
            }
            Ok(())
        });
        assert_eq!(fs::read_to_string(dir.path().join("lib.js")).unwrap(), LIB);
        assert!(gate.stop());
        let error = result.err().expect("apply must refuse a missing source");
        assert_eq!(error.exit_code, 2);
        assert!(error.message.contains("analysis inputs changed"), "{error}");
    }

    #[test]
    fn recheck_failure_keeps_write_records() {
        let dir = tempfile::tempdir().unwrap();
        let output = apply(dir.path(), &WriteGate::default(), |config, _, _| {
            if fs::read_to_string(config.root.join("lib.js")).unwrap() != LIB {
                return Err(ProgrammaticError::new("Companion unavailable", 2)
                    .with_code("COMPANION_UNAVAILABLE")
                    .with_help("Check the companion."));
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(output.exit_code, 2);
        assert!(output.recheck.is_none());
        let report = output.report().into_envelope().unwrap();
        assert_eq!(report["total_fixed"], 1);
        assert_eq!(report["skipped"], 0);
        assert!(report.get("recheck").is_none());
        assert!(
            output
                .fixes
                .iter()
                .any(|fix| fix["path"] == "lib.js" && fix["applied"] == true)
        );
        assert!(
            output
                .messages
                .iter()
                .any(|message| message.contains("recheck failed")
                    && message.contains("Companion unavailable"))
        );
        let diagnostic = report["fixes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["type"] == "recheck_error")
            .expect("the report must explain why the recheck failed");
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("Companion unavailable")
        );
        assert_eq!(diagnostic["code"], "COMPANION_UNAVAILABLE");
        assert_eq!(diagnostic["help"], "Check the companion.");
    }
}
