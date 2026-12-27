use std::cell::OnceCell;
use std::sync::{LazyLock, OnceLock};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::{
    CompiledIgnoreExportRule, IgnoreExportsUsedInFileConfig, ResolvedConfig, Severity,
};
use fallow_types::extract::{ExportInfo, ExportName, ModuleInfo};

use crate::discover::FileId;
use crate::graph::{
    AmbiguityParticipants, EffectiveExportResolution, ExportNamespace, ExportSymbol,
    ImportedNameRef, ModuleGraph, ModuleNode,
};
use crate::resolve::{has_react_native_plugin, platform_family_key};
use crate::results::{
    DuplicateExport, DuplicateLocation, ExportUsage, PrivateTypeLeak, ReferenceLocation,
    StaleSuppression, SuppressionOrigin, UnusedExport,
};
use crate::suppress::{Rule, SuppressionContext};

use crate::plugins::{ConfigExportCredit, is_export_ignored};

use super::public_packages::SurfaceDeclarations;
use super::{LineOffsetsMap, byte_offset_to_line_col, read_source};

#[path = "unused_exports_adapter.rs"]
mod adapter;
use adapter::star_re_export_overlays;
#[path = "unused_exports_cjs.rs"]
mod cjs;
#[path = "unused_exports_condition_targets.rs"]
mod condition_targets;
use condition_targets::ConditionTargetFamilies;
#[path = "unused_exports_declaration_siblings.rs"]
mod declaration_siblings;
use declaration_siblings::{
    DeclarationSiblingCredit, declaration_sibling_credit, runtime_sibling_path,
};
#[path = "unused_exports_entry_star.rs"]
mod entry_star;
use entry_star::{EntryStarCredit, EntryStarCreditInput};
#[path = "unused_exports_namespace_escapes.rs"]
mod namespace_escapes;
pub(super) use namespace_escapes::find_namespace_escape_candidates;
#[path = "unused_exports_svelte.rs"]
mod svelte;
use svelte::SvelteInstanceScripts;
#[path = "unused_exports_test_only.rs"]
mod test_only;
use test_only::export_has_kept_entry_credit;
pub(super) use test_only::find_test_only_export_candidates;
#[path = "unused_exports_manual_mocks.rs"]
mod manual_mocks;
use manual_mocks::drop_manual_mocks_of_group_modules;
#[path = "unused_exports_merged_namespaces.rs"]
mod merged_namespaces;
use merged_namespaces::MergedNamespaceExports;
#[path = "unused_exports_types.rs"]
mod types;
use types::drop_types_paired_with_schemas;
pub use types::suppress_signature_backing_types;

/// Pre-compiled glob matchers for plugin/framework used_exports rules, with
/// the export names of each rule.
pub(super) type PluginMatchers<'a> = crate::plugins::PathRuleIndex<Vec<&'a str>>;

const TANSTACK_ROUTER_PLUGIN_NAME: &str = "tanstack-router";

type UnusedExportModuleResult = (Vec<UnusedExport>, Vec<UnusedExport>, Vec<StaleSuppression>);

/// Lazy per-file cache of exports used inside their own file.
///
/// Shared across passes that inspect the same files so each file is read and
/// parsed at most once when an unreferenced export needs the check.
pub(super) struct SameFileUsedExportsCache {
    by_file: FxHashMap<FileId, OnceLock<FxHashSet<String>>>,
}

impl SameFileUsedExportsCache {
    pub(super) fn new(file_ids: impl IntoIterator<Item = FileId>) -> Self {
        Self {
            by_file: file_ids
                .into_iter()
                .map(|id| (id, OnceLock::new()))
                .collect(),
        }
    }
}

enum LazySameFileUsedExports<'a> {
    Shared(&'a OnceLock<FxHashSet<String>>),
    Local(OnceCell<FxHashSet<String>>),
}

impl LazySameFileUsedExports<'_> {
    fn get_or_init(&self, init: impl FnOnce() -> FxHashSet<String>) -> &FxHashSet<String> {
        match self {
            Self::Shared(lock) => lock.get_or_init(init),
            Self::Local(cell) => cell.get_or_init(init),
        }
    }
}

struct UnusedExportModuleContext<'a> {
    graph: &'a ModuleGraph,
    config: &'a ResolvedConfig,
    ignore_matchers: &'a [CompiledIgnoreExportRule],
    plugin_matchers: &'a PluginMatchers<'a>,
    config_export_credit: &'a ConfigExportCredit<'a>,
    ignore_exports_used_in_file: IgnoreExportsUsedInFileConfig,
    module_info_by_id: Option<&'a FxHashMap<FileId, &'a ModuleInfo>>,
    same_file_used_cache: Option<&'a SameFileUsedExportsCache>,
    suppressions: &'a SuppressionContext<'a>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
    /// Declarations whose export credit is lost to a star-export collision.
    ambiguity: &'a AmbiguityParticipants,
    /// Sorted Effect schema export names per file. `Some` only when
    /// `effect.schemaExportsAsTypes` is on.
    schema_exports: Option<&'a FxHashMap<FileId, Vec<String>>>,
    /// Export names of each declaration file that the importers of its JS
    /// sibling use (`lib.d.mts` next to `lib.mjs`).
    declaration_sibling_credit: &'a DeclarationSiblingCredit,
    entry_star_credit: &'a EntryStarCredit<'a>,
    /// Export credits derived from configured OpenAPI `contractConsumers`.
    contract_credits: Option<&'a super::contract_consumers::ContractConsumerCredits>,
    /// Type-only namespace declarations credited by same-name value exports.
    merged_namespaces: Option<&'a MergedNamespaceExports>,
    /// The import references that count as a use.
    references: ReferenceView<'a>,
    /// The test-side files of a default-scope run, or `None` in a production
    /// run. An `@expected-unused` export that only these files use is still
    /// unused, so its tag is not stale.
    test_side: Option<&'a FxHashSet<FileId>>,
    /// Kept entry and `@public` barrel surface for `ReferenceView::Without`.
    kept_entry_surface: OnceLock<SurfaceDeclarations>,
}

/// The import references that the unused-export pass counts as a use.
#[derive(Clone, Copy)]
enum ReferenceView<'a> {
    /// Every reference counts.
    All,
    /// No import reference counts. The namespace escape pass uses it to ask
    /// which escape-credited exports would be findings without the escape
    /// credit.
    None,
    /// A reference from one of these files does not count. The test-only
    /// export pass uses it to ask which exports would be findings without
    /// their test-side references.
    Without(&'a FxHashSet<FileId>),
}

/// Compile plugin-discovered used_exports rules (includes framework preset rules).
pub(super) fn compile_plugin_matchers(
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
) -> PluginMatchers<'_> {
    let Some(pr) = plugin_result else {
        return PluginMatchers::default();
    };
    compile_used_export_rules(pr.used_exports.iter())
}

/// The plugins whose used-export rules name a module contract: a loader reads
/// the same export names from each matching file, so those names are not
/// duplicates. TanStack Router reads the route exports. Kysely reads `up` and
/// `down` from each migration file (issue #5294).
const DUPLICATE_EXPORT_CONTRACT_PLUGINS: &[&str] = &[TANSTACK_ROUTER_PLUGIN_NAME, "kysely"];

/// Compile the module contract export rules for duplicate-export filtering.
fn compile_duplicate_export_contract_matchers(
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
) -> PluginMatchers<'_> {
    let Some(pr) = plugin_result else {
        return PluginMatchers::default();
    };
    compile_used_export_rules(
        pr.used_exports
            .iter()
            .filter(|rule| DUPLICATE_EXPORT_CONTRACT_PLUGINS.contains(&rule.plugin_name.as_str())),
    )
}

fn is_tanstack_router_active(
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
) -> bool {
    plugin_result.is_some_and(|pr| {
        pr.active_plugins
            .iter()
            .any(|plugin| plugin == TANSTACK_ROUTER_PLUGIN_NAME)
    })
}

/// Whether Metro platform-extension resolution is in effect, which is the only
/// situation where sibling `<stem>.<platform><ext>` files are one module
/// selected per platform rather than independent duplicates.
fn is_react_native_active(plugin_result: Option<&crate::plugins::AggregatedPluginResult>) -> bool {
    plugin_result.is_some_and(|pr| has_react_native_plugin(&pr.active_plugins))
}

