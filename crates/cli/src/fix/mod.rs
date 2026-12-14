use rustc_hash::{FxHashMap, FxHashSet};
use sha2::{Digest, Sha256};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::{CatalogPrecedingCommentPolicy, OutputFormat};
use fallow_engine::fix_plan::exports::{ExportCandidates, blocked_export_names};
use fallow_types::output_dead_code::{MutationEvidence, ReachabilityCaveat};

mod approval;
mod catalog;
mod class_member_boundary;
mod class_members;
mod config;
mod deps;
mod enum_helpers;
mod enum_members;
mod export_list;
mod exports;
mod incomplete_analysis;
mod io;
mod list_imports;
mod plan;
mod scope;
mod source_edits;

pub use fallow_config::is_config_fixable;
pub use scope::FixScope;

use crate::exit_codes::exit_invalid_input;
use plan::SkipMessage;
use plan::{CapturedHashes, CommitOutcome, FixPlan, SkippedFile};

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

/// The entries of a per-file grouping, sorted by path.
///
/// The fixers group their findings in hash maps, which have no order. Each
/// fixer walks its files in this order, so the `--dry-run` lines and the JSON
/// fix entries come out in path order on every run.
fn in_path_order<K: Ord, V>(grouping: impl IntoIterator<Item = (K, V)>) -> Vec<(K, V)> {
    let mut entries: Vec<(K, V)> = grouping.into_iter().collect();
    entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    entries
}

/// Compose the hard error for a `fix` run whose type-aware pass could not run.
///
/// `fix` is the one surface that still stops here, so it is also the one place
/// a user can get stuck. The failure alone does not say that: it names neither
/// the ceiling that most often causes it nor the flag that continues without
/// semantic evidence. Both belong in the message, the way the transport error
/// carries its own install line.
fn type_aware_failure_message(error: &str) -> String {
    format!(
        "Type-aware analysis failed: {error}. Raise the per-request ceiling with \
         FALLOW_TYPE_AWARE_TIMEOUT_SECS (seconds, default 120) when the pass ran out of time, \
         or rerun with --no-type-aware to fix without semantic evidence, which removes more \
         because nothing confirmed the extra findings are unused."
    )
}

fn run_analyze(
    run: fallow_engine::resolved_run::Runnable<'_>,
    config: &fallow_config::ResolvedConfig,
    output: OutputFormat,
    quiet: bool,
) -> Result<AnalyzedProject, ExitCode> {
    let session = crate::cli_production::open_session(run, config)
        .map_err(|e| crate::error::emit_input_error(&format!("Analysis error: {e}"), output))?;
    let output_struct = session
        .analyze_dead_code_keeping_graph()
        .map_err(|e| crate::error::emit_input_error(&format!("Analysis error: {e}"), output))?;
    let mut results = output_struct.results;
    let diagnostics = session.current_workspace_diagnostics();
    let re_exports = output_struct
        .graph
        .as_ref()
        .map(fallow_engine::module_graph::named_re_exports)
        .unwrap_or_default();
    let export_paths: FxHashSet<&Path> = results
        .unused_exports
        .iter()
        .map(|finding| finding.export.path.as_path())
        .collect();
    let imports = output_struct
        .graph
        .as_ref()
        .map(|graph| fallow_engine::module_graph::named_imports_of(graph, &export_paths))
        .unwrap_or_default();
    drop(export_paths);
    if config.type_aware.enabled {
        let projects = config
            .type_aware
            .projects
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        let outcome = match fallow_api::refine_type_aware_results_with_config(
            config,
            &mut results,
            &projects,
            &[],
            true,
            false,
            false,
        ) {
            Ok(outcome) => outcome,
            // `fix` deletes code, so it fails closed where the reporting
            // commands degrade. Degrading a report is conservative: the
            // syntactic set is a superset, so a gate only gets stricter. The
            // same superset applied by a mutating command is the opposite,
            // because the extra entries are exactly the ones a working
            // type-aware pass would have proven live and removed. Asking for
            // `--type-aware` on a command that removes code is asking for that
            // verification, so its absence must stop the run rather than widen
            // the deletion.
            Err(error) => {
                return Err(crate::error::emit_input_error(
                    &type_aware_failure_message(&error.to_string()),
                    output,
                ));
            }
        };
        if let Some(outcome) = outcome {
            if !quiet {
                for warning in &outcome.type_aware.warnings {
                    eprintln!("Type-aware: {warning}");
                }
            }
            let incomplete = outcome
                .type_aware
                .meta
                .identity
                .as_ref()
                .is_some_and(|identity| {
                    identity.completeness != fallow_types::semantic::SemanticCompleteness::Complete
                });
            if config.type_aware.require == fallow_config::TypeAwareRequire::Complete && incomplete
            {
                return Err(crate::error::emit_input_error(
                    "Type-aware completeness is required, but at least one fix candidate was retained because semantic evidence was incomplete.",
                    output,
                ));
            }
        }
    }
    fallow_engine::dead_code::stamp_missing_finding_ids(&mut results, &config.root);
    Ok(AnalyzedProject {
        results,
        file_hashes: output_struct.file_hashes,
        graph_facts: GraphFacts {
            re_exports,
            imports,
        },
        diagnostics,
        workspaces: session.workspaces().to_vec(),
    })
}

/// The analysis facts that the fixers read.
struct AnalyzedProject {
    results: fallow_types::results::AnalysisResults,
    file_hashes: CapturedHashes,
    /// The module graph facts that the export fixer reads.
    graph_facts: GraphFacts,
    /// The workspace and source-discovery diagnostics of the analysis, read
    /// after the parse so that read and parse failures are in the list.
    diagnostics: Vec<fallow_config::WorkspaceDiagnostic>,
    /// The workspace packages, for the package baselines of the change scope.
    workspaces: Vec<fallow_config::WorkspaceInfo>,
}

/// The module graph facts that the export fixer reads.
struct GraphFacts {
    /// Named re-exports, so the export fixer never removes an export that a
    /// kept re-export still names.
    re_exports: Vec<fallow_engine::module_graph::NamedReExport>,
    /// The named and default imports of the files with unused exports, so
    /// the export fixer also removes each import binding that the file
    /// never reads (issue #5822).
    imports: Vec<fallow_engine::module_graph::NamedImport>,
}

