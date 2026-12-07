//! In-memory delta base snapshot execution for `fallow audit`.
//!
//! When an audit only modifies existing source files and `base_ref` is an
//! ancestor of `HEAD`, the base pass reuses HEAD's file discovery, workspace
//! manifests, plugin results, entry points, and unchanged module parses and
//! resolutions. Only the modified files are re-parsed and re-resolved in memory
//! from their base text, avoiding base worktree creation and duplicate full-repo
//! parsing.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fallow_config::{ResolvedConfig, WorkspaceInfo};
use fallow_types::discover::DiscoveredFile;
use fallow_types::extract::ModuleInfo;
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::core_backend;
use crate::module_graph::RetainedModuleGraph;
use crate::results::SharedDeadCodeAnalysisArtifacts;
use crate::run_beside::run_beside;
use crate::session::{AnalysisSession, SharedParsedModules};
use crate::session_graph::{
    EntryPointsAndGraph, GraphChoice, discover_entry_points_and_graph_for_delta,
};
use crate::{EngineError, EngineResult};

/// Slot capturing HEAD's reusable dead-code state for an in-memory base delta.
pub type AuditDeadCodeDeltaSlot = Mutex<Option<Box<AuditDeadCodeDeltaState>>>;

/// Reusable HEAD dead-code state captured for an in-memory base delta pass.
pub struct AuditDeadCodeDeltaState {
    config: ResolvedConfig,
    prelude_parts: core_backend::OwnedDeadCodePreludeParts,
    entry_points: core_backend::DeadCodeEntryPoints,
    workspaces: Vec<WorkspaceInfo>,
    modules: Arc<[ModuleInfo]>,
    delta_resolve: Option<core_backend::DeltaResolveState>,
}

/// Output of an in-memory base dead-code delta pass, matching the artifacts
/// needed for base key extraction and base health analysis.
pub struct BaseDeadCodeDeltaOutput {
    /// Unscoped base dead-code findings (after ID stamping and configured ignores).
    pub results: AnalysisResults,
    /// Config used by the base pass (same as head config, with `AnalysisSnapshot::Base`).
    pub config: ResolvedConfig,
    /// Discovered files shared with the head pass.
    pub files: Vec<DiscoveredFile>,
    /// Workspaces shared with the head pass.
    pub workspaces: Vec<WorkspaceInfo>,
    /// Rebuilt base module graph (for CRAP scoring in base health).
    pub graph: RetainedModuleGraph,
    /// Base modules (unchanged head modules plus re-parsed base modified files).
    pub modules: Arc<[ModuleInfo]>,
    /// Script-used packages from the shared prelude.
    pub script_used_packages: FxHashSet<String>,
}

impl AuditDeadCodeDeltaState {
    /// Discovered files captured from the HEAD pass.
    #[must_use]
    pub fn files(&self) -> &[DiscoveredFile] {
        self.prelude_parts.files()
    }

