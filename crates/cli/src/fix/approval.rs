//! An approval describes the local planner's output. Only the local plan can write.

use crate::fix::FixFlags;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::{OutputFormat, ResolvedConfig, WorkspaceInfo};
use fallow_engine::change_scope::{ChangeScope, ChangeScopeOwner, ChangeScopeRequest};
use fallow_engine::dead_code::DeadCodeScope;
use fallow_engine::fix_plan::content_hash as hash;
use fallow_engine::fix_plan::{CapturedHashes, GraphFacts, confidence::FixScope};
use fallow_engine::resolved_run::Runnable;
use fallow_engine::workspace_scope::WorkspaceScope;
use fallow_output::{FixEditPlan, FixFileEdit, FixRecheck, FixReplacement};
use fallow_types::identity::dead_code_finding_ids;
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashSet;
use serde_json::Value;

use super::{CommitBatch, FixOptions, run_analyze};

fn relative(root: &Path, path: &Path) -> io::Result<String> {
    let path = dunce::simplified(path);
    for (depth, base) in dunce::simplified(root).ancestors().enumerate() {
        if let Ok(tail) = path.strip_prefix(base)
            && let Some(text) = tail.to_str()
        {
            return Ok(format!(
                "{}{}",
                "../".repeat(depth),
                text.replace(std::path::MAIN_SEPARATOR, "/")
            ));
        }
    }
    Err(io::Error::other(
        "Cannot represent the fix target relative to the project root",
    ))
}

pub(super) fn file_edit(
    root: &Path,
    path: &Path,
    resolved: &Path,
    original: Option<&[u8]>,
    content: &[u8],
) -> io::Result<FixFileEdit> {
    let utf8 = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let before = std::str::from_utf8(original.unwrap_or_default()).map_err(utf8)?;
    let after = std::str::from_utf8(content).map_err(utf8)?;
    Ok(FixFileEdit {
        path: relative(root, path)?,
        resolved_path: relative(root, resolved)?,
        content_hash: original.map_or_else(|| "missing".to_owned(), hash),
        result_hash: hash(content),
        edits: replacements(before, after),
    })
}

/// Keep unchanged lines out of the approval document.
fn replacements(before: &str, after: &str) -> Vec<FixReplacement> {
    let diff = similar::TextDiff::from_lines(before, after);
    let mut offset = 0;
    let mut edits = Vec::new();
    for op in diff.ops() {
        let start = offset;
        offset += op
            .old_range()
            .map(|index| diff.old_lookup()[index].len())
            .sum::<usize>();
        if op.tag() != similar::DiffTag::Equal {
            edits.push(FixReplacement {
                start,
                end: offset,
                text: op
                    .new_range()
                    .map(|index| &diff.new_lookup()[index])
                    .collect(),
            });
        }
    }
    edits
}

