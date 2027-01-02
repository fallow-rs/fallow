//! The setup and detect phase of the dead-code analysis: the shared run
//! context, the plugin result that the detectors read, and the parallel
//! detectors.

use super::*;

/// The context that each detector of one dead-code pass shares.
pub(super) struct DeadCodeRunContext<'a> {
    pub(super) suppressions: SuppressionContext<'a>,
    pub(super) line_offsets_by_file: LineOffsetsMap<'a>,
    pub(super) pkg: Option<PackageJson>,
    pub(super) public_api_entry_points: FxHashSet<FileId>,
    pub(super) declared_deps: FxHashSet<String>,
}

/// Build the shared context of one dead-code pass.
pub(super) fn build_dead_code_run_context<'a>(
    graph: &'a ModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
    modules: &'a [ModuleInfo],
) -> DeadCodeRunContext<'a> {
    let suppressions = SuppressionContext::new(modules).with_refinable_capture(
        config.type_aware.enabled && config.rules.stale_suppressions != Severity::Off,
    );
    let line_offsets_by_file: LineOffsetsMap<'a> = modules
        .iter()
        .filter(|m| !m.line_offsets.is_empty())
        .map(|m| (m.file_id, m.line_offsets.as_ref()))
        .collect();

    let pkg = fallow_config::load_dir_package_json(&config.root);
    let public_api_entry_points =
        public_api_package_entry_points(graph, config, pkg.as_ref(), workspaces);
    let declared_deps =
        package_json_utils::collect_declared_dependency_names(config, pkg.as_ref(), workspaces);

    DeadCodeRunContext {
        suppressions,
        line_offsets_by_file,
        pkg,
        public_api_entry_points,
        declared_deps,
    }
}

/// Inputs to the dead-code setup-and-detect phase: the pre-run-shared context
/// plus the raw plugin result the iconify augmentation may extend.
pub(super) struct SetupAndDetectInput<'a, 'm> {
    pub(super) graph: &'a ModuleGraph,
    pub(super) config: &'a ResolvedConfig,
    pub(super) resolved_modules: &'a [ResolvedModule],
    pub(super) plugin_result: Option<&'a crate::plugins::AggregatedPluginResult>,
    pub(super) workspaces: &'a [fallow_config::WorkspaceInfo],
    pub(super) modules: &'a [ModuleInfo],
    pub(super) suppressions: &'a SuppressionContext<'m>,
    pub(super) line_offsets_by_file: &'a LineOffsetsMap<'m>,
    pub(super) pkg: Option<&'a PackageJson>,
    pub(super) public_api_entry_points: &'a FxHashSet<FileId>,
    pub(super) declared_deps: &'a FxHashSet<String>,
    pub(super) class_member_rules: &'a ClassMemberRules,
    pub(super) collect_usages: bool,
    /// Production-mode files that take no part; they credit no package.
    pub(super) excluded: &'a FxHashSet<FileId>,
    /// Raw findings emitted by code-config `customRules`.
    pub(super) custom_findings: &'a [crate::RawCustomPolicyFinding],
    pub(super) source_overrides: Option<&'a SourceOverrides>,
    /// Export credits derived from configured OpenAPI `contractConsumers`.
    pub(super) contract_credits: Option<&'a contract_consumers::ContractConsumerCredits>,
}

pub(super) struct SetupAndDetectOutput {
    pub(super) results: AnalysisResults,
    pub(super) incomplete_peer_manifests: FxHashSet<std::path::PathBuf>,
}

