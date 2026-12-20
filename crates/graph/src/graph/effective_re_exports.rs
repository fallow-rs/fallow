//! Effective outward re-export routes for one canonical binding.

use std::collections::VecDeque;

use fallow_types::discover::FileId;
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::ModuleLoadMechanism;

use super::effective_exports::{EffectiveExportBinding, EffectiveExportIndex};
use super::types::{
    ModuleNode, ReferencePathId, ReferencePathInterner, ReferenceRouteGraphId,
    ReferenceRouteGraphSpec, ReferenceRouteNodeId, ReferenceRouteNodeSpec,
};
use super::{EffectiveExportResolution, ExportNamespace, ModuleGraph};

/// One module/name pair that effectively exposes a traced binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveReExportRoute {
    barrel_file: FileId,
    exported_name: String,
}

impl EffectiveReExportRoute {
    /// Module exposing the binding at this step.
    #[must_use]
    pub const fn barrel_file(&self) -> FileId {
        self.barrel_file
    }

    /// Name exposed by this module.
    #[must_use]
    pub fn exported_name(&self) -> &str {
        &self.exported_name
    }
}

impl ModuleGraph {
    /// Every effective outward route from one exported binding.
    ///
    /// Routes carry aliases across named re-exports, omit ambiguous and
    /// shadowed paths, deduplicate convergent diamonds, and terminate on cycles.
    #[must_use]
    pub fn effective_re_export_routes(
        &self,
        source_file: FileId,
        source_name: &str,
        namespace: ExportNamespace,
    ) -> Vec<EffectiveReExportRoute> {
        let EffectiveExportResolution::Unique(source_binding) =
            self.resolve_export(source_file, source_name, namespace)
        else {
            return Vec::new();
        };

        let mut re_exports_by_source: FxHashMap<FileId, Vec<(FileId, usize)>> =
            FxHashMap::default();
        for module in &self.modules {
            for (index, re_export) in module.re_exports.iter().enumerate() {
                re_exports_by_source
                    .entry(re_export.source_file)
                    .or_default()
                    .push((module.file_id, index));
            }
        }

        let initial = (source_file, source_name.to_string());
        let mut visited = FxHashSet::from_iter([initial.clone()]);
        let mut queue = VecDeque::from([initial]);
        let mut routes = Vec::new();

        while let Some((current_file, current_name)) = queue.pop_front() {
            let Some(re_exports) = re_exports_by_source.get(&current_file) else {
                continue;
            };
            for &(barrel_file, re_export_index) in re_exports {
                let re_export = &self.modules[barrel_file.0 as usize].re_exports[re_export_index];
                let Some(exported_name) = effective_destination_name(
                    &self.edges.arena,
                    re_export,
                    &current_name,
                    namespace,
                ) else {
                    continue;
                };
                if self.resolve_export(barrel_file, exported_name, namespace)
                    != EffectiveExportResolution::Unique(source_binding)
                {
                    continue;
                }

                let destination = (barrel_file, exported_name.to_string());
                if !visited.insert(destination.clone()) {
                    continue;
                }
                routes.push(EffectiveReExportRoute {
                    barrel_file,
                    exported_name: destination.1.clone(),
                });
                queue.push_back(destination);
            }
        }

        routes
    }
}

/// The routes from one module/name pair to the export slots that receive its
/// references.
///
/// `terminal` is the origin declaration. `forwarders` are the named
/// re-exports (`export { foo } from`, `export * as foo from`) that the search
/// reaches through `export *` hops only. The search does not walk past a
/// forwarder: the forwarder owns an export slot, so propagation continues
/// from that slot and credits every hop behind it.
pub(in crate::graph) struct EffectiveDeclarationRoute {
    pub(in crate::graph) binding: EffectiveExportBinding,
    graph: ReferenceRouteGraphSpec,
    start: ReferenceRouteNodeId,
    terminal: Option<ReferenceRouteNodeId>,
    forwarders: Vec<(FileId, String, ReferenceRouteNodeId)>,
}

impl EffectiveDeclarationRoute {
    pub(in crate::graph) fn intern(
        self,
        reference_paths: &mut ReferencePathInterner,
    ) -> InternedEffectiveDeclarationRoutes {
        let graph = reference_paths
            .tracks_provenance()
            .then(|| reference_paths.intern_route_graph(self.graph));
        let start = self.start;
        let route = |terminal| InternedEffectiveDeclarationRoute {
            graph,
            start,
            terminal,
        };
        InternedEffectiveDeclarationRoutes {
            origin: self.terminal.map(route),
            forwarders: self
                .forwarders
                .into_iter()
                .map(|(file, name, node)| ForwarderRoute {
                    file,
                    name: name.into_boxed_str(),
                    route: route(node),
                })
                .collect(),
        }
    }
}

