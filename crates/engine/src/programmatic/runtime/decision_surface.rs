use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::repo_refs::{self, TemporaryBaseWorktree};
use fallow_output::ReviewDeltas;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::audit::audit_run::{AuditKeySnapshot, ManifestText, read_manifest_text, renamed_files};
use crate::programmatic::analysis_context::{
    ProgrammaticAnalysisContext, changed_files_for_run, resolve_programmatic_analysis_context,
    workspace_roots_for_session,
};
use crate::programmatic::decision_surface::{
    BoundaryAnchor, CoordinationAnchor, DEFAULT_DECISION_CAP, DecisionInputs,
    extract_decision_surface,
};
use crate::programmatic::{AnalysisOptions, run};
use crate::programmatic::{AuditOptions, DecisionSurfaceOptions};
use fallow_output::ProgrammaticError;
use fallow_output::exit_code::{EXIT_INVALID_INPUT, EXIT_OK};
use fallow_output::runtime_output::DecisionSurfaceProgrammaticOutput;

use super::ProgrammaticResult;

/// Run changed-code decision-surface analysis through the typed programmatic API.
///
/// # Errors
///
/// Returns a structured error for invalid options, base-ref discovery failures,
/// git changed-file failures, or analysis failures.
pub fn run_decision_surface(
    options: &DecisionSurfaceOptions,
) -> ProgrammaticResult<DecisionSurfaceProgrammaticOutput> {
    let start = Instant::now();
    let base = super::audit_base_ref::resolve_audit_base_ref(&audit_options_for_decision_surface(
        options,
    ))?;
    let (surface, exit_code) = match compare(options, &base, false)? {
        Compared::Changes(comparison) => (comparison.surface, EXIT_OK),
        Compared::NoChanges => (fallow_output::DecisionSurface::default(), EXIT_OK),
        Compared::NoBase => (
            fallow_output::DecisionSurface::default(),
            EXIT_INVALID_INPUT,
        ),
    };
    Ok(DecisionSurfaceProgrammaticOutput {
        surface,
        exit_code,
        elapsed: start.elapsed(),
        telemetry_analysis_run_id: None,
    })
}

/// What a comparison with the base found.
enum Compared {
    Changes(Box<Comparison>),
    /// No file changed against the base.
    NoChanges,
    /// A shallow clone gave no base.
    NoBase,
}

struct Comparison {
    surface: fallow_output::DecisionSurface,
    head: DecisionAnalysis,
    deltas: ReviewDeltas,
    changed_files: FxHashSet<PathBuf>,
    base: AuditKeySnapshot,
}

fn compare(
    options: &DecisionSurfaceOptions,
    resolved_base: &repo_refs::ResolvedAuditBase,
    brief: bool,
) -> ProgrammaticResult<Compared> {
    let analysis = AnalysisOptions {
        changed_since: Some(resolved_base.git_ref.clone()),
        ..options.analysis.clone()
    };
    let resolved = resolve_programmatic_analysis_context(&analysis)?;
    let changed_files = changed_files_for_run(&resolved)?.unwrap_or_default();
    if changed_files.is_empty() {
        return Ok(if resolved_base.is_head_of_shallow_clone(&resolved.root) {
            Compared::NoBase
        } else {
            Compared::NoChanges
        });
    }
    let head =
        resolved.install(|| analyze(&resolved, &analysis, Some(&changed_files), None, brief))?;
    let manifests = changed_manifests(&resolved.root, &changed_files);
    let compare_commit = resolved_base.compare_commit(&resolved.root);
    let renames = renamed_files(&resolved.root, &compare_commit);
    let old_paths = renamed_old_paths(&resolved.root, &renames);
    let mut base = compute_base_decision_snapshot(
        options,
        &resolved.root,
        &compare_commit,
        &BaseManifests {
            manifests: &manifests,
            old_paths: &old_paths,
        },
        &head.config,
        brief,
    )?;
    base.keys.remap_for_renames(&renames, &resolved.root);
    absorb_inherited_bases(
        options,
        &resolved.root,
        &resolved_base.inherited_refs,
        &head.config,
        &mut base.keys,
    );
    let manifest_pairs = manifest_pairs(&resolved.root, &manifests, &base);
    let workspaces = crate::programmatic::dependency_deltas::WorkspaceLookup::new(
        &head.workspaces,
        &resolved.root,
    );
    let dependency_anchors =
        crate::programmatic::dependency_deltas::dependency_anchors_from_manifests_with_workspaces(
            &manifest_pairs,
            head.package_importers.as_ref(),
            Some(&workspaces),
        );
    let workspace_packages =
        crate::programmatic::dependency_deltas::workspace_package_deltas_from_manifests(
            &manifest_pairs,
            Some(&workspaces),
        );
    let deltas = build_decision_deltas(&head, &base, &dependency_anchors, workspace_packages);
    let surface = build_surface(
        options,
        &head,
        &deltas,
        &dependency_anchors,
        &old_paths,
        &changed_files,
    );

    Ok(Compared::Changes(Box::new(Comparison {
        head,
        deltas,
        surface,
        changed_files,
        base: base.keys,
    })))
}

