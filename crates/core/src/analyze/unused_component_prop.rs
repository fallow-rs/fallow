//! Detection of unused Vue `<script setup>` `defineProps` props, Svelte 5
//! `$props()` props, and Astro `interface Props` fields: a declared prop
//! referenced NOWHERE inside its own single-file component (neither `<script>` /
//! frontmatter nor `<template>` / markup). Astro props are harvested from the
//! frontmatter `interface Props { ... }` and credited via `Astro.props`
//! destructure / member access / template `{prop}` usage.
//!
//! Single-file finding, zero-FP doctrine. The harvest + usage flags live on
//! `ModuleInfo.component_props` (set during extraction); this detector only reads
//! them, applies the dep gate and the whole-file abstain ladder, and emits one
//! finding per genuinely-unused prop.
//!
//! Abstain ladder (each abstains the WHOLE file's prop findings):
//! - `has_unharvestable_props`: opaque or imported prop declarations.
//! - `has_props_attrs_fallthrough`: `v-bind="$attrs"/$props/props"` or a
//!   rest-destructure of the props return.
//! - `has_define_expose`: a prop may be re-exposed.
//! - `has_define_model`: two-way model props are out of scope for v1.

use fallow_types::sort_rows;
use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::{
    ComponentFunction, ComponentPropSource, ExportName, ImportedName, ModuleInfo, SemanticFact,
};

use crate::discover::FileId;
use crate::graph::{EffectiveExportResolution, ExportNamespace, ModuleGraph, ModuleNode};
use crate::resolve::ResolvedModule;
use crate::results::UnusedComponentProp;

use super::predicates::{component_name_for, declares_react_runtime, is_react_file};
use super::{LineOffsetsMap, byte_offset_to_line_col};

/// Result of the SFC (Vue/Svelte/Astro) prop scan: the findings plus the count
/// of props exempted by `unusedComponentProps.ignorePattern` (drives the
/// human-output note so a typo'd pattern matching nothing is not a silent no-op).
#[derive(Debug, Default)]
pub struct SfcPropScan {
    pub findings: Vec<UnusedComponentProp>,
    pub exempted: usize,
}

/// Find Vue `<script setup>` `defineProps` and Svelte 5 `$props()` props
/// referenced nowhere in their own SFC. Returns framework findings only when
/// the matching framework dependency is declared.
#[must_use]
pub fn find_unused_component_props(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    declared_deps: &FxHashSet<String>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    ignore_pattern: Option<&regex::Regex>,
) -> SfcPropScan {
    let vue_gated = declared_deps.contains("vue")
        || declared_deps.contains("@vue/runtime-core")
        || declared_deps.contains("nuxt");
    let svelte_gated = declared_deps.contains("svelte") || declared_deps.contains("@sveltejs/kit");
    let astro_gated = declared_deps.contains("astro");
    if !vue_gated && !svelte_gated && !astro_gated {
        return SfcPropScan::default();
    }

    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        modules.iter().map(|m| (m.file_id, m)).collect();

    let mut scan = SfcPropScan::default();
    for node in graph.modules() {
        if !node.is_reachable() {
            continue;
        }
        let Some(framework) = component_prop_framework(&node.path) else {
            continue;
        };
        match framework {
            ComponentPropFramework::Vue if !vue_gated => continue,
            ComponentPropFramework::Svelte if !svelte_gated => continue,
            ComponentPropFramework::Astro if !astro_gated => continue,
            _ => {}
        }
        let Some(module) = modules_by_id.get(&node.file_id) else {
            continue;
        };
        collect_module_unused_sfc_props(
            node,
            module,
            line_offsets_by_file,
            ignore_pattern,
            &mut scan,
        );
    }

    sort_rows(&mut scan.findings, |a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.prop_name.cmp(&b.prop_name))
    });
    scan
}

fn collect_module_unused_sfc_props(
    node: &ModuleNode,
    module: &ModuleInfo,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    ignore_pattern: Option<&regex::Regex>,
    scan: &mut SfcPropScan,
) {
    if module.component_props().is_empty() {
        return;
    }
    // Whole-file abstain ladder: any signal that a prop could be consumed
    // indirectly skips the file (zero-FP doctrine).
    if module.has_unharvestable_props()
        || module.has_props_attrs_fallthrough()
        || module.has_define_expose()
        || module.has_define_model()
    {
        return;
    }

    let component_name = component_name_for(&node.path);
    for prop in module.component_props() {
        if prop.used_in_script || prop.used_in_template {
            continue;
        }
        // Opt-in `unusedComponentProps.ignorePattern`: exempt props whose LOCAL
        // destructure binding name matches (the ESLint `varsIgnorePattern`
        // convention keys on the local binding, e.g. `_stage`, which falls back
        // to the public name when there is no alias).
        if matches_ignore_pattern(ignore_pattern, &prop.local) {
            scan.exempted += 1;
            continue;
        }
        let (line, col) =
            byte_offset_to_line_col(line_offsets_by_file, node.file_id, prop.span_start);
        scan.findings.push(UnusedComponentProp {
            path: node.path.clone(),
            component_name: component_name.clone(),
            prop_name: prop.name.clone(),
            line,
            col,
        });
    }
}

