use std::path::Path;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::workspace_scope::{WorkspaceScope, WorkspaceScopeError, WorkspaceScopeMode};

use crate::error::emit_input_error;
/// Scope results to the union of the given workspace roots.
///
/// The full cross-workspace graph is still built (so cross-package imports
/// are resolved), but only issues from files under any `ws_root` are reported.
///
/// An issue passes when `WorkspaceScope::contains` holds its path;
/// dependency-level issues are scoped to the matching workspaces' own
/// `package.json` files.
pub fn filter_to_workspaces(
    results: &mut fallow_types::results::AnalysisResults,
    ws_roots: &WorkspaceScope,
) {
    fallow_engine::dead_code::filter_to_workspaces(results, ws_roots);
}

pub use fallow_engine::changed_files::changed_files as try_get_changed_files;

/// Drop the findings whose source line is not on an added line of the diff.
/// The one implementation lives in the engine, so the CLI and the programmatic
/// API filter a diff the same way.
pub use fallow_engine::diff_scope::filter_dead_code_by_diff as filter_results_by_diff;

/// Strict gate predicate for `fallow security --gate new` (issue #886): retain a
/// security finding ONLY when the change INTRODUCED it, not merely when it lives
/// in a changed file.
///
/// This is deliberately STRICTER than the advisory `filter_results_by_diff`: a
/// CI gate that fails on "a pre-existing sink in a file the PR happened to touch"
/// is a flapping gate, so this drops the two file-level / pass-through conditions
/// the advisory display keeps:
/// - the `SecretSource && touches_file` FILE-level exception (advisory keeps it so
///   you SEE a leak when you edit the secret-reading file; in a gate it fires on
///   an untouched sink the moment any env-config file is touched). The gate
///   keeps a `SecretSource` hop only when a secret read of the hop
///   (`secret_reads`, or the hop line) is on an added line, and
/// - the `Intermediate` / `ClientBoundary` pass-through hop lines of a taint
///   trace (editing an unrelated line in a transit module is not new exposure).
///
/// A `client-server-leak` trace is different: each non-terminal hop line is the
/// import of the next module. An added import on an `Intermediate` hop joins
/// the client cone to the secret reader or the server-only module, so the gate
/// keeps the candidate when that hop line is on an added line (issue #5024).
/// The gate has no base graph, so an edit of an import line that already
/// existed also keeps the candidate. The finding keeps its anchor on the
/// client boundary, so its `finding_id` and suppression position stay the same.
///
/// It KEEPS the sink anchor on an added line (a genuinely new sink) AND an
/// `UntrustedSource` / `ModuleSource` / `Sink` trace hop on an added line (a
/// change that wires a new untrusted source INTO an existing sink is real new
/// exposure that anchor-line-only would miss; `ModuleSource` covers the
/// module-level cross-module source node, the role the arg-vs-module split
/// (#1093) renamed it to, so wiring a source-module import on an added line
/// still trips the gate). A secret read on an added line is new exposure in the
/// same way: it fails the gate also when the module already existed (issue
/// #4881). Unfilterable paths (outside `root`) are RETAINED
/// (`line_in_diff` returns `true` for them): a candidate the gate cannot prove is
/// old fails conservatively, the safe direction for a security gate.
pub fn retain_gate_new(
    results: &mut fallow_types::results::AnalysisResults,
    diff_index: &crate::report::ci::diff_filter::DiffIndex,
    root: &Path,
) {
    use fallow_types::results::TraceHopRole;

    let line_in_diff = |path: &Path, line: u32| -> bool {
        match diff_index.key_for(path, root) {
            Some(p) => diff_index
                .added_lines_in(&p)
                .is_some_and(|set| set.contains(&u64::from(line))),
            None => true,
        }
    };
    let taint_hop_added = |path: &Path, line: u32, role: TraceHopRole| -> bool {
        matches!(
            role,
            TraceHopRole::UntrustedSource | TraceHopRole::ModuleSource | TraceHopRole::Sink
        ) && line_in_diff(path, line)
    };
    let secret_read_added = |hop: &fallow_types::results::TraceHop| -> bool {
        hop.role == TraceHopRole::SecretSource
            && (line_in_diff(&hop.path, hop.line)
                || hop
                    .secret_reads
                    .iter()
                    .any(|read| line_in_diff(&hop.path, read.line)))
    };

    let leak_edge_added = |f: &fallow_types::results::SecurityFinding| -> bool {
        f.kind == fallow_types::results::SecurityFindingKind::ClientServerLeak
            && f.trace.iter().any(|hop| {
                hop.role == TraceHopRole::Intermediate && line_in_diff(&hop.path, hop.line)
            })
    };

    results.security_findings.retain(|f| {
        line_in_diff(&f.path, f.line)
            || leak_edge_added(f)
            || f.trace
                .iter()
                .any(|hop| taint_hop_added(&hop.path, hop.line, hop.role) || secret_read_added(hop))
            || f.reachability.as_ref().is_some_and(|reachability| {
                reachability
                    .untrusted_source_trace
                    .iter()
                    .any(|hop| taint_hop_added(&hop.path, hop.line, hop.role))
            })
    });
    results
        .security_unresolved_callee_diagnostics
        .retain(|d| line_in_diff(&d.path, d.line));
}