#[path = "audit_review.rs"]
mod review;
pub use review::run_audit_brief;

fn audit_options_for_decision_surface(options: &DecisionSurfaceOptions) -> AuditOptions {
    AuditOptions {
        analysis: options.analysis.clone(),
        base: options.base.clone(),
        ..AuditOptions::default()
    }
}

pub(super) struct DecisionAnalysis {
    workspace_roots: Option<crate::workspace_scope::WorkspaceScope>,
    retained: Option<crate::module_graph::RetainedModuleGraph>,
    provenance: crate::trace::TraceProvenance,
    branching: fallow_output::BranchingSnapshot,
    root: PathBuf,
    pub(super) results: fallow_types::results::AnalysisResults,
    /// Unfiltered unresolved imports captured before `changed_files` scoping so
    /// deleted files still surface unchanged callers importing them.
    pub(super) all_unresolved_imports: Vec<fallow_types::output_dead_code::UnresolvedImportFinding>,
    public_api: FxHashSet<String>,
    public_api_consumers: FxHashMap<String, Vec<String>>,
    impact_closure: Option<crate::module_graph::ImpactClosurePaths>,
    export_lines: Option<FxHashMap<String, Vec<(String, u32)>>>,
    internal_consumers: Option<FxHashMap<String, u64>>,
    package_importers: Option<FxHashMap<String, crate::module_graph::PackageImporters>>,
    routing: fallow_output::RoutingFacts,
    workspaces: Vec<fallow_config::WorkspaceInfo>,
    /// The configuration the analysis session loaded, kept so the base
    /// snapshot can resolve rule severity against the head configuration.
    pub(super) config: fallow_config::ResolvedConfig,
}

struct DecisionGraphSignals {
    public_api: FxHashSet<String>,
    public_api_consumers: FxHashMap<String, Vec<String>>,
    impact_closure: Option<crate::module_graph::ImpactClosurePaths>,
    export_lines: Option<FxHashMap<String, Vec<(String, u32)>>>,
    internal_consumers: Option<FxHashMap<String, u64>>,
    package_importers: Option<FxHashMap<String, crate::module_graph::PackageImporters>>,
}

/// Root-relative, forward-slashed paths of the changed `package.json`
/// manifests, sorted.
fn changed_manifests(root: &Path, changed_files: &FxHashSet<PathBuf>) -> Vec<String> {
    let mut manifests: Vec<String> = changed_files
        .iter()
        .filter_map(|abs| abs.strip_prefix(root).ok())
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .filter(|rel| crate::programmatic::dependency_deltas::is_manifest_path(rel))
        .collect();
    manifests.sort();
    manifests
}

/// The base-relative path of each file that the change renamed, keyed by its
/// root-relative head path.
fn renamed_old_paths(
    root: &Path,
    renames: &[crate::changed_files::RenamedFile],
) -> FxHashMap<String, String> {
    renames
        .iter()
        .map(|rename| {
            (
                crate::module_graph::relative_key_path(&rename.to, root),
                crate::module_graph::relative_key_path(&rename.from, root),
            )
        })
        .filter(|(to, from)| to != from)
        .collect()
}

/// The changed manifests, by head path, and the base path of each renamed one.
struct BaseManifests<'a> {
    manifests: &'a [String],
    old_paths: &'a FxHashMap<String, String>,
}

/// Pair each changed manifest's head text with the base text captured from the
/// base worktree. A manifest that one side refuses to read is skipped, because
/// its changes are not known. One absent at base reads as new.
fn manifest_pairs(
    root: &Path,
    manifests: &[String],
    base: &DecisionSnapshot,
) -> Vec<crate::programmatic::dependency_deltas::ManifestPair> {
    manifests
        .iter()
        .filter_map(|manifest| {
            let ManifestText::Text(head) = read_manifest_text(root, &root.join(manifest)) else {
                return None;
            };
            let base = match base.manifests.get(manifest) {
                Some(ManifestText::Text(text)) => Some(text.clone()),
                Some(ManifestText::Missing) | None => None,
                Some(ManifestText::Refused) => return None,
            };
            Some(crate::programmatic::dependency_deltas::ManifestPair {
                manifest: manifest.clone(),
                base,
                head,
            })
        })
        .collect()
}