#[derive(Clone)]
pub struct FixOptions<'a> {
    pub plan: Option<&'a Path>,
    pub root: &'a Path,
    pub config_path: &'a Option<PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    pub quiet: bool,
    pub emit_output: bool,
    pub dry_run: bool,
    pub yes: bool,
    /// The resolved run of the command. `None` in a test or a benchmark hook,
    /// which loads the config without production mode.
    pub run: crate::cli_production::DeadCodeRun<'a>,
    /// Refuse to create a new fallow config file when none exists. The
    /// duplicate-export config-add path is skipped with an explanatory
    /// entry; source-file fixes proceed normally. Honored by
    /// `fix::config::apply_config_fixes`.
    pub no_create_config: bool,
    pub type_aware: Option<bool>,
    pub type_aware_projects: &'a [PathBuf],
    pub type_aware_require: Option<fallow_config::TypeAwareRequire>,
    /// The positional path and the global scope flags. `fix` plans only the
    /// findings that `dead-code` reports with the same scope; the analysis
    /// itself still runs whole-project so fixability stays sound.
    pub scope: FixScope<'a>,
    /// `--show-cascade`: also fix the export and member findings of unused
    /// files. By default `fix` skips them, as the report hides them.
    pub show_cascade: bool,
}

pub fn run_fix(opts: &FixOptions<'_>) -> ExitCode {
    run_fix_with_count(opts).0
}

pub fn run_fix_with_count(opts: &FixOptions<'_>) -> (ExitCode, usize) {
    let mut fix_count = 0;
    let exit_code = run_fix_impl(opts, &mut fix_count);
    (exit_code, fix_count)
}

fn run_fix_impl(opts: &FixOptions<'_>, fix_count: &mut usize) -> ExitCode {
    let unattended = !opts.dry_run && opts.plan.is_none() && !std::io::stdin().is_terminal();
    if unattended && opts.yes {
        eprintln!(
            "Warning: unattended fix --yes can apply edits that differ from the preview. Save `fallow fix --dry-run --format json` and use `fallow fix --plan <FILE>` after review."
        );
    }
    if unattended && !opts.yes {
        let msg = "fix command requires --yes (or --force) or --plan in non-interactive environments. \
                   Use --dry-run --format json to preview changes first, then pass --plan <FILE>.";
        return crate::error::emit_programmatic_error(
            &fallow_api::ProgrammaticError::new(msg, 2)
                .with_code("FALLOW_FIX_CONFIRMATION_REQUIRED")
                .with_help(
                    "Save `fallow fix --dry-run --format json`, review the preview, then use --plan <FILE> or --yes.",
                ),
            opts.output,
            crate::error::requested_json_style(),
        );
    }

    match execute(opts, fix_count) {
        Ok(code) | Err(code) => code,
    }
}

fn configured_run<'a>(
    opts: &FixOptions<'_>,
    source: crate::cli_production::DeadCodeRun<'a>,
) -> Result<
    (
        fallow_engine::resolved_run::Runnable<'a>,
        fallow_config::ResolvedConfig,
    ),
    ExitCode,
> {
    let (run, mut config) = crate::cli_production::dead_code_config(source)?;
    crate::check::apply_type_aware_overrides_from(
        Some(run.run()),
        opts.output,
        &crate::check::TypeAwareRequest {
            enabled: opts.type_aware,
            config_override: None,
            projects: opts.type_aware_projects,
            require: opts.type_aware_require,
            // `fix` removes no private type leak, so the companion does no
            // API-surface work for the rule.
            issue_filters_active: true,
        },
        &mut config,
    )?;

    if opts.show_cascade {
        config.show_cascade = true;
    }

    Ok((run, config))
}

fn execute(opts: &FixOptions<'_>, fix_count: &mut usize) -> Result<ExitCode, ExitCode> {
    let approved = opts
        .plan
        .map(approval::read)
        .transpose()
        .map_err(|error| approval::error(opts, &error))?;
    let (run, config) = configured_run(opts, opts.run)?;
    let AnalyzedProject {
        mut results,
        file_hashes,
        graph_facts,
        diagnostics,
        workspaces,
    } = run_analyze(run, &config, opts.output, opts.quiet)?;
    scope::narrow_to_report(opts, &config, &workspaces, &mut results)?;
    let bound = opts.plan.is_some()
        || (opts.emit_output && opts.dry_run && matches!(opts.output, OutputFormat::Json));
    if results.total_issues() == 0 && !bound {
        return Ok(if opts.emit_output {
            emit_empty_fix_output(opts)
        } else {
            ExitCode::SUCCESS
        });
    }

    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(opts.root).map_err(|error| {
        crate::error::emit_input_error(&format!("Failed to resolve fix root: {error}"), opts.output)
    })?;
    // Reproduce the preview records before the commit, even for a human apply.
    let mut planning = opts.clone();
    if opts.plan.is_some() {
        planning.dry_run = true;
        planning.output = OutputFormat::Json;
    }
    let (had_write_error, catalog_totals) = apply_all_fixes(ApplyAllFixesInput {
        opts: &planning,
        config: &config,
        results: &results,
        file_hashes: &file_hashes,
        graph_facts: &graph_facts,
        plan: &mut plan,
        fixes: &mut fixes,
    });

    check_source_edits(&planning, (&results, &graph_facts), &mut plan, &mut fixes);
    let ids = fallow_types::identity::dead_code_finding_ids(&mut results);
    let preview = if bound {
        Some(
            approval::build(opts, run, &config, ids.clone(), &mut plan)
                .map_err(|error| approval::error(opts, &error))?,
        )
    } else {
        None
    };

    let exit_code = finalize_fix_run(
        opts,
        plan,
        &mut fixes,
        had_write_error,
        &FinalizeContext {
            run,
            approved,
            ids: &ids,
            preview,
            catalog_totals: &catalog_totals,
            config: &config,
            diagnostics: &diagnostics,
        },
    );
    *fix_count = fixes.len();
    Ok(exit_code)
}

