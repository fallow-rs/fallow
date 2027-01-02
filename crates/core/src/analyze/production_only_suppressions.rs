//! Keep a suppression that only production mode needs out of the stale list.
//!
//! Production mode excludes test, story, and fixture files from discovery. An
//! export that only those files import is unused under `--production`, so its
//! `unused-export` or `unused-type` suppression is needed there. A run without
//! `--production` credits the test import and does not consume the
//! suppression. Reporting it stale there would leave no comment that is clean
//! in both modes (issue #3825).
//!
//! The same applies to an `unused-enum-member`, `unused-class-member`, or
//! `unused-store-member` suppression on a member that only those files read
//! (issue #3962).

use std::cell::OnceCell;

use fallow_config::{ResolvedConfig, Severity};
use fallow_types::extract::ExportName;
use fallow_types::suppress::SuppressionTarget;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::FileId;
use crate::graph::{ExportSymbol, ModuleGraph, ModuleNode};
use crate::resolve::ResolvedModule;
use crate::results::{StaleSuppression, SuppressedSemanticCandidate, UnusedMember};
use crate::suppress::{Rule, Suppression, SuppressionContext};

use super::members::{
    UnusedMemberResults, UnusedMemberScanInput, find_unused_members_with_public_api_entry_points,
};
use super::unused_deps::production_exclude_globset;
use super::{
    LineOffsetsMap, PostDetectionInput, byte_offset_to_line_col, lit_is_declared,
    store_member_rule_is_active,
};

const MEMBER_KINDS: [Rule; 5] = [
    Rule::UnusedEnumMember,
    Rule::UnusedClassMember,
    Rule::UnusedStoreMember,
    Rule::UnusedNamespaceMember,
    Rule::UnusedProtectedClassMember,
];

/// Lazy per-run cache for production-only suppression checks.
///
/// Every field stays uninitialized when the run has no unconsumed suppressions,
/// so runs without stale-suppression candidates pay zero cost.
struct ProductionSuppressionCache {
    /// Whether each module (indexed by `FileId`) is excluded by production mode.
    excluded: OnceCell<Vec<bool>>,
    /// Reverse re-export map (`source_file -> [(barrel_file_id, edge_index)]`)
    /// over barrels that production mode keeps.
    reverse_re_exports: OnceCell<FxHashMap<FileId, Vec<(FileId, usize)>>>,
    /// Production member scan view, computed once on first member suppression.
    production_members: OnceCell<ProductionMemberView>,
}

impl ProductionSuppressionCache {
    const fn new() -> Self {
        Self {
            excluded: OnceCell::new(),
            reverse_re_exports: OnceCell::new(),
            production_members: OnceCell::new(),
        }
    }

    fn excluded(&self, graph: &ModuleGraph, config: &ResolvedConfig) -> &[bool] {
        self.excluded.get_or_init(|| {
            let excludes = production_exclude_globset();
            graph
                .modules()
                .iter()
                .map(|module| is_production_excluded_with(config, excludes, module))
                .collect()
        })
    }