    /// Re-run dead-code analysis for the base snapshot in memory using
    /// `base_sources` for the modified files.
    ///
    /// Returns `None` when any modified file is absent from discovery, is a
    /// plugin config file, exceeds discovery size/minification filters, is a
    /// symlink (or the project has discovered symlinks), fails to parse
    /// cleanly, when an added doc may be imported by a module, or when
    /// production mode is active.
    #[must_use]
    pub fn run_base_delta(
        mut self,
        base_sources: &FxHashMap<PathBuf, String>,
        added_docs: &[PathBuf],
        need_complexity: bool,
    ) -> Option<BaseDeadCodeDeltaOutput> {
        if self.config.production {
            return None;
        }
        let modified_paths: Vec<&Path> = base_sources.keys().map(PathBuf::as_path).collect();
        if self.prelude_parts.has_symlink_for_paths(&modified_paths) {
            return None;
        }
        let mut files = self.prelude_parts.files().to_vec();
        if self.modules.len() != files.len() {
            return None;
        }
        if !added_docs.is_empty()
            && any_module_may_import_added_doc(&self.modules, &files, added_docs)
        {
            return None;
        }
        let modified = collect_modified_base_files(
            &files,
            &self.prelude_parts,
            &self.config,
            &self.workspaces,
            base_sources,
        )?;
        let (base_modules, changed_indices) = parse_modified_base_modules(
            &self.config,
            &mut self.modules,
            &files,
            &modified,
            need_complexity,
        );
        if changed_indices.iter().any(|&idx| {
            let module = &base_modules[idx];
            module.parse_error_count > 0 || module.parse_panicked || module.parse_nesting_too_deep
        }) {
            return None;
        }
        if !added_docs.is_empty()
            && changed_indices.iter().any(|&idx| {
                any_module_may_import_added_doc(
                    std::slice::from_ref(&base_modules[idx]),
                    std::slice::from_ref(&files[idx]),
                    added_docs,
                )
            })
        {
            return None;
        }
        for &(idx, source) in &modified {
            files[idx].size_bytes = source.len() as u64;
        }

        let mut base_config = self.config;
        base_config.analysis_snapshot = fallow_config::AnalysisSnapshot::Base;
        base_config.no_cache = true;
        // Manifest and lockfile detectors only report findings anchored to
        // package.json / pnpm-workspace.yaml, which cannot be in `base_sources`
        // (and are dropped by `scope_dependency_findings`). Skip them here
        // and restore `rules` immediately after detection.
        let saved_rules = base_config.rules.clone();
        disable_manifest_anchored_rules(&mut base_config.rules);
        let prelude = core_backend::prelude_from_owned_parts(&base_config, self.prelude_parts);
        let mut resolved = match self.delta_resolve {
            Some(delta) => core_backend::resolve_dead_code_delta_imports(
                &prelude,
                &base_modules,
                delta,
                &changed_indices,
            ),
            None => core_backend::resolve_dead_code_imports(&prelude, &base_modules),
        };
        let graph = core_backend::build_dead_code_graph(
            &prelude,
            &mut resolved.project,
            &self.entry_points,
            &base_modules,
        );
        let mut detector = core_backend::run_dead_code_detectors(
            &prelude,
            &graph.graph,
            &resolved.project.modules,
            &base_modules,
            false,
            &self.entry_points,
        );
        let script_used_packages = prelude.script_used_packages();
        prelude.finish();
        base_config.rules = saved_rules;
        crate::dead_code::stamp_finding_ids(&mut detector.results, &base_config.root);
        crate::security::stamp_security_finding_ids(&mut detector.results, &base_config.root);
        crate::dead_code::filter_configured_ignored_findings(&mut detector.results, &base_config);

        Some(BaseDeadCodeDeltaOutput {
            results: detector.results,
            config: base_config,
            files,
            workspaces: self.workspaces,
            graph: graph.graph,
            modules: base_modules,
            script_used_packages,
        })
    }
}

fn disable_manifest_anchored_rules(rules: &mut fallow_config::RulesConfig) {
    use fallow_config::Severity::Off;
    rules.unused_dependencies = Off;
    rules.unused_dev_dependencies = Off;
    rules.unused_optional_dependencies = Off;
    rules.type_only_dependencies = Off;
    rules.test_only_dependencies = Off;
    rules.dev_dependencies_in_production = Off;
    rules.unused_catalog_entries = Off;
    rules.empty_catalog_groups = Off;
    rules.unresolved_catalog_references = Off;
    rules.unused_dependency_overrides = Off;
    rules.misconfigured_dependency_overrides = Off;
}

fn collect_modified_base_files<'a>(
    files: &[DiscoveredFile],
    prelude_parts: &core_backend::OwnedDeadCodePreludeParts,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    base_sources: &'a FxHashMap<PathBuf, String>,
) -> Option<Vec<(usize, &'a str)>> {
    let path_to_idx: FxHashMap<&Path, usize> = files
        .iter()
        .enumerate()
        .map(|(idx, file)| (file.path.as_path(), idx))
        .collect();
    let mut modified = Vec::with_capacity(base_sources.len());
    for (path, source) in base_sources {
        let &idx = path_to_idx.get(path.as_path())?;
        if prelude_parts.is_plugin_config_path(path, &config.root, workspaces) {
            return None;
        }
        if core_backend::OwnedDeadCodePreludeParts::is_skipped_by_discovery_filters(
            path,
            source,
            config.max_file_size_bytes,
        ) {
            return None;
        }
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return None;
        }
        modified.push((idx, source.as_str()));
    }
    modified.sort_unstable_by_key(|(idx, _)| *idx);
    Some(modified)
}