fn compile_used_export_rules<'a>(
    rules: impl Iterator<Item = &'a crate::plugins::PluginUsedExportRule>,
) -> PluginMatchers<'a> {
    PluginMatchers::build(
        rules.map(|rule| {
            (
                &rule.rule.path,
                rule.rule.exports.iter().map(String::as_str).collect(),
            )
        }),
        "used_exports pattern",
    )
}

/// Whether the only export of `module` is the default that an `export = x`
/// forward of an import makes (issue #3392).
///
/// `export = x` sets the whole module object, the same as `module.exports =
/// x`, so it is never an unused export: a module that only assigns
/// `module.exports` is skipped too. The `remove-export` fix also cannot apply
/// to it, because `export =` has no `export` keyword to remove.
fn is_export_assignment_forwarder(module: &ModuleNode) -> bool {
    module.forwards_default_as_module_object()
        && module
            .exports
            .iter()
            .all(|export| matches!(export.name, ExportName::Default))
}

/// Check whether a module should be skipped for unused-export analysis.
fn should_skip_module(
    module: &ModuleNode,
    has_plugin_used_exports: bool,
    include_entry_exports: bool,
) -> bool {
    if module.is_entry_point() && !has_plugin_used_exports && !include_entry_exports {
        return true;
    }
    if !module.is_reachable() {
        return super::predicates::is_config_file(&module.path)
            || module.exports.iter().all(|e| e.references.is_empty());
    }
    if module.has_cjs_exports() && module.exports.is_empty() {
        return true;
    }
    if is_export_assignment_forwarder(module) {
        return true;
    }
    module.path.extension().is_some_and(|ext| ext == "svelte")
}

/// Pick up the subset of ignore + plugin matchers whose globs match this module's
/// project-relative path.
fn matchers_for_module<'a>(
    module_path: &std::path::Path,
    config_root: &std::path::Path,
    ignore_matchers: &'a [CompiledIgnoreExportRule],
    plugin_matchers: &'a PluginMatchers<'_>,
) -> (Vec<&'a [String]>, Vec<&'a [&'a str]>) {
    if ignore_matchers.is_empty() && plugin_matchers.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let relative_path =
        fallow_types::strip_path_prefix(module_path, config_root).unwrap_or(module_path);
    let file_str = relative_path.to_string_lossy();
    let mi: Vec<&[String]> = ignore_matchers
        .iter()
        .filter(|rule| rule.matcher.is_match(file_str.as_ref()))
        .map(|rule| rule.exports.as_slice())
        .collect();
    let mp: Vec<&[&str]> = plugin_matchers
        .matching(file_str.as_ref())
        .into_iter()
        .map(Vec::as_slice)
        .collect();
    (mi, mp)
}

fn local_export_binding_name(export: &ExportInfo) -> Option<&str> {
    export.local_name().or(match &export.name {
        ExportName::Named(name) => Some(name.as_str()),
        ExportName::Default => None,
    })
}

fn is_js_like_source(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext,
                "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts"
            )
        })
}

fn has_route_path_segment(module_path: &std::path::Path, config_root: &std::path::Path) -> bool {
    let relative_path =
        fallow_types::strip_path_prefix(module_path, config_root).unwrap_or(module_path);
    relative_path
        .to_string_lossy()
        .replace('\\', "/")
        .split('/')
        .any(|segment| segment == "routes")
}

fn is_route_tree_generated_file(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("routeTree.gen."))
}

fn is_route_referenced_by_tanstack_generated_tree(
    export_name: &str,
    export: &ExportSymbol,
    module: &ModuleNode,
    graph: &ModuleGraph,
    config_root: &std::path::Path,
) -> bool {
    export_name == "Route"
        && has_route_path_segment(&module.path, config_root)
        && export.references.iter().any(|reference| {
            graph
                .modules()
                .get(reference.from_file.0 as usize)
                .is_some_and(|from| is_route_tree_generated_file(&from.path))
        })
}

/// Read the program source for the same-file use check. A Vue or Svelte SFC
/// gives its merged inline scripts, so a type that a compiler macro such as
/// `defineProps<T>()` uses counts as a same-file use (issue #3347).
fn same_file_program_source(path: &std::path::Path) -> Option<(String, oxc_span::SourceType)> {
    if fallow_extract::is_sfc_file(path) {
        return fallow_extract::sfc_merged_script_source(&read_source(path));
    }
    if !is_js_like_source(path) {
        return None;
    }
    let source = read_source(path);
    if source.is_empty() {
        return None;
    }
    Some((
        source,
        oxc_span::SourceType::from_path(path).unwrap_or_default(),
    ))
}

fn collect_exports_used_in_file(module: &ModuleInfo, path: &std::path::Path) -> FxHashSet<String> {
    if module.exports.is_empty() {
        return FxHashSet::default();
    }
    let Some((source, source_type)) = same_file_program_source(path) else {
        return FxHashSet::default();
    };

    fallow_extract::parse_bounded_or_default(&source, source_type, |parser_return| {
        let semantic_ret = oxc_semantic::SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&parser_return.program);
        let semantic = semantic_ret.semantic;
        let scoping = semantic.scoping();
        let nodes = semantic.nodes();
        let root_scope = scoping.root_scope_id();

        let mut used = FxHashSet::default();
        for export in module.exports.iter() {
            let Some(local_name) = local_export_binding_name(export) else {
                continue;
            };
            let name = oxc_str::Ident::from(local_name);
            let Some(symbol_id) = scoping.get_binding(root_scope, name) else {
                continue;
            };
            let has_real_use = scoping
                .get_resolved_references(symbol_id)
                .any(|reference| !is_inside_export_specifier(nodes, reference.node_id()));
            if has_real_use {
                used.insert(export.name.to_string());
            }
        }

        used
    })
}

/// Walk ancestors of `node_id` and return `true` if the reference originates
/// from inside an `export { foo }` / `export { foo as bar }` specifier or an
/// `export default foo` declaration. Those identifiers are the export site
/// itself, not a same-file *use*, so they must not satisfy
/// `ignoreExportsUsedInFile` (Knip parity).
fn is_inside_export_specifier(
    nodes: &oxc_semantic::AstNodes<'_>,
    node_id: oxc_syntax::node::NodeId,
) -> bool {
    nodes
        .ancestor_kinds(node_id)
        .any(|kind| matches!(kind, oxc_ast::AstKind::ExportSpecifier(_)))
        || matches!(
            nodes.parent_kind(node_id),
            oxc_ast::AstKind::ExportDefaultDeclaration(_)
        )
}

/// Pick up the subset of ignore matchers whose globs match this module's path.
pub(super) fn ignore_matchers_for_module<'a>(
    module_path: &std::path::Path,
    config_root: &std::path::Path,
    ignore_matchers: &'a [CompiledIgnoreExportRule],
) -> Vec<&'a [String]> {
    if ignore_matchers.is_empty() {
        return Vec::new();
    }
    let relative_path =
        fallow_types::strip_path_prefix(module_path, config_root).unwrap_or(module_path);
    let file_str = relative_path.to_string_lossy();
    ignore_matchers
        .iter()
        .filter(|rule| rule.matcher.is_match(file_str.as_ref()))
        .map(|rule| rule.exports.as_slice())
        .collect()
}

fn export_has_reachable_reference(
    graph: &ModuleGraph,
    module: &ModuleNode,
    export: &ExportSymbol,
    references: ReferenceView<'_>,
) -> bool {
    let skipped = match references {
        ReferenceView::All => None,
        ReferenceView::None => return false,
        ReferenceView::Without(files) => Some(files),
    };
    let counts = |file: FileId| skipped.is_none_or(|files| !files.contains(&file));
    if module.is_reachable() {
        return export.references.iter().any(|r| counts(r.from_file));
    }
    export.references.iter().any(|r| {
        counts(r.from_file)
            && graph.module(r.from_file).is_some_and(|m| {
                debug_assert_eq!(
                    m.file_id, r.from_file,
                    "ModuleGraph::modules FileId-as-index invariant broken"
                );
                m.is_reachable()
            })
    })
}