/// Whether a prop's local destructure binding name matches the opt-in
/// `unusedComponentProps.ignorePattern`. Matching is unanchored (`is_match`,
/// substring), mirroring ESLint's `RegExp.test`; users anchor with `^_`.
fn matches_ignore_pattern(ignore_pattern: Option<&regex::Regex>, local: &str) -> bool {
    ignore_pattern.is_some_and(|re| re.is_match(local))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ComponentPropFramework {
    Vue,
    Svelte,
    Astro,
}

/// Whether the path is an SFC whose props feed `unused-component-prop`. `.astro`
/// joins `.vue` / `.svelte`: its `interface Props` declaration + `Astro.props`
/// usage are harvested into the same `ComponentProp` IR + abstain flags during
/// extraction.
fn component_prop_framework(path: &Path) -> Option<ComponentPropFramework> {
    match path.extension().and_then(|e| e.to_str()) {
        Some("vue") => Some(ComponentPropFramework::Vue),
        Some("svelte") => Some(ComponentPropFramework::Svelte),
        Some("astro") => Some(ComponentPropFramework::Astro),
        _ => None,
    }
}

/// Result of the React prop scan: the findings plus the number of React
/// components inspected (for the "React detected, N components scanned"
/// diagnostic, so a silent dep-gate or silent abstain is observable).
#[derive(Debug, Default)]
pub struct ReactPropScan {
    /// Per-prop unused-component-prop findings.
    pub findings: Vec<UnusedComponentProp>,
    /// React components inspected across all reachable JSX modules.
    pub components_scanned: usize,
    /// Props exempted by `unusedComponentProps.ignorePattern` (drives the
    /// human-output note; see [`SfcPropScan::exempted`]).
    pub exempted: usize,
}

/// Inputs to the React/Preact `unused-component-prop` scan.
pub struct ReactPropScanInput<'a> {
    pub graph: &'a ModuleGraph,
    pub modules: &'a [ModuleInfo],
    pub resolved_modules: &'a [ResolvedModule],
    pub declared_deps: &'a FxHashSet<String>,
    pub public_api_entry_points: &'a FxHashSet<FileId>,
    pub line_offsets_by_file: &'a LineOffsetsMap<'a>,
    pub config: &'a fallow_config::ResolvedConfig,
}