pub(super) fn build(
    opts: &FixOptions<'_>,
    run: Runnable<'_>,
    config: &ResolvedConfig,
    finding_ids: Vec<String>,
    plan: &CommitBatch,
) -> io::Result<FixEditPlan> {
    let mut policy = serde_json::json!({
        "config": run.run().config(),
        "config_file": run.run().config_file().value(),
        "fix": config.fix,
        "no_create_config": opts.flags.contains(FixFlags::NO_CREATE_CONFIG),
        "scope": opts.scope,
        "package_baselines": config.workspace_changed_since,
        "diff": crate::report::ci::diff_filter::shared_diff_raw().map(|diff| hash(diff.as_bytes())),
    });
    policy.sort_all_objects();
    Ok(FixEditPlan {
        version: 1,
        analysis_fingerprint: fallow_engine::dead_code::analysis_fingerprint(config),
        policy_hash: hash(&serde_json::to_vec(&policy)?),
        finding_ids,
        files: plan.file_edits()?,
    })
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
pub(super) enum Approval {
    Preview {
        dry_run: bool,
        fixes: Vec<Value>,
        plan: FixEditPlan,
    },
    Plan(FixEditPlan),
}

pub(super) fn read(path: &Path) -> io::Result<Approval> {
    const MAX_PLAN_BYTES: u64 = 64 * 1024 * 1024;
    let bytes = fallow_io::read_guard::read_bytes_bounded(path, MAX_PLAN_BYTES)
        .map_err(io::Error::other)?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) fn validate(
    approval: &Approval,
    current: &FixEditPlan,
    fixes: &[Value],
) -> io::Result<()> {
    let (approved, matches_preview) = match approval {
        Approval::Preview {
            dry_run,
            fixes: records,
            plan,
        } => (plan, *dry_run && records == fixes),
        Approval::Plan(plan) => (plan, true),
    };
    let reason = if approved.version != current.version {
        "Expected a supported dry-run preview"
    } else if approved.policy_hash != current.policy_hash
        || approved.analysis_fingerprint != current.analysis_fingerprint
    {
        "The configuration, policy or analysis inputs changed"
    } else if approved.finding_ids != current.finding_ids {
        "The finding set changed"
    } else if approved.files != current.files || !matches_preview {
        "The file content, target or proposed edits changed"
    } else {
        return Ok(());
    };
    Err(io::Error::new(io::ErrorKind::InvalidInput, reason))
}

pub(super) fn error(opts: &FixOptions<'_>, reason: &dyn std::fmt::Display) -> ExitCode {
    crate::error::emit_input_error(
        &format!(
            "Cannot use this fix plan. {reason}. No fixes were written. Run `fallow fix --dry-run --format json` again with the same scope and review the new plan."
        ),
        opts.output,
    )
}

pub(super) fn record_writes(
    root: &Path,
    fixes: &mut [Value],
    outcome: &super::commit::CommitOutcome,
) {
    let written: super::FxHashSet<_> = outcome
        .written
        .iter()
        .map(|path| fallow_types::path_util::display_relative(root, path))
        .collect();
    for fix in fixes {
        if fix.get("skipped").is_some() {
            continue;
        }
        let target = fix
            .get("path")
            .or_else(|| fix.get("file"))
            .and_then(Value::as_str);
        let applied = target.is_some_and(|path| written.contains(path));
        fix["applied"] = Value::Bool(applied);
        if let Some(record) = fix.as_object_mut() {
            record.remove("dry_run");
            record.remove("proposed_diff");
        }
    }
}

pub(super) fn recheck(
    opts: &FixOptions<'_>,
    context: &super::FinalizeContext<'_>,
    fixes: &[Value],
) -> Result<FixRecheck, ExitCode> {
    let mut project = run_analyze(context.run, context.config, opts.output, true)?;
    let raw = dead_code_finding_ids(&mut project.results);
    let reload = fixes
        .iter()
        .any(|fix| fix["type"] == "add_ignore_exports" && fix["applied"] == true);
    let refreshed;
    let config = if reload {
        refreshed = opts.run.reload()?;
        let (run, config) = configured_run(
            opts,
            crate::cli_production::DeadCodeRun::resolved(&refreshed),
        )?;
        project = run_analyze(run, &config, opts.output, true)?;
        config
    } else {
        context.config.clone()
    };
    narrow_to_report(opts, &config, &project.workspaces, &mut project.results)?;
    let visible = dead_code_finding_ids(&mut project.results);
    let mut result = FixRecheck::default();
    for id in context.ids {
        if visible.binary_search(id).is_ok() {
            result.remaining.push(id.clone());
        } else if raw.binary_search(id).is_ok() {
            result.hidden.push(id.clone());
        } else {
            result.absent.push(id.clone());
        }
    }
    if !opts.flags.contains(FixFlags::QUIET)
        && !matches!(opts.output, fallow_config::OutputFormat::Json)
    {
        eprintln!(
            "Recheck: {} absent, {} hidden, {} still reported.",
            result.absent.len(),
            result.hidden.len(),
            result.remaining.len()
        );
    }
    Ok(result)
}

impl<'a> From<&'a crate::cli_args::Cli> for FixScope<'a> {
    fn from(cli: &'a crate::cli_args::Cli) -> Self {
        Self {
            path: None,
            workspace: cli.workspace.as_deref(),
            changed_workspaces: cli.changed_workspaces.as_deref(),
            changed_since: cli.changed_since.as_deref(),
            no_package_baselines: cli.no_package_baselines,
        }
    }
}
/// Keep only the findings that the report shows. An unknown workspace or a
/// `--changed-workspaces` ref that does not resolve is an input error.
pub(super) fn narrow_to_report(
    opts: &FixOptions<'_>,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    results: &mut AnalysisResults,
) -> Result<(), ExitCode> {
    // The rule pass removes each finding whose rule an `overrides` entry turns
    // `off` for its file, and hides the findings of unused files.
    fallow_engine::dead_code::apply_rule_severities(results, config);
    let flags = &opts.scope;
    let roots = crate::check::filtering::resolve_workspace_scope(
        opts.root,
        flags.workspace,
        flags.changed_workspaces,
        &config.workspace_patterns,
        opts.output,
    )?;
    let roots = WorkspaceScope::with_root(roots, flags.path.as_ref());
    let changed_files = flags
        .changed_since
        .and_then(|git_ref| crate::requests::resolve_changed_since(opts.root, git_ref));
    let change_scope = ChangeScope::resolve(
        ChangeScopeRequest {
            owner: ChangeScopeOwner::Run,
            global_ref: flags.changed_since.is_some(),
            files: changed_files.as_ref(),
            cache: Some(crate::requests::package_baseline_cache()),
            no_package_baselines: flags.no_package_baselines,
        },
        config,
        workspaces,
    )
    .map_err(|err| {
        crate::error::emit_input_error(&format!("Workspace baseline error: {err}"), opts.output)
    })?;
    crate::requests::warn_if_package_baselines_stood_down(&change_scope);
    if crate::requests::comparison_failed() {
        return Err(crate::error::emit_input_error(
            "Cannot limit fixes to the requested files. Fetch the base ref or correct the workspace baselines.",
            opts.output,
        ));
    }
    let diff = crate::report::ci::diff_filter::shared_diff_index();
    let scope = DeadCodeScope {
        workspace_roots: roots.as_ref(),
        changes: Some(&change_scope),
        diff: diff.map(|index| (index, opts.root)),
        files: None,
    };
    fallow_engine::dead_code::apply_scope(results, &scope, config);
    Ok(())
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

/// Keep the graph evidence from the full run when semantic checks narrow the results.
pub(super) fn checked_results(
    mut results: AnalysisResults,
    graph: Option<&fallow_engine::module_graph::RetainedModuleGraph>,
    config: &ResolvedConfig,
    output: OutputFormat,
    quiet: bool,
) -> Result<(AnalysisResults, GraphFacts), ExitCode> {
    let re_exports = graph
        .map(fallow_engine::module_graph::named_re_exports)
        .unwrap_or_default();
    let export_paths: FxHashSet<&Path> = results
        .unused_exports
        .iter()
        .map(|finding| finding.export.path.as_path())
        .collect();
    let imports = graph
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
        let outcome = match fallow_type_aware::refine_type_aware_results_with_config(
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
    Ok((
        results,
        GraphFacts {
            re_exports,
            imports,
        },
    ))
}

/// The analysis facts that the fixers read.
pub(super) struct AnalyzedProject {
    pub(super) results: fallow_types::results::AnalysisResults,
    pub(super) file_hashes: CapturedHashes,
    /// The module graph facts that the export fixer reads.
    pub(super) graph_facts: GraphFacts,
    /// The workspace and source-discovery diagnostics of the analysis, read
    /// after the parse so that read and parse failures are in the list.
    pub(super) diagnostics: Vec<fallow_config::WorkspaceDiagnostic>,
    /// The workspace packages, for the package baselines of the change scope.
    pub(super) workspaces: Vec<fallow_config::WorkspaceInfo>,
}

pub(super) fn configured_run<'a>(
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
            finding_filters_active: true,
        },
        &mut config,
    )?;

    if opts.flags.contains(FixFlags::SHOW_CASCADE) {
        config.runtime = config
            .runtime
            .with(fallow_config::ResolvedConfigFlags::SHOW_CASCADE);
    }

    Ok((run, config))
}