fn stale_expected_unused_suppression(
    module: &ModuleNode,
    export: &ExportSymbol,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> StaleSuppression {
    let (line, col) =
        byte_offset_to_line_col(line_offsets_by_file, module.file_id, export.span.start);
    StaleSuppression {
        finding_id: None,
        path: module.path.clone(),
        line,
        col,
        origin: SuppressionOrigin::JsdocTag {
            export_name: export.name.to_string(),
            reason: export.expected_unused_reason().map(str::to_owned),
        },
        missing_reason: false,
        next_line_kinds: Vec::new(),
        next_line_blank: false,
        evidence: None,
        actions: StaleSuppression::actions_for(false),
        effective_severity: None,
    }
}

/// Record stale-suppression entries for an `@expected-unused` export: a missing
/// reason (when required) and/or the export turning out to be referenced.
fn record_expected_unused_stale(
    module: &ModuleNode,
    export: &ExportSymbol,
    ctx: &UnusedExportModuleContext<'_>,
    is_referenced: bool,
    stale_expected_unused: &mut Vec<StaleSuppression>,
) {
    if ctx.config.rules.require_suppression_reason != Severity::Off
        && export.expected_unused_reason().is_none()
    {
        let (line, col) =
            byte_offset_to_line_col(ctx.line_offsets_by_file, module.file_id, export.span.start);
        stale_expected_unused.push(StaleSuppression {
            finding_id: None,
            path: module.path.clone(),
            line,
            col,
            origin: SuppressionOrigin::JsdocTag {
                export_name: export.name.to_string(),
                reason: None,
            },
            missing_reason: true,
            next_line_kinds: Vec::new(),
            next_line_blank: false,
            evidence: None,
            actions: StaleSuppression::actions_for(true),
            effective_severity: None,
        });
    }
    if is_referenced {
        stale_expected_unused.push(stale_expected_unused_suppression(
            module,
            export,
            ctx.line_offsets_by_file,
        ));
    }
}

/// The inputs of the unused-export pass.
#[derive(Clone, Copy)]
pub(super) struct UnusedExportInput<'a> {
    pub(super) graph: &'a ModuleGraph,
    pub(super) modules: &'a [ModuleInfo],
    pub(super) config: &'a ResolvedConfig,
    pub(super) plugin_result: Option<&'a crate::plugins::AggregatedPluginResult>,
    pub(super) suppressions: &'a SuppressionContext<'a>,
    pub(super) line_offsets_by_file: &'a LineOffsetsMap<'a>,
    pub(super) contract_credits: Option<&'a super::contract_consumers::ContractConsumerCredits>,
}

/// Find exports that are never imported by other files, honoring optional
/// OpenAPI `contractConsumers` export credits.
pub(super) fn find_unused_exports_with_input(
    input: UnusedExportInput<'_>,
) -> (Vec<UnusedExport>, Vec<UnusedExport>, Vec<StaleSuppression>) {
    let graph = input.graph;
    let config = input.config;
    // Only an `@expected-unused` export reads the test-side set, so a run
    // without one skips the reach walk.
    let has_expected_unused = graph.modules().iter().any(|module| {
        module.exports.iter().any(|export| {
            matches!(
                export.visibility,
                fallow_types::extract::VisibilityTag::ExpectedUnused
            )
        })
    });
    let test_side = (!config.production() && has_expected_unused)
        .then(|| crate::test_side::test_side_files(graph, config));
    with_unused_export_context(
        input,
        ReferenceView::All,
        test_side.as_ref(),
        None,
        |module_context| {
            let module_results: Vec<UnusedExportModuleResult> = graph
                .modules()
                .par_iter()
                .map(|module| find_unused_exports_for_module(module, module_context, None))
                .collect();

            let mut unused_exports = Vec::new();
            let mut unused_types = Vec::new();
            let mut stale_expected_unused = Vec::new();
            for (exports, types, stale_expected) in module_results {
                unused_exports.extend(exports);
                unused_types.extend(types);
                stale_expected_unused.extend(stale_expected);
            }
            (unused_exports, unused_types, stale_expected_unused)
        },
    )
}

/// Build the shared state of the unused-export pass and run `run` with it.
fn with_unused_export_context<'a, R>(
    input: UnusedExportInput<'a>,
    references: ReferenceView<'a>,
    test_side: Option<&'a FxHashSet<FileId>>,
    same_file_used_cache: Option<&'a SameFileUsedExportsCache>,
    run: impl FnOnce(&UnusedExportModuleContext<'_>) -> R,
) -> R {
    let UnusedExportInput {
        graph,
        modules,
        config,
        plugin_result,
        suppressions,
        line_offsets_by_file,
        contract_credits,
    } = input;
    let ignore_matchers = config.compiled_ignore_exports.as_slice();
    let plugin_matchers = compile_plugin_matchers(plugin_result);
    let config_export_credit = ConfigExportCredit::new(
        plugin_result,
        config.include_entry_exports() || config.workspace_settings.any_include_entry_exports(),
    );
    let ignore_exports_used_in_file = match references {
        ReferenceView::Without(_) => config.ignore_exports_used_in_file.for_test_only_exports(),
        ReferenceView::All | ReferenceView::None => config.ignore_exports_used_in_file,
    };
    let module_info_by_id: Option<FxHashMap<FileId, &ModuleInfo>> = ignore_exports_used_in_file
        .is_enabled()
        .then(|| modules.iter().map(|m| (m.file_id, m)).collect());

    let schema_exports = types::schema_exports_by_file(config, graph, modules);

    let ambiguity = graph.ambiguity_participants();
    let declaration_sibling_credit =
        declaration_sibling_credit(graph, modules, module_info_by_id.as_ref());
    let entry_star_credit = EntryStarCredit::build(&EntryStarCreditInput {
        graph,
        config,
        ignore_matchers,
        plugin_matchers: &plugin_matchers,
        config_export_credit: &config_export_credit,
    });
    let merged_namespaces = MergedNamespaceExports::collect(config, modules);
    let module_context = UnusedExportModuleContext {
        graph,
        config,
        ignore_matchers,
        plugin_matchers: &plugin_matchers,
        config_export_credit: &config_export_credit,
        ignore_exports_used_in_file,
        module_info_by_id: module_info_by_id.as_ref(),
        same_file_used_cache,
        suppressions,
        line_offsets_by_file,
        ambiguity: &ambiguity,
        schema_exports: schema_exports.as_ref(),
        declaration_sibling_credit: &declaration_sibling_credit,
        entry_star_credit: &entry_star_credit,
        contract_credits,
        merged_namespaces: merged_namespaces.as_ref(),
        references,
        test_side,
        kept_entry_surface: OnceLock::new(),
    };
    run(&module_context)
}

/// `only` limits the pass to the exports at these indexes.
fn find_unused_exports_for_module(
    module: &ModuleNode,
    ctx: &UnusedExportModuleContext<'_>,
    only: Option<&FxHashSet<usize>>,
) -> UnusedExportModuleResult {
    let mut stale_expected_unused = Vec::new();

    if (module.exports.is_empty() && !module.has_cjs_exports())
        || ctx.config.markdown_sources.rule(&module.path).is_some()
    {
        return (Vec::new(), Vec::new(), stale_expected_unused);
    }

    let (matching_ignore, mut matching_plugin) = matchers_for_module(
        &module.path,
        &ctx.config.root,
        ctx.ignore_matchers,
        ctx.plugin_matchers,
    );
    if should_skip_module(
        module,
        !matching_plugin.is_empty(),
        module.is_consumer_checked() || ctx.config.include_entry_exports_for(&module.path),
    ) {
        return (Vec::new(), Vec::new(), stale_expected_unused);
    }
    // A `usedExports` rule on `lib.mjs` also names the exports of `lib.d.mts`,
    // which types the same module.
    if let Some(sibling) = runtime_sibling_path(&module.path) {
        let (_, sibling_plugin) =
            matchers_for_module(&sibling, &ctx.config.root, &[], ctx.plugin_matchers);
        matching_plugin.extend(sibling_plugin);
    }

    let same_file_used_exports = ctx
        .same_file_used_cache
        .and_then(|cache| cache.by_file.get(&module.file_id))
        .map_or_else(
            || LazySameFileUsedExports::Local(OnceCell::new()),
            LazySameFileUsedExports::Shared,
        );
    let re_export_names: FxHashSet<&str> = module
        .re_exports
        .iter()
        .map(|re| re.exported_name(ctx.graph))
        .collect();

    let config_credited_exports =
        config_credited_exports(module, ctx.config, ctx.config_export_credit);
    let mut match_ctx = UnusedExportMatchContext {
        same_file_used_exports: &same_file_used_exports,
        re_export_names: &re_export_names,
        matching_ignore: &matching_ignore,
        matching_plugin: &matching_plugin,
        config_credited_exports: &config_credited_exports,
        stale_expected_unused: &mut stale_expected_unused,
    };
    let (unused_exports, unused_types) =
        collect_module_unused_export_findings(module, ctx, &mut match_ctx, only);

    (unused_exports, unused_types, stale_expected_unused)
}

