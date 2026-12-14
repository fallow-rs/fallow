//! An approval describes the local planner's output. Only the local plan can write.

use std::io;
use std::path::Path;
use std::process::ExitCode;

use super::sha256_hex as hash;
use fallow_config::ResolvedConfig;
use fallow_engine::resolved_run::Runnable;
use fallow_output::{FixEditPlan, FixFileEdit, FixRecheck, FixReplacement};
use fallow_types::identity::dead_code_finding_ids;
use serde_json::Value;

use super::{FixOptions, FixPlan};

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
    plan: &mut FixPlan,
) -> io::Result<FixEditPlan> {
    let mut policy = serde_json::json!({
        "config": run.run().config(),
        "config_file": run.run().config_file().value(),
        "fix": config.fix,
        "no_create_config": opts.no_create_config,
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

pub(super) fn record_writes(root: &Path, fixes: &mut [Value], outcome: &super::CommitOutcome) {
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
    let mut project = super::run_analyze(context.run, context.config, opts.output, true)?;
    let raw = dead_code_finding_ids(&mut project.results);
    let reload = fixes
        .iter()
        .any(|fix| fix["type"] == "add_ignore_exports" && fix["applied"] == true);
    let refreshed;
    let config = if reload {
        refreshed = opts.run.reload()?;
        let (run, config) = super::configured_run(
            opts,
            crate::cli_production::DeadCodeRun::resolved(&refreshed),
        )?;
        project = super::run_analyze(run, &config, opts.output, true)?;
        config
    } else {
        context.config.clone()
    };
    super::scope::narrow_to_report(opts, &config, &project.workspaces, &mut project.results)?;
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
    if !opts.quiet && !matches!(opts.output, fallow_config::OutputFormat::Json) {
        eprintln!(
            "Recheck: {} absent, {} hidden, {} still reported.",
            result.absent.len(),
            result.hidden.len(),
            result.remaining.len()
        );
    }
    Ok(result)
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
}
