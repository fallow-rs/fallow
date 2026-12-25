//! The diagnostics that withhold `low_confidence_incomplete_analysis` fixes,
//! and the step that unblocks each one.
//!
//! A fix carries that skip reason when its finding has a reachability caveat.
//! The caveat names the consequence, not the cause, so without this list the
//! only hint was "resolve the workspace diagnostics". That list also holds
//! diagnostics that withhold no fix (`undeclared-workspace`), so a user could
//! resolve every listed diagnostic and still get no fix (issue #5127).

use std::path::{Path, PathBuf};
/// The scope of a fix run. The diff of `--diff-file`, `--diff-stdin` or
/// `FALLOW_DIFF_FILE` comes from the shared diff that the CLI start reads.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct FixScope<'a> {
    /// Positional `[PATH]`: root-joined absolute file or directory inside
    /// the root. `None` means whole-project scope.
    #[serde(serialize_with = "fallow_types::serde_path::serialize_option")]
    pub path: Option<PathBuf>,
    /// `--workspace`.
    pub workspace: Option<&'a [String]>,
    /// `--changed-workspaces`.
    pub changed_workspaces: Option<&'a str>,
    /// `--changed-since`.
    pub changed_since: Option<&'a str>,
    /// `--no-package-baselines`.
    pub no_package_baselines: bool,
}

impl FixScope<'_> {
    /// Combine the host flags with a resolved positional path.
    pub fn of_cli(flags: impl Into<Self>, path: Option<PathBuf>) -> Self {
        Self {
            path,
            ..flags.into()
        }
    }
}

use fallow_config::{ResolvedConfig, WorkspaceDiagnostic, WorkspaceDiagnosticKind};
use fallow_output::IncompleteAnalysisDiagnostic;
use fallow_types::output_dead_code::ReachabilityCaveat;

use super::plan::SkipReason;

/// Select the diagnostics of the run that explain the withheld
/// `low_confidence_incomplete_analysis` fixes, each with its action. The list
/// is empty when no fix of `fixes` is withheld for an incomplete analysis.
///
/// A file that the run never read comes first. Its caveat reaches every
/// verdict of the run. A parse failure comes after it: the caveat pass
/// narrows a parse failure in an unreachable module to member and
/// dependency verdicts, so it is the less likely cause of a withheld export.
/// `node-modules-missing` is included only when a withheld fix carries
/// `incomplete-peer-dependencies`.
pub fn blocking_diagnostics(
    config: &ResolvedConfig,
    diagnostics: &[WorkspaceDiagnostic],
    fixes: &[serde_json::Value],
) -> Vec<IncompleteAnalysisDiagnostic> {
    let has_source_skip = fixes
        .iter()
        .any(|fix| is_incomplete_analysis_skip(fix) && fix_has_source_caveat(fix));
    let has_peer_skip = fixes
        .iter()
        .any(|fix| is_incomplete_analysis_skip(fix) && fix_has_peer_caveat(fix));
    if !has_source_skip && !has_peer_skip {
        return Vec::new();
    }
    let install_cmd = fallow_config::PackageManager::detect_nearest(&config.root)
        .unwrap_or(fallow_config::PackageManager::Npm)
        .install_command();
    let mut blocking: Vec<IncompleteAnalysisDiagnostic> = diagnostics
        .iter()
        .filter(|diagnostic| {
            if matches!(diagnostic.kind, WorkspaceDiagnosticKind::NodeModulesMissing) {
                return has_peer_skip;
            }
            has_source_skip
                && (!is_parse_failure(&diagnostic.kind)
                    || !config
                        .ignore_findings
                        .is_ignored_path(&config.root, &diagnostic.path))
        })
        .filter_map(|diagnostic| {
            let relative = diagnostic.clone().into_root_relative(&config.root);
            let action = if matches!(relative.kind, WorkspaceDiagnosticKind::NodeModulesMissing) {
                Some(format!(
                    "Dependencies are not installed, so peer dependencies of used packages could not be verified. Run `{install_cmd}` to install dependencies."
                ))
            } else {
                action(&relative.kind, &display(&relative.path))
            }?;
            Some(IncompleteAnalysisDiagnostic {
                diagnostic: relative,
                action,
            })
        })
        .collect();
    sort_and_dedup(&mut blocking);
    blocking
}

/// Put files that the run never read before parse failures, then sort by
/// path, kind and action, and drop duplicates.
fn sort_and_dedup(blocking: &mut Vec<IncompleteAnalysisDiagnostic>) {
    blocking.sort_by(|a, b| {
        (
            is_parse_failure(&a.diagnostic.kind),
            &a.diagnostic.path,
            a.diagnostic.kind.id(),
            &a.action,
        )
            .cmp(&(
                is_parse_failure(&b.diagnostic.kind),
                &b.diagnostic.path,
                b.diagnostic.kind.id(),
                &b.action,
            ))
    });
    blocking.dedup_by(|a, b| a.diagnostic.path == b.diagnostic.path && a.action == b.action);
}