fn collect_module_unused_export_findings(
    module: &ModuleNode,
    ctx: &UnusedExportModuleContext<'_>,
    match_ctx: &mut UnusedExportMatchContext<'_>,
    only: Option<&FxHashSet<usize>>,
) -> (Vec<UnusedExport>, Vec<UnusedExport>) {
    let mut unused_exports = Vec::new();
    let mut unused_types = Vec::new();

    let schema_exports = ctx
        .schema_exports
        .and_then(|by_file| by_file.get(&module.file_id))
        .map_or(&[][..], Vec::as_slice);

    for (index, export) in module.exports.iter().enumerate() {
        if only.is_some_and(|only| !only.contains(&index)) {
            continue;
        }
        let is_schema = !export.is_type_only
            && schema_exports
                .binary_search_by(|name| name.as_str().cmp(export_name_str(&export.name)))
                .is_ok();
        if let Some(unused) = unused_export_for_module(
            module,
            export,
            is_schema,
            ctx,
            UnusedExportMatchContext {
                same_file_used_exports: match_ctx.same_file_used_exports,
                re_export_names: match_ctx.re_export_names,
                matching_ignore: match_ctx.matching_ignore,
                matching_plugin: match_ctx.matching_plugin,
                config_credited_exports: match_ctx.config_credited_exports,
                stale_expected_unused: &mut *match_ctx.stale_expected_unused,
            },
        ) {
            if export.is_type_only || is_schema {
                unused_types.push(unused);
            } else {
                unused_exports.push(unused);
            }
        }
    }

    drop_types_paired_with_schemas(&mut unused_types);
    (unused_exports, unused_types)
}

/// The export names that a tool reads from `module` as its config file.
fn config_credited_exports<'a>(
    module: &ModuleNode,
    config: &ResolvedConfig,
    credit: &ConfigExportCredit<'a>,
) -> Vec<&'a [String]> {
    if credit.is_empty() || !config.include_entry_exports_for(&module.path) {
        return Vec::new();
    }
    let relative_path = module.path.strip_prefix(&config.root);
    let file_str = relative_path.unwrap_or(&module.path).to_string_lossy();
    credit.exports_for(file_str.as_ref())
}

fn same_file_used_exports(
    module: &ModuleNode,
    ctx: &UnusedExportModuleContext<'_>,
) -> FxHashSet<String> {
    ctx.module_info_by_id
        .map_or_else(FxHashSet::default, |by_id| {
            by_id
                .get(&module.file_id)
                .map_or_else(FxHashSet::default, |info| {
                    collect_exports_used_in_file(info, &module.path)
                })
        })
}

struct UnusedExportMatchContext<'a> {
    same_file_used_exports: &'a LazySameFileUsedExports<'a>,
    re_export_names: &'a FxHashSet<&'a str>,
    matching_ignore: &'a [&'a [String]],
    matching_plugin: &'a [&'a [&'a str]],
    config_credited_exports: &'a [&'a [String]],
    stale_expected_unused: &'a mut Vec<StaleSuppression>,
}

fn export_name_str(name: &ExportName) -> &str {
    match name {
        ExportName::Named(name) => name.as_str(),
        ExportName::Default => "default",
    }
}

/// `is_schema` marks an Effect schema export that `effect.schemaExportsAsTypes`
/// reports as an unused type.
fn unused_export_for_module(
    module: &ModuleNode,
    export: &ExportSymbol,
    is_schema: bool,
    ctx: &UnusedExportModuleContext<'_>,
    match_ctx: UnusedExportMatchContext<'_>,
) -> Option<UnusedExport> {
    let mut match_ctx = match_ctx;
    let export_str = export_name_str(&export.name);
    if module.is_fixture_entry() && matches!(export.name, ExportName::Default) {
        return None;
    }

    if unused_export_candidate_is_skipped(module, export, ctx, export_str, &mut match_ctx) {
        return None;
    }

    // An Effect schema reported under unused-types is a runtime value, so
    // neither the unusedExports switch nor the type-only keys apply to it.
    let ignore_local_use = if is_schema {
        ctx.ignore_exports_used_in_file == IgnoreExportsUsedInFileConfig::Bool(true)
    } else {
        ctx.ignore_exports_used_in_file
            .suppresses(export.is_type_only)
    };
    if ignore_local_use
        && match_ctx
            .same_file_used_exports
            .get_or_init(|| same_file_used_exports(module, ctx))
            .contains(export_str)
    {
        return None;
    }

    let (line, col) =
        byte_offset_to_line_col(ctx.line_offsets_by_file, module.file_id, export.span.start);
    let is_type = export.is_type_only || is_schema;
    let finding_kind = if is_type {
        Rule::UnusedType
    } else {
        Rule::UnusedExport
    };
    let is_re_export = match_ctx.re_export_names.contains(export_str);
    let rule_active = if is_type {
        ctx.config.rules.unused_types != Severity::Off
    } else {
        ctx.config.rules.unused_exports != Severity::Off
    };
    // A schema export keeps the `unused-export` comments written before the
    // option was on, so they do not turn stale.
    let suppressed = if rule_active {
        ctx.suppressions.suppress_refinable_candidate(
            module.file_id,
            line,
            finding_kind,
            is_schema.then_some(Rule::UnusedExport),
            || {
                let unused = build_unused_export(
                    module,
                    export,
                    export_str.to_owned(),
                    line,
                    col,
                    is_re_export,
                );
                if is_type {
                    crate::results::SuppressedSemanticCandidate::UnusedType(unused)
                } else {
                    crate::results::SuppressedSemanticCandidate::UnusedExport(unused)
                }
            },
        )
    } else {
        ctx.suppressions
            .is_suppressed(module.file_id, line, finding_kind)
            || (is_schema
                && ctx.suppressions.is_suppressed_by_compat_kind(
                    module.file_id,
                    line,
                    Rule::UnusedExport,
                ))
    };
    if suppressed {
        return None;
    }

    Some(build_unused_export(
        module,
        export,
        export_str.to_owned(),
        line,
        col,
        is_re_export,
    ))
}

fn unused_export_candidate_is_skipped(
    module: &ModuleNode,
    export: &ExportSymbol,
    ctx: &UnusedExportModuleContext<'_>,
    export_str: &str,
    match_ctx: &mut UnusedExportMatchContext<'_>,
) -> bool {
    let sibling_credit = ctx
        .declaration_sibling_credit
        .get(&module.file_id)
        .is_some_and(|names| names.contains(export_str));
    let contract_credit = ctx
        .contract_credits
        .is_some_and(|credits| credits.is_export_credited(module.file_id, export_str));
    let side_effect_use = module.is_reachable() && export.is_side_effect_used;
    let merged_credit = |refs| {
        ctx.merged_namespaces
            .is_some_and(|m| m.credits(module, export, export_str, ctx, refs))
    };
    let referenced = |refs| {
        sibling_credit
            || contract_credit
            || side_effect_use
            || merged_credit(refs)
            || export_has_reachable_reference(ctx.graph, module, export, refs)
            || export_has_kept_entry_credit(ctx, module, export, export_str, refs)
    };
    let is_referenced = referenced(ctx.references);
    if matches!(
        export.visibility,
        fallow_types::extract::VisibilityTag::ExpectedUnused
    ) {
        let used_outside_tests = match ctx.test_side {
            Some(test_side) => referenced(ReferenceView::Without(test_side)),
            None => is_referenced,
        };
        record_expected_unused_stale(
            module,
            export,
            ctx,
            used_outside_tests,
            match_ctx.stale_expected_unused,
        );
        return true;
    }

    if export.visibility.suppresses_unused() || is_referenced {
        return true;
    }

    // A declaration that lost its credit to a star-export collision is unknown,
    // not dead: the barrel exports nothing under that name, so no importer can
    // credit it. Reporting it would attribute a barrel mistake to a source file
    // that contains none. See issue #2263.
    if ctx
        .ambiguity
        .contains_declaration(module.file_id, export_str, export.is_type_only)
    {
        return true;
    }

    cjs::is_credited(module, export_str, match_ctx)
        || ctx.entry_star_credit.credits(module.file_id, export_str)
}