/// Find React/Preact component props that no component reads. Returns an empty
/// scan unless the project declares `react` / `react-dom` / `next` /
/// `preact`.
///
/// Two kinds of rows feed the scan:
/// - `react_props`: a destructured prop whose local has no reference in its
///   component.
/// - `react_unread_declared_props`: a member of a same-file props type that no
///   component of the type destructures or reads. The extractor applies the
///   syntax-level abstain rules of this kind; entry-point, visibility-tag,
///   cross-file value-use, and unused-export abstains apply here.
///
/// React is just another producer of the SAME `unused-component-prop` finding:
/// it emits into `results.unused_component_props` alongside the Vue arm.
///
/// Abstain ladder (zero-FP, mirrors Vue's whole-file `has_unharvestable_props`,
/// but PER-COMPONENT because a `.tsx` file can declare several components):
/// - `ComponentFunction.has_unharvestable_props`: a rest/spread param
///   (`{ ...rest }` / a trailing rest parameter), a bare-identifier props param
///   (the `forwardRef<T, Props>` / `memo` imported-interface case, ADR-001), an
///   array-pattern param, a computed prop key, or a nested destructure fallow
///   cannot flatten with confidence. The whole component abstains.
/// - Entry-point / visibility-tag exposure: a component exposed by a package or
///   framework entry point (directly or through a re-export barrel, regardless
///   of `includeEntryExports`), or carrying a retained visibility tag
///   (`@public`, `@beta`, `@alpha`, `@internal` per `keepExportTags`, including
///   on barrel re-exports), is part of the public contract and abstains.
/// - Cross-file value use: an exported component imported and used outside JSX
///   tags in another file (for example `memo(Card, comparator)`, `styled(Card)`,
///   `<Route component={Card} />`, compound assignment `Card.Item = Item`,
///   `Object.assign`, object export `export const UI = { Card }`, namespace
///   value use, or dynamic import) abstains.
/// - Unused exported component: an exported component with zero external
///   consumers and no local render in its own file abstains so it is not
///   double-reported alongside `unused-export`.
/// - For `react_unread_declared_props`, one abstained component in
///   `type_components` makes the shared props type abstain, in each source
///   order.
#[must_use]
pub fn find_unused_react_props(input: &ReactPropScanInput<'_>) -> ReactPropScan {
    if !declares_react_runtime(input.declared_deps) {
        return ReactPropScan::default();
    }

    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        input.modules.iter().map(|m| (m.file_id, m)).collect();
    let abstained_origins = collect_abstained_export_origins(
        input.graph,
        input.modules,
        input.resolved_modules,
        &modules_by_id,
        input.public_api_entry_points,
        input.config,
    );

    let mut scan = ReactPropScan::default();
    for node in input.graph.modules() {
        if !node.is_reachable() {
            continue;
        }
        if !is_react_file(&node.path) {
            continue;
        }
        let Some(module) = modules_by_id.get(&node.file_id) else {
            continue;
        };
        collect_module_unused_react_props(
            node,
            module,
            abstained_origins.get(&node.file_id),
            input.line_offsets_by_file,
            input.config,
            &mut scan,
        );
    }

    sort_rows(&mut scan.findings, |a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.component_name.cmp(&b.component_name))
            .then(a.prop_name.cmp(&b.prop_name))
    });
    scan
}

/// Entry points whose exports form an external contract: all package and
/// framework entry points plus `public_api_entry_points`. Deliberately ignores
/// `includeEntryExports` so framework route/page components stay protected.
fn entry_point_surface(
    graph: &ModuleGraph,
    public_api_entry_points: &FxHashSet<FileId>,
) -> FxHashSet<FileId> {
    let mut entries: FxHashSet<FileId> = graph
        .modules()
        .iter()
        .filter(|node| node.is_entry_point())
        .map(|node| node.file_id)
        .collect();
    entries.extend(public_api_entry_points.iter().copied());
    entries
}

/// Collect export names per defining file that must abstain:
/// - exports exposed by an entry point (directly or via barrels);
/// - barrel re-exports carrying a retained visibility tag;
/// - exports used outside JSX tags by any importing file (value/type uses,
///   namespace value uses, dynamic imports).
fn collect_abstained_export_origins(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    resolved_modules: &[ResolvedModule],
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
    public_api_entry_points: &FxHashSet<FileId>,
    config: &fallow_config::ResolvedConfig,
) -> FxHashMap<FileId, FxHashSet<String>> {
    let mut by_file: FxHashMap<FileId, FxHashSet<String>> = FxHashMap::default();
    let exposed_entries = entry_point_surface(graph, public_api_entry_points);
    insert_surface_origins(graph, &exposed_entries, &mut by_file);

    for module in modules {
        for re_export in &module.re_exports {
            if re_export.is_type_only
                || !re_export.visibility.suppresses_unused()
                || !config.keep_export_tags.retains(re_export.visibility)
            {
                continue;
            }
            if re_export.exported_name == "*" {
                insert_file_surface_origins(graph, module.file_id, &mut by_file);
            } else {
                insert_resolved_export_origins(
                    graph,
                    module.file_id,
                    &re_export.exported_name,
                    &mut by_file,
                );
            }
        }
    }

    for resolved in resolved_modules {
        collect_importer_value_uses(graph, resolved, modules_by_id, &mut by_file);
    }

    by_file
}

fn insert_surface_origins(
    graph: &ModuleGraph,
    entries: &FxHashSet<FileId>,
    by_file: &mut FxHashMap<FileId, FxHashSet<String>>,
) {
    for origin in graph.public_export_origins(entries) {
        by_file
            .entry(origin.file_id())
            .or_default()
            .insert(origin.export_name().to_string());
    }
}

fn insert_file_surface_origins(
    graph: &ModuleGraph,
    file_id: FileId,
    by_file: &mut FxHashMap<FileId, FxHashSet<String>>,
) {
    let single = FxHashSet::from_iter([file_id]);
    insert_surface_origins(graph, &single, by_file);
}