/// Build the plugin result augmented with Iconify, inline loader and default
/// JSX runtime packages, derive plugin-backed slices, then run the parallel
/// dead-code detectors.
/// Extracted from `find_dead_code_full` to keep that orchestrator's body as
/// setup -> detect -> populate.
pub(super) fn run_setup_and_detect(input: &SetupAndDetectInput<'_, '_>) -> SetupAndDetectOutput {
    let credit_modules = || {
        input
            .modules
            .iter()
            .filter(|m| !input.excluded.contains(&m.file_id))
    };
    let iconify_referenced = iconify::collect_iconify_referenced_deps(input);
    let loader_referenced =
        inline_loaders::collect_inline_loader_referenced_deps(input.resolved_modules, input.graph);
    let implicit_referenced = jsx_runtime_credits::collect_implicit_package_credits(
        input.plugin_result,
        credit_modules(),
        input.graph,
        &input.config.root,
        input.workspaces,
    );
    let runtime_remotes = collect_federation_runtime_remotes(input);
    let analysis_credits = analysis_dependency_credits(&iconify_referenced, &loader_referenced);
    let augmented_plugin_result;
    let plugin_result = if iconify_referenced.is_empty()
        && loader_referenced.is_empty()
        && implicit_referenced.is_empty()
        && runtime_remotes.is_empty()
    {
        input.plugin_result
    } else {
        let mut owned = input.plugin_result.cloned().unwrap_or_default();
        owned.referenced_dependencies.extend(iconify_referenced);
        owned.referenced_dependencies.extend(loader_referenced);
        owned
            .package_referenced_dependencies
            .extend(implicit_referenced);
        owned.provided_dependencies.extend(runtime_remotes);
        augmented_plugin_result = owned;
        Some(&augmented_plugin_result)
    };

    let (virtual_prefixes, generated_patterns, generated_type_prefixes) =
        plugin_slices::derive_plugin_string_slices(plugin_result);

    let detector_input = DeadCodeDetectorInput {
        graph: input.graph,
        config: input.config,
        resolved_modules: input.resolved_modules,
        workspaces: input.workspaces,
        modules: input.modules,
        suppressions: input.suppressions,
        line_offsets_by_file: input.line_offsets_by_file,
        plugin_result,
        pkg: input.pkg,
        user_class_members: &input.class_member_rules.user,
        semantic_framework_candidates: &input.class_member_rules.semantic_framework_candidates,
        public_api_entry_points: input.public_api_entry_points,
        virtual_prefixes: &virtual_prefixes,
        generated_patterns: &generated_patterns,
        generated_type_prefixes: &generated_type_prefixes,
        declared_deps: input.declared_deps,
        collect_usages: input.collect_usages,
        custom_findings: input.custom_findings,
        source_overrides: input.source_overrides,
        contract_credits: input.contract_credits,
    };
    let (mut results, incomplete_peer_manifests) = run_parallel_dead_code_detectors(detector_input);
    results.namespace_escapes =
        namespace_escape_detector::run_namespace_escape_detector(detector_input);
    results.test_only_exports =
        test_only_export_detector::run_test_only_export_detector(detector_input);
    results.test_only_files = test_only_file_detector::run_test_only_file_detector(detector_input);
    results.unconsumed_workspace_exports =
        unconsumed_workspace_exports::run_unconsumed_workspace_export_detector(detector_input);
    results.unused_package_imports =
        package_imports::run_unused_package_import_detector(detector_input);
    results.missing_package_targets =
        package_imports::run_missing_package_target_detector(detector_input);
    results.low_signal_tests =
        super::low_signal_tests::run_low_signal_test_detector(detector_input);
    results.writes_outside_transaction =
        super::write_outside_transaction::run_write_outside_transaction_detector(detector_input);
    semantic_scope::attach(&mut results, input.graph, input.config, plugin_result);
    results.missing_unique_constraints =
        super::missing_unique_constraint::run_missing_unique_constraint_detector(detector_input);
    semantic_scope::attach(&mut results, input.graph, input.config, plugin_result);
    results.analysis_dependency_credits = analysis_credits;
    SetupAndDetectOutput {
        results,
        incomplete_peer_manifests,
    }
}

/// The trace credit of each package that the Iconify scan or an inline
/// loader request credits. The unused-dependency check reads these names
/// through the plugin-referenced set, so the trace gives the same credit.
fn analysis_dependency_credits(
    iconify: &[String],
    loaders: &[String],
) -> Vec<(String, fallow_types::trace::ToolingCredit)> {
    let credit = |reason: &str| fallow_types::trace::ToolingCredit {
        reason: reason.to_owned(),
        plugin: None,
        config: None,
        reference: None,
    };
    let mut credits: Vec<_> = iconify
        .iter()
        .map(|name| (name.clone(), credit("iconify-icons")))
        .chain(
            loaders
                .iter()
                .map(|name| (name.clone(), credit("inline-loader"))),
        )
        .collect();
    credits.sort_by(|a, b| a.0.cmp(&b.0));
    credits
}

/// Read the Module Federation runtime calls that extraction recorded, record an
/// advisory for each call whose argument is not a static literal, and return
/// the provider rules for the remotes that literal calls name (issue #2795).
///
/// The facts come from `ModuleInfo`, which a warm parse cache restores, so a
/// warm run records the same rules and advisories as a cold one.
fn collect_federation_runtime_remotes(
    input: &SetupAndDetectInput<'_, '_>,
) -> Vec<crate::plugins::ProvidedDependencyRule> {
    let included = input
        .modules
        .iter()
        .filter(|m| !input.excluded.contains(&m.file_id));
    let sources = included.filter_map(|module| {
        let node = input.graph.module(module.file_id)?;
        Some((node.path.as_path(), &*module.semantic_facts))
    });
    let remotes = crate::plugins::runtime_remotes(sources, &input.config.root, input.workspaces);
    let diagnostics: Vec<fallow_config::WorkspaceDiagnostic> = remotes
        .diagnostics
        .into_iter()
        .map(|diagnostic| diagnostic.into_workspace_diagnostic(&input.config.root))
        .collect();
    fallow_config::record_workspace_diagnostics(input.config, diagnostics);
    remotes.rules
}