fn build_unused_export(
    module: &ModuleNode,
    export: &ExportSymbol,
    export_name: String,
    line: u32,
    col: u32,
    is_re_export: bool,
) -> UnusedExport {
    UnusedExport {
        path: module.path.clone(),
        export_name,
        is_type_only: export.is_type_only,
        line,
        col,
        span_start: export.span.start,
        is_re_export,
        deprecated: export.deprecated,
        deprecated_reason: export.deprecated_reason().map(str::to_owned),
    }
}

/// File-name suffixes that idiomatically declare local helper types
/// (`type Story = StoryObj<typeof Component>`) used by virtually every export.
/// Skipping these in private-type-leak detection keeps Storybook codebases
/// from drowning in true-but-unhelpful findings.
const STORYBOOK_SUFFIXES: &[&str] = &[
    ".stories.ts",
    ".stories.tsx",
    ".stories.js",
    ".stories.jsx",
    ".stories.mts",
    ".stories.cts",
    ".stories.mjs",
    ".stories.cjs",
    ".story.ts",
    ".story.tsx",
    ".story.js",
    ".story.jsx",
    ".story.mts",
    ".story.cts",
    ".story.mjs",
    ".story.cjs",
];

fn is_storybook_file(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            STORYBOOK_SUFFIXES
                .iter()
                .any(|suffix| name.ends_with(suffix))
        })
}

/// File-path globs for framework routing conventions where per-file private types are shared across exports.
const ROUTE_CONVENTION_PATTERNS: &[&str] = &[
    "**/app/**/page.{ts,tsx,js,jsx}",
    "**/app/**/layout.{ts,tsx,js,jsx}",
    "**/app/**/template.{ts,tsx,js,jsx}",
    "**/app/**/loading.{ts,tsx,js,jsx}",
    "**/app/**/error.{ts,tsx,js,jsx}",
    "**/app/**/not-found.{ts,tsx,js,jsx}",
    "**/app/**/route.{ts,tsx,js,jsx}",
    "**/app/**/default.{ts,tsx,js,jsx}",
    "**/app/**/global-error.{ts,tsx,js,jsx}",
    "**/app/**/forbidden.{ts,tsx,js,jsx}",
    "**/app/**/unauthorized.{ts,tsx,js,jsx}",
    "**/app/global-not-found.{ts,tsx,js,jsx}",
    "**/app/page.{ts,tsx,js,jsx}",
    "**/app/layout.{ts,tsx,js,jsx}",
    "**/app/template.{ts,tsx,js,jsx}",
    "**/app/loading.{ts,tsx,js,jsx}",
    "**/app/error.{ts,tsx,js,jsx}",
    "**/app/not-found.{ts,tsx,js,jsx}",
    "**/app/route.{ts,tsx,js,jsx}",
    "**/app/default.{ts,tsx,js,jsx}",
    "**/app/global-error.{ts,tsx,js,jsx}",
    "**/app/**/opengraph-image.{ts,tsx,js,jsx}",
    "**/app/**/twitter-image.{ts,tsx,js,jsx}",
    "**/app/**/icon.{ts,tsx,js,jsx}",
    "**/app/**/apple-icon.{ts,tsx,js,jsx}",
    "**/app/**/manifest.{ts,tsx,js,jsx}",
    "**/app/**/sitemap.{ts,tsx,js,jsx}",
    "**/app/**/robots.{ts,tsx,js,jsx}",
    "**/pages/**/*.{ts,tsx,js,jsx}",
    "**/src/templates/**/*.{ts,tsx,js,jsx}",
    "**/routes/*.{ts,tsx,js,jsx}",
    "**/routes/**/route.{ts,tsx,js,jsx}",
    "**/routes/**/_layout.{ts,tsx,js,jsx}",
    "**/routes/**/_index.{ts,tsx,js,jsx}",
    "**/routes/**/index.{ts,tsx,js,jsx}",
    "**/routes/**/__root.{ts,tsx,js,jsx}",
    "**/app/**/_layout.{ts,tsx,js,jsx}",
    "**/app/**/+*.{ts,tsx,js,jsx}",
];

#[expect(
    clippy::expect_used,
    reason = "route convention globs are hard-coded and covered by entry point tests"
)]
fn build_route_convention_globset() -> globset::GlobSet {
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in ROUTE_CONVENTION_PATTERNS {
        let glob = globset::GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .expect("static route-convention glob pattern must be valid");
        builder.add(glob);
    }
    builder
        .build()
        .expect("static route-convention globset must build")
}

fn is_route_convention_file(absolute_path: &std::path::Path, root: &std::path::Path) -> bool {
    let relative = absolute_path.strip_prefix(root).unwrap_or(absolute_path);
    let normalized = relative.to_string_lossy().replace('\\', "/");
    ROUTE_CONVENTION_GLOBSET.is_match(normalized.as_str())
}

static ROUTE_CONVENTION_GLOBSET: LazyLock<globset::GlobSet> =
    LazyLock::new(build_route_convention_globset);

/// Find exported signatures that reference same-file type declarations that
/// are not exported by that same name.
pub fn find_private_type_leaks(
    graph: &ModuleGraph,
    modules: &[fallow_types::extract::ModuleInfo],
    config: &ResolvedConfig,
    suppressions: &SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> Vec<PrivateTypeLeak> {
    let mut leaks = Vec::new();
    for module_info in modules {
        if module_info.public_signature_type_references.is_empty()
            || module_info.local_type_declarations.is_empty()
        {
            continue;
        }
        let Some(module) = graph.module(module_info.file_id) else {
            continue;
        };
        debug_assert_eq!(
            module.file_id, module_info.file_id,
            "ModuleGraph::modules FileId-as-index invariant broken"
        );
        if is_storybook_file(&module.path) || is_route_convention_file(&module.path, &config.root) {
            continue;
        }
        collect_module_private_type_leaks(
            module,
            module_info,
            suppressions,
            line_offsets_by_file,
            &mut leaks,
        );
    }

    leaks
}

/// Collect private-type-leak findings for a single module: every public
/// signature reference to a same-file type declaration not exported by name.
fn collect_module_private_type_leaks(
    module: &ModuleNode,
    module_info: &fallow_types::extract::ModuleInfo,
    suppressions: &SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    leaks: &mut Vec<PrivateTypeLeak>,
) {
    let local_types: FxHashSet<&str> = module_info
        .local_type_declarations
        .iter()
        .map(|decl| decl.name.as_str())
        .collect();
    let mut exported_names: FxHashSet<&str> = FxHashSet::default();
    for export in module_info.exports.iter() {
        match &export.name {
            ExportName::Named(exported_name) => {
                let local = export.local_name().unwrap_or(exported_name.as_str());
                exported_names.insert(local);
            }
            ExportName::Default => {
                for decl in &module_info.local_type_declarations {
                    if export.span.start <= decl.span.start && decl.span.end <= export.span.end {
                        exported_names.insert(decl.name.as_str());
                    }
                }
            }
        }
    }

    let mut seen: FxHashSet<(&str, &str)> = FxHashSet::default();
    for reference in &module_info.public_signature_type_references {
        // A `satisfies` clause checks the value but does not change the
        // exported type, so its type cannot leak through the export.
        if reference.from_satisfies {
            continue;
        }
        if !local_types.contains(reference.type_name.as_str())
            || exported_names.contains(reference.type_name.as_str())
        {
            continue;
        }
        if !seen.insert((reference.export_name.as_str(), reference.type_name.as_str())) {
            continue;
        }
        let (line, col) = byte_offset_to_line_col(
            line_offsets_by_file,
            module_info.file_id,
            reference.span.start,
        );
        if suppressions.is_suppressed(module_info.file_id, line, Rule::PrivateTypeLeak) {
            continue;
        }
        leaks.push(PrivateTypeLeak {
            path: module.path.clone(),
            export_name: reference.export_name.clone(),
            type_name: reference.type_name.clone(),
            line,
            col,
            span_start: reference.span.start,
            semantic: None,
        });
    }
}

type DynamicReExportSources = FxHashMap<usize, FxHashMap<String, FxHashSet<usize>>>;

/// Record dynamic-import edges that act as named re-exports. A dynamic import
/// counts only when the wrapper module exports the same name, mirroring a
/// static `export { X } from` shape without conflating unrelated names.
fn collect_dynamic_reexport_sources(
    resolved_modules: &[crate::resolve::ResolvedModule],
    graph: &ModuleGraph,
    re_export_sources: &mut DynamicReExportSources,
) {
    use crate::extract::ExportName;
    use fallow_types::extract::ImportedName;

    for resolved in resolved_modules {
        let wrapper_idx = resolved.file_id.0 as usize;
        let Some(wrapper) = graph.modules().get(wrapper_idx) else {
            continue;
        };
        debug_assert_eq!(
            wrapper.file_id, resolved.file_id,
            "ModuleGraph::modules FileId-as-index invariant broken"
        );
        let wrapper_exports = &wrapper.exports;

        for dynamic_import in &resolved.resolved_dynamic_imports {
            let Some(source_file_id) = dynamic_import.target.internal_file_id() else {
                continue;
            };

            let ImportedName::Named(name) = dynamic_import.info.imported_name() else {
                continue;
            };
            if !wrapper_exports
                .iter()
                .any(|export| matches!(&export.name, ExportName::Named(n) if n == name))
            {
                continue;
            }

            let source_idx = source_file_id.0 as usize;
            if source_idx >= graph.module_count()
                || !importer_reads_export(graph, wrapper.file_id, source_file_id, name)
            {
                continue;
            }
            re_export_sources
                .entry(wrapper_idx)
                .or_default()
                .entry(name.to_owned())
                .or_default()
                .insert(source_idx);
        }
    }
}

/// Whether `importer` reads the export `name` of `source`. An import that only
/// names the path of `source` gives the importer no export.
fn importer_reads_export(
    graph: &ModuleGraph,
    importer: FileId,
    source: FileId,
    name: &str,
) -> bool {
    graph
        .outgoing_symbol_edges(importer)
        .filter(|(target, _)| *target == source)
        .any(|(_, symbols)| {
            symbols.iter().any(|symbol| {
                symbol.load_kind().gives_exports()
                    && matches!(symbol.imported_name, ImportedNameRef::Named(imported) if imported == name)
            })
        })
}

/// An export name occurrence in a single module, collected before deduplication.
struct ExportEntry {
    module_idx: usize,
    path: std::path::PathBuf,
    file_id: FileId,
    span_start: u32,
    is_type_only: bool,
}

impl ExportEntry {
    const fn namespaces(&self) -> &'static [ExportNamespace] {
        if self.is_type_only {
            &[ExportNamespace::Type]
        } else {
            &[ExportNamespace::Type, ExportNamespace::Value]
        }
    }

    fn connects_importer(&self, graph: &ModuleGraph, importer: FileId, export_name: &str) -> bool {
        self.namespaces().iter().any(|&namespace| {
            graph.importer_connects_export_origin(importer, self.file_id, export_name, namespace)
        })
    }
}