/// Analyze one revision for the decision surface. `severity_config` resolves
/// rule severity in place of the session's own configuration; the base
/// snapshot passes the head configuration so both revisions are judged by the
/// rules under review, as the CLI's base worktree pass already does.
#[cfg(test)]
pub(super) fn run_decision_analysis(
    resolved: &ProgrammaticAnalysisContext,
    analysis: &AnalysisOptions,
    changed_files: Option<&FxHashSet<PathBuf>>,
    severity_config: Option<&fallow_config::ResolvedConfig>,
) -> ProgrammaticResult<DecisionAnalysis> {
    analyze(resolved, analysis, changed_files, severity_config, false)
}

fn analyze(
    resolved: &ProgrammaticAnalysisContext,
    analysis: &AnalysisOptions,
    changed_files: Option<&FxHashSet<PathBuf>>,
    severity_config: Option<&fallow_config::ResolvedConfig>,
    brief: bool,
) -> ProgrammaticResult<DecisionAnalysis> {
    let options = super::dead_code::default_dead_code_options(analysis);
    let run = super::dead_code::resolve_dead_code_run(
        &options,
        &run::ProgrammaticEntry::DecisionSurface,
    )?;
    let session = super::dead_code::load_dead_code_session(&options, resolved, &run)?;
    let root = session.root().to_path_buf();
    let artifacts = session
        .analyze_dead_code_with_session_artifacts(false, true, changed_files.cloned())
        .map_err(|err| {
            ProgrammaticError::new(format!("decision-surface analysis failed: {err}"), 2)
                .with_code("FALLOW_DECISION_SURFACE_FAILED")
                .with_context("decision-surface")
        })?;
    let crate::session::AnalysisSessionArtifacts {
        analysis: mut output,
        changed_files,
        ..
    } = artifacts;
    let changed_files = changed_files.as_ref();

    // Rule severity is resolved before anything is framed as a decision, so a
    // rule or a per-path override that turns a finding off also removes the
    // decision built from it. The CLI reaches the same state through `check`.
    let severity = severity_config.unwrap_or_else(|| session.config());
    crate::dead_code::apply_rule_severities(&mut output.results, severity);

    let all_unresolved_imports = if brief {
        output.results.unresolved_imports.clone()
    } else {
        Vec::new()
    };
    let workspace_roots = workspace_roots_for_session(resolved, &session)?;
    filter_decision_results(&mut output.results, workspace_roots.as_ref(), changed_files);

    let graph_signals =
        decision_graph_signals(output.graph.as_ref(), &session, &root, changed_files);
    let routing = changed_files.map_or_else(fallow_output::RoutingFacts::default, |files| {
        crate::programmatic::routing::compute_routing(&root, session.config(), files)
    });

    let branching = if brief {
        let parts = session.shared_parsed_parts(true);
        crate::audit::audit_run::branching_keys(
            &crate::health::branching::branching_by_file(&parts.files, &parts.modules),
            &root,
        )
    } else {
        fallow_output::BranchingSnapshot::default()
    };
    Ok(DecisionAnalysis {
        workspace_roots,
        retained: if brief && changed_files.is_some() {
            output.graph
        } else {
            None
        },
        provenance: output.trace_provenance,
        branching,
        root,
        results: output.results,
        all_unresolved_imports,
        public_api: graph_signals.public_api,
        public_api_consumers: graph_signals.public_api_consumers,
        impact_closure: graph_signals.impact_closure,
        export_lines: graph_signals.export_lines,
        internal_consumers: graph_signals.internal_consumers,
        package_importers: graph_signals.package_importers,
        routing,
        workspaces: session.workspaces().to_vec(),
        config: session.config().clone(),
    })
}

