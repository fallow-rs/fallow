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
use std::cell::OnceCell;
use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::{ComponentFunction, ComponentPropSource, ModuleInfo};

use crate::discover::FileId;
use crate::graph::{ModuleGraph, ModuleNode};
use crate::resolve::platform_family_key;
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

/// Find React/Preact component props that no component reads. Returns an empty
/// scan unless the project declares `react` / `react-dom` / `next` /
/// `preact`.
///
/// Two kinds of rows feed the scan:
/// - `react_props`: a destructured prop whose local has no reference in its
///   component.
/// - `react_unread_declared_props`: a member of a same-file props type that no
///   component of the type destructures or reads. The extractor applies the
///   abstain rules of this kind, and only `is_exported` applies here.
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
/// - `ComponentFunction.is_exported`: a prop on an EXPORTED component is part of
///   its public contract (consumers pass it; the component need not read it).
///   The whole component abstains, reusing the public-API posture the
///   `unrendered-component` / entry-export logic takes. For
///   `react_unread_declared_props`, one exported component makes the shared
///   props type abstain, in each source order.
/// - [`OtherPropReaders`]: another file can read the prop.
#[must_use]
pub fn find_unused_react_props(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    declared_deps: &FxHashSet<String>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    ignore_pattern: Option<&regex::Regex>,
) -> ReactPropScan {
    if !declares_react_runtime(declared_deps) {
        return ReactPropScan::default();
    }

    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        modules.iter().map(|m| (m.file_id, m)).collect();

    let readers = OtherPropReaders::new(graph, modules);
    let mut scan = ReactPropScan::default();
    for node in graph.modules() {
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
            (node, module),
            &readers,
            line_offsets_by_file,
            ignore_pattern,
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

/// The readers of a React prop outside the file of its component.
///
/// - A parent can read the props of an element that it gets, for example
///   `child.props.value` in a tab list. A static name counts in each file,
///   because an element can travel through any module. A use that can read any
///   prop, such as `{...child.props}`, counts for the components that are near
///   the reader in the import graph, see [`WRAPPER_IMPORT_STEPS`]. Import
///   cycles connect most files of an app, so without a limit one such use
///   would silence the rule in the whole project.
/// - `Card.android.tsx` and `Card.tsx` get the same props from their callers, so
///   one of them can declare a prop that only the other one reads.
///
/// Only a file with an unread prop asks, so a project without one builds none
/// of the sets.
struct OtherPropReaders<'a> {
    graph: &'a ModuleGraph,
    modules: &'a [ModuleInfo],
    element_reads: OnceCell<ElementReads<'a>>,
    platform_families: OnceCell<FxHashSet<(&'a Path, &'a str)>>,
}

/// The import steps from a component to a file that can read its element: the
/// file imports a wrapper such as `Tabs`, and the wrapper imports a helper that
/// reads the children.
const WRAPPER_IMPORT_STEPS: usize = 2;

/// The import steps from a reader to a component that it creates itself.
const READER_IMPORT_STEPS: usize = 1;

/// `starts` and each file at most `steps` steps from them. `next` gives the
/// neighbours of a file, and whether the edge to each one is a step.
fn within_steps(
    starts: &[FileId],
    steps: usize,
    next: impl Fn(FileId) -> Vec<(FileId, bool)>,
) -> FxHashSet<FileId> {
    let mut seen: FxHashSet<FileId> = starts.iter().copied().collect();
    let mut level = starts.to_vec();
    for remaining in (0..=steps).rev() {
        let mut next_level = Vec::new();
        while let Some(file) = level.pop() {
            for (target, is_step) in next(file) {
                if is_step {
                    next_level.push(target);
                } else if seen.insert(target) {
                    level.push(target);
                }
            }
        }
        if remaining == 0 {
            break;
        }
        next_level.retain(|&target| seen.insert(target));
        level = next_level;
    }
    seen
}

struct ElementReads<'a> {
    names: FxHashSet<&'a str>,
    /// The files with a use that can read any prop, and the files near them.
    near_opaque_use: FxHashSet<FileId>,
}