    fn is_excluded(&self, graph: &ModuleGraph, config: &ResolvedConfig, file_id: FileId) -> bool {
        self.excluded(graph, config)
            .get(file_id.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    fn reverse_re_exports(
        &self,
        graph: &ModuleGraph,
        config: &ResolvedConfig,
    ) -> &FxHashMap<FileId, Vec<(FileId, usize)>> {
        self.reverse_re_exports.get_or_init(|| {
            let excluded = self.excluded(graph, config);
            let mut reverse: FxHashMap<FileId, Vec<(FileId, usize)>> = FxHashMap::default();
            for barrel in graph.modules() {
                if excluded
                    .get(barrel.file_id.0 as usize)
                    .copied()
                    .unwrap_or(false)
                {
                    continue;
                }
                for (edge_index, edge) in barrel.re_exports.iter().enumerate() {
                    reverse
                        .entry(edge.source_file)
                        .or_default()
                        .push((barrel.file_id, edge_index));
                }
            }
            reverse
        })
    }
}

/// Append the stale suppressions of this run to the results, without a
/// suppression that only production mode needs. A `stale-suppression`
/// comment then hides the stale findings that it covers (issue #5580).
pub(super) fn append_stale(input: &mut PostDetectionInput<'_, '_>) {
    let cache = ProductionSuppressionCache::new();
    let stale = find_stale(input, &cache);
    input.results.stale_suppressions.extend(stale);
    input
        .suppressions
        .hide_stale_findings(input.graph, &mut input.results.stale_suppressions);
    if input.config.type_aware.enabled {
        let groups = input
            .suppressions
            .collect_refinable_stale_candidates_except(
                input.graph,
                input.config,
                |file_id, suppression, candidates| {
                    is_suppression_needed_in_production(
                        input,
                        file_id,
                        suppression,
                        candidates,
                        &cache,
                    )
                },
            );
        super::semantic_scope::attach_suppressed_candidates(
            input.results,
            input.graph,
            input.config,
            groups,
        );
    }
}

/// Collect the stale suppressions of this run, without a suppression that
/// only production mode needs.
fn find_stale(
    input: &PostDetectionInput<'_, '_>,
    cache: &ProductionSuppressionCache,
) -> Vec<StaleSuppression> {
    input
        .suppressions
        .find_stale_except(input.graph, input.config, |file_id, suppression| {
            is_suppression_needed_in_production(input, file_id, suppression, &[], cache)
        })
}

fn is_suppression_needed_in_production(
    input: &PostDetectionInput<'_, '_>,
    file_id: FileId,
    suppression: &Suppression,
    covered_candidates: &[SuppressedSemanticCandidate],
    cache: &ProductionSuppressionCache,
) -> bool {
    is_needed_in_production(
        input.graph,
        input.config,
        input.line_offsets_by_file,
        file_id,
        suppression,
        cache,
    ) || is_member_needed_in_production(input, file_id, suppression, covered_candidates, cache)
}

/// Whether `member` is already represented in `covered_candidates` (so its
/// production-only need will be decided by type-aware refinement rather than
/// treating it as an unrefined production-only sibling).
fn candidate_covers_member(
    covered_candidates: &[SuppressedSemanticCandidate],
    kind: Rule,
    member: &UnusedMember,
) -> bool {
    kind == Rule::UnusedClassMember
        && covered_candidates.iter().any(|candidate| {
            matches!(
                candidate,
                SuppressedSemanticCandidate::ClassMember(existing)
                    if existing.path == member.path
                        && existing.parent_name == member.parent_name
                        && existing.member_name == member.member_name
                        && existing.line == member.line
                        && existing.col == member.col
            )
        })
}

/// Whether production mode would report a member that `suppression` covers.
///
/// Production mode excludes a test file, so it does not credit a member
/// access in that file. The check scans the members again without the
/// accesses of production-excluded files. The scan runs once, and only when
/// an unconsumed suppression can cover a member.
fn is_member_needed_in_production(
    input: &PostDetectionInput<'_, '_>,
    file_id: FileId,
    suppression: &Suppression,
    covered_candidates: &[SuppressedSemanticCandidate],
    cache: &ProductionSuppressionCache,
) -> bool {
    let (graph, config) = (input.graph, input.config);
    if config.production() {
        return false;
    }
    let mut kinds = MEMBER_KINDS
        .into_iter()
        .filter(|&kind| targets_kind(suppression, kind) && is_member_rule_active(input, kind))
        .peekable();
    if kinds.peek().is_none() {
        return false;
    }
    let Some(module) = graph.module(file_id) else {
        return false;
    };
    if cache.is_excluded(graph, config, file_id)
        || module
            .exports
            .iter()
            .all(|export| export.members().is_empty())
    {
        return false;
    }
    let view = cache
        .production_members
        .get_or_init(|| ProductionMemberView::new(input, cache));
    if !view
        .reachable
        .get(file_id.0 as usize)
        .copied()
        .unwrap_or(false)
    {
        return false;
    }
    kinds.any(|kind| {
        unused_members_of_kind(&view.unused, kind).any(|member| {
            member.path == module.path
                && suppression.matches_finding_kind(member.line, kind)
                && !candidate_covers_member(covered_candidates, kind, member)
                && module.exports.iter().any(|export| {
                    export.name.to_string() == member.parent_name
                        && has_production_reference(graph, config, cache, export)
                })
        })
    })
}

/// The members that production mode would scan, computed once per run.
struct ProductionMemberView {
    /// The members that the scan without production-excluded files reports.
    unused: UnusedMemberResults,
    /// The modules that production mode can reach, indexed by `FileId`.
    reachable: Vec<bool>,
}

impl ProductionMemberView {
    fn new(input: &PostDetectionInput<'_, '_>, cache: &ProductionSuppressionCache) -> Self {
        Self {
            unused: find_production_unused_members(input, cache),
            reachable: production_reachable_modules(input.graph, input.config, cache),
        }
    }
}

/// The modules that an entry point reaches without a production-excluded
/// module on the path.
///
/// Production mode does not scan the members of a module that only a test
/// reaches. It reports the module as an unused file. The walk starts from
/// every entry point that production mode keeps, so the set can be larger
/// than the production set but not smaller.
fn production_reachable_modules(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    cache: &ProductionSuppressionCache,
) -> Vec<bool> {
    let excluded = cache.excluded(graph, config);
    let kept = |file_id: FileId| {
        graph.module(file_id).is_some()
            && !excluded.get(file_id.0 as usize).copied().unwrap_or(false)
    };
    let mut reachable = vec![false; graph.module_count()];
    let mut pending: Vec<FileId> = graph
        .modules()
        .iter()
        .filter(|module| module.is_entry_point() && kept(module.file_id))
        .map(|module| module.file_id)
        .collect();
    while let Some(file_id) = pending.pop() {
        let Some(seen) = reachable.get_mut(file_id.0 as usize) else {
            continue;
        };
        if std::mem::replace(seen, true) {
            continue;
        }
        pending.extend(graph.edges_for(file_id).into_iter().filter(|target| {
            !reachable.get(target.0 as usize).copied().unwrap_or(true) && kept(*target)
        }));
    }
    reachable
}

/// Whether `suppression` names `kind` or covers every issue kind.
fn targets_kind(suppression: &Suppression, kind: Rule) -> bool {
    match &suppression.target {
        None => true,
        Some(SuppressionTarget::Finding(target)) => *target == kind,
        Some(SuppressionTarget::Group(group)) => group.members().contains(kind),
        Some(SuppressionTarget::PolicyRule(_)) => false,
    }
}

/// Whether the run reports members of `kind` at all.
fn is_member_rule_active(input: &PostDetectionInput<'_, '_>, kind: Rule) -> bool {
    let rules = &input.config.rules;
    match kind {
        Rule::UnusedEnumMember => rules.unused_enum_members != Severity::Off,
        Rule::UnusedClassMember => rules.unused_class_members != Severity::Off,
        Rule::UnusedNamespaceMember => rules.unused_namespace_members != Severity::Off,
        Rule::UnusedProtectedClassMember => rules.unused_protected_class_members != Severity::Off,
        Rule::UnusedFrozenObjectMember => rules.unused_frozen_object_members != Severity::Off,
        Rule::UnusedStoreMember => store_member_rule_is_active(input.config, input.declared_deps),
        _ => false,
    }
}

/// The members of `kind` that the production scan reports.
///
/// A class member that only the semantic pass can confirm counts as reported,
/// so the check keeps its suppression rather than call it stale.
fn unused_members_of_kind(
    members: &UnusedMemberResults,
    kind: Rule,
) -> Box<dyn Iterator<Item = &UnusedMember> + '_> {
    match kind {
        Rule::UnusedEnumMember => Box::new(members.enum_members.iter()),
        Rule::UnusedClassMember => Box::new(
            members
                .class_members
                .iter()
                .map(|candidate| &candidate.member),
        ),
        Rule::UnusedStoreMember => Box::new(members.store_members.iter()),
        Rule::UnusedNamespaceMember => Box::new(members.namespace_members.iter()),
        Rule::UnusedProtectedClassMember => Box::new(members.protected_class_members.iter()),
        _ => Box::new(std::iter::empty()),
    }
}

/// Scan the members without the modules that production mode excludes.
///
/// The scan uses the class-member rules of the run and an empty suppression
/// context. It does not consume a suppression of this run, and it reports each
/// member that production mode would report before suppressions apply.
fn find_production_unused_members(
    input: &PostDetectionInput<'_, '_>,
    cache: &ProductionSuppressionCache,
) -> UnusedMemberResults {
    let excluded = cache.excluded(input.graph, input.config);
    let production_modules: Vec<&ResolvedModule> = input
        .resolved_modules
        .iter()
        .filter(|resolved| {
            input.graph.module(resolved.file_id).is_some()
                && !excluded
                    .get(resolved.file_id.0 as usize)
                    .copied()
                    .unwrap_or(false)
        })
        .collect();
    let no_suppressions = SuppressionContext::empty();
    find_unused_members_with_public_api_entry_points(UnusedMemberScanInput {
        root: &input.config.root,
        graph: input.graph,
        resolved_modules: &production_modules,
        modules: input.modules,
        suppressions: &no_suppressions,
        line_offsets_by_file: input.line_offsets_by_file,
        user_class_member_allowlist: &input.class_member_rules.user,
        semantic_framework_candidates: &input.class_member_rules.semantic_framework_candidates,
        ignore_decorators: &input.config.ignore_decorators,
        public_api_entry_points: input.public_api_entry_points,
        entry_exports_config: Some(input.config),
        lit_active: lit_is_declared(input.declared_deps),
        report_unmatched_patterns: false,
        source_overrides: input.source_overrides,
    })
}

/// Whether a file that production mode keeps references `export`.
///
/// Without such a reference, production mode reports the export itself and
/// does not scan its members.
fn has_production_reference(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    cache: &ProductionSuppressionCache,
    export: &ExportSymbol,
) -> bool {
    let excluded = cache.excluded(graph, config);
    export.references.iter().any(|reference| {
        graph.module(reference.from_file).is_some()
            && !excluded
                .get(reference.from_file.0 as usize)
                .copied()
                .unwrap_or(false)
    })
}

/// Whether production mode would report an export that `suppression` covers.
///
/// Always `false` in production mode: that run consumes the suppression
/// directly when it is needed.
fn is_needed_in_production(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    file_id: FileId,
    suppression: &Suppression,
    cache: &ProductionSuppressionCache,
) -> bool {
    if config.production() {
        return false;
    }
    let Some(module) = graph.module(file_id) else {
        return false;
    };
    module.exports.iter().any(|export| {
        let (line, _) = byte_offset_to_line_col(line_offsets_by_file, file_id, export.span.start);
        let kind = if export.is_type_only {
            Rule::UnusedType
        } else {
            Rule::UnusedExport
        };
        suppression.matches_finding_kind(line, kind)
            && is_referenced_only_by_production_excluded_files(graph, config, cache, export)
            && !is_re_exported_by_production_entry(graph, config, cache, file_id, &export.name)
    })
}

/// Whether `export` has references and every one of them comes from a file
/// that production mode excludes from discovery.
fn is_referenced_only_by_production_excluded_files(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    cache: &ProductionSuppressionCache,
    export: &ExportSymbol,
) -> bool {
    let excluded = cache.excluded(graph, config);
    !export.references.is_empty()
        && export.references.iter().all(|reference| {
            graph.module(reference.from_file).is_some()
                && excluded
                    .get(reference.from_file.0 as usize)
                    .copied()
                    .unwrap_or(false)
        })
}

/// Whether an entry point that production mode keeps re-exports the export,
/// directly or through a chain of barrels.
///
/// Production mode credits the exports of an entry-point barrel that has no
/// consumer in the graph, so such an export is used there.
fn is_re_exported_by_production_entry(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    cache: &ProductionSuppressionCache,
    file_id: FileId,
    name: &ExportName,
) -> bool {
    let reverse = cache.reverse_re_exports(graph, config);
    let start = match name {
        ExportName::Named(name) => name.clone(),
        ExportName::Default => "default".to_owned(),
    };
    let mut seen: FxHashSet<(FileId, String)> = FxHashSet::default();
    let mut pending = vec![(file_id, start)];
    while let Some((source, name)) = pending.pop() {
        if !seen.insert((source, name.clone())) {
            continue;
        }
        let Some(edges) = reverse.get(&source) else {
            continue;
        };
        for &(barrel_id, edge_index) in edges {
            let Some(barrel) = graph.module(barrel_id) else {
                continue;
            };
            let Some(edge) = barrel.re_exports.get(edge_index) else {
                continue;
            };
            let forwards =
                edge.imported_name(graph) == name || (edge.imports_star() && name != "default");
            if !forwards {
                continue;
            }
            if barrel.is_entry_point() {
                return true;
            }
            let next = if edge.exports_star() {
                name.clone()
            } else {
                edge.exported_name(graph).to_owned()
            };
            pending.push((barrel_id, next));
        }
    }
    false
}

/// Whether production mode leaves `module` out of discovery.
fn is_production_excluded_with(
    config: &ResolvedConfig,
    excludes: Option<&globset::GlobSet>,
    module: &ModuleNode,
) -> bool {
    let relative = module
        .path
        .strip_prefix(&config.root)
        .unwrap_or(&module.path);
    excludes.is_some_and(|excludes| excludes.is_match(relative))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::{DiscoveredFile, EntryPoint, EntryPointSource};
    use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule, ResolvedReExport};
    use fallow_config::{FallowConfig, OutputFormat};
    use fallow_types::extract::{ExportInfo, ImportInfo, ReExportInfo, VisibilityTag};
    use std::path::PathBuf;