fn decision_graph_signals(
    graph: Option<&crate::module_graph::RetainedModuleGraph>,
    session: &crate::session::AnalysisSession,
    root: &Path,
    changed_files: Option<&FxHashSet<PathBuf>>,
) -> DecisionGraphSignals {
    let public_api = graph.map_or_else(FxHashSet::default, |graph| {
        crate::programmatic::review_deltas::public_export_keys_for(
            graph,
            session.config(),
            session.workspaces(),
            root,
        )
    });
    // Only a removal reads consumers, and only from the base side, which
    // runs without a changed-file set.
    let public_api_consumers =
        graph
            .filter(|_| changed_files.is_none())
            .map_or_else(FxHashMap::default, |graph| {
                crate::programmatic::review_deltas::public_export_consumers_for(
                    graph,
                    session.config(),
                    session.workspaces(),
                    root,
                )
            });
    let impact_closure = graph.and_then(|graph| {
        changed_files.and_then(|files| {
            crate::module_graph::impact_closure_for_changed_paths(graph, root, files)
        })
    });
    let export_lines = graph.and_then(|graph| {
        changed_files.and_then(|files| {
            crate::module_graph::export_lines_for_changed_paths(graph, root, files)
        })
    });
    let internal_consumers = graph.and_then(|graph| {
        changed_files.and_then(|files| {
            crate::module_graph::internal_consumers_for_changed_paths(
                graph,
                root,
                files,
                &FxHashSet::default(),
            )
        })
    });
    let package_importers = graph.and_then(|graph| {
        changed_files.and_then(|files| {
            crate::module_graph::package_importers_for_changed_paths(graph, files)
        })
    });

    DecisionGraphSignals {
        public_api,
        public_api_consumers,
        impact_closure,
        export_lines,
        internal_consumers,
        package_importers,
    }
}

fn filter_decision_results(
    results: &mut fallow_types::results::AnalysisResults,
    workspace_roots: Option<&crate::workspace_scope::WorkspaceScope>,
    changed_files: Option<&FxHashSet<PathBuf>>,
) {
    if let Some(workspace_roots) = workspace_roots {
        crate::dead_code::filter_to_workspaces(results, workspace_roots);
    }
    if let Some(changed_files) = changed_files {
        crate::dead_code::filter_by_changed_files(results, changed_files);
    }
}

/// Merge the decision keys of each inherited base into `base`, by the rules
/// of the audit: a key that an inherited base has is not new, and a public
/// export that an inherited base dropped is not a removal of the change.
///
/// An inherited base that cannot be analyzed is skipped, so the comparison
/// stays the stricter one against the primary base, as in the audit.
fn absorb_inherited_bases(
    options: &DecisionSurfaceOptions,
    current_root: &Path,
    inherited_refs: &[String],
    head_config: &fallow_config::ResolvedConfig,
    base: &mut AuditKeySnapshot,
) {
    let no_manifests = BaseManifests {
        manifests: &[],
        old_paths: &FxHashMap::default(),
    };
    for inherited_ref in inherited_refs {
        let Ok(inherited) = compute_base_decision_snapshot(
            options,
            current_root,
            inherited_ref,
            &no_manifests,
            head_config,
            false,
        ) else {
            continue;
        };
        let mut keys = inherited.keys;
        keys.remap_for_renames(&renamed_files(current_root, inherited_ref), current_root);
        base.absorb_inherited(keys);
    }
}

fn compute_base_decision_snapshot(
    options: &DecisionSurfaceOptions,
    current_root: &Path,
    base_ref: &str,
    manifests: &BaseManifests<'_>,
    head_config: &fallow_config::ResolvedConfig,
    brief: bool,
) -> ProgrammaticResult<DecisionSnapshot> {
    let worktree =
        TemporaryBaseWorktree::create(current_root, base_ref, &head_config.workspace_patterns)
            .map_err(|err| {
                ProgrammaticError::new(err.to_string(), 2)
                    .with_code("FALLOW_DECISION_SURFACE_FAILED")
                    .with_context("decisionSurface.base")
            })?;
    let base_root = match repo_refs::resolve_base_analysis_root(current_root, worktree.path()) {
        repo_refs::BaseAnalysisRoot::Present(root) => root,
        // A root the base commit does not contain has an empty base snapshot:
        // no boundary edges, no cycles, no public API and no manifests, so the
        // whole surface reads as new in this change.
        repo_refs::BaseAnalysisRoot::NewInHead(_) => return Ok(DecisionSnapshot::default()),
    };
    // The base manifests are read while the worktree still exists; a manifest
    // absent at base stays absent (it is new in this change). A renamed
    // manifest is read under its base path and keyed by its head path, so a
    // move compares the same dependencies.
    let base_manifests: FxHashMap<String, ManifestText> = manifests
        .manifests
        .iter()
        .map(|manifest| {
            let base_path = manifests.old_paths.get(manifest).unwrap_or(manifest);
            let text = read_manifest_text(&base_root, &base_root.join(base_path));
            (manifest.clone(), text)
        })
        .collect();
    let base_analysis = AnalysisOptions {
        root: Some(base_root),
        config_path: options.analysis.config_path.clone(),
        changed_since: None,
        explain: false,
        ..options.analysis.clone()
    };
    let resolved = resolve_programmatic_analysis_context(&base_analysis)?;
    let base =
        resolved.install(|| analyze(&resolved, &base_analysis, None, Some(head_config), brief))?;
    let mut snapshot = snapshot_from_decision_analysis(&base);
    snapshot.manifests = base_manifests;
    Ok(snapshot)
}