/// Resolve whichever workspace scoping flag the user passed. Returns `None`
/// when neither `--workspace` nor `--changed-workspaces` is set, so callers
/// can leave analysis at full scope.
///
/// `--workspace` and `--changed-workspaces` are mutually exclusive at the
/// CLI layer; this helper errors if both are set as a defence-in-depth check.
pub fn resolve_workspace_scope(
    root: &Path,
    workspace: Option<&[String]>,
    changed_workspaces: Option<&str>,
    workspace_patterns: &[String],
    ignore_workspaces: &fallow_config::IgnoreWorkspacesMatcher,
    output: OutputFormat,
) -> Result<Option<WorkspaceScope>, ExitCode> {
    if workspace.is_none() && changed_workspaces.is_none() {
        return Ok(None);
    }
    let workspaces = fallow_engine::discover::discover_workspace_packages_with_ignores(
        root,
        workspace_patterns,
        ignore_workspaces,
    );
    fallow_engine::workspace_scope::resolve_workspace_scope(
        root,
        workspace,
        changed_workspaces,
        &workspaces,
        ignore_workspaces,
    )
    .map_err(|err| emit_workspace_scope_error(err, output))
}

/// Resolve `--workspace` patterns against workspaces that the caller has
/// already discovered, for example the workspaces of an analysis session.
pub fn resolve_workspace_scope_in(
    root: &Path,
    patterns: &[String],
    workspaces: &[fallow_config::WorkspaceInfo],
    output: OutputFormat,
) -> Result<WorkspaceScope, ExitCode> {
    let empty = fallow_config::IgnoreWorkspacesMatcher::empty();
    fallow_engine::workspace_scope::resolve_workspace_scope(
        root,
        Some(patterns),
        None,
        workspaces,
        &empty,
    )
    .map_err(|err| emit_workspace_scope_error(err, output))?
    .ok_or_else(|| {
        emit_workspace_scope_error(
            WorkspaceScopeError::NoWorkspaces {
                mode: WorkspaceScopeMode::Workspace,
                patterns: patterns.to_vec(),
                git_ref: None,
            },
            output,
        )
    })
}

fn emit_workspace_scope_error(err: WorkspaceScopeError, output: OutputFormat) -> ExitCode {
    let msg = match err {
        WorkspaceScopeError::NoWorkspaces {
            mode,
            patterns,
            git_ref,
        } => no_workspaces_message(mode, &patterns, git_ref.as_deref()),
        WorkspaceScopeError::InvalidPattern { pattern, message } => {
            format!("--workspace: invalid pattern '{pattern}': {message}")
        }
        WorkspaceScopeError::UnmatchedPatterns {
            patterns,
            available,
        } => format!(
            "--workspace: no workspaces matched pattern{}: {}. Available: {available}",
            if patterns.len() == 1 { "" } else { "s" },
            quote_owned_patterns(&patterns),
        ),
        WorkspaceScopeError::EmptyAfterExclusions { included, excluded } => format!(
            "--workspace: all workspaces were excluded by the filter. Included: {included}. Excluded: {excluded}."
        ),
        WorkspaceScopeError::ChangedWorkspacesFailed { git_ref, message } => {
            format!("--changed-workspaces failed for ref '{git_ref}': {message}")
        }
        WorkspaceScopeError::MutuallyExclusive => {
            "--workspace and --changed-workspaces are mutually exclusive. Pick one: --workspace for explicit package names/globs, --changed-workspaces for git-derived monorepo CI scoping.".to_owned()
        }
    };
    emit_input_error(&msg, output)
}