fn insert_resolved_export_origins(
    graph: &ModuleGraph,
    target: FileId,
    export_name: &str,
    by_file: &mut FxHashMap<FileId, FxHashSet<String>>,
) {
    match graph.resolve_export(target, export_name, ExportNamespace::Value) {
        EffectiveExportResolution::Unique(binding) => {
            if let Some(source) = binding.namespace_source() {
                insert_file_surface_origins(graph, source, by_file);
            } else if let Some(origin) = graph.export_binding_origin(binding) {
                by_file
                    .entry(origin.file_id())
                    .or_default()
                    .insert(origin.export().name.to_string());
            }
        }
        EffectiveExportResolution::Ambiguous => {
            insert_file_surface_origins(graph, target, by_file);
        }
        EffectiveExportResolution::Missing => {}
    }
}

fn collect_importer_value_uses(
    graph: &ModuleGraph,
    resolved: &ResolvedModule,
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
    by_file: &mut FxHashMap<FileId, FxHashSet<String>>,
) {
    let forward_only = forward_only_import_bindings(resolved);
    let jsx_tag_only = jsx_tag_only_bindings_for(modules_by_id, resolved.file_id);

    for import in &resolved.resolved_imports {
        let Some(target) = import.target.internal_file_id() else {
            continue;
        };
        let local = import.info.local_name();
        if resolved.unused_import_bindings.contains(local)
            || forward_only.contains(local)
            || jsx_tag_only.contains(local)
        {
            continue;
        }
        insert_imported_value_use(graph, target, import.info.imported_name(), by_file);
    }

    collect_dynamic_import_value_uses(graph, resolved, by_file);
}

fn forward_only_import_bindings(resolved: &ResolvedModule) -> FxHashSet<&str> {
    resolved
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            SemanticFact::ForwardOnlyImportBinding(binding) => Some(binding.local_name.as_str()),
            _ => None,
        })
        .collect()
}

fn jsx_tag_only_bindings_for<'a>(
    modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
    file_id: FileId,
) -> FxHashSet<&'a str> {
    modules_by_id
        .get(&file_id)
        .map(|module| {
            module
                .jsx_tag_only_import_bindings()
                .iter()
                .map(String::as_str)
                .collect()
        })
        .unwrap_or_default()
}

fn insert_imported_value_use(
    graph: &ModuleGraph,
    target: FileId,
    imported: ImportedName<&str>,
    by_file: &mut FxHashMap<FileId, FxHashSet<String>>,
) {
    match imported {
        ImportedName::Named(name) => {
            insert_resolved_export_origins(graph, target, name, by_file);
        }
        ImportedName::Default => {
            insert_resolved_export_origins(graph, target, "default", by_file);
        }
        ImportedName::Namespace => {
            insert_file_surface_origins(graph, target, by_file);
        }
        ImportedName::SideEffect => {}
    }
}

fn collect_dynamic_import_value_uses(
    graph: &ModuleGraph,
    resolved: &ResolvedModule,
    by_file: &mut FxHashMap<FileId, FxHashSet<String>>,
) {
    for dynamic_import in &resolved.resolved_dynamic_imports {
        if let Some(target) = dynamic_import.target.internal_file_id() {
            insert_file_surface_origins(graph, target, by_file);
        }
    }
    for (_, targets) in &resolved.resolved_dynamic_patterns {
        for &target in targets {
            insert_file_surface_origins(graph, target, by_file);
        }
    }
}

fn export_name_str(name: &ExportName) -> &str {
    match name {
        ExportName::Named(n) => n.as_str(),
        ExportName::Default => "default",
    }
}

/// Local component names (plus an optional anonymous `"default"` export) that
/// can expand through same-file `memo` / `forwardRef` wrapper pairs.
#[derive(Default)]
struct ComponentSet<'a> {
    names: FxHashSet<&'a str>,
    default: bool,
}

impl<'a> ComponentSet<'a> {
    fn insert_export(&mut self, export: &'a fallow_types::extract::ExportInfo) {
        if let Some(local) = export.local_name() {
            self.names.insert(local);
        }
        if export.name == ExportName::Default {
            self.default = true;
        }
    }

    fn expand(&mut self, wrappers: &'a [(String, String)]) {
        if wrappers.is_empty() {
            return;
        }
        while self.expand_step(wrappers) {}
    }

    fn expand_step(&mut self, wrappers: &'a [(String, String)]) -> bool {
        let mut changed = false;
        for (wrapper, inner) in wrappers {
            let active =
                (wrapper == "default" && self.default) || self.names.contains(wrapper.as_str());
            if active && self.names.insert(inner.as_str()) {
                changed = true;
            }
        }
        changed
    }
}