#[derive(Default)]
struct DecisionSnapshot {
    /// The boundary-edge, cycle and public-export keys, with the public-export
    /// consumers. These use the audit snapshot type, so an inherited base
    /// merges by the same rules as in the audit. The other key sets stay empty.
    keys: AuditKeySnapshot,
    /// Base read of each changed manifest, keyed by root-relative path. Only
    /// the primary base supplies these, as in the audit.
    manifests: FxHashMap<String, ManifestText>,
}

fn snapshot_from_decision_analysis(analysis: &DecisionAnalysis) -> DecisionSnapshot {
    DecisionSnapshot {
        keys: AuditKeySnapshot {
            branching: analysis.branching.clone(),
            boundary_edges: crate::programmatic::review_deltas::boundary_edge_keys(
                &analysis.results.boundary_violations,
            ),
            cycles: crate::programmatic::review_deltas::cycle_keys(
                &analysis.results.circular_dependencies,
                &analysis.root,
            ),
            public_api: analysis.public_api.clone(),
            public_api_consumers: analysis.public_api_consumers.clone(),
            ..AuditKeySnapshot::default()
        },
        manifests: FxHashMap::default(),
    }
}

fn build_decision_deltas(
    head: &DecisionAnalysis,
    base: &DecisionSnapshot,
    dependency_anchors: &[crate::programmatic::decision_surface::DependencyAnchor],
    workspace_packages: Vec<String>,
) -> ReviewDeltas {
    let head_snapshot = snapshot_from_decision_analysis(head).keys;
    let base = &base.keys;
    let mut deltas = fallow_output::ReviewDeltas {
        boundary_introduced: crate::programmatic::review_deltas::introduced_keys(
            &head_snapshot.boundary_edges,
            &base.boundary_edges,
        ),
        cycle_introduced: crate::programmatic::review_deltas::introduced_keys(
            &head_snapshot.cycles,
            &base.cycles,
        ),
        public_api_added: crate::programmatic::review_deltas::introduced_keys(
            &head_snapshot.public_api,
            &base.public_api,
        ),
        public_api_removed: crate::programmatic::review_deltas::public_api_removals(
            &head_snapshot.public_api,
            base.public_api_removal_base(),
            &base.public_api_consumers,
        ),
        public_api_changed: Vec::new(),
        public_api_signature_coverage: None,
        dependency_added: Vec::new(),
        dependency_major_bumped: Vec::new(),
        workspace_dependency_added: Vec::new(),
        workspace_package_added: Vec::new(),
        contract_deltas: None,
    };
    crate::programmatic::dependency_deltas::fill_dependency_delta_keys(
        &mut deltas,
        dependency_anchors,
    );
    crate::programmatic::dependency_deltas::fill_workspace_package_delta_keys(
        &mut deltas,
        workspace_packages,
    );
    deltas
}