/// One named re-export that forwards the binding, with the route to it.
pub(in crate::graph) struct ForwarderRoute {
    pub(in crate::graph) file: FileId,
    pub(in crate::graph) name: Box<str>,
    pub(in crate::graph) route: InternedEffectiveDeclarationRoute,
}

pub(in crate::graph) struct InternedEffectiveDeclarationRoutes {
    /// The route to the origin declaration, when `export *` hops alone reach it.
    pub(in crate::graph) origin: Option<InternedEffectiveDeclarationRoute>,
    pub(in crate::graph) forwarders: Vec<ForwarderRoute>,
}

#[derive(Clone, Copy)]
pub(in crate::graph) struct InternedEffectiveDeclarationRoute {
    graph: Option<ReferenceRouteGraphId>,
    start: ReferenceRouteNodeId,
    terminal: ReferenceRouteNodeId,
}

impl InternedEffectiveDeclarationRoute {
    pub(in crate::graph) fn extend_path(
        &self,
        parent: Option<ReferencePathId>,
        reference_paths: &mut ReferencePathInterner,
    ) -> Option<ReferencePathId> {
        let graph = self.graph?;
        reference_paths.route(
            parent,
            graph,
            self.start,
            self.terminal,
            Some(ModuleLoadMechanism::EsModule),
        )
    }
}

pub(in crate::graph) fn effective_declaration_route(
    arena: &super::symbols::SymbolArena,
    modules: &[ModuleNode],
    index: &EffectiveExportIndex,
    file: FileId,
    name: &str,
    namespace: ExportNamespace,
) -> Option<EffectiveDeclarationRoute> {
    let EffectiveExportResolution::Unique(binding) = index.resolve(file, name, namespace) else {
        return None;
    };

    let mut search = RouteSearch::new((file, name));
    let mut terminal = None;
    let mut forwarders = Vec::new();

    while let Some(state_id) = search.frontier.pop_front() {
        let (current_file, current_name) = search.states[state_id];
        let module = modules.get(current_file.0 as usize)?;
        let stop = if current_file == binding.origin_file() {
            Some(origin_stop(binding, state_id == 0))
        } else if state_id != 0 && forwards_by_name(arena, module, current_name, namespace) {
            Some(RouteStop::Forwarder)
        } else {
            None
        };
        if let Some(stop) = stop {
            match stop {
                RouteStop::Terminal => terminal = Some(state_id),
                RouteStop::Forwarder => forwarders.push(state_id),
                RouteStop::Nothing => {}
            }
            continue;
        }
        for edge in &module.re_exports {
            let Some(source_name) = effective_source_name(arena, edge, current_name, namespace)
            else {
                continue;
            };
            if index.resolve(edge.source_file, source_name, namespace)
                == EffectiveExportResolution::Unique(binding)
            {
                search.link(state_id, (edge.source_file, source_name));
            }
        }
    }

    if terminal.is_none() && forwarders.is_empty() {
        return None;
    }
    let forwarders = forwarders
        .into_iter()
        .map(|id| {
            let (file, name) = search.states[id];
            (file, name.to_string(), ReferenceRouteNodeId(id as u32))
        })
        .collect();
    Some(EffectiveDeclarationRoute {
        binding,
        graph: search.into_graph(),
        start: ReferenceRouteNodeId(0),
        terminal: terminal.map(|id| ReferenceRouteNodeId(id as u32)),
        forwarders,
    })
}