/// Replace the generic help of each withheld entry with one that names the
/// matching blocking diagnostic and its action. With no matching cause the
/// entry keeps its existing help text.
pub fn name_blocking_diagnostics_in_help(
    fixes: &mut [serde_json::Value],
    blocking: &[IncompleteAnalysisDiagnostic],
) {
    let source_blocking: Vec<IncompleteAnalysisDiagnostic> = blocking
        .iter()
        .filter(|entry| {
            !matches!(
                entry.diagnostic.kind,
                WorkspaceDiagnosticKind::NodeModulesMissing
            )
        })
        .cloned()
        .collect();
    let peer_blocking: Vec<IncompleteAnalysisDiagnostic> = blocking
        .iter()
        .filter(|entry| {
            matches!(
                entry.diagnostic.kind,
                WorkspaceDiagnosticKind::NodeModulesMissing
            )
        })
        .cloned()
        .collect();
    let source_help = specific_help(&source_blocking);
    let peer_help = specific_peer_help(&peer_blocking);
    let combined_help = specific_combined_help(&source_blocking, &peer_blocking);

    for fix in fixes
        .iter_mut()
        .filter(|fix| is_incomplete_analysis_skip(fix))
    {
        let help = match (fix_has_source_caveat(fix), fix_has_peer_caveat(fix)) {
            (false, true) => peer_help.as_ref(),
            (true, true) => combined_help.as_ref(),
            _ => source_help.as_ref(),
        };
        if let Some(help) = help {
            fix["help"] = serde_json::Value::String(help.clone());
        }
    }
}

/// Whether incomplete analysis prevented the fix.
pub fn is_incomplete_analysis_skip(fix: &serde_json::Value) -> bool {
    fix.get("skip_reason").and_then(serde_json::Value::as_str)
        == Some(SkipReason::LowConfidenceIncompleteAnalysis.as_wire_str())
}

/// Whether a fix record carries the `incomplete-peer-dependencies` caveat.
pub fn fix_has_peer_caveat(fix: &serde_json::Value) -> bool {
    fix.get("reachability_caveats")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|caveats| {
            caveats.iter().any(|caveat| {
                caveat.as_str() == Some(ReachabilityCaveat::IncompletePeerDependencies.token())
            })
        })
}

/// Whether a fix record carries any source-analysis caveat (or no explicit
/// caveat token list).
pub fn fix_has_source_caveat(fix: &serde_json::Value) -> bool {
    let Some(caveats) = fix
        .get("reachability_caveats")
        .and_then(serde_json::Value::as_array)
    else {
        return true;
    };
    caveats.is_empty()
        || caveats.iter().any(|caveat| {
            caveat.as_str() != Some(ReachabilityCaveat::IncompletePeerDependencies.token())
        })
}

fn specific_peer_help(blocking: &[IncompleteAnalysisDiagnostic]) -> Option<String> {
    let first = blocking.first()?;
    Some(format!(
        "Preserved because peer-dependency evidence is incomplete: {} Then run `fallow fix --dry-run` and review the new preview.",
        first.action
    ))
}

fn specific_combined_help(
    source_blocking: &[IncompleteAnalysisDiagnostic],
    peer_blocking: &[IncompleteAnalysisDiagnostic],
) -> Option<String> {
    match (source_blocking.first(), peer_blocking.first()) {
        (Some(source), Some(peer)) => {
            let cause = format_source_cause(source_blocking, source);
            Some(format!(
                "Preserved because the import graph and peer-dependency evidence are incomplete: {cause}. {} {} Then run `fallow fix --dry-run` and review the new preview.",
                source.action, peer.action
            ))
        }
        (Some(source), None) => {
            let cause = format_source_cause(source_blocking, source);
            Some(format!(
                "Preserved because the import graph and peer-dependency evidence are incomplete: {cause}. {} Also install dependencies so peer relationships can be verified. Then run `fallow fix --dry-run` and review the new preview.",
                source.action
            ))
        }
        (None, Some(_)) => specific_peer_help(peer_blocking),
        (None, None) => None,
    }
}

fn format_source_cause(
    blocking: &[IncompleteAnalysisDiagnostic],
    first: &IncompleteAnalysisDiagnostic,
) -> String {
    let path = display(&first.diagnostic.path);
    if blocking.len() == 1 {
        format!("fallow did not fully analyze `{path}`")
    } else {
        format!(
            "fallow did not fully analyze {} paths (see `incomplete_analysis_diagnostics`), the first is `{path}`",
            blocking.len()
        )
    }
}