    fn make_export(name: &str) -> ExportInfo {
        ExportInfo::named(name.to_owned(), false, oxc_span::Span::new(0, 10))
    }

    fn make_re_export(imported: &str, exported: &str, target: FileId) -> ResolvedReExport {
        ResolvedReExport {
            info: ReExportInfo {
                source: "./target".to_owned(),
                imported_name: imported.to_owned(),
                exported_name: exported.to_owned(),
                is_type_only: false,
                span: oxc_span::Span::new(0, 10),
                statement_span: oxc_span::Span::new(0, 10),
                source_span: oxc_span::Span::new(0, 10),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(target),
        }
    }

    fn make_import(name: &str, target: FileId) -> ResolvedImport {
        ResolvedImport {
            info: ImportInfo::named("./target".to_owned(), name.to_owned()),
            target: ResolveResult::InternalModule(target),
        }
    }

    #[test]
    fn pins_production_re_export_and_test_only_export_suppressions() {
        let root = PathBuf::from("/proj");
        let paths = [
            root.join("src/index.ts"),
            root.join("src/barrel.ts"),
            root.join("src/leaf.ts"),
            root.join("src/leaf.test.ts"),
        ];
        let files: Vec<DiscoveredFile> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| DiscoveredFile {
                id: FileId(i as u32),
                path: p.clone(),
                size_bytes: 100,
            })
            .collect();
        let entry_points = vec![EntryPoint {
            path: paths[0].clone(),
            source: EntryPointSource::ManualEntry,
        }];
        let resolved = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: paths[0].clone(),
                re_exports: vec![make_re_export("*", "*", FileId(1))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: paths[1].clone(),
                re_exports: vec![make_re_export("viaEntry", "viaEntry", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: paths[2].clone(),
                exports: vec![make_export("viaEntry"), make_export("testOnly")].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: paths[3].clone(),
                resolved_imports: vec![
                    make_import("viaEntry", FileId(2)),
                    make_import("testOnly", FileId(2)),
                ],
                ..Default::default()
            },
        ];
        let graph = ModuleGraph::build(&resolved, &entry_points, &files);
        let config =
            FallowConfig::default().resolve(root, OutputFormat::Human, 1, true, true, None);
        let line_offsets = super::super::LineOffsetsMap::default();
        let suppression = Suppression {
            line: 1,
            comment_line: 1,
            target: Some(SuppressionTarget::Finding(Rule::UnusedExport)),
            reason: None,
            scope: fallow_types::suppress::SuppressionScope::Line,
        };

        let cache = ProductionSuppressionCache::new();
        assert!(is_re_exported_by_production_entry(
            &graph,
            &config,
            &cache,
            FileId(2),
            &ExportName::Named("viaEntry".to_owned()),
        ));
        assert!(!is_re_exported_by_production_entry(
            &graph,
            &config,
            &cache,
            FileId(2),
            &ExportName::Named("testOnly".to_owned()),
        ));
        assert!(is_needed_in_production(
            &graph,
            &config,
            &line_offsets,
            FileId(2),
            &suppression,
            &cache,
        ));
    }
}