fn is_contract_abstained_export(
    export: &fallow_types::extract::ExportInfo,
    abstained_names: Option<&FxHashSet<String>>,
    config: &fallow_config::ResolvedConfig,
) -> bool {
    let tagged =
        export.visibility.suppresses_unused() && config.keep_export_tags.retains(export.visibility);
    let origin_abstained =
        abstained_names.is_some_and(|set| set.contains(export_name_str(&export.name)));
    tagged || origin_abstained || export.is_side_effect_used()
}

fn export_has_external_refs(node: &ModuleNode, name: &ExportName) -> bool {
    node.exports
        .iter()
        .find(|sym| &sym.name == name)
        .is_some_and(|sym| !sym.references.is_empty() || sym.is_side_effect_used)
}

/// Local component names in `module` that must abstain: entry-exposed,
/// visibility-tagged, side-effect-used, cross-file value-used, or completely
/// dead unused exports (every export reaching the component has zero external
/// consumers and nothing renders it locally).
fn abstained_react_components<'a>(
    node: &ModuleNode,
    module: &'a ModuleInfo,
    abstained_names: Option<&FxHashSet<String>>,
    config: &fallow_config::ResolvedConfig,
) -> FxHashSet<&'a str> {
    let mut contract = ComponentSet::default();
    let mut exported = ComponentSet::default();
    let mut live = ComponentSet::default();

    for export in module.exports.iter().filter(|e| !e.is_type_only()) {
        exported.insert_export(export);
        if is_contract_abstained_export(export, abstained_names, config) {
            contract.insert_export(export);
        }
        if export_has_external_refs(node, &export.name) {
            live.insert_export(export);
        }
    }

    let wrappers = module.component_wrappers();
    contract.expand(wrappers);
    exported.expand(wrappers);
    live.expand(wrappers);

    let mut rendered_locally = ComponentSet {
        names: module
            .render_edges()
            .iter()
            .map(|edge| edge.child_component_name.as_str())
            .collect(),
        default: false,
    };
    rendered_locally.expand(wrappers);

    // Avoid double-reporting an unused exported component alongside
    // `unused-export` only when every export reaching it (directly or through a
    // wrapper) has zero external references and nothing renders it locally.
    for component in exported.names {
        if !live.names.contains(component) && !rendered_locally.names.contains(component) {
            contract.names.insert(component);
        }
    }

    contract.names
}

fn collect_module_unused_react_props(
    node: &ModuleNode,
    module: &ModuleInfo,
    abstained_names: Option<&FxHashSet<String>>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    config: &fallow_config::ResolvedConfig,
    scan: &mut ReactPropScan,
) {
    if module.component_functions().is_empty() {
        return;
    }
    scan.components_scanned += module.component_functions().len();
    if module.react_props().is_empty() && module.react_unread_declared_props().is_empty() {
        return;
    }

    let ignore_pattern = config.unused_component_props_ignore.as_ref();

    let abstained = abstained_react_components(node, module, abstained_names, config);
    let unharvestable = react_components(module, |c| c.has_unharvestable_props);
    let destructured = module.react_props().iter().filter(|prop| {
        prop.source == ComponentPropSource::Binding
            && !prop.used_in_script
            && !unharvestable.contains(prop.component.as_str())
            && !abstained.contains(prop.component.as_str())
    });
    let declared = module.react_unread_declared_props().iter().filter(|prop| {
        !prop
            .type_components
            .iter()
            .any(|component| abstained.contains(component.as_str()))
    });
    let unread = destructured
        .map(|prop| (&prop.component, &prop.name, &prop.local, prop.span_start))
        .chain(declared.map(|prop| (&prop.component, &prop.name, &prop.local, prop.span_start)));
    for (component, name, local, span_start) in unread {
        // Opt-in `unusedComponentProps.ignorePattern`: exempt props whose local
        // binding name matches: the destructure alias, or the props parameter.
        if matches_ignore_pattern(ignore_pattern, local) {
            scan.exempted += 1;
            continue;
        }
        let (line, col) = byte_offset_to_line_col(line_offsets_by_file, node.file_id, span_start);
        scan.findings.push(UnusedComponentProp {
            path: node.path.clone(),
            component_name: component.clone(),
            prop_name: name.clone(),
            line,
            col,
        });
    }
}

/// The names of the components in the file that `matches` accepts.
fn react_components(
    module: &ModuleInfo,
    matches: impl Fn(&ComponentFunction) -> bool,
) -> FxHashSet<&str> {
    module
        .component_functions()
        .iter()
        .filter(|component| matches(component))
        .map(|component| component.name.as_str())
        .collect()
}