fn build_surface(
    options: &DecisionSurfaceOptions,
    head: &DecisionAnalysis,
    deltas: &ReviewDeltas,
    dependency_anchors: &[crate::programmatic::decision_surface::DependencyAnchor],
    old_paths: &FxHashMap<String, String>,
    changed_files: &FxHashSet<PathBuf>,
) -> fallow_output::DecisionSurface {
    let boundary_anchors = boundary_anchors(head, deltas);
    let mut coordination = coordination_anchors(head.impact_closure.as_ref());
    let resolve_line = export_line_resolver(head.export_lines.as_ref());
    for anchor in &mut coordination {
        anchor.line = resolve_line(&anchor.changed_file, &anchor.consumed_symbols);
    }
    let public_api_anchor_line = deltas.public_api_added.first().map_or(0, |key| {
        let mut parts = key.splitn(2, "::");
        let path = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        resolve_line(path, &[name.to_string()])
    });
    let affected_not_shown = head
        .impact_closure
        .as_ref()
        .map_or(0, |closure| closure.affected_not_shown.len() as u64);
    let root = head.root.clone();
    let max_file_size_bytes = head.config.max_file_size_bytes;
    let head_source = move |rel: &str| {
        crate::project_text::read_project_text(&root, Path::new(rel), max_file_size_bytes).ok()
    };
    let rename_old_path = |rel: &str| old_paths.get(rel).cloned();
    // A consumer path is a base path. A renamed file is in the diff under its
    // head path, so its base path counts too.
    let rename_sources: FxHashSet<&str> = old_paths.values().map(String::as_str).collect();
    let in_diff =
        |rel: &str| rename_sources.contains(rel) || changed_files.contains(&head.root.join(rel));
    let internal_consumers_map = head.internal_consumers.as_ref();
    let internal_consumers = |rel: &str| -> u64 {
        internal_consumers_map
            .and_then(|map| map.get(rel))
            .copied()
            .unwrap_or(0)
    };
    extract_decision_surface(&DecisionInputs {
        deltas,
        boundary_anchors: &boundary_anchors,
        coordination: &coordination,
        dependency_anchors,
        public_api_anchor_line,
        // The typed API compares no signatures, so no changed export exists.
        public_api_changed_anchor_line: 0,
        affected_not_shown,
        routing: &head.routing,
        head_source: &head_source,
        rename_old_path: &rename_old_path,
        internal_consumers: &internal_consumers,
        in_diff: &in_diff,
        cap: options.max_decisions.unwrap_or(DEFAULT_DECISION_CAP),
    })
}

fn boundary_anchors(head: &DecisionAnalysis, deltas: &ReviewDeltas) -> Vec<BoundaryAnchor> {
    let mut boundary_anchors = Vec::new();
    let mut seen_pairs = FxHashSet::default();
    for finding in &head.results.boundary_violations {
        let key = crate::programmatic::review_deltas::boundary_edge_key(finding);
        if !deltas.boundary_introduced.contains(&key) || !seen_pairs.insert(key.clone()) {
            continue;
        }
        boundary_anchors.push(BoundaryAnchor {
            zone_pair_key: key,
            from_file: crate::module_graph::relative_key_path(
                &finding.violation.from_path,
                &head.root,
            ),
            from_zone: finding.violation.from_zone.clone(),
            to_zone: finding.violation.to_zone.clone(),
            line: finding.violation.line,
        });
    }
    boundary_anchors
}

fn coordination_anchors(
    closure: Option<&crate::module_graph::ImpactClosurePaths>,
) -> Vec<CoordinationAnchor> {
    let Some(closure) = closure else {
        return Vec::new();
    };
    let mut by_file: FxHashMap<String, (u64, FxHashSet<String>)> = FxHashMap::default();
    for gap in &closure.coordination_gap {
        let entry = by_file
            .entry(gap.changed_file.clone())
            .or_insert_with(|| (0, FxHashSet::default()));
        entry.0 += 1;
        for symbol in &gap.consumed_symbols {
            entry.1.insert(symbol.clone());
        }
    }
    let mut anchors = by_file
        .into_iter()
        .map(|(changed_file, (consumer_count, symbols))| {
            let mut consumed_symbols: Vec<String> = symbols.into_iter().collect();
            consumed_symbols.sort_unstable();
            CoordinationAnchor {
                changed_file,
                consumed_symbols,
                consumer_count,
                line: 0,
            }
        })
        .collect::<Vec<_>>();
    fallow_types::sort_rows(&mut anchors, |a, b| a.changed_file.cmp(&b.changed_file));
    anchors
}