/// Run the post-edit check over the queued source edits, withdraw the fix
/// entries of each dropped edit, and print the preview lines of the kept
/// edits.
fn check_source_edits(
    opts: &FixOptions<'_>,
    (results, graph_facts): (&fallow_types::results::AnalysisResults, &GraphFacts),
    plan: &mut FixPlan,
    fixes: &mut Vec<serde_json::Value>,
) {
    let unused_exports = source_edits::unused_export_names(results);
    let dropped = plan
        .sources_mut()
        .check_edits(&source_edits::PostEditInput {
            unused_exports: &unused_exports,
            re_exports: &graph_facts.re_exports,
        });
    source_edits::withdraw_dropped_fixes((opts.root, &mut *plan), fixes, &dropped, opts.output);
    let previews = plan.take_previews(|path, line| {
        dropped
            .iter()
            .any(|edit| edit.path == path && edit.lines.contains(&line))
    });
    for preview in previews {
        eprintln!("{preview}");
    }
}

/// The run facts that [`finalize_fix_run`] reads besides the plan.
struct FinalizeContext<'a> {
    run: fallow_engine::resolved_run::Runnable<'a>,
    approved: Option<approval::Approval>,
    ids: &'a [String],
    preview: Option<fallow_output::FixEditPlan>,
    catalog_totals: &'a CatalogFixTotals,
    config: &'a fallow_config::ResolvedConfig,
    diagnostics: &'a [fallow_config::WorkspaceDiagnostic],
}

/// Commit the plan, emit output, and compute the exit code after every fixer ran.
fn finalize_fix_run(
    opts: &FixOptions<'_>,
    plan: FixPlan,
    fixes: &mut Vec<serde_json::Value>,
    mut had_write_error: bool,
    context: &FinalizeContext<'_>,
) -> ExitCode {
    let catalog_totals = context.catalog_totals;
    let plan_skip_records = build_skipped_records(opts.root, plan.skipped(), opts.output);
    fixes.extend(plan_skip_records.iter().cloned());

    let has_recoverable_skip = plan
        .skipped()
        .iter()
        .any(|skip| !skip.reason.is_intentional());

    let blocking =
        incomplete_analysis::blocking_diagnostics(context.config, context.diagnostics, fixes);
    incomplete_analysis::name_blocking_diagnostics_in_help(fixes, &blocking);

    if let (Some(approved), Some(current)) = (&context.approved, &context.preview) {
        if had_write_error || has_recoverable_skip || context.run.run().sources_changed() {
            return approval::error(opts, &"The analysis inputs changed or planning failed");
        }
        if let Err(error) = approval::validate(approved, current, fixes) {
            return approval::error(opts, &error);
        }
    }
    let commit_outcome = commit_fix_plan(opts, plan, fixes);
    strip_target_sidechannel(fixes);
    let recheck = if commit_outcome.written.is_empty() {
        None
    } else {
        match approval::recheck(opts, context, fixes) {
            Ok(report) => Some(report),
            Err(code) => {
                eprintln!("Fixes were written, but the finding recheck failed.");
                return code;
            }
        }
    };
    let skip_counts = count_fix_skips(&plan_skip_records);
    if commit_outcome.had_failures() {
        had_write_error = true;
    }
    if has_recoverable_skip {
        had_write_error = true;
    }

    if opts.emit_output
        && let Err(code) = emit_fix_output(&FixOutputInput {
            output: opts.output,
            json_style: opts.json_style,
            quiet: opts.quiet,
            dry_run: opts.dry_run,
            fixes,
            plan: context.preview.as_ref().filter(|_| opts.dry_run),
            recheck: recheck.as_ref(),
            catalog_applied: catalog_totals.applied,
            catalog_skipped: catalog_totals.skipped,
            catalog_comment_lines_removed: catalog_totals.comment_lines_removed,
            content_changed_count: skip_counts.content_changed,
            mixed_line_endings_count: skip_counts.mixed_line_endings,
            low_confidence_count: skip_counts.low_confidence,
            low_confidence_dependency_count: count_withheld_dependency_fixes(fixes),
            low_confidence_member_count: count_withheld_member_fixes(fixes),
            kept_re_export_count: count_withheld_export_fixes(
                fixes,
                plan::SkipReason::KeptReExport,
            ),
            shared_declaration_count: count_withheld_export_fixes(
                fixes,
                plan::SkipReason::SharedDeclarationInUse,
            ),
            test_importer_count: count_withheld_export_fixes(
                fixes,
                plan::SkipReason::TestImporters,
            ),
            kept_import_count: count_withheld_export_fixes(fixes, plan::SkipReason::KeptImport),
            incomplete_analysis_diagnostics: &blocking,
        })
    {
        return code;
    }

    if had_write_error {
        exit_invalid_input()
    } else {
        ExitCode::SUCCESS
    }
}

/// Run every per-issue-type fixer, returning `(had_write_error, catalog_totals)`.
struct ApplyAllFixesInput<'a> {
    opts: &'a FixOptions<'a>,
    config: &'a fallow_config::ResolvedConfig,
    results: &'a fallow_types::results::AnalysisResults,
    file_hashes: &'a CapturedHashes,
    graph_facts: &'a GraphFacts,
    plan: &'a mut FixPlan,
    fixes: &'a mut Vec<serde_json::Value>,
}

fn apply_all_fixes(input: ApplyAllFixesInput<'_>) -> (bool, CatalogFixTotals) {
    let ApplyAllFixesInput {
        opts,
        config,
        results,
        file_hashes,
        graph_facts,
        plan,
        fixes,
    } = input;
    class_members::apply_class_member_fixes(class_members::ClassMemberFixInput {
        root: opts.root,
        findings: &results.unused_class_members,
        hashes: file_hashes,
        plan: &mut *plan,
        output: opts.output,
        dry_run: opts.dry_run,
        fixes: &mut *fixes,
    });

    apply_unused_export_fixes(
        &mut FixApplicationInput {
            root: opts.root,
            results,
            file_hashes,
            plan: &mut *plan,
            output: opts.output,
            dry_run: opts.dry_run,
            fixes: &mut *fixes,
        },
        graph_facts,
    );

    deps::apply_dependency_fixes(&mut deps::DependencyFixInput {
        root: opts.root,
        results,
        hashes: file_hashes,
        plan: &mut *plan,
        output: opts.output,
        dry_run: opts.dry_run,
        fixes: &mut *fixes,
    });

    let mut had_write_error = config::apply_config_fixes(config::ConfigFixInput {
        root: opts.root,
        config_path: opts.config_path.as_ref(),
        results,
        output: opts.output,
        dry_run: opts.dry_run,
        no_create_config: opts.no_create_config,
        plan: &mut *plan,
        fixes,
    });

    apply_unused_enum_member_fixes(&mut FixApplicationInput {
        root: opts.root,
        results,
        file_hashes,
        plan: &mut *plan,
        output: opts.output,
        dry_run: opts.dry_run,
        fixes: &mut *fixes,
    });

    let catalog_totals = apply_catalog_fixes(&mut CatalogFixRequest {
        root: opts.root,
        results,
        file_hashes,
        plan,
        delete_preceding_comments: config.fix.catalog.delete_preceding_comments,
        output: opts.output,
        dry_run: opts.dry_run,
        fixes,
    });
    had_write_error |= catalog_totals.write_error;

    (had_write_error, catalog_totals)
}