/// Partition `entries` into connected components where two entries are connected
/// when they share at least one common importer in `graph`, or one directly
/// imports the other.
///
/// Returns index sets into `entries`; each inner vec is one component.
/// Singleton components (no shared importer with any sibling) are included so
/// the caller can drop them as unrelated leaf modules.
fn partition_by_common_importer(
    entries: &[ExportEntry],
    export_name: &str,
    graph: &ModuleGraph,
) -> Vec<Vec<usize>> {
    let n = entries.len();
    let mut union_find = UnionFind::new(n);

    // Build importer -> [entry index] map so we can union all entries that share
    // a common importer.
    let mut importer_to_entries: FxHashMap<FileId, Vec<usize>> = FxHashMap::default();
    for (i, entry) in entries.iter().enumerate() {
        for &importer in graph.reverse_deps(entry.file_id) {
            if !entry.connects_importer(graph, importer, export_name) {
                continue;
            }
            importer_to_entries.entry(importer).or_default().push(i);
        }
    }

    // Union all entries that share a common importer.
    for members in importer_to_entries.values() {
        if let Some((&first, rest)) = members.split_first() {
            for &other in rest {
                union_find.union(first, other);
            }
        }
    }

    // Also union entries where one directly imports the other (i.e. the importer
    // itself is a member of the duplicate set). Build a `file_id -> first index`
    // map once (first index wins, mirroring `position()`), so the importer lookup
    // is O(1) instead of a linear `position()` scan over the growing entries vec
    // nested inside the per-entry x per-importer loops (issue #1843 follow-up).
    let mut entry_index_by_file_id: FxHashMap<FileId, usize> = FxHashMap::default();
    for (i, entry) in entries.iter().enumerate() {
        entry_index_by_file_id.entry(entry.file_id).or_insert(i);
    }
    for (i, entry) in entries.iter().enumerate() {
        for &importer in graph.reverse_deps(entry.file_id) {
            if !entry.connects_importer(graph, importer, export_name) {
                continue;
            }
            if let Some(&j) = entry_index_by_file_id.get(&importer) {
                union_find.union(i, j);
            }
        }
    }

    union_find.components()
}

/// Union-Find with path compression for duplicate-export component grouping.
struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..len).collect(),
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let root_a = self.find(a);
        let root_b = self.find(b);
        if root_a != root_b {
            self.parent[root_a] = root_b;
        }
    }

    fn components(mut self) -> Vec<Vec<usize>> {
        // Group entry indices by their union-find root.
        let mut components: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
        for i in 0..self.parent.len() {
            let root = self.find(i);
            components.entry(root).or_default().push(i);
        }

        components.into_values().collect()
    }
}

/// Find exports that appear with the same name in multiple files (potential duplicates).
///
/// Barrel re-exports (files that only re-export from other modules via `export { X } from './source'`)
/// are excluded. Having an index.ts re-export the same name as the source module is the normal
/// barrel file pattern, not a true duplicate.
///
/// `resolved_modules` is the set of modules with their resolved dynamic imports.
/// Pass `&[]` to opt out of dynamic-import re-export detection (existing static
/// `export { X } from '...'` re-exports are still recognized).
pub fn find_duplicate_exports(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    suppressions: &SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    resolved_modules: &[crate::resolve::ResolvedModule],
) -> Vec<DuplicateExport> {
    find_duplicate_exports_with_plugins(
        graph,
        config,
        suppressions,
        line_offsets_by_file,
        None,
        resolved_modules,
    )
}

pub(super) fn find_duplicate_exports_with_plugins(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    suppressions: &SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
    resolved_modules: &[crate::resolve::ResolvedModule],
) -> Vec<DuplicateExport> {
    let dynamic_re_export_sources = build_dynamic_re_export_source_map(graph, resolved_modules);
    let export_locations = collect_duplicate_export_locations(
        graph,
        config,
        suppressions,
        plugin_result,
        resolved_modules,
    );
    let condition_families = ConditionTargetFamilies::build(resolved_modules);
    let collapse = AlternativeFiles {
        platform_families: is_react_native_active(plugin_result),
        condition_families: &condition_families,
    };

    let mut sorted_locations: Vec<_> = export_locations.into_iter().collect();
    sorted_locations.sort_by(|a, b| a.0.cmp(&b.0));

    sorted_locations
        .into_iter()
        .filter_map(|(name, locations)| {
            evaluate_duplicate_export_group(
                name,
                locations,
                &dynamic_re_export_sources,
                graph,
                line_offsets_by_file,
                &collapse,
            )
        })
        .collect()
}

/// Map each wrapper module and exported name to the dynamic-import modules that
/// supply it. Static exports are resolved by the graph's canonical effective
/// export index instead of maintaining a second source map here.
fn build_dynamic_re_export_source_map(
    graph: &ModuleGraph,
    resolved_modules: &[crate::resolve::ResolvedModule],
) -> DynamicReExportSources {
    let mut re_export_sources = DynamicReExportSources::default();
    collect_dynamic_reexport_sources(resolved_modules, graph, &mut re_export_sources);
    re_export_sources
}