pub(super) fn config_seed(root: &Path) -> String {
    crate::init::build_json_config(&crate::init::detect_project(root))
}
/// Render a unified diff between current and proposed file contents.
pub(super) fn render_unified_diff(path_display: &str, current: &str, proposed: &str) -> String {
    let diff = similar::TextDiff::from_lines(current, proposed);
    let mut out = String::new();
    let _ = writeln!(out, "--- {path_display} (current)");
    let _ = writeln!(out, "+++ {path_display} (proposed)");
    let unified = diff.unified_diff().context_radius(3).to_string();
    out.push_str(&unified);
    out
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacements_preserve_byte_offsets_and_line_endings() {
        for (before, after) in [
            ("", "new file\n"),
            (
                "\u{feff}é\r\nremove\r\nkeep\r\nold",
                "\u{feff}é\r\nkeep\r\nnew",
            ),
            ("remove all", ""),
            ("same\n", "same\n"),
        ] {
            let mut result = before.to_owned();
            for edit in replacements(before, after).into_iter().rev() {
                result.replace_range(edit.start..edit.end, &edit.text);
            }
            assert_eq!(result, after);
        }
    }

    #[test]
    fn approval_distinguishes_creation_from_an_empty_file() {
        let root = Path::new("root");
        let target = root.join("config.json");
        let edit = |bytes| file_edit(root, &target, &target, bytes, b"{}").unwrap();
        assert_eq!(edit(None).content_hash, "missing");
        assert_eq!(
            edit(Some(b"")).content_hash,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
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

    #[test]
    fn unified_diff_renders_additions_against_existing() {
        let current = "{\n  \"rules\": {}\n}\n";
        let proposed = "{\n  \"ignoreExports\": [\n    { \"file\": \"src/a.ts\", \"exports\": [\"*\"] }\n  ],\n  \"rules\": {}\n}\n";
        let diff = render_unified_diff(".fallowrc.json", current, proposed);
        assert!(diff.contains("--- .fallowrc.json (current)"));
        assert!(diff.contains("+++ .fallowrc.json (proposed)"));
        assert!(
            diff.lines()
                .any(|l| l.starts_with("+    { \"file\": \"src/a.ts\""))
        );
    }

    #[test]
    fn apply_missing_config_creates_init_shape_file() {
        use fallow_engine::fix_plan::{ConfigHost, FixSelection, PlanRequest, plan};
        use fallow_types::output_dead_code::DuplicateExportFinding;
        use fallow_types::results::{DuplicateExport, DuplicateLocation};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("tsconfig.json"), "{}").unwrap();
        std::fs::create_dir_all(root.join(".storybook")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"app","devDependencies":{"vitest":"^1","react":"^18"}}"#,
        )
        .unwrap();

        let results = AnalysisResults {
            duplicate_exports: vec![DuplicateExportFinding::with_actions(DuplicateExport {
                export_name: "Card".to_owned(),
                locations: vec![DuplicateLocation {
                    path: root.join("src/components/Button/index.ts"),
                    line: 1,
                    col: 0,
                }],
            })],
            ..Default::default()
        };
        let reader = crate::fix::commit::DiskReader::new(root, None).unwrap();
        let selection = FixSelection::Project(ConfigHost {
            seed: config_seed,
            diff: render_unified_diff,
        });
        let config_target = fallow_config::classify_config_fix_plan(root, None, false);
        let edits = plan(&PlanRequest {
            root,
            results: &results,
            selection,
            config: None,
            scope: None,
            config_target: Some(&config_target),
            reader: &reader,
            captured_hashes: &CapturedHashes::default(),
            graph: &GraphFacts::default(),
            dry_run: false,
            output: OutputFormat::Human,
        });
        assert!(!edits.had_error);
        assert_eq!(edits.records.len(), 1);
        assert_eq!(edits.records[0]["applied"], true);
        assert_eq!(
            edits.records[0]["created_files"],
            serde_json::json!([".fallowrc.json"])
        );
        assert!(reader.bind(edits).commit().failed.is_empty());
        let content = std::fs::read_to_string(root.join(".fallowrc.json")).unwrap();
        let parsed: serde_json::Value =
            jsonc_parser::parse_to_serde_value(&content, &jsonc_parser::ParseOptions::default())
                .expect("seed parses as JSONC");
        let entries = parsed["ignoreExports"].as_array().expect("ignoreExports");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["file"], "src/components/Button/index.ts");
        assert!(parsed["$schema"].is_string(), "seed includes $schema");
        assert!(parsed["entry"].is_array(), "seed includes entry");
        assert!(
            parsed["ignorePatterns"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v == ".storybook/**")),
            "seed includes Storybook ignore pattern"
        );
        assert_eq!(
            parsed["rules"]["unused-dependencies"], "warn",
            "seed includes test-framework rule"
        );
    }
}