fn no_workspaces_message(
    mode: WorkspaceScopeMode,
    patterns: &[String],
    git_ref: Option<&str>,
) -> String {
    match mode {
        WorkspaceScopeMode::Workspace => format!(
            "--workspace {} specified but no workspaces found. Ensure root package.json has a \"workspaces\" field, pnpm-workspace.yaml exists, tsconfig.json has \"references\", or the project sets \"workspaces.patterns\" in the fallow config.",
            quote_owned_patterns(patterns)
        ),
        WorkspaceScopeMode::ChangedWorkspaces => {
            let git_ref = git_ref.unwrap_or_default();
            format!(
                "--changed-workspaces '{git_ref}' specified but no workspaces found. Ensure root package.json has a \"workspaces\" field, pnpm-workspace.yaml exists, tsconfig.json has \"references\", or the project sets \"workspaces.patterns\" in the fallow config."
            )
        }
    }
}

fn quote_owned_patterns(patterns: &[String]) -> String {
    patterns
        .iter()
        .map(|pattern| format!("'{pattern}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[path = "filtering_gate_tests.rs"]
mod gate_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::ci::diff_filter::DiffIndex;
    use fallow_engine::changed_files::filter_results_by_changed_files as filter_changed_files;
    use fallow_types::extract::{SkippedSecurityCalleeExpressionKind, SkippedSecurityCalleeReason};
    use fallow_types::output_dead_code::*;
    use fallow_types::results::*;
    use fallow_types::results::{SecurityReachability, SecuritySeverity};
    use std::path::PathBuf;

    pub(super) fn unresolved_callee_diagnostic(
        path: &str,
        line: u32,
    ) -> SecurityUnresolvedCalleeDiagnostic {
        SecurityUnresolvedCalleeDiagnostic {
            path: PathBuf::from(path),
            line,
            col: 0,
            reason: SkippedSecurityCalleeReason::DynamicDispatch,
            expression_kind: SkippedSecurityCalleeExpressionKind::Other,
        }
    }

    #[test]
    fn filter_changed_files_keeps_only_changed() {
        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("/project/src/a.ts"),
            }));
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("/project/src/b.ts"),
            }));

        let mut changed = rustc_hash::FxHashSet::default();
        changed.insert(PathBuf::from("/project/src/a.ts"));

        filter_changed_files(&mut results, &changed);

        assert_eq!(results.unused_files.len(), 1);
        assert_eq!(
            results.unused_files[0].file.path,
            PathBuf::from("/project/src/a.ts")
        );
    }

    #[test]
    fn filter_to_workspaces_unions_multiple_roots() {
        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("/project/packages/ui/src/a.ts"),
            }));
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("/project/packages/api/src/b.ts"),
            }));
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("/project/packages/legacy/src/c.ts"),
            }));

        let roots = [
            PathBuf::from("/project/packages/ui"),
            PathBuf::from("/project/packages/api"),
        ];
        filter_to_workspaces(&mut results, &roots.to_vec().into());

        assert_eq!(results.unused_files.len(), 2);
    }

    #[test]
    fn filter_to_workspaces_scopes_deps_to_matched_package_jsons() {
        let mut results = AnalysisResults::default();
        results
            .unused_dependencies
            .push(UnusedDependencyFinding::with_actions(UnusedDependency {
                package_name: "lodash".into(),
                location: DependencyLocation::Dependencies,
                path: PathBuf::from("/project/packages/ui/package.json"),
                line: 5,
                used_in_workspaces: Vec::new(),
                declared_and_imported_in: Vec::new(),
            }));
        results
            .unused_dependencies
            .push(UnusedDependencyFinding::with_actions(UnusedDependency {
                package_name: "react".into(),
                location: DependencyLocation::Dependencies,
                path: PathBuf::from("/project/packages/api/package.json"),
                line: 5,
                used_in_workspaces: Vec::new(),
                declared_and_imported_in: Vec::new(),
            }));
        results
            .unused_dependencies
            .push(UnusedDependencyFinding::with_actions(UnusedDependency {
                package_name: "axios".into(),
                location: DependencyLocation::Dependencies,
                path: PathBuf::from("/project/packages/legacy/package.json"),
                line: 5,
                used_in_workspaces: Vec::new(),
                declared_and_imported_in: Vec::new(),
            }));

        let roots = [
            PathBuf::from("/project/packages/ui"),
            PathBuf::from("/project/packages/api"),
        ];
        filter_to_workspaces(&mut results, &roots.to_vec().into());

        assert_eq!(results.unused_dependencies.len(), 2);
        let names: Vec<&str> = results
            .unused_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_ref())
            .collect();
        assert!(names.contains(&"lodash"));
        assert!(names.contains(&"react"));
        assert!(!names.contains(&"axios"));
    }

    #[test]
    fn filter_to_workspaces_empty_slice_drops_everything() {
        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("/project/packages/ui/src/a.ts"),
            }));
        filter_to_workspaces(&mut results, &WorkspaceScope::default());
        assert_eq!(results.unused_files.len(), 0);
    }

    #[test]
    fn resolve_workspace_scope_neither_flag_returns_none() {
        let root = Path::new("/project");
        let empty = fallow_config::IgnoreWorkspacesMatcher::empty();
        let got =
            resolve_workspace_scope(root, None, None, &[], &empty, OutputFormat::Human).unwrap();
        assert!(got.is_none());
    }

    #[test]
    fn resolve_workspace_scope_both_flags_is_error() {
        let root = Path::new("/project");
        let patterns = ["web".to_owned()];
        let empty = fallow_config::IgnoreWorkspacesMatcher::empty();
        let got = resolve_workspace_scope(
            root,
            Some(&patterns),
            Some("main"),
            &[],
            &empty,
            OutputFormat::Human,
        );
        assert!(
            got.is_err(),
            "--workspace + --changed-workspaces must error out"
        );
    }

    /// A low-severity security finding with empty optional fields. Tests set
    /// the fields they check and take the rest from here.
    pub(super) fn sample_security_finding() -> SecurityFinding {
        SecurityFinding {
            finding_id: String::new(),
            stable_finding_id: None,
            stable_group_id: None,
            stable_id_input: None,
            kind: SecurityFindingKind::TaintedSink,
            category: None,
            cwe: None,
            path: PathBuf::new(),
            line: 1,
            col: 0,
            evidence: "candidate".into(),
            source_backed: false,
            source_read: None,
            severity: SecuritySeverity::Low,
            trace: Vec::new(),
            actions: Vec::new(),
            dead_code: None,
            reachability: None,
            candidate: SecurityCandidate::default(),
            taint_flow: None,
            runtime: None,
            attack_surface: None,
        }
    }

    #[test]
    fn filter_by_diff_scopes_unresolved_callee_diagnostics_to_added_lines() {
        let diff = DiffIndex::from_unified_diff(
            "diff --git a/src/a.ts b/src/a.ts\n\
             --- a/src/a.ts\n\
             +++ b/src/a.ts\n\
             @@ -10,1 +10,2 @@\n\
              \x20ctx\n\
             +client[method](req.body.name);\n",
        );
        let root = Path::new("/project");
        let mut results = AnalysisResults::default();
        results
            .security_unresolved_callee_diagnostics
            .push(unresolved_callee_diagnostic("/project/src/a.ts", 11));
        results
            .security_unresolved_callee_diagnostics
            .push(unresolved_callee_diagnostic("/project/src/a.ts", 30));

        filter_results_by_diff(&mut results, &diff, root);

        assert_eq!(results.security_unresolved_callee_diagnostics.len(), 1);
        assert_eq!(results.security_unresolved_callee_diagnostics[0].line, 11);
    }

    #[test]
    fn filter_by_diff_keeps_project_level_deps_even_when_diff_misses_package_json() {
        let diff = DiffIndex::from_unified_diff(
            "diff --git a/src/a.ts b/src/a.ts\n\
             --- a/src/a.ts\n\
             +++ b/src/a.ts\n\
             @@ -1,3 +1,2 @@\n\
              keep\n\
             -import 'lodash';\n\
              keep\n",
        );
        let root = Path::new("/project");
        let mut results = AnalysisResults::default();
        results
            .unused_dependencies
            .push(UnusedDependencyFinding::with_actions(UnusedDependency {
                package_name: "lodash".into(),
                location: DependencyLocation::Dependencies,
                path: PathBuf::from("/project/package.json"),
                line: 42,
                used_in_workspaces: Vec::new(),
                declared_and_imported_in: Vec::new(),
            }));
        results
            .unused_catalog_entries
            .push(UnusedCatalogEntryFinding::with_actions(
                UnusedCatalogEntry {
                    entry_name: "react".into(),
                    catalog_name: "default".into(),
                    path: PathBuf::from("/project/pnpm-workspace.yaml"),
                    line: 5,
                    hardcoded_consumers: Vec::new(),
                },
            ));
        filter_results_by_diff(&mut results, &diff, root);
        assert_eq!(
            results.unused_dependencies.len(),
            1,
            "unused-dependency must bypass the diff filter"
        );
        assert_eq!(
            results.unused_catalog_entries.len(),
            1,
            "unused-catalog-entry must bypass the diff filter"
        );
    }

    #[test]
    fn filter_by_diff_keeps_security_finding_when_secret_source_changed() {
        let diff = DiffIndex::from_unified_diff(
            "diff --git a/src/server.ts b/src/server.ts\n\
             --- a/src/server.ts\n\
             +++ b/src/server.ts\n\
             @@ -8,1 +8,2 @@\n\
              const keep = true;\n\
             +export const db = process.env.DATABASE_URL;\n",
        );
        let root = Path::new("/project");
        let mut results = AnalysisResults::default();
        results.security_findings.push(SecurityFinding {
            kind: SecurityFindingKind::ClientServerLeak,
            category: None,
            cwe: None,
            path: PathBuf::from("/project/src/client.tsx"),
            line: 2,
            col: 0,
            trace: vec![
                TraceHop::new(
                    PathBuf::from("/project/src/client.tsx"),
                    2,
                    0,
                    TraceHopRole::ClientBoundary,
                ),
                TraceHop::new(
                    PathBuf::from("/project/src/server.ts"),
                    1,
                    0,
                    TraceHopRole::SecretSource,
                ),
            ],
            ..sample_security_finding()
        });

        filter_results_by_diff(&mut results, &diff, root);

        assert_eq!(results.security_findings.len(), 1);
    }

    #[test]
    fn filter_by_diff_keeps_security_finding_when_untrusted_source_trace_changed() {
        let diff = DiffIndex::from_unified_diff(
            "diff --git a/src/route.ts b/src/route.ts\n\
             --- a/src/route.ts\n\
             +++ b/src/route.ts\n\
             @@ -3,0 +3,1 @@\n\
             +import { run } from './runner';\n",
        );
        let root = Path::new("/project");
        let mut results = AnalysisResults::default();
        results.security_findings.push(SecurityFinding {
            kind: SecurityFindingKind::TaintedSink,
            category: Some("command-injection".into()),
            cwe: Some(78),
            path: PathBuf::from("/project/src/runner.ts"),
            line: 10,
            col: 0,
            reachability: Some(SecurityReachability {
                reachable_from_entry: false,
                reachable_from_untrusted_source: true,
                taint_confidence: None,
                untrusted_source_hop_count: Some(1),
                untrusted_source_trace: vec![
                    TraceHop::new(
                        PathBuf::from("/project/src/route.ts"),
                        3,
                        0,
                        TraceHopRole::UntrustedSource,
                    ),
                    TraceHop::new(
                        PathBuf::from("/project/src/runner.ts"),
                        10,
                        0,
                        TraceHopRole::Sink,
                    ),
                ],
                blast_radius: 0,
                crosses_boundary: false,
            }),
            ..sample_security_finding()
        });

        filter_results_by_diff(&mut results, &diff, root);

        assert_eq!(results.security_findings.len(), 1);
    }

    #[test]
    fn filter_by_diff_keeps_duplicate_export_when_pr_adds_one_against_off_diff_existing() {
        let diff = DiffIndex::from_unified_diff(
            "diff --git a/src/a.ts b/src/a.ts\n\
             --- a/src/a.ts\n\
             +++ b/src/a.ts\n\
             @@ -0,0 +1,1 @@\n\
             +export const helper = 1;\n",
        );
        let root = Path::new("/project");
        let mut results = AnalysisResults::default();
        results
            .duplicate_exports
            .push(DuplicateExportFinding::with_actions(DuplicateExport {
                export_name: "helper".into(),
                locations: vec![
                    DuplicateLocation {
                        path: PathBuf::from("/project/src/a.ts"),
                        line: 1,
                        col: 0,
                    },
                    DuplicateLocation {
                        path: PathBuf::from("/project/src/b.ts"),
                        line: 5,
                        col: 0,
                    },
                ],
            }));
        filter_results_by_diff(&mut results, &diff, root);
        assert_eq!(
            results.duplicate_exports.len(),
            1,
            "PR-introduced duplicate must surface even when only one location is in the diff"
        );
        assert_eq!(
            results.duplicate_exports[0].export.locations.len(),
            2,
            "both locations must be retained so the renderer can show the conflict pair"
        );
        let paths: Vec<&Path> = results.duplicate_exports[0]
            .export
            .locations
            .iter()
            .map(|loc| loc.path.as_path())
            .collect();
        assert!(paths.contains(&Path::new("/project/src/a.ts")));
        assert!(paths.contains(&Path::new("/project/src/b.ts")));
    }

    #[test]
    fn resolve_workspace_scope_returns_none_without_workspace_flags() {
        let empty = fallow_config::IgnoreWorkspacesMatcher::empty();
        let result = resolve_workspace_scope(
            Path::new("/nonexistent/root"),
            None,
            None,
            &["packages/*".to_string()],
            &empty,
            OutputFormat::Json,
        );
        assert!(matches!(result, Ok(None)));
    }
}