/// Collect every non-default, non-ignored named export across reachable,
/// non-entry-point modules, keyed by export name. The resulting groups feed
/// duplicate detection.
fn collect_duplicate_export_locations(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    suppressions: &SuppressionContext<'_>,
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
    resolved_modules: &[crate::resolve::ResolvedModule],
) -> FxHashMap<String, Vec<ExportEntry>> {
    let ignore_matchers = config.compiled_ignore_exports.as_slice();
    let duplicate_contract_matchers = compile_duplicate_export_contract_matchers(plugin_result);
    let has_tanstack_router = is_tanstack_router_active(plugin_result);
    let svelte_instance_scripts = SvelteInstanceScripts::collect(resolved_modules);

    let mut export_locations: FxHashMap<String, Vec<ExportEntry>> = FxHashMap::default();

    for (idx, module) in graph.modules().iter().enumerate() {
        collect_module_duplicate_export_locations(
            &mut export_locations,
            DuplicateExportModuleInput {
                graph,
                config,
                suppressions,
                ignore_matchers,
                duplicate_contract_matchers: &duplicate_contract_matchers,
                has_tanstack_router,
                svelte_instance_scripts: &svelte_instance_scripts,
                module_idx: idx,
                module,
            },
        );
    }

    export_locations
}

#[derive(Clone, Copy)]
struct DuplicateExportModuleInput<'a> {
    graph: &'a ModuleGraph,
    config: &'a ResolvedConfig,
    suppressions: &'a SuppressionContext<'a>,
    ignore_matchers: &'a [CompiledIgnoreExportRule],
    duplicate_contract_matchers: &'a PluginMatchers<'a>,
    has_tanstack_router: bool,
    svelte_instance_scripts: &'a SvelteInstanceScripts<'a>,
    module_idx: usize,
    module: &'a ModuleNode,
}

fn collect_module_duplicate_export_locations(
    export_locations: &mut FxHashMap<String, Vec<ExportEntry>>,
    input: DuplicateExportModuleInput<'_>,
) {
    if !input.module.is_reachable()
        || input.module.is_entry_point()
        || is_css_module_path(&input.module.path)
    {
        return;
    }
    if input
        .suppressions
        .is_file_suppressed(input.module.file_id, Rule::DuplicateExport)
    {
        return;
    }

    let matching_ignore = ignore_matchers_for_module(
        &input.module.path,
        &input.config.root,
        input.ignore_matchers,
    );
    let (_, matching_contracts) = matchers_for_module(
        &input.module.path,
        &input.config.root,
        &[],
        input.duplicate_contract_matchers,
    );

    for export in &input.module.exports {
        let Some((name, entry)) =
            duplicate_export_entry(export, &input, &matching_ignore, &matching_contracts)
        else {
            continue;
        };
        export_locations.entry(name).or_default().push(entry);
    }
}

fn duplicate_export_entry(
    export: &ExportSymbol,
    input: &DuplicateExportModuleInput<'_>,
    matching_ignore: &[&[String]],
    matching_contracts: &[&[&str]],
) -> Option<(String, ExportEntry)> {
    if matches!(export.name, crate::extract::ExportName::Default)
        || matches!(&export.name, crate::extract::ExportName::Named(name) if name == "default")
    {
        return None;
    }
    if export.span.start == 0 && export.span.end == 0 {
        return None;
    }
    if input
        .svelte_instance_scripts
        .declares(input.module.file_id, export)
    {
        return None;
    }
    let name = export.name.to_string();
    if is_export_ignored(&name, matching_ignore, matching_contracts) {
        return None;
    }
    if input.has_tanstack_router
        && is_route_referenced_by_tanstack_generated_tree(
            &name,
            export,
            input.module,
            input.graph,
            &input.config.root,
        )
    {
        return None;
    }

    Some((
        name,
        ExportEntry {
            module_idx: input.module_idx,
            path: input.module.path.clone(),
            file_id: input.module.file_id,
            span_start: export.span.start,
            is_type_only: export.is_type_only,
        },
    ))
}

fn is_css_module_path(path: &std::path::Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some((stem, extension)) = file_name.rsplit_once('.') else {
        return false;
    };
    stem.ends_with(".module") && matches!(extension, "css" | "scss" | "sass" | "less")
}

/// Files that load in place of each other, so their same-name exports are one
/// origin: Metro platform-extension families when the React Native or Expo
/// plugin is active, and the condition targets of a package `imports` entry.
struct AlternativeFiles<'a> {
    platform_families: bool,
    condition_families: &'a ConditionTargetFamilies,
}

/// Evaluate one same-name export group into an optional duplicate finding:
/// strip re-export chain members, collapse Metro platform-extension families
/// and the targets of each package `imports` entry (see [`AlternativeFiles`]),
/// drop each manual mock whose own module is in the group,
/// partition the remaining origins into importer-connected components, and
/// collect the surviving locations.
fn evaluate_duplicate_export_group(
    name: String,
    locations: Vec<ExportEntry>,
    dynamic_re_export_sources: &DynamicReExportSources,
    graph: &ModuleGraph,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    collapse: &AlternativeFiles<'_>,
) -> Option<DuplicateExport> {
    // One module that exports a name twice holds a TypeScript declaration
    // merge (`class C` plus `namespace C`), not a second origin.
    let mut seen_modules: FxHashSet<usize> = FxHashSet::default();
    let locations: Vec<ExportEntry> = locations
        .into_iter()
        .filter(|entry| seen_modules.insert(entry.module_idx))
        .collect();
    if locations.len() <= 1 {
        return None;
    }

    // Strip re-export chain members and star re-export overlays: a module
    // that re-exports the export of another group member, or star re-exports
    // that member and replaces one binding, is not an independent origin.
    let module_indices: FxHashSet<usize> = locations.iter().map(|e| e.module_idx).collect();
    let overlays = star_re_export_overlays(&locations, &name, graph);
    let independent_entries: Vec<ExportEntry> = locations
        .into_iter()
        .filter(|entry| {
            !is_re_export_chain_member(
                entry,
                &name,
                &module_indices,
                dynamic_re_export_sources,
                graph,
            ) && !overlays.contains(&entry.file_id)
        })
        .collect();
    let independent_entries = collapse_shared_forwarded_bindings(independent_entries, &name, graph);

    // Collapse after the re-export strip so a barrel that re-exports from the
    // platform winner is still recognized as a chain member of the family.
    let independent_entries = if collapse.platform_families {
        collapse_platform_family_entries(independent_entries)
    } else {
        independent_entries
    };
    let independent_entries = collapse.condition_families.collapse(independent_entries);
    let independent_entries = drop_manual_mocks_of_group_modules(independent_entries);

    if independent_entries.len() <= 1 {
        return None;
    }

    // Partition independent entries into connected components where two
    // entries are connected when they share a common importer. This prevents
    // a cross-package member (e.g. a backend `class Label` that no frontend
    // module imports) from inflating `value_modules` and defeating the
    // value+type self-suppression check that should apply only to the
    // frontend component.
    let components = partition_by_common_importer(&independent_entries, &name, graph);

    let mut surviving_locations: Vec<DuplicateLocation> = Vec::new();
    for component_indices in components {
        surviving_locations.extend(component_duplicate_locations(
            &component_indices,
            &independent_entries,
            line_offsets_by_file,
        ));
    }

    if surviving_locations.len() <= 1 {
        return None;
    }

    Some(DuplicateExport {
        export_name: name,
        locations: surviving_locations,
    })
}

/// Keep one member per Metro platform-extension family in `entries`.
///
/// With the React Native or Expo plugin active the resolver credits an import
/// of `./UserMenu` to every family member, so `UserMenu.tsx` and
/// `UserMenu.ios.tsx` share each importer and would otherwise partition into
/// one duplicate component. The variants are one module selected per
/// platform, not independent origins. The base file stands in for the family
/// when present (it is Metro's fallback on every other platform), otherwise
/// the lowest path, so a genuine duplicate elsewhere is still reported
/// against a stable member. Entry order is preserved.
fn collapse_platform_family_entries(entries: Vec<ExportEntry>) -> Vec<ExportEntry> {
    let keep = platform_family_keep_mask(&entries);
    entries
        .into_iter()
        .zip(keep)
        .filter_map(|(entry, keep)| keep.then_some(entry))
        .collect()
}

/// Mark which of `entries` survive family collapsing: every entry outside a
/// family, and every entry of each family's representative file.
fn platform_family_keep_mask(entries: &[ExportEntry]) -> Vec<bool> {
    let mut families: FxHashMap<(&std::path::Path, &str), Vec<(usize, bool)>> =
        FxHashMap::default();
    for (i, entry) in entries.iter().enumerate() {
        let Some(key) = platform_family_key(&entry.path) else {
            continue;
        };
        families
            .entry((key.parent, key.base))
            .or_default()
            .push((i, key.is_platform_variant));
    }

    let mut keep = vec![true; entries.len()];
    for members in families.into_values() {
        let Some(representative) = platform_family_representative(entries, &members) else {
            continue;
        };
        for &(i, _) in &members {
            if entries[i].file_id != representative {
                keep[i] = false;
            }
        }
    }
    keep
}