fn emit_empty_fix_output(opts: &FixOptions<'_>) -> ExitCode {
    if matches!(
        opts.output,
        OutputFormat::Json | OutputFormat::GithubSummary
    ) {
        let fixes = [];
        match fallow_output::serialize_fix_json_output(fallow_output::FixJsonOutputInput {
            dry_run: opts.dry_run,
            fixes: &fixes,
            skipped_content_changed: 0,
            skipped_mixed_line_endings: 0,
            skipped_low_confidence_exports: 0,
            skipped_low_confidence_dependencies: 0,
            skipped_low_confidence_members: 0,
            skipped_kept_re_exports: 0,
            skipped_shared_declarations: 0,
            skipped_test_importers: 0,
            skipped_kept_imports: 0,
            incomplete_analysis_diagnostics: &[],
        }) {
            Ok(envelope) if matches!(opts.output, OutputFormat::GithubSummary) => {
                return crate::report::github_summary::print_fix_summary(&envelope);
            }
            Ok(envelope) => match opts.json_style.serialize(&envelope) {
                Ok(json) => crate::report::sink::stdoutln!("{json}"),
                Err(e) => {
                    eprintln!("Error: failed to serialize fix output: {e}");
                    return exit_invalid_input();
                }
            },
            Err(e) => {
                eprintln!("Error: failed to serialize fix output: {e}");
                return exit_invalid_input();
            }
        }
    } else if matches!(opts.output, OutputFormat::GithubAnnotations) {
        // The jq layer emits no annotations for `fix` (annotate.sh's `fix)`
        // case is empty); keep the annotation stream empty.
    } else if !opts.quiet {
        eprintln!("No issues to fix.");
    }
    ExitCode::SUCCESS
}

struct FixApplicationInput<'a> {
    root: &'a Path,
    results: &'a fallow_types::results::AnalysisResults,
    file_hashes: &'a CapturedHashes,
    plan: &'a mut FixPlan,
    output: OutputFormat,
    dry_run: bool,
    fixes: &'a mut Vec<serde_json::Value>,
}

fn apply_unused_export_fixes(input: &mut FixApplicationInput<'_>, graph_facts: &GraphFacts) {
    let candidates = ExportCandidates::collect(input.results);
    exports::withhold_test_imported_exports(
        &mut exports::WithheldEntrySink {
            root: input.root,
            plan: input.plan,
            output: input.output,
            dry_run: input.dry_run,
            fixes: input.fixes,
        },
        &candidates.test_imported,
    );
    let unresolved_import_files: FxHashSet<PathBuf> = input
        .results
        .unresolved_imports
        .iter()
        .map(|finding| finding.import.path.clone())
        .collect();
    exports::apply_export_fixes(&mut exports::ExportFixInput {
        root: input.root,
        exports_by_file: &candidates.by_file,
        hashes: input.file_hashes,
        unresolved_import_files: &unresolved_import_files,
        caveats_by_file: &candidates.caveats_by_file,
        re_exports: &graph_facts.re_exports,
        imports: &graph_facts.imports,
        plan: input.plan,
        output: input.output,
        dry_run: input.dry_run,
        fixes: input.fixes,
    });
}

/// Plan the enum-member removals this run has the evidence to perform.
///
/// A member is reported unused when no module the run PARSED accesses it, so
/// a member whose only reference sits in a file the run never read reads as
/// unused exactly like an export does. The gate is asked once per finding via
/// [`MutationEvidence::may_auto_apply_mutation`]; a finding that fails it never
/// reaches the file grouping, and is reported as a withheld entry instead so
/// the JSON stream says what was not done and why.
fn apply_unused_enum_member_fixes(input: &mut FixApplicationInput<'_>) {
    if input.results.unused_enum_members.is_empty() {
        return;
    }
    let mut enum_members_by_file: FxHashMap<PathBuf, Vec<&fallow_types::results::UnusedMember>> =
        FxHashMap::default();
    for finding in &input.results.unused_enum_members {
        if !finding.may_auto_apply_mutation() {
            push_withheld_enum_member_entry(input, finding);
            continue;
        }
        enum_members_by_file
            .entry(finding.member.path.clone())
            .or_default()
            .push(&finding.member);
    }
    if enum_members_by_file.is_empty() {
        return;
    }
    let unused_exports = source_edits::unused_export_names(input.results);
    let blocked = blocked_export_names(input.results);
    let foldable = |path: &Path, name: &str| {
        !blocked.contains(&(path, name))
            && unused_exports
                .get(path)
                .is_some_and(|names| names.contains(name))
    };
    enum_members::apply_enum_member_fixes(enum_members::EnumMemberFixInput {
        root: input.root,
        members_by_file: &enum_members_by_file,
        foldable: &foldable,
        hashes: input.file_hashes,
        plan: input.plan,
        output: input.output,
        dry_run: input.dry_run,
        fixes: input.fixes,
    });
}