fn specific_help(blocking: &[IncompleteAnalysisDiagnostic]) -> Option<String> {
    let first = blocking.first()?;
    let cause = format_source_cause(blocking, first);
    Some(format!(
        "Preserved because the import graph is incomplete: {cause}. {} Then run `fallow fix --dry-run` and review the new preview.",
        first.action
    ))
}

/// A parse failure raises a caveat only when `ignoreFindings` does not cover
/// the file. The caveat pass skips a covered file (see `GraphConfidenceContext`).
const fn is_parse_failure(kind: &WorkspaceDiagnosticKind) -> bool {
    matches!(
        kind,
        WorkspaceDiagnosticKind::SourceParseDegraded { .. }
            | WorkspaceDiagnosticKind::SourceNestingTooDeep { .. }
    )
}

/// The step that lets the run analyze `path`, for each kind that can raise a
/// reachability caveat. `None` for every other kind.
fn action(kind: &WorkspaceDiagnosticKind, path: &str) -> Option<String> {
    let text = match kind {
        WorkspaceDiagnosticKind::SkippedSourceDotdir => format!(
            "Fallow skips hidden folders. To analyze this one, add `!{path}/**` to `ignorePatterns` in the fallow config."
        ),
        WorkspaceDiagnosticKind::SkippedLargeFile { .. } => format!(
            "Fallow skipped this large file. Raise the limit with `--max-file-size <MB>`, or add `{path}` to `ignorePatterns`."
        ),
        WorkspaceDiagnosticKind::SkippedMinifiedFile { .. } => format!(
            "Fallow skipped this file as minified code. Add `{path}` to `ignorePatterns`, or rename it with a `.min.js` suffix."
        ),
        WorkspaceDiagnosticKind::SourceReadFailure { .. } => format!(
            "Fallow could not read this file. Restore the file or its read permissions, or add `{path}` to `ignorePatterns`."
        ),
        WorkspaceDiagnosticKind::SourceParseDegraded { .. } => format!(
            "This file has syntax errors. Fix the syntax, or add `{path}` to `ignoreFindings` if the file is broken on purpose."
        ),
        WorkspaceDiagnosticKind::SourceNestingTooDeep { .. } => format!(
            "Fallow did not parse this file because it nests too deep. Reduce its nesting, or add `{path}` to `ignoreFindings` if it is generated code."
        ),
        _ => return None,
    };
    Some(text)
}