fn any_module_may_import_added_doc(
    modules: &[ModuleInfo],
    files: &[DiscoveredFile],
    added_docs: &[PathBuf],
) -> bool {
    let targets: Vec<(String, String, &Path)> = added_docs
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_ascii_lowercase();
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&name)
                .to_ascii_lowercase();
            Some((name, stem, path.as_path()))
        })
        .collect();
    if targets.len() != added_docs.len() {
        return true;
    }
    for (file, module) in files.iter().zip(modules.iter()) {
        let specifiers = module
            .imports
            .iter()
            .map(|i| i.source.as_str())
            .chain(module.re_exports.iter().map(|r| r.source.as_str()))
            .chain(module.dynamic_imports.iter().map(|d| d.source.as_str()))
            .chain(module.require_calls.iter().map(|r| r.source.as_str()));
        for spec in specifiers {
            let clean = spec.split(['?', '#']).next().unwrap_or(spec);
            let seg = clean.rsplit('/').next().unwrap_or(clean);
            let lower = seg.to_ascii_lowercase();
            if targets
                .iter()
                .any(|(name, stem, _)| lower == *name || lower == *stem)
            {
                return true;
            }
        }
        for pattern in &module.dynamic_import_patterns {
            if dynamic_pattern_may_match_doc(pattern, &file.path, &targets) {
                return true;
            }
        }
    }
    false
}

fn dynamic_pattern_may_match_doc(
    pattern: &fallow_types::extract::DynamicImportPattern,
    importer_path: &Path,
    targets: &[(String, String, &Path)],
) -> bool {
    let clean_suffix = pattern
        .suffix
        .as_deref()
        .map(|s| s.split(['?', '#']).next().unwrap_or(s).to_ascii_lowercase());
    for (name, _, doc_path) in targets {
        if let Some(suffix) = clean_suffix.as_deref()
            && !suffix.is_empty()
            && !name.ends_with(suffix)
        {
            continue;
        }
        if pattern.prefix.starts_with("./") || pattern.prefix.starts_with("../") {
            let Some(importer_dir) = importer_path.parent() else {
                return true;
            };
            let static_prefix = pattern
                .prefix
                .split(['*', '?', '[', '{'])
                .next()
                .unwrap_or("");
            let dir_part = static_prefix.rsplit_once('/').map_or("", |(dir, _)| dir);
            let base_dir = normalize_relative_dir(importer_dir, dir_part);
            if doc_path.starts_with(&base_dir) {
                return true;
            }
        } else {
            return true;
        }
    }
    false
}

fn normalize_relative_dir(base: &Path, rel: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            seg => out.push(seg),
        }
    }
    out
}

fn parse_modified_base_modules(
    config: &ResolvedConfig,
    head_modules: &mut Arc<[ModuleInfo]>,
    files: &[DiscoveredFile],
    modified: &[(usize, &str)],
    need_complexity: bool,
) -> (Arc<[ModuleInfo]>, Vec<usize>) {
    let flag_patterns = config.flags.patterns();
    let parse_request = fallow_extract::ParseRequest {
        needs: fallow_extract::ParseNeeds {
            complexity: need_complexity,
            call_facts: config.reads_call_facts(),
            flags: config.reads_feature_flags(),
            component_contracts: config.reads_component_contracts(),
            security: config.reads_security_facts(),
        },
        cancellation: None,
        flag_patterns: &flag_patterns,
        mode: config.extraction_mode,
        observer: None,
    };
    let mut changed_indices = Vec::with_capacity(modified.len());
    if let Some(slice) = Arc::get_mut(head_modules) {
        for &(idx, source) in modified {
            let file = &files[idx];
            slice[idx] = fallow_extract::parse_source_with_request(
                file.id,
                &file.path,
                source,
                &parse_request,
            );
            changed_indices.push(idx);
        }
        return (Arc::clone(head_modules), changed_indices);
    }
    let mut base_modules: Vec<ModuleInfo> = head_modules.to_vec();
    for &(idx, source) in modified {
        let file = &files[idx];
        base_modules[idx] =
            fallow_extract::parse_source_with_request(file.id, &file.path, source, &parse_request);
        changed_indices.push(idx);
    }
    (base_modules.into(), changed_indices)
}