/// Emit the skip entry for an enum member the gate withheld. Mirrors the
/// dependency entry: the shared `skip_reason` an agent already branches on,
/// plus the caveat tokens, so a caller gates on the marker rather than parsing
/// prose. Withholding is per member, not per file rewrite, so this never
/// reaches the plan's per-file skip list.
fn push_withheld_enum_member_entry(
    input: &mut FixApplicationInput<'_>,
    finding: &fallow_types::output_dead_code::UnusedEnumMemberFinding,
) {
    let relative = finding
        .member
        .path
        .strip_prefix(input.root)
        .unwrap_or(&finding.member.path);
    let tokens: Vec<&str> = finding
        .reachability_caveats
        .iter()
        .map(|caveat| ReachabilityCaveat::token(*caveat))
        .collect();
    input.fixes.push(serde_json::json!({
        "type": "remove_enum_member",
        "path": relative.to_string_lossy().replace('\\', "/"),
        "line": finding.member.line,
        "parent": finding.member.parent_name,
        "name": finding.member.member_name,
        "applied": false,
        "skipped": true,
        "skip_reason": plan::SkipReason::LowConfidenceIncompleteAnalysis.as_wire_str(),
        "help": plan::SkipReason::LowConfidenceIncompleteAnalysis.help(),
        "reachability_caveats": tokens,
    }));
}

impl CommitOutcome {
    /// Sentinel used by the orchestrator on the dry-run path to avoid
    /// touching disk while still satisfying the post-commit code shape.
    fn empty_for_dry_run() -> Self {
        Self {
            written: rustc_hash::FxHashSet::default(),
            failed: Vec::new(),
        }
    }

    fn had_failures(&self) -> bool {
        !self.failed.is_empty()
    }
}

struct FixOutputInput<'a> {
    plan: Option<&'a fallow_output::FixEditPlan>,
    recheck: Option<&'a fallow_output::FixRecheck>,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
    quiet: bool,
    dry_run: bool,
    fixes: &'a [serde_json::Value],
    catalog_applied: usize,
    catalog_skipped: usize,
    catalog_comment_lines_removed: usize,
    content_changed_count: usize,
    mixed_line_endings_count: usize,
    low_confidence_count: usize,
    low_confidence_dependency_count: usize,
    low_confidence_member_count: usize,
    kept_re_export_count: usize,
    shared_declaration_count: usize,
    test_importer_count: usize,
    kept_import_count: usize,
    incomplete_analysis_diagnostics: &'a [fallow_output::IncompleteAnalysisDiagnostic],
}

struct CatalogFixTotals {
    applied: usize,
    skipped: usize,
    comment_lines_removed: usize,
    write_error: bool,
}

struct CatalogFixRequest<'a> {
    root: &'a Path,
    results: &'a fallow_types::results::AnalysisResults,
    file_hashes: &'a CapturedHashes,
    plan: &'a mut FixPlan,
    delete_preceding_comments: CatalogPrecedingCommentPolicy,
    output: OutputFormat,
    dry_run: bool,
    fixes: &'a mut Vec<serde_json::Value>,
}

struct FixSkipCounts {
    content_changed: usize,
    mixed_line_endings: usize,
    low_confidence: usize,
}

fn count_fix_skips(records: &[serde_json::Value]) -> FixSkipCounts {
    let count_reason = |reason: &str| {
        records
            .iter()
            .filter(|record| {
                record
                    .get("skip_reason")
                    .and_then(serde_json::Value::as_str)
                    == Some(reason)
            })
            .count()
    };
    let low_confidence = records
        .iter()
        .filter(|record| {
            matches!(
                record
                    .get("skip_reason")
                    .and_then(serde_json::Value::as_str),
                Some(
                    "low_confidence_off_graph"
                        | "low_confidence_unresolved_imports"
                        | "low_confidence_incomplete_analysis"
                )
            )
        })
        .count();
    FixSkipCounts {
        content_changed: count_reason("content_changed"),
        mixed_line_endings: count_reason("mixed_line_endings"),
        low_confidence,
    }
}

/// Count the `remove-dependency` writes withheld because the finding carried a
/// reachability caveat. These never reach the plan (the withholding is per
/// package, not per file), so they are counted off the emitted entries.
fn count_withheld_dependency_fixes(fixes: &[serde_json::Value]) -> usize {
    fixes
        .iter()
        .filter(|fix| {
            fix.get("type").and_then(serde_json::Value::as_str) == Some("remove_dependency")
                && fix.get("skip_reason").and_then(serde_json::Value::as_str)
                    == Some("low_confidence_incomplete_analysis")
        })
        .count()
}

/// Count the member writes withheld because the finding carried a reachability
/// caveat. Withheld per member rather than per file rewrite, so like the
/// dependency counter these are read off the emitted entries instead of the
/// plan's skip list.
///
/// Both member removals count here. `skipped_low_confidence_members` is named
/// for the shape, not for one kind, and a class member whose removal the
/// sidecar had approved is withheld for exactly the reason an enum member is:
/// a member access is credited from any module the run parsed, so any file it
/// did not read can hide one.
fn count_withheld_member_fixes(fixes: &[serde_json::Value]) -> usize {
    fixes
        .iter()
        .filter(|fix| {
            matches!(
                fix.get("type").and_then(serde_json::Value::as_str),
                Some("remove_enum_member" | "remove_class_member")
            ) && fix.get("skip_reason").and_then(serde_json::Value::as_str)
                == Some("low_confidence_incomplete_analysis")
        })
        .count()
}

/// Count the export removals withheld for `reason`. Withheld per export, so
/// they are read off the emitted entries.
fn count_withheld_export_fixes(fixes: &[serde_json::Value], reason: plan::SkipReason) -> usize {
    fixes
        .iter()
        .filter(|fix| {
            fix.get("skip_reason").and_then(serde_json::Value::as_str) == Some(reason.as_wire_str())
        })
        .count()
}

fn apply_catalog_fixes(request: &mut CatalogFixRequest<'_>) -> CatalogFixTotals {
    let summary = catalog::apply_catalog_fixes(catalog::CatalogFixInput {
        root: request.root,
        entries: &request.results.unused_catalog_entries,
        groups: &request.results.empty_catalog_groups,
        preceding_comment_policy: request.delete_preceding_comments,
        hashes: request.file_hashes,
        plan: &mut *request.plan,
        output: request.output,
        dry_run: request.dry_run,
        fixes: &mut *request.fixes,
    });
    CatalogFixTotals {
        applied: summary.applied,
        skipped: summary.skipped,
        comment_lines_removed: summary.comment_lines_removed,
        write_error: summary.write_error,
    }
}