impl<'a> OtherPropReaders<'a> {
    fn new(graph: &'a ModuleGraph, modules: &'a [ModuleInfo]) -> Self {
        Self {
            graph,
            modules,
            element_reads: OnceCell::new(),
            platform_families: OnceCell::new(),
        }
    }

    /// Whether another file can read each prop of the components in `node`.
    fn can_read_any_prop(&self, node: &ModuleNode) -> bool {
        self.has_platform_sibling(&node.path)
            || self.element_reads().near_opaque_use.contains(&node.file_id)
    }

    /// Whether a file reads `prop` from an element by its name.
    fn reads_by_name(&self, prop: &str) -> bool {
        self.element_reads().names.contains(prop)
    }

    fn element_reads(&self) -> &ElementReads<'a> {
        self.element_reads.get_or_init(|| ElementReads {
            names: self
                .modules
                .iter()
                .flat_map(ModuleInfo::react_element_prop_reads)
                .map(String::as_str)
                .collect(),
            near_opaque_use: self.near_opaque_use(),
        })
    }

    fn near_opaque_use(&self) -> FxHashSet<FileId> {
        let readers: Vec<FileId> = self
            .modules
            .iter()
            .filter(|module| module.has_opaque_element_props_use())
            .map(|module| module.file_id)
            .collect();
        let mut near = within_steps(&readers, WRAPPER_IMPORT_STEPS, |file| {
            let importers = self.graph.importers_of(file).iter();
            importers
                .map(|&importer| (importer, !self.re_exports(importer, file)))
                .collect()
        });
        near.extend(within_steps(&readers, READER_IMPORT_STEPS, |file| {
            let imports = self.graph.edges_for(file).into_iter();
            imports
                .map(|import| (import, !self.re_exports(file, import)))
                .collect()
        }));
        near
    }

    /// Whether `file` is a barrel for `source`. Such an edge is no step.
    fn re_exports(&self, file: FileId, source: FileId) -> bool {
        self.graph
            .modules()
            .get(file.0 as usize)
            .is_some_and(|node| {
                node.re_exports
                    .iter()
                    .any(|edge| edge.source_file == source)
            })
    }

    fn has_platform_sibling(&self, path: &Path) -> bool {
        let families = self.platform_families.get_or_init(|| {
            let mut members: FxHashMap<(&Path, &str), (usize, bool)> = FxHashMap::default();
            for key in self
                .graph
                .modules()
                .iter()
                .filter_map(|node| platform_family_key(&node.path))
            {
                let (count, has_variant) = members.entry((key.parent, key.base)).or_default();
                *count += 1;
                *has_variant |= key.is_platform_variant;
            }
            members
                .into_iter()
                .filter(|(_, (count, has_variant))| *count > 1 && *has_variant)
                .map(|(family, _)| family)
                .collect()
        });
        platform_family_key(path).is_some_and(|key| families.contains(&(key.parent, key.base)))
    }
}

fn collect_module_unused_react_props(
    (node, module): (&ModuleNode, &ModuleInfo),
    readers: &OtherPropReaders<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    ignore_pattern: Option<&regex::Regex>,
    scan: &mut ReactPropScan,
) {
    if module.component_functions().is_empty() {
        return;
    }
    scan.components_scanned += module.component_functions().len();
    if module.react_props().is_empty() && module.react_unread_declared_props().is_empty() {
        return;
    }

    let abstained = react_components(module, |c| c.has_unharvestable_props || c.is_exported);
    let exported = react_components(module, |c| c.is_exported);
    let destructured = module.react_props().iter().filter(|prop| {
        prop.source == ComponentPropSource::Binding
            && !prop.used_in_script
            && !abstained.contains(prop.component.as_str())
    });
    let declared = module.react_unread_declared_props().iter().filter(|prop| {
        !prop
            .type_components
            .iter()
            .any(|component| exported.contains(component.as_str()))
    });
    let mut unread = destructured
        .map(|prop| (&prop.component, &prop.name, &prop.local, prop.span_start))
        .chain(declared.map(|prop| (&prop.component, &prop.name, &prop.local, prop.span_start)))
        .filter(|(_, name, ..)| !readers.reads_by_name(name))
        .peekable();
    if unread.peek().is_none() || readers.can_read_any_prop(node) {
        return;
    }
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