impl AnalysisSession {
    /// Run dead-code analysis while sharing Oxc parse tokens with duplication
    /// and capturing [`AuditDeadCodeDeltaState`] into `delta_slot`.
    ///
    /// # Errors
    ///
    /// Returns an error if parsing or analysis fails.
    pub fn analyze_dead_code_sharing_parse_capturing_delta(
        &self,
        need_complexity: bool,
        retain_graph: bool,
        tokens: &crate::duplicates::SharedParseTokens,
        delta_slot: &AuditDeadCodeDeltaSlot,
        after_parse: &(dyn Fn() + Sync),
    ) -> EngineResult<SharedDeadCodeAnalysisArtifacts> {
        self.ensure_not_cancelled("parsing")?;
        let cancellation = self.cancellation.as_deref();
        let parse = || self.parse_modules_sharing_parse(need_complexity, cancellation, tokens);
        let (parsed, prelude) = run_beside(parse, || {
            core_backend::prepare_dead_code_backend_prelude_beside(&self.config, &self.discovery)
        });
        let SharedParsedModules { modules, metrics } = parsed.unwrap_or_else(parse);
        self.ensure_not_cancelled("the dead-code pipeline")?;
        let pipeline = || {
            run_dead_code_pipeline_capturing_delta(DeltaPipelineInput {
                session: self,
                prelude: prelude?,
                modules,
                metrics,
                retention: retain_graph.into(),
                retain_modules: need_complexity,
                delta_slot,
            })
        };
        let (ran_beside, result) = run_beside(after_parse, pipeline);
        if ran_beside.is_none() {
            after_parse();
        }
        result
    }

    /// Run dead-code analysis with shared artifacts while capturing
    /// [`AuditDeadCodeDeltaState`] into `delta_slot`.
    ///
    /// # Errors
    ///
    /// Returns an error if parsing or analysis fails.
    pub fn analyze_dead_code_with_shared_artifacts_capturing_delta(
        &self,
        need_complexity: bool,
        retain_graph: bool,
        delta_slot: &AuditDeadCodeDeltaSlot,
    ) -> EngineResult<SharedDeadCodeAnalysisArtifacts> {
        self.ensure_not_cancelled("parsing")?;
        let cancellation = self.cancellation.as_deref();
        let parse = || self.parse_modules(need_complexity, cancellation);
        let (parsed, prelude) = run_beside(parse, || {
            core_backend::prepare_dead_code_backend_prelude_beside(&self.config, &self.discovery)
        });
        let SharedParsedModules { modules, metrics } = parsed.unwrap_or_else(parse);
        self.ensure_not_cancelled("the dead-code pipeline")?;
        run_dead_code_pipeline_capturing_delta(DeltaPipelineInput {
            session: self,
            prelude: prelude?,
            modules,
            metrics,
            retention: retain_graph.into(),
            retain_modules: need_complexity,
            delta_slot,
        })
    }
}

struct DeltaPipelineInput<'a> {
    session: &'a AnalysisSession,
    prelude: core_backend::DeadCodeBackendPrelude<'a>,
    modules: Arc<[ModuleInfo]>,
    metrics: core_backend::ParseMetrics,
    retention: GraphChoice,
    retain_modules: bool,
    delta_slot: &'a AuditDeadCodeDeltaSlot,
}