fn commit_fix_plan(
    opts: &FixOptions<'_>,
    plan: FixPlan,
    fixes: &mut [serde_json::Value],
) -> CommitOutcome {
    if opts.dry_run {
        return CommitOutcome::empty_for_dry_run();
    }
    let outcome = plan.commit();
    if opts.plan.is_some() {
        approval::record_writes(opts.root, fixes, &outcome);
    }
    let batch_aborted = outcome.written.is_empty() && !outcome.failed.is_empty();
    patch_applied_field_on_failure(fixes, opts.root, &outcome.failed, batch_aborted);
    outcome
}

fn emit_fix_output(input: &FixOutputInput<'_>) -> Result<(), ExitCode> {
    if matches!(
        input.output,
        OutputFormat::Json | OutputFormat::GithubSummary
    ) {
        let mut report = fallow_output::build_fix_json_output(fallow_output::FixJsonOutputInput {
            dry_run: input.dry_run,
            fixes: input.fixes,
            skipped_content_changed: input.content_changed_count,
            skipped_mixed_line_endings: input.mixed_line_endings_count,
            skipped_low_confidence_exports: input.low_confidence_count,
            skipped_low_confidence_dependencies: input.low_confidence_dependency_count,
            skipped_low_confidence_members: input.low_confidence_member_count,
            skipped_kept_re_exports: input.kept_re_export_count,
            skipped_shared_declarations: input.shared_declaration_count,
            skipped_test_importers: input.test_importer_count,
            skipped_kept_imports: input.kept_import_count,
            incomplete_analysis_diagnostics: input.incomplete_analysis_diagnostics,
        });
        report.plan = input.plan;
        report.recheck = input.recheck;
        match serde_json::to_value(report) {
            Ok(envelope) if matches!(input.output, OutputFormat::GithubSummary) => {
                let _ = crate::report::github_summary::print_fix_summary(&envelope);
            }
            Ok(envelope) => match input.json_style.serialize(&envelope) {
                Ok(json) => crate::report::sink::stdoutln!("{json}"),
                Err(e) => {
                    eprintln!("Error: failed to serialize fix output: {e}");
                    return Err(exit_invalid_input());
                }
            },
            Err(e) => {
                eprintln!("Error: failed to serialize fix output: {e}");
                return Err(exit_invalid_input());
            }
        }
    } else if matches!(input.output, OutputFormat::GithubAnnotations) {
        // The jq layer emits no annotations for `fix` (annotate.sh's `fix)`
        // case is empty); keep the annotation stream empty.
    } else {
        emit_human_summary(&HumanSummaryInput {
            quiet: input.quiet,
            dry_run: input.dry_run,
            fixes: input.fixes,
            catalog_applied: input.catalog_applied,
            catalog_skipped: input.catalog_skipped,
            catalog_comment_lines_removed: input.catalog_comment_lines_removed,
            content_changed_count: input.content_changed_count,
            mixed_line_endings_count: input.mixed_line_endings_count,
            low_confidence_count: input.low_confidence_count,
            low_confidence_dependency_count: input.low_confidence_dependency_count,
            low_confidence_member_count: input.low_confidence_member_count,
            kept_re_export_count: input.kept_re_export_count,
            shared_declaration_count: input.shared_declaration_count,
            test_importer_count: input.test_importer_count,
            kept_import_count: input.kept_import_count,
            incomplete_analysis_diagnostics: input.incomplete_analysis_diagnostics,
        });
    }
    Ok(())
}

