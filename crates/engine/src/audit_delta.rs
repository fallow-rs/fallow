//! In-memory delta base snapshot execution for `fallow audit`.
//!
//! When an audit only modifies existing source files and `base_ref` is an
//! ancestor of `HEAD`, the base pass reuses HEAD's file discovery, workspace
//! manifests, plugin results, entry points, and unchanged module parses and
//! resolutions. Only the modified files are re-parsed and re-resolved in memory
//! from their base text, avoiding base worktree creation and duplicate full-repo
//! parsing.

use fallow_config::ResolvedConfigFlags;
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
    cancellation: Option<Arc<std::sync::atomic::AtomicBool>>,
}

/// Output of an in-memory base dead-code delta pass, matching the artifacts
/// needed for base key extraction and base health analysis.
pub struct BaseDeadCodeDeltaOutput {
    /// Unscoped base dead-code findings (after configured ignores).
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
    /// When `head_results` is `Some`, this function turns off each base rule
    /// whose HEAD collection is empty. Rules that
    /// `prune_base_rules_for_head` does not name stay on.
    ///
    /// Returns `None` when any modified file is absent from discovery, is a
    /// plugin config file, can name a Tailwind config file, exceeds discovery
    /// size/minification filters, is a symlink (or the project has discovered
    /// symlinks), gains or loses a call that makes it an entry point, or fails
    /// to parse cleanly. Also returns `None` when an added doc may be imported
    /// by a module, when production mode is active, or when the config has
    /// `contractConsumers`. The
    /// `missing-unique-constraint` rule reads the Drizzle tables from disk, so
    /// a change of such a table also returns `None` when that rule has work.
    #[must_use]
    pub fn run_base_delta(
        mut self,
        base_sources: &FxHashMap<PathBuf, String>,
        added_docs: &[PathBuf],
        need_complexity: bool,
        head_results: Option<&AnalysisResults>,
    ) -> Option<BaseDeadCodeDeltaOutput> {
        // The entry points of the head hold the export credits of the contract
        // clients, and a base client can credit other exports.
        if self.config.production() || !self.config.contract_consumers.is_empty() {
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
        let changes_tables = modified.iter().any(|&(idx, source)| {
            source.contains("drizzle-orm") || imports_drizzle(&self.modules[idx])
        });
        let (base_modules, changed_indices) =
            self.parse_base_modules(&files, &modified, need_complexity)?;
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
        base_config.runtime = base_config.runtime.with(ResolvedConfigFlags::NO_CACHE);
        // For uncached audits without overrides or head stale suppressions,
        // skip rules whose HEAD collections are empty. Restore `rules`
        // immediately after detection.
        let saved_rules = base_config.rules.clone();
        configure_base_delta_rules(&mut base_config, head_results);
        if changes_tables
            && base_config.reads_checked_creates()
            && base_modules
                .iter()
                .any(|module| module.checked_creates.is_some())
        {
            return None;
        }
        let read_scopes = core_backend::begin_analysis_read_scopes();
        let prelude =
            core_backend::prelude_from_owned_parts(&read_scopes, &base_config, self.prelude_parts);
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
            &self.entry_points,
            core_backend::DetectorRunOptions::new(false, self.cancellation)
                .with_source_overrides(base_sources),
        )
        .ok()?;
        let script_used_packages = prelude.script_used_packages();
        prelude.finish();
        base_config.rules = saved_rules;
        // Base audit snapshots compare stable finding keys and never read
        // stamped finding IDs.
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

    /// The modules of the base, and the index of each module that differs from
    /// the head. `None` when a changed file does not parse cleanly, or when it
    /// gains or loses a call that makes it an entry point, because the base run
    /// reuses the entry points of the head.
    fn parse_base_modules(
        &mut self,
        files: &[DiscoveredFile],
        modified: &[(usize, &str)],
        need_complexity: bool,
    ) -> Option<(Arc<[ModuleInfo]>, Vec<usize>)> {
        let marked = |parts: &core_backend::OwnedDeadCodePreludeParts, modules: &[ModuleInfo]| {
            modified
                .iter()
                .map(|&(idx, _)| parts.is_marked_by_call(&files[idx].path, &modules[idx]))
                .collect::<Vec<bool>>()
        };
        let marked_at_head = marked(&self.prelude_parts, &self.modules);
        let (base_modules, changed_indices) = parse_modified_base_modules(
            &self.config,
            &mut self.modules,
            files,
            modified,
            need_complexity,
        );
        let is_unclean = changed_indices.iter().any(|&idx| {
            let module = &base_modules[idx];
            module.parse_error_count > 0
                || module.parse_panicked()
                || module.parse_nesting_too_deep()
        });
        if is_unclean || marked(&self.prelude_parts, &base_modules) != marked_at_head {
            return None;
        }
        Some((base_modules, changed_indices))
    }
}

fn imports_drizzle(module: &ModuleInfo) -> bool {
    module
        .imports
        .iter()
        .any(|import| import.source.starts_with("drizzle-orm"))
}

/// Narrow the rules of the in-memory base run.
fn configure_base_delta_rules(
    base_config: &mut ResolvedConfig,
    head_results: Option<&AnalysisResults>,
) {
    if let Some(head) = head_results
        && base_config.overrides.is_empty()
        && head.stale_suppressions.is_empty()
    {
        prune_base_rules_for_head(&mut base_config.rules, head);
    }
}

/// Disable the rules that read a manifest or a lockfile, one group at a time.
///
/// One detector pass classifies a dependency into one of the dependency rules,
/// and one pass reads the catalogs and the overrides. So a group stays on when
/// the head has a finding of any rule in it.
fn prune_manifest_rules_for_head(rules: &mut fallow_config::RulesConfig, head: &AnalysisResults) {
    use fallow_config::Severity::Off;
    if head.unused_dependencies.is_empty()
        && head.unused_dev_dependencies.is_empty()
        && head.unused_optional_dependencies.is_empty()
        && head.type_only_dependencies.is_empty()
        && head.test_only_dependencies.is_empty()
        && head.dev_dependencies_in_production.is_empty()
    {
        rules.unused_dependencies = Off;
        rules.unused_dev_dependencies = Off;
        rules.unused_optional_dependencies = Off;
        rules.type_only_dependencies = Off;
        rules.test_only_dependencies = Off;
        rules.dev_dependencies_in_production = Off;
    }
    if head.unused_catalog_entries.is_empty()
        && head.empty_catalog_groups.is_empty()
        && head.unresolved_catalog_references.is_empty()
        && head.unused_dependency_overrides.is_empty()
        && head.misconfigured_dependency_overrides.is_empty()
    {
        rules.unused_catalog_entries = Off;
        rules.empty_catalog_groups = Off;
        rules.unresolved_catalog_references = Off;
        rules.unused_dependency_overrides = Off;
        rules.misconfigured_dependency_overrides = Off;
    }
}

const fn off_if_empty(rule: &mut fallow_config::Severity, empty: bool) {
    if empty {
        *rule = fallow_config::Severity::Off;
    }
}

/// Disable base-side dead-code rules whose corresponding HEAD finding
/// collection is empty. HEAD holds the findings of the whole project here.
///
/// Always keeps `unused_files`, `unused_exports`, and `unused_server_actions`
/// (which reclassifies findings out of `unused_exports`). Callers must ensure
/// `head.stale_suppressions.is_empty()` and `config.overrides.is_empty()` so
/// suppression accounting and per-path rule overrides cannot diverge.
fn prune_base_rules_for_head(rules: &mut fallow_config::RulesConfig, head: &AnalysisResults) {
    prune_manifest_rules_for_head(rules, head);
    prune_base_core_rules_for_head(rules, head);
    prune_base_framework_rules_for_head(rules, head);
}

fn prune_base_core_rules_for_head(rules: &mut fallow_config::RulesConfig, head: &AnalysisResults) {
    // `namespace_escapes` inspects hidden unused types, and `unused_types`
    // checks `private_type_leaks` to protect types used in live same-file
    // signatures, so keep each prerequisite whenever its dependent rule runs.
    let need_unused_types = !head.unused_types.is_empty() || !head.namespace_escapes.is_empty();
    off_if_empty(&mut rules.unused_types, !need_unused_types);
    off_if_empty(
        &mut rules.private_type_leaks,
        head.private_type_leaks.is_empty() && !need_unused_types,
    );
    off_if_empty(
        &mut rules.deprecated_exports_in_use,
        head.deprecated_exports_in_use.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_enum_members,
        head.unused_enum_members.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_class_members,
        head.unused_class_members.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_namespace_members,
        head.unused_namespace_members.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_protected_class_members,
        head.unused_protected_class_members.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_frozen_object_members,
        head.unused_frozen_object_members.is_empty(),
    );
    off_if_empty(
        &mut rules.namespace_escapes,
        head.namespace_escapes.is_empty(),
    );
    prune_base_test_and_package_rules_for_head(rules, head);
    off_if_empty(
        &mut rules.unused_store_members,
        head.unused_store_members.is_empty(),
    );
    off_if_empty(
        &mut rules.unresolved_imports,
        head.unresolved_imports.is_empty(),
    );
    off_if_empty(
        &mut rules.unlisted_dependencies,
        head.unlisted_dependencies.is_empty(),
    );
    off_if_empty(
        &mut rules.unlisted_binaries,
        head.unlisted_binaries.is_empty(),
    );
    off_if_empty(
        &mut rules.duplicate_exports,
        head.duplicate_exports.is_empty(),
    );
    off_if_empty(
        &mut rules.duplicate_export_aliases,
        head.duplicate_export_aliases.is_empty(),
    );
    off_if_empty(
        &mut rules.circular_dependencies,
        head.circular_dependencies.is_empty(),
    );
    off_if_empty(&mut rules.re_export_cycle, head.re_export_cycles.is_empty());
    off_if_empty(&mut rules.package_cycle, head.package_cycles.is_empty());
    off_if_empty(
        &mut rules.boundary_violation,
        head.boundary_violations.is_empty(),
    );
    off_if_empty(
        &mut rules.boundary_coverage,
        head.boundary_coverage_violations.is_empty(),
    );
    off_if_empty(
        &mut rules.boundary_call_violation,
        head.boundary_call_violations.is_empty(),
    );
    off_if_empty(
        &mut rules.policy_violation,
        head.policy_violations.is_empty(),
    );
    off_if_empty(
        &mut rules.stale_suppressions,
        head.stale_suppressions.is_empty(),
    );
    off_if_empty(
        &mut rules.require_suppression_reason,
        head.stale_suppressions.is_empty(),
    );
    if head.security_findings.is_empty() {
        rules.security = fallow_config::SecurityLevels::default();
    }
}

fn prune_base_test_and_package_rules_for_head(
    rules: &mut fallow_config::RulesConfig,
    head: &AnalysisResults,
) {
    off_if_empty(
        &mut rules.test_only_exports,
        head.test_only_exports.is_empty(),
    );
    off_if_empty(&mut rules.test_only_files, head.test_only_files.is_empty());
    off_if_empty(
        &mut rules.unconsumed_workspace_exports,
        head.unconsumed_workspace_exports.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_package_imports,
        head.unused_package_imports.is_empty(),
    );
    off_if_empty(
        &mut rules.missing_package_targets,
        head.missing_package_targets.is_empty(),
    );
    off_if_empty(
        &mut rules.low_signal_tests,
        head.low_signal_tests.is_empty(),
    );
    off_if_empty(
        &mut rules.missing_unique_constraints,
        head.missing_unique_constraints.is_empty(),
    );
}

fn prune_base_framework_rules_for_head(
    rules: &mut fallow_config::RulesConfig,
    head: &AnalysisResults,
) {
    off_if_empty(
        &mut rules.unprovided_injects,
        head.unprovided_injects.is_empty(),
    );
    off_if_empty(
        &mut rules.writes_outside_transaction,
        head.writes_outside_transaction.is_empty(),
    );
    off_if_empty(
        &mut rules.unrendered_components,
        head.unrendered_components.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_component_props,
        head.unused_component_props.is_empty(),
    );
    off_if_empty(
        &mut rules.absent_component_props,
        head.absent_component_props.is_empty(),
    );
    off_if_empty(
        &mut rules.constant_parameters,
        head.constant_parameters.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_return_keys,
        head.unused_return_keys.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_argument_keys,
        head.unused_argument_keys.is_empty(),
    );
    off_if_empty(
        &mut rules.absent_component_slots,
        head.absent_component_slots.is_empty(),
    );
    off_if_empty(
        &mut rules.absent_component_listeners,
        head.absent_component_listeners.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_component_emits,
        head.unused_component_emits.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_component_inputs,
        head.unused_component_inputs.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_component_outputs,
        head.unused_component_outputs.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_svelte_events,
        head.unused_svelte_events.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_effect_layers,
        head.unused_effect_layers.is_empty(),
    );
    // `unproduced_catch_tags` skips handlers already covered by an active
    // `unused_tagged_errors` finding, so keep `unused_tagged_errors` when
    // catch-tag findings are present on HEAD.
    off_if_empty(
        &mut rules.unused_tagged_errors,
        head.unused_tagged_errors.is_empty() && head.unproduced_catch_tags.is_empty(),
    );
    off_if_empty(
        &mut rules.unproduced_catch_tags,
        head.unproduced_catch_tags.is_empty(),
    );
    off_if_empty(
        &mut rules.unused_load_data_keys,
        head.unused_load_data_keys.is_empty(),
    );
    off_if_empty(
        &mut rules.prop_drilling,
        head.prop_drilling_chains.is_empty(),
    );
    off_if_empty(&mut rules.thin_wrapper, head.thin_wrappers.is_empty());
    off_if_empty(
        &mut rules.duplicate_prop_shape,
        head.duplicate_prop_shapes.is_empty(),
    );
    off_if_empty(
        &mut rules.invalid_client_export,
        head.invalid_client_exports.is_empty(),
    );
    off_if_empty(
        &mut rules.mixed_client_server_barrel,
        head.mixed_client_server_barrels.is_empty(),
    );
    off_if_empty(
        &mut rules.misplaced_directive,
        head.misplaced_directives.is_empty(),
    );
    off_if_empty(&mut rules.route_collision, head.route_collisions.is_empty());
    off_if_empty(
        &mut rules.dynamic_segment_name_conflict,
        head.dynamic_segment_name_conflicts.is_empty(),
    );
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
        if prelude_parts.is_plugin_config_path(path, &config.root, workspaces)
            || prelude_parts.can_change_tailwind_config_use(path, source)
        {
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
        needs: fallow_types::flag_set!(fallow_extract::ParseNeeds {
            COMPLEXITY: need_complexity,
            CALL_FACTS: config.reads_call_facts(),
            FLAGS: config.reads_feature_flags(),
            COMPONENT_CONTRACTS: config.reads_component_contracts(),
            TEST_SIGNALS: config.reads_test_signals(),
            CHECKED_CREATES: config.reads_checked_creates(),
            SECURITY: config.reads_security_facts(),
        }),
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
    pub(crate) fn analyze_dead_code_sharing_parse_capturing_delta(
        &self,
        need_complexity: bool,
        retain_graph: bool,
        tokens: &crate::duplication::SharedParseTokens,
        delta_slot: &AuditDeadCodeDeltaSlot,
        after_parse: &(dyn Fn() + Sync),
    ) -> EngineResult<SharedDeadCodeAnalysisArtifacts> {
        self.ensure_not_cancelled("parsing")?;
        let cancellation = self.cancellation.as_deref();
        let parse = || self.parse_modules_sharing_parse(need_complexity, cancellation, tokens);
        let read_scopes = core_backend::begin_analysis_read_scopes();
        let (parsed, prelude) = run_beside(parse, || self.prelude_beside(&read_scopes));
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
    pub(crate) fn analyze_dead_code_with_shared_artifacts_capturing_delta(
        &self,
        need_complexity: bool,
        retain_graph: bool,
        delta_slot: &AuditDeadCodeDeltaSlot,
    ) -> EngineResult<SharedDeadCodeAnalysisArtifacts> {
        self.ensure_not_cancelled("parsing")?;
        let cancellation = self.cancellation.as_deref();
        let parse = || self.parse_modules(need_complexity, cancellation);
        let read_scopes = core_backend::begin_analysis_read_scopes();
        let (parsed, prelude) = run_beside(parse, || self.prelude_beside(&read_scopes));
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
    let _manifest_reads = fallow_config::begin_manifest_read_pass();
    let stopped = |stage: &str| -> EngineResult<()> {
        if session
            .cancellation
            .as_deref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
        {
            return Err(EngineError::cancelled(stage));
        }
        Ok(())
    };
    let prelude_timings = prelude.timings();
    stopped("dead-code entry-point discovery")?;
    let (
        EntryPointsAndGraph {
            entry_points,
            trace_provenance,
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
        &entry_points,
        core_backend::DetectorRunOptions::new(true, session.cancellation.clone()),
    )?;
    finalize_head_detector_results(
        config,
        discovery,
        &modules,
        &resolved.project.modules,
        &graph.graph,
        &mut detector.results,
    );
    let test_side_scan_ms = crate::test_side_imports::attach_for_pipeline(
        &mut detector.results,
        config,
        crate::test_side_imports::ProductionScanContext::new(
            discovery,
            &prelude,
            &entry_points,
            &modules,
            &resolved,
            graph.graph_skip.is_some(),
        ),
        &stopped,
    )?;
    stopped("assembling the dead-code report")?;
    Ok(finalize_delta_artifacts(DeltaFinalizeInput {
        session,
        prelude,
        prelude_timings,
        parse_metrics: metrics,
        entry_points,
        modules,
        resolved,
        delta_resolve,
        delta_slot,
        detector,
        graph,
        graph_cache_rejection,
        test_side_scan_ms,
        trace_provenance,
        retention,
        retain_modules,
    }))
}

struct DeltaFinalizeInput<'a> {
    session: &'a AnalysisSession,
    prelude: core_backend::DeadCodeBackendPrelude<'a>,
    prelude_timings: core_backend::DeadCodePreludeTimings,
    parse_metrics: core_backend::ParseMetrics,
    entry_points: core_backend::DeadCodeEntryPoints,
    modules: Arc<[ModuleInfo]>,
    resolved: core_backend::DeadCodeResolvedModules,
    delta_resolve: Option<core_backend::DeltaResolveState>,
    delta_slot: &'a AuditDeadCodeDeltaSlot,
    detector: core_backend::DeadCodeDetectorRun,
    graph: core_backend::DeadCodeGraphRun,
    graph_cache_rejection: Option<fallow_types::cache_rejection::CacheRejection>,
    test_side_scan_ms: Option<f64>,
    trace_provenance: fallow_types::trace::TraceProvenance,
    retention: crate::session_graph::GraphChoice,
    retain_modules: bool,
}

fn finalize_delta_artifacts(input: DeltaFinalizeInput<'_>) -> SharedDeadCodeAnalysisArtifacts {
    let DeltaFinalizeInput {
        session,
        prelude,
        prelude_timings,
        parse_metrics,
        entry_points,
        modules,
        resolved,
        delta_resolve,
        delta_slot,
        mut detector,
        graph,
        graph_cache_rejection,
        test_side_scan_ms,
        mut trace_provenance,
        retention,
        retain_modules,
    } = input;
    let config = &session.config;
    let discovery = &session.discovery;
    let profile =
        core_backend::dead_code_pipeline_profile(core_backend::DeadCodePipelineProfileInput {
            retain_timings: retention.traces(),
            prelude: &prelude,
            prelude_timings,
            parse_metrics,
            module_count: modules.len(),
            entry_points: &entry_points,
            resolved: &resolved,
            graph: &graph,
            detector: &detector,
            file_count: discovery.files().len(),
            workspace_count: discovery.workspaces().len(),
            graph_cache_rejection,
            test_side_scan_ms,
        });
    let script_used_packages = prelude.script_used_packages();
    retention.finalize_trace(&config.root, &mut trace_provenance, &mut detector.results);
    prelude.finish();
    let file_hashes = retention.collect_file_hashes(&modules, discovery.files());
    store_delta_state(
        delta_slot,
        session,
        prelude.into_owned_parts(),
        entry_points,
        &modules,
        delta_resolve,
    );

    SharedDeadCodeAnalysisArtifacts {
        results: detector.results,
        timings: profile.timings,
        graph: retention.keeps_graph().then_some(graph.graph),
        modules: retain_modules.then_some(modules),
        files: retain_modules.then(|| discovery.files().to_vec()),
        script_used_packages,
        trace_provenance,
        file_hashes,
    }
}

fn store_delta_state(
    delta_slot: &std::sync::Mutex<Option<Box<AuditDeadCodeDeltaState>>>,
    session: &AnalysisSession,
    prelude_parts: core_backend::OwnedDeadCodePreludeParts,
    entry_points: core_backend::DeadCodeEntryPoints,
    modules: &Arc<[ModuleInfo]>,
    delta_resolve: Option<core_backend::DeltaResolveState>,
) {
    if let Ok(mut slot) = delta_slot.lock() {
        *slot = Some(Box::new(AuditDeadCodeDeltaState {
            config: session.config.clone(),
            prelude_parts,
            entry_points,
            workspaces: session.workspaces().to_vec(),
            modules: Arc::clone(modules),
            delta_resolve,
            cancellation: session.cancellation.clone(),
        }));
    }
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

#[cfg(test)]
mod prune_base_rules_tests {
    use super::*;
    use fallow_config::{RulesConfig, Severity};
    use fallow_types::output_dead_code::{
        NamespaceEscapeFinding, UnproducedCatchTagFinding, UnusedTypeFinding,
    };
    use fallow_types::results::{
        NamespaceEscape, NamespaceEscapeReason, UnproducedCatchTag, UnusedExport,
    };

    fn all_error_rules() -> RulesConfig {
        RulesConfig {
            unused_files: Severity::Error,
            unused_exports: Severity::Error,
            unused_server_actions: Severity::Error,
            unused_types: Severity::Error,
            private_type_leaks: Severity::Error,
            namespace_escapes: Severity::Error,
            unused_tagged_errors: Severity::Error,
            unproduced_catch_tags: Severity::Error,
            unused_class_members: Severity::Error,
            circular_dependencies: Severity::Error,
            ..RulesConfig::default()
        }
    }

    #[test]
    fn empty_head_prunes_non_global_rules_and_keeps_global_rules() {
        let mut rules = all_error_rules();
        let head = AnalysisResults::default();
        prune_base_rules_for_head(&mut rules, &head);

        assert_eq!(rules.unused_files, Severity::Error);
        assert_eq!(rules.unused_exports, Severity::Error);
        assert_eq!(rules.unused_server_actions, Severity::Error);
        assert_eq!(rules.unused_types, Severity::Off);
        assert_eq!(rules.private_type_leaks, Severity::Off);
        assert_eq!(rules.namespace_escapes, Severity::Off);
        assert_eq!(rules.unused_tagged_errors, Severity::Off);
        assert_eq!(rules.unproduced_catch_tags, Severity::Off);
        assert_eq!(rules.unused_class_members, Severity::Off);
        assert_eq!(rules.circular_dependencies, Severity::Off);
    }

    #[test]
    fn namespace_escape_on_head_keeps_unused_types_and_private_type_leaks() {
        let mut rules = all_error_rules();
        let mut head = AnalysisResults::default();
        head.namespace_escapes
            .push(NamespaceEscapeFinding::with_actions(NamespaceEscape {
                path: PathBuf::from("src/index.ts"),
                line: 1,
                col: 0,
                local_name: "Ns".to_string(),
                module: PathBuf::from("src/types.ts"),
                hidden_exports: 1,
                reason: NamespaceEscapeReason::WholeObjectUse,
            }));
        prune_base_rules_for_head(&mut rules, &head);

        assert_eq!(rules.namespace_escapes, Severity::Error);
        assert_eq!(rules.unused_types, Severity::Error);
        assert_eq!(rules.private_type_leaks, Severity::Error);
        assert_eq!(rules.unused_class_members, Severity::Off);
    }

    #[test]
    fn unused_types_on_head_keeps_private_type_leaks() {
        let mut rules = all_error_rules();
        let mut head = AnalysisResults::default();
        head.unused_types
            .push(UnusedTypeFinding::with_actions(UnusedExport {
                path: PathBuf::from("src/types.ts"),
                export_name: "Dead".to_string(),
                is_type_only: true,
                line: 1,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));
        prune_base_rules_for_head(&mut rules, &head);

        assert_eq!(rules.unused_types, Severity::Error);
        assert_eq!(rules.private_type_leaks, Severity::Error);
        assert_eq!(rules.namespace_escapes, Severity::Off);
    }

    #[test]
    fn unproduced_catch_tags_on_head_keeps_unused_tagged_errors() {
        let mut rules = all_error_rules();
        let mut head = AnalysisResults::default();
        head.unproduced_catch_tags
            .push(UnproducedCatchTagFinding::with_actions(
                UnproducedCatchTag {
                    path: PathBuf::from("src/handler.ts"),
                    tag: "MissingError".to_string(),
                    line: 1,
                    col: 0,
                    candidate_classes: Vec::new(),
                },
            ));
        prune_base_rules_for_head(&mut rules, &head);

        assert_eq!(rules.unproduced_catch_tags, Severity::Error);
        assert_eq!(rules.unused_tagged_errors, Severity::Error);
        assert_eq!(rules.unused_effect_layers, Severity::Off);
    }
}