/// The breadth-first search state of [`effective_declaration_route`].
///
/// States borrow their names from the module re-export edges, so the search
/// walks the topology without allocating one string per visited hop.
struct RouteSearch<'a> {
    states: Vec<(FileId, &'a str)>,
    state_ids: FxHashMap<(FileId, &'a str), usize>,
    successors: Vec<Vec<usize>>,
    frontier: VecDeque<usize>,
}

impl<'a> RouteSearch<'a> {
    fn new(initial: (FileId, &'a str)) -> Self {
        Self {
            states: vec![initial],
            state_ids: FxHashMap::from_iter([(initial, 0)]),
            successors: vec![Vec::new()],
            frontier: VecDeque::from([0_usize]),
        }
    }

    /// Record the hop from state `from` to `state`, and queue `state` on its
    /// first visit.
    fn link(&mut self, from: usize, state: (FileId, &'a str)) {
        let next_id = if let Some(next_id) = self.state_ids.get(&state) {
            *next_id
        } else {
            let next_id = self.states.len();
            self.states.push(state);
            self.state_ids.insert(state, next_id);
            self.successors.push(Vec::new());
            self.frontier.push_back(next_id);
            next_id
        };
        self.successors[from].push(next_id);
    }

    fn into_graph(mut self) -> ReferenceRouteGraphSpec {
        for next in &mut self.successors {
            next.sort_unstable();
            next.dedup();
        }
        let nodes = self
            .states
            .iter()
            .zip(self.successors)
            .map(|((target, _), successors)| {
                ReferenceRouteNodeSpec::new(
                    *target,
                    ModuleLoadMechanism::EsModule,
                    successors
                        .into_iter()
                        .map(|id| ReferenceRouteNodeId(id as u32))
                        .collect(),
                )
            })
            .collect();
        ReferenceRouteGraphSpec::new(nodes)
    }
}

/// What the route search records when it stops at a state.
enum RouteStop {
    /// The origin declaration.
    Terminal,
    /// A re-export that names the binding.
    Forwarder,
    Nothing,
}

/// The stop for a state in the origin file of `binding`.
///
/// A namespace object and an external re-export have no declaration slot.
/// Their origin is the re-export that names them, unless the search starts
/// there.
fn origin_stop(binding: EffectiveExportBinding, is_start: bool) -> RouteStop {
    if binding.origin_slot().is_some() {
        RouteStop::Terminal
    } else if is_start {
        RouteStop::Nothing
    } else {
        RouteStop::Forwarder
    }
}

/// Whether `module` exports `name` through a re-export that names it, and
/// not only through `export *`.
fn forwards_by_name(
    arena: &super::symbols::SymbolArena,
    module: &ModuleNode,
    name: &str,
    namespace: ExportNamespace,
) -> bool {
    module.re_exports.iter().any(|edge| {
        arena.get(edge.exported_name) == name
            && !edge.exports_star()
            && !(namespace == ExportNamespace::Value && edge.is_type_only)
    })
}

fn effective_destination_name<'a>(
    arena: &'a super::symbols::SymbolArena,
    re_export: &super::ReExportEdge,
    source_name: &'a str,
    namespace: ExportNamespace,
) -> Option<&'a str> {
    if namespace == ExportNamespace::Value && re_export.is_type_only {
        return None;
    }
    if re_export.exports_star() {
        return (source_name != "default").then_some(source_name);
    }
    if re_export.imports_star() || arena.get(re_export.imported_name) != source_name {
        return None;
    }
    Some(arena.get(re_export.exported_name))
}

fn effective_source_name<'a>(
    arena: &'a super::symbols::SymbolArena,
    re_export: &super::ReExportEdge,
    exported_name: &'a str,
    namespace: ExportNamespace,
) -> Option<&'a str> {
    if namespace == ExportNamespace::Value && re_export.is_type_only {
        return None;
    }
    if re_export.exports_star() {
        return (exported_name != "default").then_some(exported_name);
    }
    if arena.get(re_export.exported_name) != exported_name || re_export.imports_star() {
        return None;
    }
    Some(arena.get(re_export.imported_name))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::extract::{ExportInfo, ExportName, ReExportInfo, VisibilityTag};
    use oxc_span::Span;

    use super::*;
    use crate::graph::ReExportEdge;
    use crate::graph::types::{ExportSymbol, ReferencePathNode};
    use crate::resolve::{ResolveResult, ResolvedModule, ResolvedReExport};

    fn source_export() -> ExportInfo {
        ExportInfo::named("foo".to_string(), false, Span::new(0, 3))
    }

    fn re_export(target: FileId, imported_name: &str, exported_name: &str) -> ResolvedReExport {
        ResolvedReExport {
            info: ReExportInfo {
                source: "./source".to_string(),
                imported_name: imported_name.to_string(),
                exported_name: exported_name.to_string(),
                is_type_only: false,
                span: Span::default(),
                statement_span: Span::default(),
                source_span: Span::default(),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(target),
        }
    }

    fn re_export_edge(
        arena: &mut crate::graph::symbols::SymbolArena,
        source_file: FileId,
        imported_name: &str,
        exported_name: &str,
    ) -> ReExportEdge {
        let mut names = FxHashMap::default();
        ReExportEdge {
            source_file,
            imported_name: arena.intern(imported_name, &mut names),
            exported_name: arena.intern(exported_name, &mut names),
            is_type_only: false,
            span: Span::default(),
        }
    }

    fn module(
        file_id: FileId,
        path: &str,
        exports: Vec<ExportSymbol>,
        re_exports: Vec<ReExportEdge>,
    ) -> ModuleNode {
        ModuleNode {
            file_id,
            path: PathBuf::from(path),
            edge_start: 0,
            edge_end: 0,
            exports,
            re_exports,
            flags: 0,
        }
    }

    fn source_symbol() -> ExportSymbol {
        ExportSymbol::new(ExportName::Named("foo".to_string()), false, Span::new(0, 3))
    }

    #[test]
    fn declaration_route_retains_star_surface_and_origin_hops() {
        let resolved = vec![
            ResolvedModule {
                file_id: FileId(0),
                re_exports: vec![re_export(FileId(1), "*", "*")],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                exports: vec![source_export()].into(),
                ..Default::default()
            },
        ];
        let mut arena = crate::graph::symbols::SymbolArena::default();
        let mut modules = vec![
            module(
                FileId(0),
                "/project/inner.ts",
                Vec::new(),
                vec![re_export_edge(&mut arena, FileId(1), "*", "*")],
            ),
            module(
                FileId(1),
                "/project/source.ts",
                vec![source_symbol()],
                Vec::new(),
            ),
        ];
        let index = EffectiveExportIndex::build(&resolved);

        let route = effective_declaration_route(
            &arena,
            &modules,
            &index,
            FileId(0),
            "foo",
            ExportNamespace::Value,
        )
        .expect("the star surface must retain a route to its declaration");

        assert_eq!(route.binding.origin_file(), FileId(1));
        let mut paths = ReferencePathInterner::new(true);
        let route = route
            .intern(&mut paths)
            .origin
            .expect("the route reaches the origin declaration");
        let path = route
            .extend_path(None, &mut paths)
            .expect("tracked routes return one interned path");
        let finalized = paths.finalize(&mut modules);
        let ReferencePathNode::Route {
            graph,
            start,
            terminal,
            start_mechanism,
            ..
        } = finalized.paths[path.index()]
        else {
            panic!("effective declaration routes use the compact route contract");
        };
        assert_eq!(
            finalized
                .routes
                .canonical_hops(graph, start, terminal, start_mechanism),
            vec![
                (FileId(1), ModuleLoadMechanism::EsModule),
                (FileId(0), ModuleLoadMechanism::EsModule),
            ]
        );
    }

    #[test]
    fn declaration_route_retains_rename_star_and_origin_hops() {
        let resolved = vec![
            ResolvedModule {
                file_id: FileId(0),
                re_exports: vec![re_export(FileId(1), "foo", "alias")],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                re_exports: vec![re_export(FileId(2), "*", "*")],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                exports: vec![source_export()].into(),
                ..Default::default()
            },
        ];
        let mut arena = crate::graph::symbols::SymbolArena::default();
        let mut modules = vec![
            module(
                FileId(0),
                "/project/rename.ts",
                Vec::new(),
                vec![re_export_edge(&mut arena, FileId(1), "foo", "alias")],
            ),
            module(
                FileId(1),
                "/project/inner.ts",
                Vec::new(),
                vec![re_export_edge(&mut arena, FileId(2), "*", "*")],
            ),
            module(
                FileId(2),
                "/project/source.ts",
                vec![source_symbol()],
                Vec::new(),
            ),
        ];
        let index = EffectiveExportIndex::build(&resolved);
        let route = effective_declaration_route(
            &arena,
            &modules,
            &index,
            FileId(0),
            "alias",
            ExportNamespace::Value,
        )
        .expect("the renamed star surface must retain its declaration route");

        assert_eq!(route.binding.origin_file(), FileId(2));
        let mut paths = ReferencePathInterner::new(true);
        let route = route
            .intern(&mut paths)
            .origin
            .expect("the route reaches the origin declaration");
        let path = route
            .extend_path(None, &mut paths)
            .expect("tracked routes return one interned path");
        let finalized = paths.finalize(&mut modules);
        let ReferencePathNode::Route {
            graph,
            start,
            terminal,
            start_mechanism,
            ..
        } = finalized.paths[path.index()]
        else {
            panic!("effective declaration routes use the compact route contract");
        };
        assert_eq!(
            finalized
                .routes
                .canonical_hops(graph, start, terminal, start_mechanism),
            vec![
                (FileId(2), ModuleLoadMechanism::EsModule),
                (FileId(1), ModuleLoadMechanism::EsModule),
                (FileId(0), ModuleLoadMechanism::EsModule),
            ]
        );
    }
}