/// Build JSON entries for files the FixPlan decided to skip during the
/// hash-precondition check. One entry per skipped file; the orchestrator
/// surfaces them in the same `fixes` array used for applied fixes so
/// downstream consumers (JSON renderer, human summary, jq scripts) see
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
) -> Vec<serde_json::Value> {
    skipped
        .iter()
        .map(|skip| {
            let relative = skip.path.strip_prefix(root).unwrap_or(&skip.path);
            if !matches!(output, OutputFormat::Json) {
                eprintln!("{}", skip.reason.human_message(relative));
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

/// Walk every fix entry produced by the per-issue-type fixers and flip
/// `applied` to false for any entry whose target path landed in the
/// commit's `failed` set. The fixer pushed entries with optimistic
/// `applied: true`; this is the post-commit correction.
fn patch_applied_field_on_failure(
    fixes: &mut [serde_json::Value],
    root: &Path,
    failed: &[(PathBuf, std::io::Error)],
    batch_aborted: bool,
) {
    if failed.is_empty() {
        return;
    }
    let failed_paths: rustc_hash::FxHashSet<PathBuf> =
        failed.iter().map(|(p, _)| p.clone()).collect();
    for (path, err) in failed {
        let relative = path.strip_prefix(root).unwrap_or(path);
        eprintln!(
            "Error: failed to write {}: {err}",
            relative.to_string_lossy().replace('\\', "/")
        );
    }
    for entry in fixes.iter_mut() {
        let target = entry.get("__target").and_then(|v| v.as_str());
        let Some(target_str) = target else { continue };
        if batch_aborted || failed_paths.contains(&PathBuf::from(target_str)) {
            entry["applied"] = serde_json::json!(false);
        }
    }
}

/// Remove the orchestrator-private `__target` correlation field from
/// every fix entry before serialization. The field is an implementation
/// detail; the public JSON shape stays unchanged.
fn strip_target_sidechannel(fixes: &mut [serde_json::Value]) {
    for entry in fixes.iter_mut() {
        if let Some(obj) = entry.as_object_mut() {
            obj.remove("__target");
        }
    }
}

/// Print the human stderr summary block at the end of a fix run.
///
/// Ordering rationale: the most actionable next step (`pnpm install`)
/// follows the success line so users see what to do next before any
/// residual-work warnings. Skipped-entry counts come last because they
/// describe work the user opted out of rather than work they need to
/// do right now.
struct HumanSummaryInput<'a> {
    /// Suppresses the progress half of the summary only. What fallow REFUSED
    /// to change is never suppressed; see [`emit_human_summary`].
    quiet: bool,
    dry_run: bool,
    fixes: &'a [serde_json::Value],
    catalog_applied: usize,
    catalog_skipped: usize,
    catalog_comment_lines_removed: usize,
    content_changed_count: usize,
    mixed_line_endings_count: usize,
    low_confidence_count: usize,
    low_confidence_dependency_count: usize,
    low_confidence_member_count: usize,
    kept_re_export_count: usize,
    shared_declaration_count: usize,
    test_importer_count: usize,
    kept_import_count: usize,
    incomplete_analysis_diagnostics: &'a [fallow_output::IncompleteAnalysisDiagnostic],
}

/// Emit the human fix summary, split by what `--quiet` may drop.
///
/// `--quiet` drops progress: the created-config notices, the `Fixed N issue(s)`
/// / `Dry run complete` line, and the post-fix `pnpm install` reminder. It does
/// NOT drop what fallow refused to change. `Would remove` lines are gated on
/// format alone, so suppressing only the withheld half turned a quiet plan that
/// is partial into one that reads as complete.
fn emit_human_summary(input: &HumanSummaryInput<'_>) {
    if !input.quiet {
        emit_created_config_messages(input.fixes);
        emit_fix_count_line(
            input.dry_run,
            input.fixes,
            input.catalog_comment_lines_removed,
        );
        if !input.dry_run && input.catalog_applied > 0 {
            eprintln!(
                "Catalog entries were removed from pnpm-workspace.yaml. Run `pnpm install` to refresh pnpm-lock.yaml.",
            );
        }
    }
    emit_residual_skip_warnings(input);
    incomplete_analysis::print_blocking_diagnostics(
        input.fixes,
        input.incomplete_analysis_diagnostics,
    );
}

fn emit_created_config_messages(fixes: &[serde_json::Value]) {
    for fix in fixes {
        if fix.get("type").and_then(serde_json::Value::as_str) != Some("add_ignore_exports")
            || fix.get("applied").and_then(serde_json::Value::as_bool) != Some(true)
        {
            continue;
        }
        let Some(target) = fix
            .get("created_files")
            .and_then(serde_json::Value::as_array)
            .and_then(|files| files.first())
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        let entry_count = fix
            .get("entries")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len);
        eprintln!(
            "Created {target} with {entry_count} ignoreExports rule(s). Check it in alongside the source edits."
        );
    }
}

/// Print the leading dry-run notice or `Fixed N issue(s)` count line.
fn emit_fix_count_line(
    dry_run: bool,
    fixes: &[serde_json::Value],
    catalog_comment_lines_removed: usize,
) {
    if dry_run {
        eprintln!("Dry run complete. No files were modified.");
        return;
    }
    let fixed_count = fallow_output::count_applied_fixes(fixes);
    if catalog_comment_lines_removed > 0 {
        let line_word = if catalog_comment_lines_removed == 1 {
            "line"
        } else {
            "lines"
        };
        eprintln!(
            "Fixed {fixed_count} issue(s) (+{catalog_comment_lines_removed} catalog comment {line_word})."
        );
    } else {
        eprintln!("Fixed {fixed_count} issue(s).");
    }
}

/// Print the trailing skipped-entry warning lines (catalog guards, hash
/// mismatch, mixed line endings, low-confidence exports).
///
/// Every line here names a mutation fallow declined to make, so none of them
/// honour `--quiet`. See [`emit_human_summary`].
fn emit_residual_skip_warnings(input: &HumanSummaryInput<'_>) {
    for warning in residual_skip_warnings(input) {
        if let Some(line) = warning.render() {
            eprintln!("{line}");
        }
    }
}

/// One residual skip line: `{prefix}{count} {noun}{suffix}`, printed only
/// when `count` is above zero.
struct SkipWarning {
    count: usize,
    prefix: &'static str,
    singular: &'static str,
    plural: &'static str,
    suffix: &'static str,
}

impl SkipWarning {
    fn render(&self) -> Option<String> {
        if self.count == 0 {
            return None;
        }
        let noun = if self.count == 1 {
            self.singular
        } else {
            self.plural
        };
        Some(format!(
            "{}{} {noun}{}",
            self.prefix, self.count, self.suffix
        ))
    }
}

fn residual_skip_warnings(input: &HumanSummaryInput<'_>) -> [SkipWarning; 10] {
    [
        SkipWarning {
            count: input.catalog_skipped,
            prefix: "Skipped ",
            singular: "catalog entry",
            plural: "catalog entries",
            suffix: " with hardcoded consumers or other guards (run with --format json for details).",
        },
        SkipWarning {
            count: input.content_changed_count,
            prefix: "Skipped ",
            singular: "file",
            plural: "files",
            suffix: " that changed since `fallow dead-code` ran. Re-run `fallow fix` to refresh the analysis.",
        },
        SkipWarning {
            count: input.mixed_line_endings_count,
            prefix: "Skipped ",
            singular: "file",
            plural: "files",
            suffix: " with mixed CRLF/LF line endings or a bare CR line ending. Normalize each file (`dos2unix <path>` or `git config core.autocrlf input` + re-checkout) before re-running.",
        },
        SkipWarning {
            count: input.low_confidence_count,
            prefix: "Kept unused exports in ",
            singular: "file",
            plural: "files",
            suffix: " where consumers may be invisible to fallow (test, mock, and fixture directories, files with unresolved imports, or files whose verdict rests on a source the run did not fully analyze). Still listed by `fallow dead-code`; remove by hand if you have confirmed they are unused.",
        },
        SkipWarning {
            count: input.low_confidence_dependency_count,
            prefix: "Kept ",
            singular: "declared package",
            plural: "declared packages",
            suffix: " whose only import may sit in a file this run did not fully read. Resolve the paths listed below, then re-run `fallow fix`.",
        },
        SkipWarning {
            count: input.low_confidence_member_count,
            prefix: "Kept ",
            singular: "unused enum member",
            plural: "unused enum members",
            suffix: " whose only reference may sit in a file this run did not fully analyze. Resolve the paths listed below, then re-run `fallow fix`.",
        },
        SkipWarning {
            count: input.kept_re_export_count,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " that a kept re-export still names. Removing them would break that re-export. Remove the re-export first (run with --format json for each entry), then re-run `fallow fix`.",
        },
        SkipWarning {
            count: input.shared_declaration_count,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " whose `export` keyword also exports a name that is in use, as in `export const { a, b } = x;`. Move each unused name to a declaration without `export` by hand (run with --format json for each entry).",
        },
        SkipWarning {
            count: input.test_importer_count,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " that a test, story, fixture or other file outside the production scope imports. Removing them would break that import. Change or remove the import first (run with --format json for each entry), then re-run `fallow fix --production`.",
        },
        SkipWarning {
            count: input.kept_import_count,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " that a file still imports without a read of the binding, where fix cannot remove that import. Remove the import by hand (run with --format json for each entry), then re-run `fallow fix`.",
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_batch_and_single_document_export_plans_agree() {
        use fallow_api::fix_plan::exports::plan_export_keyword_removals;
        use fallow_types::output_dead_code::{TestImporters, UnusedExportFinding};
        use fallow_types::results::{AnalysisResults, UnusedExport};
        use plan::SkipReason;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("module.ts");
        let prefix = "/* café */ ";
        let source = format!("{prefix}export const a = 1, b = 2;\r\n");
        std::fs::write(&path, &source).unwrap();
        let finding = |name: &str| {
            UnusedExportFinding::with_actions(UnusedExport {
                path: path.clone(),
                export_name: name.to_owned(),
                line: 1,
                col: 0,
                span_start: 0,
                is_type_only: false,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            })
        };
        let mut imported = finding("b");
        imported.test_importers =
            TestImporters::from_files(vec![dir.path().join("module.test.ts")]);
        let mut caveated = finding("b");
        caveated.reachability_caveats = vec![ReachabilityCaveat::IncompleteImportGraph];

        for (findings, expected) in [
            (vec![finding("a"), finding("b")], None),
            (vec![finding("a")], Some(SkipReason::SharedDeclarationInUse)),
            (
                vec![finding("a"), imported],
                Some(SkipReason::TestImporters),
            ),
            (
                vec![finding("a"), caveated],
                Some(SkipReason::LowConfidenceIncompleteAnalysis),
            ),
        ] {
            let results = AnalysisResults {
                unused_exports: findings,
                ..Default::default()
            };
            let single = plan_export_keyword_removals(&results, &path, &source, 0..=0);
            let mut plan = FixPlan::for_root(dir.path()).unwrap();
            let mut fixes = Vec::new();
            apply_unused_export_fixes(
                &mut FixApplicationInput {
                    root: dir.path(),
                    results: &results,
                    file_hashes: &CapturedHashes::default(),
                    plan: &mut plan,
                    output: OutputFormat::Json,
                    dry_run: true,
                    fixes: &mut fixes,
                },
                &GraphFacts {
                    imports: vec![],
                    re_exports: vec![],
                },
            );
            let mut batch = std::mem::take(plan.sources_mut());
            assert!(
                batch
                    .check_edits(&source_edits::PostEditInput {
                        unused_exports: &source_edits::unused_export_names(&results),
                        re_exports: &[],
                    })
                    .is_empty()
            );
            let rewrites = batch.into_rewrites();
            assert_eq!(single.is_empty(), rewrites.is_empty(), "{expected:?}");
            if let Some(reason) = expected {
                assert!(single.is_empty(), "{reason:?}");
                assert!(
                    plan.skipped().iter().any(|skip| skip.reason == reason)
                        || fixes
                            .iter()
                            .any(|fix| fix["skip_reason"] == reason.as_wire_str()),
                    "{reason:?}"
                );
            } else {
                assert_eq!(single.len(), results.unused_exports.len());
                for removal in single {
                    let edit = removal.edit;
                    let range = edit.start as usize..edit.end as usize;
                    assert_eq!(range, prefix.len()..prefix.len() + "export ".len());
                    assert!(edit.replacement.is_empty());
                    let mut after = source.clone();
                    after.replace_range(range, &edit.replacement);
                    assert_eq!(rewrites[0].2, after.as_bytes());
                }
            }
        }
    }

    #[test]
    fn content_changed_skip_reports_how_to_refresh_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("source.ts");
        let original = "export const value = 1;\n";
        std::fs::write(&file, original).unwrap();
        let mut hashes = CapturedHashes::default();
        hashes.insert(
            file.clone(),
            xxhash_rust::xxh3::xxh3_64(original.as_bytes()),
        );
        let mut plan = FixPlan::for_root(dir.path()).unwrap();
        assert!(plan::read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan).is_some());

        let changed = "export const value = 2;\n";
        std::fs::write(&file, changed).unwrap();
        assert!(plan::read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan).is_none());
        let records = build_skipped_records(dir.path(), plan.skipped(), OutputFormat::Json);
        assert_eq!(records[0]["skip_reason"], "content_changed");
        assert_eq!(
            records[0]["help"],
            "Save a new preview with `fallow fix --dry-run --format json`. After approval, apply it with `fallow fix --plan <FILE>`."
        );
        assert_eq!(std::fs::read_to_string(file).unwrap(), changed);
    }

    #[test]
    fn aborted_batch_marks_every_planned_fix_unapplied() {
        let root = Path::new("/project");
        let changed = root.join("changed.ts");
        let untouched = root.join("untouched.ts");
        let mut fixes = vec![
            serde_json::json!({
                "applied": true,
                "__target": changed.display().to_string(),
            }),
            serde_json::json!({
                "applied": true,
                "__target": untouched.display().to_string(),
            }),
        ];
        let failed = vec![(
            changed,
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "target changed"),
        )];

        patch_applied_field_on_failure(&mut fixes, root, &failed, true);

        assert_eq!(fixes[0]["applied"], false);
        assert_eq!(fixes[1]["applied"], false);
    }

    #[test]
    fn type_aware_failure_names_both_ways_forward() {
        let message = type_aware_failure_message("sidecar timed out after 120s");

        assert!(
            message.starts_with("Type-aware analysis failed: sidecar timed out after 120s"),
            "the original failure must stay first: {message}"
        );
        assert!(
            message.contains("FALLOW_TYPE_AWARE_TIMEOUT_SECS"),
            "the ceiling is the usual cause, so name the knob: {message}"
        );
        assert!(
            message.contains("--no-type-aware"),
            "the user must know fix can run without semantic evidence: {message}"
        );
    }
}