fn display(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// File counts for the skip summary.
pub struct FixSkipCounts {
    /// Files with a stale analysis hash.
    pub content_changed: usize,
    /// Files without a single line ending convention.
    pub mixed_line_endings: usize,
    /// Files with insufficient evidence for a removal.
    pub low_confidence: usize,
}

/// Count file skips by the reason in each record.
pub fn count_fix_skips(records: &[serde_json::Value]) -> FixSkipCounts {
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

/// Count the withheld `remove-dependency` writes: the finding carried a
/// reachability caveat, or a package script names a binary of the package.
/// These never reach the plan (the withholding is per package, not per file),
/// so they are counted off the emitted entries.
pub fn count_withheld_dependency_fixes(fixes: &[serde_json::Value]) -> usize {
    fixes
        .iter()
        .filter(|fix| {
            fix.get("type").and_then(serde_json::Value::as_str) == Some("remove_dependency")
                && matches!(
                    fix.get("skip_reason").and_then(serde_json::Value::as_str),
                    Some("low_confidence_incomplete_analysis" | "low_confidence_off_graph")
                )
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
pub fn count_withheld_member_fixes(fixes: &[serde_json::Value]) -> usize {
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
pub fn count_withheld_export_fixes(fixes: &[serde_json::Value], reason: SkipReason) -> usize {
    fixes
        .iter()
        .filter(|fix| {
            fix.get("skip_reason").and_then(serde_json::Value::as_str) == Some(reason.as_wire_str())
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_that_raises_a_caveat_has_an_action() {
        let kinds = [
            WorkspaceDiagnosticKind::SkippedSourceDotdir,
            WorkspaceDiagnosticKind::SkippedLargeFile { size_bytes: 1 },
            WorkspaceDiagnosticKind::SkippedMinifiedFile { size_bytes: 1 },
            WorkspaceDiagnosticKind::SourceReadFailure {
                error: String::new(),
            },
            WorkspaceDiagnosticKind::SourceParseDegraded {
                error_count: 1,
                panicked: false,
                flow_syntax: false,
            },
            WorkspaceDiagnosticKind::SourceNestingTooDeep { limit: 1 },
        ];
        for kind in kinds {
            assert!(action(&kind, "a").is_some(), "{} has no action", kind.id());
        }
        assert!(action(&WorkspaceDiagnosticKind::UndeclaredWorkspace, "a").is_none());
    }

    #[test]
    fn a_file_the_run_never_read_comes_before_a_parse_failure() {
        let root = Path::new("/r");
        let entry = |path: &str, kind: WorkspaceDiagnosticKind| {
            let action = action(&kind, path).unwrap();
            IncompleteAnalysisDiagnostic {
                diagnostic: WorkspaceDiagnostic::new(root, root.join(path), kind)
                    .into_root_relative(root),
                action,
            }
        };
        let parse = || WorkspaceDiagnosticKind::SourceParseDegraded {
            error_count: 1,
            panicked: false,
            flow_syntax: false,
        };
        // `lib/a.ts` sorts before `src/.tool` by path alone, so only the
        // rank of the kind puts the hidden folder first.
        let mut blocking = vec![
            entry("lib/a.ts", parse()),
            entry("src/.tool", WorkspaceDiagnosticKind::SkippedSourceDotdir),
            entry("lib/a.ts", parse()),
            entry(".b", WorkspaceDiagnosticKind::SkippedSourceDotdir),
        ];
        sort_and_dedup(&mut blocking);
        let paths: Vec<String> = blocking
            .iter()
            .map(|entry| display(&entry.diagnostic.path))
            .collect();
        assert_eq!(paths, [".b", "src/.tool", "lib/a.ts"]);
    }

    #[test]
    fn the_minified_file_action_does_not_lift_every_size_limit() {
        let text = action(
            &WorkspaceDiagnosticKind::SkippedMinifiedFile { size_bytes: 1 },
            "a.js",
        )
        .unwrap();
        assert!(!text.contains("--max-file-size"), "{text}");
    }

    #[test]
    fn help_counts_the_paths_and_names_the_first() {
        let root = Path::new("/r");
        let entry = |path: &str| IncompleteAnalysisDiagnostic {
            diagnostic: WorkspaceDiagnostic::new(
                root,
                root.join(path),
                WorkspaceDiagnosticKind::SkippedSourceDotdir,
            )
            .into_root_relative(root),
            action: format!("Add `!{path}/**` to `ignorePatterns`."),
        };
        let help = specific_help(&[entry(".a"), entry(".b")]).unwrap();
        assert!(help.contains("2 paths"), "{help}");
        assert!(help.contains("the first is `.a`"), "{help}");
        assert!(help.contains("Add `!.a/**`"), "{help}");
        assert!(specific_help(&[]).is_none());
    }

    #[test]
    fn node_modules_missing_blocks_only_peer_caveated_fixes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let diagnostics = vec![WorkspaceDiagnostic::new(
            root,
            root.join("node_modules"),
            WorkspaceDiagnosticKind::NodeModulesMissing,
        )];

        let source_only = vec![serde_json::json!({
            "type": "skipped",
            "skip_reason": "low_confidence_incomplete_analysis",
            "reachability_caveats": ["incomplete-import-graph"],
        })];
        assert!(
            blocking_diagnostics(&config, &diagnostics, &source_only).is_empty(),
            "missing node_modules must not be blamed for source-only withheld fixes"
        );

        let peer_only = vec![serde_json::json!({
            "type": "remove_dependency",
            "skip_reason": "low_confidence_incomplete_analysis",
            "reachability_caveats": ["incomplete-peer-dependencies"],
        })];
        let blocking = blocking_diagnostics(&config, &diagnostics, &peer_only);
        assert_eq!(blocking.len(), 1);
        assert_eq!(blocking[0].diagnostic.kind.id(), "node-modules-missing");
        assert!(blocking[0].action.contains("pnpm install"), "{blocking:?}");
    }

    #[test]
    fn combined_help_preserves_both_source_repair_and_install_instructions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let diagnostics = vec![
            WorkspaceDiagnostic::new(
                root,
                root.join("src/broken.ts"),
                WorkspaceDiagnosticKind::SourceParseDegraded {
                    error_count: 1,
                    panicked: false,
                    flow_syntax: false,
                },
            ),
            WorkspaceDiagnostic::new(
                root,
                root.join("node_modules"),
                WorkspaceDiagnosticKind::NodeModulesMissing,
            ),
        ];
        let mut fixes = vec![serde_json::json!({
            "type": "remove_dependency",
            "skip_reason": "low_confidence_incomplete_analysis",
            "reachability_caveats": ["incomplete-import-graph", "incomplete-peer-dependencies"],
            "help": "placeholder",
        })];
        let blocking = blocking_diagnostics(&config, &diagnostics, &fixes);
        name_blocking_diagnostics_in_help(&mut fixes, &blocking);
        let help = fixes[0]["help"].as_str().unwrap();
        assert!(
            help.contains("src/broken.ts") && help.contains("Fix the syntax"),
            "combined help must keep source repair guidance: {help}"
        );
        assert!(
            help.contains("pnpm install"),
            "combined help must keep dependency installation guidance: {help}"
        );
    }
}