fn export_line_resolver(
    export_lines: Option<&FxHashMap<String, Vec<(String, u32)>>>,
) -> impl Fn(&str, &[String]) -> u32 + '_ {
    move |rel: &str, symbols: &[String]| -> u32 {
        let Some(exports) = export_lines.and_then(|map| map.get(rel)) else {
            return 0;
        };
        exports
            .iter()
            .find(|(name, _)| symbols.iter().any(|symbol| name == symbol))
            .or_else(|| exports.first())
            .map_or(0, |(_, line)| *line)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use crate::programmatic::AnalysisOptions;
    use crate::programmatic::DecisionSurfaceOptions;

    const STACK_PROBE_ENV: &str = "FALLOW_DECISION_SURFACE_STACK_PROBE_CHILD";
    const STACK_PROBE_TEST: &str = "programmatic::runtime::decision_surface::tests::decision_surface_parses_on_the_worker_stack";
    /// Deep enough to overflow a 2 MiB thread in a release build and to fit
    /// the 16 MiB worker stack in a debug build. An assignment chain has no
    /// brackets, so the pre-parse bracket guard does not stop it.
    const ASSIGNMENT_CHAIN_DEPTH: usize = 4_000;

    #[test]
    fn a_refused_base_manifest_is_not_a_new_manifest() {
        let root = tempfile::tempdir().expect("tempdir");
        let base_manifests = [
            ("known", super::ManifestText::Text("{}".to_owned())),
            ("new", super::ManifestText::Missing),
            ("refused", super::ManifestText::Refused),
        ];
        let names = base_manifests
            .each_ref()
            .map(|(name, _)| (*name).to_owned());
        for name in &names {
            std::fs::write(root.path().join(name), "{}").expect("head manifest");
        }
        let base = super::DecisionSnapshot {
            keys: super::AuditKeySnapshot::default(),
            manifests: base_manifests
                .into_iter()
                .map(|(name, text)| (name.to_owned(), text))
                .collect(),
        };

        let pairs = super::manifest_pairs(root.path(), &names, &base);

        let compared: Vec<_> = pairs
            .iter()
            .map(|pair| (pair.manifest.as_str(), pair.base.as_deref()))
            .collect();
        assert_eq!(compared, [("known", Some("{}")), ("new", None)]);
    }

    // A stack overflow aborts the process. Run the probe in a child test binary.
    #[test]
    fn decision_surface_parses_on_the_worker_stack() {
        if std::env::var_os(STACK_PROBE_ENV).is_some() {
            run_stack_probe_child();
            return;
        }

        let current_exe = std::env::current_exe().expect("current test binary should be known");
        let output = Command::new(current_exe)
            .arg("--exact")
            .arg(STACK_PROBE_TEST)
            .arg("--nocapture")
            .env(STACK_PROBE_ENV, "1")
            .output()
            .expect("stack probe child should start");

        assert!(
            output.status.success(),
            "stack probe child failed with status {:?}\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn run_stack_probe_child() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        std::fs::write(root.join("index.ts"), "export const used = 1;\n").expect("write entry");
        git(root, &["init", "-b", "main"]);
        git(root, &["add", "."]);
        commit(root, "initial");
        git(root, &["checkout", "-b", "feature"]);
        let deep = format!(
            "export let a = 0;\n{}1;\n",
            "a=".repeat(ASSIGNMENT_CHAIN_DEPTH)
        );
        std::fs::write(root.join("deep.ts"), deep).expect("write deep file");
        git(root, &["add", "."]);
        commit(root, "deep");

        let options = DecisionSurfaceOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                threads: Some(1),
                no_cache: true,
                ..AnalysisOptions::default()
            },
            base: Some("main".to_owned()),
            max_decisions: None,
        };
        super::super::run_decision_surface(&options).expect("decision surface should run");
    }

    /// A feature branch that tracks its own upstream and merged the default
    /// branch. The default branch added the public export `fresh` and removed
    /// the public export `old`. The change did neither.
    fn branch_that_merged_the_default_branch(root: &Path) -> String {
        std::fs::write(
            root.join("package.json"),
            r#"{"name": "lib", "version": "1.0.0", "exports": {".": "./index.ts"}}"#,
        )
        .expect("write manifest");
        std::fs::write(
            root.join(".fallowrc.json"),
            r#"{"publicPackages": ["lib"]}"#,
        )
        .expect("write config");
        std::fs::write(
            root.join("index.ts"),
            "export const kept = 1;\nexport const old = 2;\n",
        )
        .expect("write entry");
        git(root, &["init", "-b", "main"]);
        git(root, &["add", "."]);
        commit(root, "initial");
        let origin = root.to_string_lossy().into_owned();
        git(root, &["remote", "add", "origin", &origin]);

        git(root, &["checkout", "-b", "feature"]);
        std::fs::write(root.join("feature.ts"), "export const feature = 1;\n")
            .expect("write feature");
        git(root, &["add", "."]);
        commit(root, "feature");
        git(
            root,
            &["update-ref", "refs/remotes/origin/feature", "feature"],
        );
        git(root, &["branch", "--set-upstream-to", "origin/feature"]);
        let pushed = crate::git_fixture::fixture_git_capture(root, &["rev-parse", "HEAD"]);

        git(root, &["checkout", "main"]);
        std::fs::write(
            root.join("index.ts"),
            "export const kept = 1;\nexport const fresh = 3;\n",
        )
        .expect("write default entry");
        git(root, &["add", "."]);
        commit(root, "default branch change");
        git(root, &["update-ref", "refs/remotes/origin/main", "main"]);

        git(root, &["checkout", "feature"]);
        git(root, &["merge", "--no-ff", "--no-edit", "origin/main"]);
        pushed.trim().to_owned()
    }

    /// The signal key of each decision, then each emitted signal id.
    fn decision_signals(root: &Path, base: Option<String>) -> (Vec<String>, Vec<String>) {
        let options = DecisionSurfaceOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                no_cache: true,
                ..AnalysisOptions::default()
            },
            base,
            max_decisions: None,
        };
        let surface = super::super::run_decision_surface(&options)
            .expect("decision surface should run")
            .surface;
        let keys = surface
            .decisions
            .iter()
            .map(|decision| decision.signal_key.clone())
            .collect();
        (keys, surface.emitted_signal_ids)
    }

    #[test]
    fn decision_surface_treats_the_changes_of_an_inherited_base_as_inherited() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        let pushed = branch_that_merged_the_default_branch(root);

        // Against the pushed branch alone, the merged default-branch work
        // reads as a change of this branch.
        let (single_base, _) = decision_signals(root, Some(pushed));
        assert_eq!(single_base, ["index.ts::fresh", "removed:index.ts::old"]);

        // The detected base names the merged default branch as inherited, so
        // none of that work is a decision of the change.
        let (inherited, emitted) = decision_signals(root, None);
        assert!(
            inherited.is_empty() && emitted.is_empty(),
            "the inherited base must absorb the default-branch work: {inherited:?}"
        );
    }

    #[test]
    fn audit_brief_treats_the_changes_of_an_inherited_base_as_inherited() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        branch_that_merged_the_default_branch(root);
        let brief = super::super::run_audit_brief(crate::programmatic::AuditOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                no_cache: true,
                ..AnalysisOptions::default()
            },
            ..crate::programmatic::AuditOptions::default()
        })
        .expect("brief should run");
        // The change set is not empty, so the empty deltas come from the compare.
        assert_eq!(brief["changed_files_count"], 1, "{brief}");
        for key in ["public_api_added", "public_api_removed"] {
            let rows = brief["deltas"][key].as_array();
            assert!(rows.is_none_or(Vec::is_empty), "{key}: {brief}");
        }
    }

    /// After the fork, `main` removed the unused export `dead` and added the
    /// public export `fresh`. The branch did neither.
    #[test]
    fn typed_runs_compare_with_the_merge_base_of_a_named_base() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        let write = |path: &str, text: &str| {
            std::fs::write(root.join(path), text).expect("write fixture file");
        };
        let util = "export const used = (n: number) => n + 1;\n";
        let dead = "\n\n\nexport const dead = 1;\n";
        let index = "import { used } from \"./util\";\nexport const kept = used(1);\n";
        write(
            "package.json",
            r#"{"name": "lib", "version": "1.0.0", "exports": {".": "./index.ts"}}"#,
        );
        write(".fallowrc.json", r#"{"publicPackages": ["lib"]}"#);
        write("index.ts", index);
        write("util.ts", &format!("{util}{dead}"));
        git(root, &["init", "-b", "main"]);
        git(root, &["add", "."]);
        commit(root, "fork point");
        git(root, &["checkout", "-b", "feature"]);
        write("util.ts", &format!("{}{dead}", util.replace("+ 1", "+ 2")));
        git(root, &["add", "."]);
        commit(root, "feature");
        git(root, &["checkout", "main"]);
        write("util.ts", util);
        write("index.ts", &format!("{index}export const fresh = 2;\n"));
        git(root, &["add", "."]);
        commit(root, "main moves");
        git(root, &["checkout", "feature"]);

        let audit = crate::programmatic::run_audit(&crate::programmatic::AuditOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                no_cache: true,
                ..AnalysisOptions::default()
            },
            base: Some("main".to_owned()),
            ..crate::programmatic::AuditOptions::default()
        })
        .expect("audit should run");
        assert_eq!(audit.base_ref, "main");
        assert_eq!(audit.attribution.dead_code_introduced, 0);
        assert_eq!(audit.attribution.dead_code_inherited, 1);

        let (keys, _) = decision_signals(root, Some("main".to_owned()));
        assert!(!keys.is_empty(), "the edit of a used export is a decision");
        assert!(
            keys.iter().all(|key| !key.starts_with("removed:")),
            "{keys:?}"
        );
    }

    fn commit(root: &Path, message: &str) {
        git(
            root,
            &[
                "-c",
                "user.email=test@example.com",
                "-c",
                "user.name=Test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                message,
            ],
        );
    }

    use crate::git_fixture::fixture_git as git;
}
