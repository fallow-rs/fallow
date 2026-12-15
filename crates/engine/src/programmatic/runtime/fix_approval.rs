//! An approval describes the local planner's output. Only the local plan can write.

use fallow_output::ProgrammaticError;
use std::fmt::Write as _;
use std::io;
use std::path::Path;

use crate::change_scope::{ChangeScope, ChangeScopeOwner, ChangeScopeRequest};
use crate::dead_code::DeadCodeScope;
use crate::fix_plan::content_hash as hash;
use crate::fix_plan::{CapturedHashes, GraphFacts};
use crate::resolved_run::Runnable;
use crate::workspace_scope::WorkspaceScope;
use fallow_config::{ResolvedConfig, WorkspaceInfo};
use fallow_output::{FixEditPlan, FixFileEdit, FixRecheck, FixReplacement};
use fallow_types::identity::dead_code_finding_ids;
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashSet;
use serde_json::Value;

use super::commit::CommitBatch;
use super::{FixRequest, run_analyze};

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
    opts: &FixRequest<'_>,
    run: Runnable<'_>,
    config: &ResolvedConfig,
    finding_ids: Vec<String>,
    plan: &CommitBatch,
) -> io::Result<FixEditPlan> {
    let mut policy = serde_json::json!({
        "config": run.run().config(),
        "config_file": run.run().config_file().value(),
        "fix": config.fix,
        "no_create_config": opts.no_create_config,
        "scope": opts.scope,
        "package_baselines": config.workspace_changed_since,
        "diff": opts.diff.map(|(_, raw)| hash(raw.as_bytes())),
    });
    policy.sort_all_objects();
    Ok(FixEditPlan {
        version: 1,
        analysis_fingerprint: crate::dead_code::analysis_fingerprint(config),
        policy_hash: hash(&serde_json::to_vec(&policy)?),
        finding_ids,
        files: plan.file_edits()?,
    })
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
/// An approved preview or the plan it contains. The runner recomputes all edits.
pub enum FixApproval {
    /// Complete JSON output from a dry run.
    Preview {
        /// The preview must come from a dry run.
        dry_run: bool,
        /// Records as shown to the user.
        fixes: Vec<Value>,
        /// Inputs and edits that the user approved.
        plan: FixEditPlan,
    },
    /// An approved plan without the surrounding report.
    Plan(FixEditPlan),
}

pub(super) fn validate(
    approval: &FixApproval,
    current: &FixEditPlan,
    fixes: &[Value],
) -> io::Result<()> {
    let (approved, matches_preview) = match approval {
        FixApproval::Preview {
            dry_run,
            fixes: records,
            plan,
        } => (plan, *dry_run && records == fixes),
        FixApproval::Plan(plan) => (plan, true),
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

pub(super) fn error(reason: impl std::fmt::Display) -> ProgrammaticError {
    ProgrammaticError::new(
        format!(
            "Cannot use this fix plan. {reason}. No fixes were written. Run `fallow fix --dry-run --format json` again with the same scope and review the new plan."
        ),
        2,
    )
}

pub(super) fn record_writes(
    root: &Path,
    fixes: &mut [Value],
    outcome: &super::commit::CommitOutcome,
) {
    let written: FxHashSet<_> = outcome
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
    opts: &FixRequest<'_>,
    ids: &[String],
    fixes: &[Value],
) -> Result<FixRecheck, ProgrammaticError> {
    let mut project = run_analyze(opts, opts.run, opts.config, true)?;
    let raw = dead_code_finding_ids(&mut project.results);
    let reload = fixes
        .iter()
        .any(|fix| fix["type"] == "add_ignore_exports" && fix["applied"] == true);
    let refreshed;
    let config = if reload {
        refreshed = (opts.reload)()?;
        let run = crate::programmatic::run::runnable(
            &refreshed.0,
            fallow_config::PlannedAnalysis::DeadCode,
        )?;
        project = run_analyze(opts, run, &refreshed.1, true)?;
        &refreshed.1
    } else {
        opts.config
    };
    narrow_to_report(opts, config, &project.workspaces, &mut project.results)?;
    let visible = dead_code_finding_ids(&mut project.results);
    let mut result = FixRecheck::default();
    for id in ids {
        if visible.binary_search(id).is_ok() {
            result.remaining.push(id.clone());
        } else if raw.binary_search(id).is_ok() {
            result.hidden.push(id.clone());
        } else {
            result.absent.push(id.clone());
        }
    }
    Ok(result)
}

/// Keep only the findings that the report shows. An unknown workspace or a
/// `--changed-workspaces` ref that does not resolve is an input error.
pub(super) fn narrow_to_report(
    opts: &FixRequest<'_>,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    results: &mut AnalysisResults,
) -> Result<(), ProgrammaticError> {
    // The rule pass removes each finding whose rule an `overrides` entry turns
    // `off` for its file, and hides the findings of unused files.
    crate::dead_code::apply_rule_severities(results, config);
    let flags = opts.scope;
    let roots = WorkspaceScope::with_root(opts.workspace.clone(), flags.path.as_ref());
    let changed_files = flags
        .changed_since
        .and_then(|git_ref| (opts.changed_since)(opts.root(), git_ref));
    let change_scope = ChangeScope::resolve(
        ChangeScopeRequest {
            owner: ChangeScopeOwner::Run,
            global_ref: flags.changed_since.is_some(),
            files: changed_files.as_ref(),
            cache: Some(opts.baselines),
            no_package_baselines: flags.no_package_baselines,
        },
        config,
        workspaces,
    )
    .map_err(|err| ProgrammaticError::new(format!("Workspace baseline error: {err}"), 2))?;
    (opts.report_baselines)(&change_scope);
    if (flags.changed_since.is_some() && changed_files.is_none())
        || change_scope
            .request_outcome()
            .is_some_and(|entry| entry.status == fallow_output::RequestStatus::NotApplied)
    {
        return Err(ProgrammaticError::new(
            "Cannot limit fixes to the requested files. Fetch the base ref or correct the workspace baselines.",
            2,
        ));
    }
    let scope = DeadCodeScope {
        workspace_roots: roots.as_ref(),
        changes: Some(&change_scope),
        diff: opts.diff.map(|(index, _)| (index, opts.root())),
        files: None,
    };
    crate::dead_code::apply_scope(results, &scope, config);
    Ok(())
}

/// Keep the graph evidence from the full run when semantic checks narrow the results.
pub(super) fn checked_results(
    mut results: AnalysisResults,
    graph: Option<&crate::module_graph::RetainedModuleGraph>,
    config: &ResolvedConfig,
    opts: &FixRequest<'_>,
    quiet: bool,
) -> Result<(AnalysisResults, GraphFacts), ProgrammaticError> {
    let re_exports = graph
        .map(crate::module_graph::named_re_exports)
        .unwrap_or_default();
    let export_paths: FxHashSet<&Path> = results
        .unused_exports
        .iter()
        .map(|finding| finding.export.path.as_path())
        .collect();
    let imports = graph
        .map(|graph| crate::module_graph::named_imports_of(graph, &export_paths))
        .unwrap_or_default();
    drop(export_paths);
    if config.type_aware.enabled {
        (opts.refine)(config, &mut results, quiet)?;
    }
    crate::dead_code::stamp_missing_finding_ids(&mut results, &config.root);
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
}