/// Pick the file that stands in for one family, or `None` when `members` do
/// not form a family: a single file (possibly with both a value and a type
/// entry), or same-stem files without any platform variant, which Metro never
/// treats as a family.
fn platform_family_representative(
    entries: &[ExportEntry],
    members: &[(usize, bool)],
) -> Option<FileId> {
    let distinct_files: FxHashSet<FileId> =
        members.iter().map(|&(i, _)| entries[i].file_id).collect();
    if distinct_files.len() < 2 || !members.iter().any(|&(_, is_variant)| is_variant) {
        return None;
    }
    let base_members = members
        .iter()
        .filter(|&&(_, is_variant)| !is_variant)
        .map(|&(i, _)| &entries[i]);
    let representative = match base_members.min_by_key(|entry| &entry.path) {
        Some(base) => base,
        None => members
            .iter()
            .map(|&(i, _)| &entries[i])
            .min_by_key(|entry| &entry.path)?,
    };
    Some(representative.file_id)
}

/// Keep one entry per binding that the entries forward from a module outside
/// the group.
///
/// `export { default as ui } from './ui'` and a second barrel that forwards
/// `ui` both bind the default of `./ui`. That module does not export `ui`, so
/// [`is_re_export_chain_member`] cannot see the chain. The entries are aliases
/// of one origin, not duplicates of each other (issue #5162).
fn collapse_shared_forwarded_bindings(
    entries: Vec<ExportEntry>,
    export_name: &str,
    graph: &ModuleGraph,
) -> Vec<ExportEntry> {
    let mut seen = FxHashSet::default();
    entries
        .into_iter()
        .filter(|entry| {
            let forwarded = entry.namespaces().iter().find_map(|&namespace| {
                match graph.resolve_export(entry.file_id, export_name, namespace) {
                    EffectiveExportResolution::Unique(binding)
                        if binding.origin_file() != entry.file_id =>
                    {
                        Some(binding)
                    }
                    _ => None,
                }
            });
            forwarded.is_none_or(|binding| seen.insert(binding))
        })
        .collect()
}

fn is_re_export_chain_member(
    entry: &ExportEntry,
    export_name: &str,
    group_modules: &FxHashSet<usize>,
    dynamic_re_export_sources: &DynamicReExportSources,
    graph: &ModuleGraph,
) -> bool {
    let is_static_re_export = entry.namespaces().iter().any(|&namespace| {
        matches!(
            graph.resolve_export(entry.file_id, export_name, namespace),
            EffectiveExportResolution::Unique(binding)
                if binding.origin_file() != entry.file_id
                    && group_modules.contains(&(binding.origin_file().0 as usize))
        )
    });
    if is_static_re_export {
        return true;
    }

    dynamic_re_export_sources
        .get(&entry.module_idx)
        .and_then(|exports| exports.get(export_name))
        .is_some_and(|sources| sources.iter().any(|source| group_modules.contains(source)))
}

/// Resolve one importer-connected component into the duplicate locations it
/// contributes, dropping unrelated singletons and the TypeScript value+type
/// self-pair (a runtime value re-declared alongside its type alias).
fn component_duplicate_locations(
    component_indices: &[usize],
    independent_entries: &[ExportEntry],
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> Vec<DuplicateLocation> {
    if component_indices.len() <= 1 {
        // A singleton component shares no importer with any sibling; it is an
        // unrelated leaf and must be dropped.
        return Vec::new();
    }

    // Value+type self-suppression: a single value export paired with a single
    // type export in the same importer-connected component is the TypeScript
    // pattern of re-declaring a runtime value alongside its type alias, not a
    // genuine duplicate.
    let value_count = component_indices
        .iter()
        .filter(|&&i| !independent_entries[i].is_type_only)
        .count();
    let type_count = component_indices
        .iter()
        .filter(|&&i| independent_entries[i].is_type_only)
        .count();
    if value_count == 1 && type_count == 1 {
        return Vec::new();
    }

    component_indices
        .iter()
        .map(|&i| {
            let e = &independent_entries[i];
            let (line, col) =
                byte_offset_to_line_col(line_offsets_by_file, e.file_id, e.span_start);
            DuplicateLocation {
                path: e.path.clone(),
                line,
                col,
            }
        })
        .collect()
}

/// Collect usage counts for all exports in the module graph.
///
/// Iterates every module and every export, producing an `ExportUsage` entry with the
/// number of importing files and the import locations. The LSP server uses this data
/// to show Code Lens annotations (e.g., "imported by 3 files") above export
/// declarations, with click-to-navigate support via `editor.action.showReferences`.
pub fn collect_export_usages(
    graph: &ModuleGraph,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> Vec<ExportUsage> {
    let mut usages = Vec::new();

    let file_paths: FxHashMap<FileId, &std::path::Path> = graph
        .modules()
        .iter()
        .map(|m| (m.file_id, m.path.as_path()))
        .collect();

    let mut source_cache: FxHashMap<FileId, (String, Vec<u32>)> = FxHashMap::default();

    for module in graph.modules() {
        if !module.is_reachable() {
            continue;
        }

        for export in &module.exports {
            if export.span.start == 0 && export.span.end == 0 {
                continue;
            }

            let (line, col) =
                byte_offset_to_line_col(line_offsets_by_file, module.file_id, export.span.start);

            let (reference_count, reference_locations) = export_reference_locations(
                export,
                &file_paths,
                line_offsets_by_file,
                &mut source_cache,
            );

            usages.push(ExportUsage {
                path: module.path.clone(),
                export_name: export.name.to_string(),
                line,
                col,
                reference_count,
                reference_locations,
            });
        }
    }

    usages
}

/// Resolve each reference on `export` to a `(path, line, col)` location,
/// falling back to an on-disk source read (cached) for files without
/// precomputed line offsets.
fn export_reference_locations(
    export: &ExportSymbol,
    file_paths: &FxHashMap<FileId, &std::path::Path>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    source_cache: &mut FxHashMap<FileId, (String, Vec<u32>)>,
) -> (usize, Vec<ReferenceLocation>) {
    // The count and the location list use different units on purpose. The
    // count is the number of distinct importing files, the unit that the Code
    // Lens title and the hover show. The list keeps one entry per physical
    // import site, so a file with two imports of the export gives two entries.
    // A reference without an import span (0..0) still counts its file, but it
    // has no position to go to, so it gives no entry in the list.
    let mut importing_files: FxHashSet<FileId> = FxHashSet::default();
    let locations = export
        .physical_references()
        .filter_map(|r| {
            importing_files.insert(r.from_file);
            reference_location(r, file_paths, line_offsets_by_file, source_cache)
        })
        .collect();
    (importing_files.len(), locations)
}

/// Resolve one reference to the `(path, line, col)` of its import statement.
/// `None` when the reference carries no span or its file is unknown.
pub(super) fn reference_location(
    reference: &crate::graph::SymbolReference,
    file_paths: &FxHashMap<FileId, &std::path::Path>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    source_cache: &mut FxHashMap<FileId, (String, Vec<u32>)>,
) -> Option<ReferenceLocation> {
    if reference.import_span.start == 0 && reference.import_span.end == 0 {
        return None;
    }
    let ref_path = file_paths.get(&reference.from_file)?;
    let (line, col) = if line_offsets_by_file.contains_key(&reference.from_file) {
        byte_offset_to_line_col(
            line_offsets_by_file,
            reference.from_file,
            reference.import_span.start,
        )
    } else {
        let (_, offsets) = source_cache.entry(reference.from_file).or_insert_with(|| {
            let src = read_source(ref_path);
            let ofs = fallow_types::extract::compute_line_offsets(&src);
            (src, ofs)
        });
        fallow_types::extract::byte_offset_to_line_col(offsets, reference.import_span.start)
    };
    Some(ReferenceLocation {
        path: ref_path.to_path_buf(),
        line,
        col,
    })
}

#[cfg(test)]
#[path = "unused_exports_adapter_tests.rs"]
mod adapter_tests;

#[cfg(test)]
#[path = "unused_exports_tests.rs"]
mod tests;