fn run_dead_code_pipeline_capturing_delta(
    input: DeltaPipelineInput<'_>,
) -> EngineResult<SharedDeadCodeAnalysisArtifacts> {
    let DeltaPipelineInput {
        session,
        prelude,
        modules,
        metrics,
        retention,
        retain_modules,
        delta_slot,
    } = input;
    let config = &session.config;
    let discovery = &session.discovery;
    let cancellation = session.cancellation.as_deref();
    let _manifest_reads = fallow_config::begin_manifest_read_pass();
    let stopped = |stage: &str| -> EngineResult<()> {
        if cancellation.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)) {
            return Err(EngineError::cancelled(stage));
        }
        Ok(())
    };
    let prelude_timings = prelude.timings();
    stopped("dead-code entry-point discovery")?;
    let (
        EntryPointsAndGraph {
            entry_points,
            mut trace_provenance,
            resolved,
            graph,
            graph_cache_rejection,
        },
        delta_resolve,
    ) = discover_entry_points_and_graph_for_delta(
        config,
        &prelude,
        &modules,
        retention.traces(),
        &stopped,
    )?;
    stopped("the dead-code detectors")?;
    let mut detector = core_backend::run_dead_code_detectors(
        &prelude,
        &graph.graph,
        &resolved.project.modules,
        &modules,
        true,
        &entry_points,
    );
    finalize_head_detector_results(
        config,
        discovery,
        &modules,
        &resolved.project.modules,
        &graph.graph,
        &mut detector.results,
    );
    if config.production {
        stopped("the test-side import scan")?;
        crate::test_side_imports::attach_test_importers(&mut detector.results, config)?;
    }
    stopped("assembling the dead-code report")?;
    let profile =
        core_backend::dead_code_pipeline_profile(core_backend::DeadCodePipelineProfileInput {
            retain_timings: retention.traces(),
            prelude: &prelude,
            prelude_timings,
            parse_metrics: metrics,
            module_count: modules.len(),
            entry_points: &entry_points,
            resolved: &resolved,
            graph: &graph,
            detector: &detector,
            file_count: discovery.files().len(),
            workspace_count: discovery.workspaces().len(),
            graph_cache_rejection,
        });
    let script_used_packages = prelude.script_used_packages();
    retention.finalize_trace(&config.root, &mut trace_provenance, &mut detector.results);
    prelude.finish();
    let file_hashes = retention.collect_file_hashes(&modules, discovery.files());
    let delta_state = AuditDeadCodeDeltaState {
        config: config.clone(),
        prelude_parts: prelude.into_owned_parts(),
        entry_points,
        workspaces: session.workspaces().to_vec(),
        modules: Arc::clone(&modules),
        delta_resolve,
    };
    if let Ok(mut slot) = delta_slot.lock() {
        *slot = Some(Box::new(delta_state));
    }

    Ok(SharedDeadCodeAnalysisArtifacts {
        results: detector.results,
        timings: profile.timings,
        graph: retention.keeps_graph().then_some(graph.graph),
        modules: retain_modules.then_some(modules),
        files: retain_modules.then(|| discovery.files().to_vec()),
        script_used_packages,
        trace_provenance,
        file_hashes,
    })
}

fn finalize_head_detector_results(
    config: &ResolvedConfig,
    discovery: &crate::discover::AnalysisDiscovery,
    modules: &[ModuleInfo],
    resolved_modules: &[fallow_graph::resolve::ResolvedModule],
    graph: &RetainedModuleGraph,
    results: &mut AnalysisResults,
) {
    let shared_state_sources_complete = crate::shared_state::sources_complete(config, discovery);
    results.shared_state =
        crate::shared_state::inventory(config, modules, resolved_modules, graph.as_graph());
    if let Some(inventory) = &mut results.shared_state {
        inventory.complete &=
            modules.len() == discovery.files().len() && shared_state_sources_complete;
    }
    crate::dead_code::stamp_finding_ids(results, &config.root);
    crate::security::stamp_security_finding_ids(results, &config.root);
    crate::dead_code::filter_configured_ignored_findings(results, config);
}
