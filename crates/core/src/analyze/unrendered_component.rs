//! Detection of Vue/Svelte/Astro single-file components that are reachable in
//! the module graph but rendered NOWHERE in the project (the
//! imported-but-never-rendered dead-half). An `.astro` component is the default
//! of its file and is rendered via a `<Tag/>` in markup, exactly like a Vue or
//! Svelte SFC; its referenced bindings are populated by the frontmatter semantic
//! pass + template-usage credit (see `crate::extract` Astro parsing).
//!
//! A `.vue`/`.svelte` SFC's default export is the component. It is "rendered"
//! when some file instantiates it: a `<Tag>` in a template, a `:is`/`this=`
//! binding, a `components: {}` / `app.component()` registration, an `h()` call,
//! a Nuxt auto-import, or a lazy `() => import('./X.vue')`. All of those make the
//! importing file REFERENCE the component binding, which fallow records (the
//! binding is removed from `unused_import_bindings`, and Nuxt auto-imports add a
//! synthetic resolved import). Only a bare barrel re-export
//! (`export { default as Foo } from './Foo.vue'`) keeps a component reachable
//! WITHOUT referencing it, which is exactly the rot this detector surfaces: a
//! component refactored out of every template but left re-exported.
//!
//! Every gate below degrades by abstaining, and crediting is deliberately
//! liberal, so a wrong credit hides a finding instead of inventing one:
//! - **Dep-gated** on `vue` / `@vue/runtime-core` / `nuxt` (for `.vue`),
//!   `svelte` / `@sveltejs/kit` (for `.svelte`), and `astro` (for `.astro`).
//! - The "rendered/used" set is built LIBERALLY (any reference, auto-import,
//!   dynamic import, side-effect import, through barrel chains): over-crediting a
//!   component can only suppress a finding, never create one.
//! - **Barrel-gated**: a component is only eligible when it is re-exported by a
//!   reachable barrel. A component reachable only through a DEAD direct import is
//!   left to `unused-import`; a component reachable through nothing is left to
//!   `unused-file`.
//! - **Entry-point abstain**: a component that is itself an entry point (route
//!   page, layout, `App.vue`, Nuxt `app.vue`/`error.vue`) is rendered by the
//!   framework, not flagged.
//! - **Public-API abstain**: a component re-exported from a non-private package
//!   entry point is rendered by a downstream consumer, not flagged.
//! - **Star-collision abstain**: when an ambiguous `export *` name loses the
//!   component's render credit, the component is unknown rather than unrendered.
//!   The barrel is faulty, so this detector does not blame the source file.

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::{
    AngularComponentSelector, ExportInfo, ExportName, ImportedName, ModuleInfo,
    RegisteredCustomElement, has_dynamic_custom_element_render, new_dynamic_import_member_spans,
};

use crate::discover::FileId;
use crate::graph::{
    AmbiguityParticipants, EffectiveExportBinding, EffectiveExportResolution, ExportNamespace,
    ModuleGraph, ModuleNode, ReferenceKind,
};
use crate::resolve::{ResolvedImport, ResolvedModule};
use crate::results::UnrenderedComponent;
use crate::suppress::{Rule, SuppressionContext};

use super::{LineOffsetsMap, byte_offset_to_line_col};

/// 1-based line the finding anchors at. An SFC's default export is the file
/// itself; there is no explicit default-export statement to point at, so the
/// finding (and its inline suppression) anchors at the file head.
const COMPONENT_LINE: u32 = 1;

/// Framework a component file belongs to, derived from its extension + the
/// project's declared dependencies.
#[derive(Clone, Copy)]
enum SfcFramework {
    Vue,
    Svelte,
    Astro,
}

impl SfcFramework {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Vue => "vue",
            Self::Svelte => "svelte",
            Self::Astro => "astro",
        }
    }
}

/// Classify a path as a dependency-gated SFC, or `None` if it is not an SFC or
/// the owning framework is not a declared dependency. `.astro` joins `.vue` /
/// `.svelte` here: an Astro component is the default of its file, rendered via a
/// `<Tag/>` in markup, and is kept alive by a barrel re-export exactly like a
/// Vue/Svelte SFC (its referenced bindings are populated by the frontmatter
/// semantic pass + template-usage credit, the same mechanism the Vue scanner
/// uses).
fn sfc_framework(path: &Path, vue: bool, svelte: bool, astro: bool) -> Option<SfcFramework> {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("vue") if vue => Some(SfcFramework::Vue),
        Some("svelte") if svelte => Some(SfcFramework::Svelte),
        Some("astro") if astro => Some(SfcFramework::Astro),
        _ => None,
    }
}

fn is_sfc_extension(path: &Path) -> bool {
    // Extension comparison without allocation; `.vue` / `.svelte` / `.astro`.
    // `.astro` is unconditional here (not dep-gated) because the crediting walks
    // only ever ADD a file to the rendered/barrel sets; the emit loop is the
    // dep-gated surface (`sfc_framework`), so a `.astro` file in a non-astro
    // project is credited/tracked but never flagged.
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("vue" | "svelte" | "astro")
    )
}

/// Find Vue/Svelte components that are reachable but rendered nowhere.
///
/// Returns empty unless the project declares `vue` / `@vue/runtime-core` /
/// `nuxt` or `svelte` / `@sveltejs/kit`.
#[must_use]
pub fn find_unrendered_components(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    modules: &[ModuleInfo],
    declared_deps: &FxHashSet<String>,
    public_api_entry_points: &FxHashSet<FileId>,
    suppressions: &SuppressionContext<'_>,
) -> Vec<UnrenderedComponent> {
    let vue = declared_deps.contains("vue")
        || declared_deps.contains("@vue/runtime-core")
        || declared_deps.contains("nuxt");
    let svelte = declared_deps.contains("svelte") || declared_deps.contains("@sveltejs/kit");
    let astro = declared_deps.contains("astro");
    if !vue && !svelte && !astro {
        return Vec::new();
    }

    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        modules.iter().map(|m| (m.file_id, m)).collect();

    let used = build_rendered_sfc_used_set(graph, resolved_modules, &modules_by_id);
    let reexported = build_barrel_reexported_sfcs(graph);
    let ambiguity = graph.ambiguity_participants();
    // Public-API abstain set: every SFC binding effectively exposed by a
    // non-private package entry point. The graph owns shadowing, ambiguity,
    // namespace, and multi-hop resolution; this analysis only classifies the
    // resulting bindings as component files.
    let public_api = public_api_reexported_sfcs(graph, public_api_entry_points);

    // Pass 3: emit.
    let scan = SfcScanContext {
        graph,
        ambiguity: &ambiguity,
        used: &used,
        reexported: &reexported,
        public_api: &public_api,
        public_api_entry_points,
        suppressions,
    };
    let mut findings = Vec::new();
    for module in graph.modules() {
        let Some(framework) = sfc_framework(&module.path, vue, svelte, astro) else {
            continue;
        };
        if let Some(finding) = evaluate_unrendered_sfc(&scan, module, framework) {
            findings.push(finding);
        }
    }

    findings
}

/// Pass 1: the set of SFC files that some file actually renders/uses, built
/// liberally (a real reference, an auto-import, a dynamic import, a side-effect
/// import) and followed through barrel re-export chains.
fn build_rendered_sfc_used_set(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
) -> FxHashSet<FileId> {
    let mut used: FxHashSet<FileId> = FxHashSet::default();
    for resolved in resolved_modules {
        let referenced: &[String] = modules_by_id
            .get(&resolved.file_id)
            .map_or(&[], |m| m.referenced_import_bindings.as_slice());
        for import in &resolved.resolved_imports {
            credit_static_import(graph, import, referenced, &mut used);
        }
        for import in &resolved.resolved_dynamic_imports {
            // A dynamic `import('./X.vue')` is always a use (lazy component).
            if let Some(target) = import.target.internal_file_id() {
                credit_rendered_sfc_chain(graph, target, "default", &mut used);
            }
        }
    }
    used
}

/// Pass 2: map each SFC default-re-exported by a REACHABLE barrel to its barrel.
/// A component is only eligible when a barrel keeps it alive; otherwise
/// `unused-file` / `unused-import` owns it.
fn build_barrel_reexported_sfcs(graph: &ModuleGraph) -> FxHashMap<FileId, FileId> {
    let mut reexported: FxHashMap<FileId, FileId> = FxHashMap::default();
    for barrel in graph.modules() {
        if !barrel.is_reachable() {
            continue;
        }
        for re in &barrel.re_exports {
            if re.imported_name(graph) == "default"
                && is_sfc_extension(&graph_path(graph, re.source_file))
            {
                reexported.entry(re.source_file).or_insert(barrel.file_id);
            }
        }
    }
    reexported
}

/// Shared read-only state threaded through the SFC emit (Pass 3) scan.
struct SfcScanContext<'a> {
    graph: &'a ModuleGraph,
    ambiguity: &'a AmbiguityParticipants,
    used: &'a FxHashSet<FileId>,
    reexported: &'a FxHashMap<FileId, FileId>,
    public_api: &'a FxHashSet<FileId>,
    public_api_entry_points: &'a FxHashSet<FileId>,
    suppressions: &'a SuppressionContext<'a>,
}

/// Evaluate one SFC module against the eligibility gate and abstain ladder
/// (reachable, non-entry-point, not used, barrel-kept-alive, not public-API, not
/// suppressed), returning a finding only when every abstain is cleared.
fn evaluate_unrendered_sfc(
    scan: &SfcScanContext<'_>,
    module: &crate::graph::ModuleNode,
    framework: SfcFramework,
) -> Option<UnrenderedComponent> {
    if !module.is_reachable() || module.is_entry_point() {
        return None;
    }
    if scan.used.contains(&module.file_id) {
        return None;
    }
    // Not kept alive by a barrel: `unused-file` / `unused-import` owns it.
    let &barrel_id = scan.reexported.get(&module.file_id)?;
    if scan
        .ambiguity
        .contains_in_namespace(module.file_id, "default", ExportNamespace::Value)
    {
        return None;
    }
    if scan.public_api.contains(&module.file_id)
        || scan.public_api_entry_points.contains(&module.file_id)
    {
        return None;
    }
    // A component file has no explicit default-export statement; the finding
    // anchors at the file head (line 1), so honor both a line-1 inline
    // suppression and a file-level suppression.
    if scan
        .suppressions
        .is_suppressed(module.file_id, COMPONENT_LINE, Rule::UnrenderedComponent)
        || scan
            .suppressions
            .is_file_suppressed(module.file_id, Rule::UnrenderedComponent)
    {
        return None;
    }

    let component_name = component_name(&module.path);
    // Absolute barrel path; serialized workspace-relative by serde_path (like
    // `path`), so JSON consumers never see a machine-specific absolute path.
    let reachable_via = scan
        .graph
        .modules()
        .get(barrel_id.0 as usize)
        .map(|b| b.path.clone());
    Some(UnrenderedComponent {
        path: module.path.clone(),
        component_name,
        framework: framework.as_str().to_string(),
        reachable_via,
        line: COMPONENT_LINE,
        col: 0,
    })
}

/// Credit the SFC target(s) of one static import, if the binding is actually
/// referenced (or is a synthetic auto-import edge), following barrel chains.
fn credit_static_import(
    graph: &ModuleGraph,
    import: &ResolvedImport,
    referenced: &[String],
    used: &mut FxHashSet<FileId>,
) {
    if import.info.is_type_only {
        return;
    }
    let Some(target) = import.target.internal_file_id() else {
        return;
    };
    let is_auto_import = import.target.is_synthetic_auto_import();
    let is_referenced = referenced
        .iter()
        .any(|name| name == import.info.local_name());
    if !is_auto_import && !is_referenced {
        return;
    }
    match import.info.imported_name() {
        ImportedName::Named(name) => credit_rendered_sfc_chain(graph, target, name, used),
        ImportedName::Default => credit_rendered_sfc_chain(graph, target, "default", used),
        ImportedName::SideEffect => {
            // A side-effect import of an SFC keeps it deliberately alive.
            if is_sfc_extension(&graph_path(graph, target)) {
                used.insert(target);
            }
        }
        ImportedName::Namespace => {
            // The rendered member is syntactically unknowable, so conservatively
            // credit every unique value binding exposed by the namespace.
            credit_all_reexported_sfcs(graph, target, used);
        }
    }
}

/// Resolve a rendered import through the graph's effective value namespace.
fn credit_rendered_sfc_chain(
    graph: &ModuleGraph,
    start_file: FileId,
    start_name: &str,
    used: &mut FxHashSet<FileId>,
) {
    let EffectiveExportResolution::Unique(binding) =
        graph.resolve_export(start_file, start_name, ExportNamespace::Value)
    else {
        return;
    };
    if let Some(origin) = sfc_default_origin(graph, binding) {
        used.insert(origin);
    } else if let Some(source) = binding.namespace_source() {
        credit_all_reexported_sfcs(graph, source, used);
    }
}

/// Credit the unique value bindings exposed by a namespace target.
fn credit_all_reexported_sfcs(graph: &ModuleGraph, start: FileId, used: &mut FxHashSet<FileId>) {
    credit_effective_sfc_bindings(
        graph,
        graph.unique_export_bindings(start, ExportNamespace::Value),
        used,
    );
}

fn credit_effective_sfc_bindings(
    graph: &ModuleGraph,
    bindings: impl IntoIterator<Item = EffectiveExportBinding>,
    used: &mut FxHashSet<FileId>,
) {
    let mut visited = FxHashSet::default();
    let mut stack: Vec<_> = bindings.into_iter().collect();
    while let Some(binding) = stack.pop() {
        if !visited.insert(binding) {
            continue;
        }
        if let Some(origin) = sfc_default_origin(graph, binding) {
            used.insert(origin);
        } else if let Some(source) = binding.namespace_source() {
            stack.extend(graph.unique_export_bindings(source, ExportNamespace::Value));
        }
    }
}

fn sfc_default_origin(graph: &ModuleGraph, binding: EffectiveExportBinding) -> Option<FileId> {
    let origin = binding.origin_file();
    if !is_sfc_extension(&graph_path(graph, origin)) {
        return None;
    }
    matches!(
        graph.resolve_export(origin, "default", ExportNamespace::Value),
        EffectiveExportResolution::Unique(default_binding) if default_binding == binding
    )
    .then_some(origin)
}

fn graph_path(graph: &ModuleGraph, file_id: FileId) -> std::path::PathBuf {
    graph
        .modules()
        .get(file_id.0 as usize)
        .map_or_default(|m| m.path.clone())
}

/// SFC bindings effectively exposed by a non-private package entry point.
fn public_api_reexported_sfcs(
    graph: &ModuleGraph,
    public_api_entry_points: &FxHashSet<FileId>,
) -> FxHashSet<FileId> {
    let mut result = FxHashSet::default();
    credit_effective_sfc_bindings(
        graph,
        graph.public_export_bindings(public_api_entry_points),
        &mut result,
    );
    result
}

/// The component name: the file stem in PascalCase-as-written (the stem is used
/// only in the human message, so the raw stem is sufficient).
fn component_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("component")
        .to_string()
}

/// Whether a single Angular selector is an ELEMENT (type) selector.
///
/// First-cut scope is element selectors only: a component ALL of whose selectors
/// are element selectors and none used is the only flaggable shape. Attribute
/// (`[appFoo]`), class (`.foo`), `:not(...)`, and any compound / combinator
/// selector are NOT element selectors, so a component carrying one abstains
/// entirely. An element selector is a plain custom-element tag name: it must
/// contain a hyphen (Angular / custom-element convention, matching the used-tag
/// harvest) and consist only of tag-name characters.
fn is_element_selector(selector: &str) -> bool {
    let s = selector.trim();
    !s.is_empty()
        && s.contains('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Find Angular `@Component`s whose element selector is rendered in NO template
/// project-wide and that are not routed / bootstrapped / dynamically rendered /
/// public-API. The Angular arm of `unrendered-component` (framework
/// `"angular"`), gated on the project declaring `@angular/core`.
///
/// First-cut scope: ELEMENT selectors only. A component is eligible only when
/// ALL of its selectors are element selectors (`is_element_selector`); any
/// attribute (`[appFoo]`) or class (`.foo`) selector, or `@Directive`, abstains
/// (directives are never harvested into `angular_component_selectors`). The
/// detector flags a reachable component when NONE of its element selectors is in
/// the project-wide used-selector set AND its class name is referenced by NO
/// other module (routed `component:` / `loadComponent().then(m => m.X)`,
/// `bootstrapApplication` / `bootstrap: [...]`, `createComponent(Class)` all
/// surface the class identifier as a referenced import binding) AND it is not
/// lazily routed through the bare `loadComponent: () => import('./x')` /
/// `loadChildren: () => import('./x.routes')` form (which carries no class name
/// and instead credits the target's DEFAULT export via arrow-wrapped
/// dynamic-import resolution, so a referenced default export abstains) AND no
/// reachable module dynamically renders a component
/// (`ViewContainerRef.createComponent` / `*ngComponentOutlet` /
/// `createComponent(<ident>)`) AND the component is not public-API-exported.
/// Over-crediting in any of the used / referenced / dynamic channels only
/// suppresses a finding, never creates one.
#[must_use]
pub fn find_unrendered_angular_components(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    declared_deps: &FxHashSet<String>,
    public_api_entry_points: &FxHashSet<FileId>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    suppressions: &SuppressionContext<'_>,
) -> Vec<UnrenderedComponent> {
    if !declared_deps.contains("@angular/core") {
        return Vec::new();
    }

    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        modules.iter().map(|m| (m.file_id, m)).collect();

    // Pass 1: project-wide signals, built LIBERALLY (every signal credits toward
    // "used", so only false negatives can result, never false positives).
    let Some(signals) = build_angular_render_signals(modules) else {
        // A component dynamically renderable from a non-literal class reference
        // could be rendered anywhere: abstain on the WHOLE project (mirrors
        // `unprovided-inject`'s `has_dynamic_provide`).
        return Vec::new();
    };

    // Public-API abstain: a component re-exported from a non-private package entry
    // point (an Angular library surface) is rendered by a downstream consumer.
    let public_api = public_api_reexported_files(graph, public_api_entry_points);

    collect_unrendered_angular_component_findings(&AngularUnrenderedScan {
        graph,
        modules_by_id: &modules_by_id,
        public_api: &public_api,
        public_api_entry_points,
        signals: &signals,
        line_offsets_by_file,
        suppressions,
    })
}

/// Find Lit / web-component custom elements registered (`@customElement` /
/// `customElements.define`) but rendered as a tag in NO `html` template
/// project-wide. Gated on `lit` / `lit-element` / `@lit/reactive-element`.
///
/// Reuses the `UnrenderedComponent` result with `framework: "lit"`; the
/// `component_name` is the TAG (`x-foo`), and the finding anchors at the
/// registering class span (a `.ts` file can register several elements).
///
/// Zero-FP ladder (BINDING, per panel review): the dominant Lit shape is a
/// PUBLISHED design system where "rendered in no LOCAL `html` template" is the
/// normal state of every element, so a published element is wholesale-abstained
/// via the existing public-API sets (a file re-exported from a non-private
/// package entry, or under a non-private exportless `src/**/index.*` surface). For
/// a PRIVATE app those sets are empty, so an internal registered-but-unrendered
/// element is eligible. A project-wide DYNAMIC render (`` html`<${tag}>` ``)
/// abstains EVERY element (mirrors `unprovided-inject`'s `has_dynamic_provide`);
/// imperative renders (`document.createElement` / `customElements.get`) credit the
/// tag as rendered. Accepts the false-negative on internal-dead elements inside
/// published packages (the panel's explicit trade-off).
/// Inputs for the Lit unrendered custom-element pass. Bundled into a struct to
/// stay within the unit-interfacing ceiling, mirroring [`AngularUnrenderedScan`].
pub struct LitUnrenderedInput<'a> {
    pub graph: &'a ModuleGraph,
    pub resolved_modules: &'a [ResolvedModule],
    pub modules: &'a [ModuleInfo],
    pub declared_deps: &'a FxHashSet<String>,
    pub public_api_entry_points: &'a FxHashSet<FileId>,
    pub line_offsets_by_file: &'a LineOffsetsMap<'a>,
    pub suppressions: &'a SuppressionContext<'a>,
    pub root: &'a Path,
}

#[must_use]
pub fn find_unrendered_lit_elements(input: &LitUnrenderedInput<'_>) -> Vec<UnrenderedComponent> {
    let graph = input.graph;
    let modules = input.modules;
    let declared_deps = input.declared_deps;
    let public_api_entry_points = input.public_api_entry_points;
    let root = input.root;

    if !has_lit_dependency(declared_deps) {
        return Vec::new();
    }

    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        modules.iter().map(|m| (m.file_id, m)).collect();

    let Some(rendered_tags) = rendered_custom_element_tags(modules) else {
        return Vec::new();
    };

    // Public-API abstain: a published element is rendered by a downstream
    // consumer. Reuses the same sets as the SFC / Angular arms.
    let public_api = public_api_reexported_files(graph, public_api_entry_points);

    // Built lazily on the first non-abstained element missing from `rendered_tags`,
    // so published Lit libraries and template-only apps pay no scan cost.
    let mut instantiation_index: Option<LitInstantiationIndex<'_>> = None;

    let mut findings = Vec::new();
    for node in graph.modules() {
        if !node.is_reachable() || node.is_entry_point() {
            continue;
        }
        let Some(module) = modules_by_id.get(&node.file_id).copied() else {
            continue;
        };
        if module.registered_custom_elements().is_empty() {
            continue;
        }
        if public_api.contains(&node.file_id) || public_api_entry_points.contains(&node.file_id) {
            continue;
        }
        // Tooling-rendered abstain: an element defined under a docs / dev / demo
        // directory is rendered by site / dev tooling fallow cannot parse
        // (Nunjucks / EJS / Markdown templates, dev-server HTML injection, story
        // harnesses), so a "rendered nowhere" verdict there is FP-prone.
        // Relativized against the project root so an absolute-path prefix segment
        // (a `~/dev/...` checkout) cannot trip it.
        let rel = node.path.strip_prefix(root).unwrap_or(node.path.as_path());
        if is_tooling_rendered_anchor(rel) {
            continue;
        }
        findings.extend(collect_module_lit_findings(
            input,
            node,
            module,
            &rendered_tags,
            &modules_by_id,
            &mut instantiation_index,
        ));
    }
    findings
}

fn collect_module_lit_findings<'a>(
    input: &LitUnrenderedInput<'a>,
    node: &ModuleNode,
    module: &'a ModuleInfo,
    rendered_tags: &FxHashSet<&str>,
    modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
    instantiation_index: &mut Option<LitInstantiationIndex<'a>>,
) -> Vec<UnrenderedComponent> {
    let mut findings = Vec::new();
    for reg in module.registered_custom_elements() {
        if rendered_tags.contains(reg.tag.as_str()) {
            continue;
        }
        let index = instantiation_index.get_or_insert_with(|| {
            LitInstantiationIndex::build(input.graph, input.resolved_modules, modules_by_id)
        });
        if index.is_registered_element_instantiated(input.graph, node.file_id, reg, modules_by_id) {
            continue;
        }
        if let Some(finding) =
            build_lit_unrendered_finding(node, reg, input.line_offsets_by_file, input.suppressions)
        {
            findings.push(finding);
        }
    }
    findings
}

fn build_lit_unrendered_finding(
    node: &ModuleNode,
    reg: &RegisteredCustomElement,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    suppressions: &SuppressionContext<'_>,
) -> Option<UnrenderedComponent> {
    let (line, col) = byte_offset_to_line_col(line_offsets_by_file, node.file_id, reg.span_start);
    if suppressions.is_suppressed(node.file_id, line, Rule::UnrenderedComponent)
        || suppressions.is_file_suppressed(node.file_id, Rule::UnrenderedComponent)
    {
        return None;
    }
    Some(UnrenderedComponent {
        path: node.path.clone(),
        // Render the TAG: it is the user's mental model and the searchable
        // artifact, not the file stem.
        component_name: reg.tag.clone(),
        framework: "lit".to_string(),
        reachable_via: None,
        line,
        col,
    })
}

/// Canonical identity of a Lit custom-element class in its declaring module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum InstantiatedLitClass<'a> {
    /// A named class declaration inside its declaring file.
    Local(FileId, &'a str),
    /// An anonymous `export default class extends LitElement {}` inside its declaring file.
    AnonymousDefault(FileId),
}

/// Lazy index of classes constructed with `new` in reachable modules, plus
/// memoized export-binding resolution for cross-file `customElements.define`.
struct LitInstantiationIndex<'a> {
    resolved_by_id: FxHashMap<FileId, &'a ResolvedModule>,
    instantiated: FxHashSet<InstantiatedLitClass<'a>>,
    binding_cache: FxHashMap<EffectiveExportBinding, Option<InstantiatedLitClass<'a>>>,
}

impl<'a> LitInstantiationIndex<'a> {
    fn build(
        graph: &ModuleGraph,
        resolved_modules: &'a [ResolvedModule],
        modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
    ) -> Self {
        let resolved_by_id: FxHashMap<FileId, &'a ResolvedModule> =
            resolved_modules.iter().map(|m| (m.file_id, m)).collect();
        let mut index = Self {
            resolved_by_id,
            instantiated: FxHashSet::default(),
            binding_cache: FxHashMap::default(),
        };
        for resolved in resolved_modules {
            if !graph
                .module(resolved.file_id)
                .is_some_and(ModuleNode::is_reachable)
            {
                continue;
            }
            let Some(module) = modules_by_id.get(&resolved.file_id).copied() else {
                continue;
            };
            index.record_new_dynamic_import_members(graph, resolved, module, modules_by_id);
            index.record_module_new_callees(graph, resolved, module, modules_by_id);
        }
        index
    }

    fn record_new_dynamic_import_members(
        &mut self,
        graph: &ModuleGraph,
        resolved: &ResolvedModule,
        module: &ModuleInfo,
        modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
    ) {
        let mut spans = new_dynamic_import_member_spans(module).peekable();
        if spans.peek().is_none() {
            return;
        }
        let span_set: FxHashSet<u32> = spans.collect();
        for import in &resolved.resolved_dynamic_imports {
            if !span_set.contains(&import.info.span.start) {
                continue;
            }
            if let Some(binding) = resolve_import_value_binding(graph, import) {
                self.insert_binding_class(graph, modules_by_id, binding);
            }
        }
    }

    fn record_module_new_callees(
        &mut self,
        graph: &ModuleGraph,
        resolved: &'a ResolvedModule,
        module: &'a ModuleInfo,
        modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
    ) {
        if !module.callee_uses.iter().any(|u| u.is_new) {
            return;
        }
        let imports_by_local = index_active_value_imports(resolved);
        for callee_use in module.callee_uses.iter().filter(|u| u.is_new) {
            let callee_path = callee_use.callee_path.as_str();
            if let Some((root, member_path)) = callee_path.split_once('.') {
                self.record_member_new_callee(
                    graph,
                    &imports_by_local,
                    root,
                    member_path,
                    modules_by_id,
                );
            } else {
                self.record_ident_new_callee(
                    graph,
                    resolved.file_id,
                    &imports_by_local,
                    callee_path,
                    modules_by_id,
                );
            }
        }
    }

    fn record_member_new_callee(
        &mut self,
        graph: &ModuleGraph,
        imports_by_local: &FxHashMap<&str, Vec<(&ResolvedImport, bool)>>,
        root: &str,
        member_path: &str,
        modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
    ) {
        let Some(entries) = imports_by_local.get(root) else {
            return;
        };
        for &(import, _) in entries {
            if let Some(binding) = resolve_member_path_value_binding(graph, import, member_path) {
                self.insert_binding_class(graph, modules_by_id, binding);
            }
        }
    }

    fn record_ident_new_callee(
        &mut self,
        graph: &ModuleGraph,
        file_id: FileId,
        imports_by_local: &FxHashMap<&str, Vec<(&ResolvedImport, bool)>>,
        callee_path: &'a str,
        modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
    ) {
        let mut matched_static_esm = false;
        if let Some(entries) = imports_by_local.get(callee_path) {
            for &(import, is_static_esm) in entries {
                matched_static_esm |= is_static_esm;
                if let Some(binding) = resolve_import_value_binding(graph, import) {
                    self.insert_binding_class(graph, modules_by_id, binding);
                }
            }
        }
        // Only a top-level static ES import forbids a module-level local
        // class with the same name; block-scoped `import()` / `require()`
        // can legally coexist with a local custom-element class.
        if !matched_static_esm {
            self.instantiated
                .insert(InstantiatedLitClass::Local(file_id, callee_path));
        }
    }

    fn insert_binding_class(
        &mut self,
        graph: &ModuleGraph,
        modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
        binding: EffectiveExportBinding,
    ) {
        if let Some(class) = self.binding_to_instantiated_class(graph, modules_by_id, binding) {
            self.instantiated.insert(class);
        }
    }

    fn binding_to_instantiated_class(
        &mut self,
        graph: &ModuleGraph,
        modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
        binding: EffectiveExportBinding,
    ) -> Option<InstantiatedLitClass<'a>> {
        if let Some(&cached) = self.binding_cache.get(&binding) {
            return cached;
        }
        let result = resolve_binding_to_instantiated_class(graph, modules_by_id, binding);
        self.binding_cache.insert(binding, result);
        result
    }

    fn is_registered_element_instantiated(
        &mut self,
        graph: &ModuleGraph,
        file_id: FileId,
        reg: &RegisteredCustomElement,
        modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
    ) -> bool {
        if reg.class_local_name.is_empty() {
            return self
                .instantiated
                .contains(&InstantiatedLitClass::AnonymousDefault(file_id));
        }
        if self.instantiated.contains(&InstantiatedLitClass::Local(
            file_id,
            reg.class_local_name.as_str(),
        )) {
            return true;
        }
        let Some(resolved) = self.resolved_by_id.get(&file_id).copied() else {
            return false;
        };
        let local_name = reg.class_local_name.as_str();
        let matching_imports = resolved
            .resolved_imports
            .iter()
            .filter(|import| {
                !import.info.is_type_only
                    && import.info.local_name() == local_name
                    && !resolved.unused_import_bindings.contains(local_name)
            })
            .chain(resolved.resolved_dynamic_imports.iter().filter(|import| {
                !import.info.is_type_only && import.info.local_name() == local_name
            }));
        for import in matching_imports {
            if let Some(binding) = resolve_import_value_binding(graph, import)
                && let Some(class) =
                    self.binding_to_instantiated_class(graph, modules_by_id, binding)
                && self.instantiated.contains(&class)
            {
                return true;
            }
        }
        false
    }
}

/// Group a module's active non-type-only imports by local binding name, tagging
/// whether each entry is a top-level static ES import (`true`) or a `require()`
/// / dynamic `import()` (`false`).
fn index_active_value_imports(
    resolved: &ResolvedModule,
) -> FxHashMap<&str, Vec<(&ResolvedImport, bool)>> {
    let mut by_local: FxHashMap<&str, Vec<(&ResolvedImport, bool)>> = FxHashMap::default();
    for import in &resolved.resolved_imports {
        let local = import.info.local_name();
        if import.info.is_type_only
            || local.is_empty()
            || resolved.unused_import_bindings.contains(local)
        {
            continue;
        }
        let is_static_esm = !import.target.is_commonjs_require();
        by_local
            .entry(local)
            .or_default()
            .push((import, is_static_esm));
    }
    for import in &resolved.resolved_dynamic_imports {
        let local = import.info.local_name();
        if import.info.is_type_only || local.is_empty() {
            continue;
        }
        by_local.entry(local).or_default().push((import, false));
    }
    by_local
}

fn resolve_import_value_binding(
    graph: &ModuleGraph,
    import: &ResolvedImport,
) -> Option<EffectiveExportBinding> {
    let target = import.target.internal_file_id()?;
    let name = match import.info.imported_name() {
        ImportedName::Named(name) => name,
        ImportedName::Default | ImportedName::Namespace => "default",
        ImportedName::SideEffect => return None,
    };
    match graph.resolve_export(target, name, ExportNamespace::Value) {
        EffectiveExportResolution::Unique(binding) => Some(binding),
        EffectiveExportResolution::Missing | EffectiveExportResolution::Ambiguous => None,
    }
}

fn resolve_member_path_value_binding(
    graph: &ModuleGraph,
    import: &ResolvedImport,
    member_path: &str,
) -> Option<EffectiveExportBinding> {
    let target = import.target.internal_file_id()?;
    let mut current_file = match import.info.imported_name() {
        ImportedName::Namespace => target,
        ImportedName::Named(name) => resolve_namespace_source(graph, target, name)?,
        ImportedName::Default => resolve_namespace_source(graph, target, "default")?,
        ImportedName::SideEffect => return None,
    };

    let mut segments = member_path.split('.').peekable();
    while let Some(segment) = segments.next() {
        let EffectiveExportResolution::Unique(binding) =
            graph.resolve_export(current_file, segment, ExportNamespace::Value)
        else {
            return None;
        };
        if segments.peek().is_none() {
            return Some(binding);
        }
        current_file = binding.namespace_source()?;
    }
    None
}

fn resolve_namespace_source(graph: &ModuleGraph, file_id: FileId, name: &str) -> Option<FileId> {
    match graph.resolve_export(file_id, name, ExportNamespace::Value) {
        EffectiveExportResolution::Unique(binding) => binding.namespace_source(),
        EffectiveExportResolution::Missing | EffectiveExportResolution::Ambiguous => None,
    }
}

fn resolve_binding_to_instantiated_class<'a>(
    graph: &ModuleGraph,
    modules_by_id: &FxHashMap<FileId, &'a ModuleInfo>,
    binding: EffectiveExportBinding,
) -> Option<InstantiatedLitClass<'a>> {
    let origin_file = binding.origin_file();
    let origin_module = modules_by_id.get(&origin_file).copied()?;
    for export in origin_module.exports.iter() {
        if export.is_type_only() {
            continue;
        }
        let export_name = match &export.name {
            ExportName::Named(name) => name.as_str(),
            ExportName::Default => "default",
        };
        if matches!(
            graph.resolve_export(origin_file, export_name, ExportNamespace::Value),
            EffectiveExportResolution::Unique(resolved) if resolved == binding
        ) {
            return Some(match export_local_name(export) {
                Some(local) => InstantiatedLitClass::Local(origin_file, local),
                None => InstantiatedLitClass::AnonymousDefault(origin_file),
            });
        }
    }
    None
}

fn export_local_name(export: &ExportInfo) -> Option<&str> {
    match (export.local_name(), &export.name) {
        (Some(local), _) => Some(local),
        (None, ExportName::Named(name)) => Some(name.as_str()),
        (None, ExportName::Default) => None,
    }
}

fn has_lit_dependency(declared_deps: &FxHashSet<String>) -> bool {
    declared_deps.contains("lit")
        || declared_deps.contains("lit-element")
        || declared_deps.contains("@lit/reactive-element")
}

fn rendered_custom_element_tags(modules: &[ModuleInfo]) -> Option<FxHashSet<&str>> {
    // Project-wide rendered-tag union, built LIBERALLY. A dynamic-render fact
    // abstains on the whole project. Older parse-cache payloads stay
    // conservative through the member-access fallback.
    let mut rendered_tags = FxHashSet::default();
    for module in modules {
        if has_dynamic_custom_element_render(module) {
            return None;
        }
        for tag in module.used_custom_element_tags() {
            rendered_tags.insert(tag.as_str());
        }
    }
    Some(rendered_tags)
}

/// Whether a workspace-relative path lives under a directory that a docs / dev /
/// demo site renders through tooling fallow cannot parse (Nunjucks / EJS /
/// Markdown templates, dev-server HTML injection, story harnesses). The Lit
/// `unrendered-component` arm abstains on such elements because their render
/// sites are invisible, so a "rendered nowhere" verdict would be a false
/// positive. Whole-segment match (a component file literally named `demo.ts` is
/// not abstained; only a `demo/` directory segment is). Conservative,
/// false-negative-preferring: a genuinely-dead element under one of these
/// directories is missed rather than risk flagging a live one.
fn is_tooling_rendered_anchor(rel: &Path) -> bool {
    const TOOLING_DIRS: &[&str] = &[
        "docs",
        "documentation",
        "dev",
        "demo",
        "demos",
        "example",
        "examples",
        "playground",
        "sandbox",
    ];
    rel.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| TOOLING_DIRS.contains(&s))
    })
}

/// Inputs for the Angular unrendered-component emit pass (Pass 2).
struct AngularUnrenderedScan<'a> {
    graph: &'a ModuleGraph,
    modules_by_id: &'a FxHashMap<FileId, &'a ModuleInfo>,
    public_api: &'a FxHashSet<FileId>,
    public_api_entry_points: &'a FxHashSet<FileId>,
    signals: &'a AngularRenderSignals<'a>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
    suppressions: &'a SuppressionContext<'a>,
}

fn collect_unrendered_angular_component_findings(
    scan: &AngularUnrenderedScan<'_>,
) -> Vec<UnrenderedComponent> {
    // Pass 2: emit.
    //
    // Unlike the Vue/Svelte arm, an entry-point component is NOT skipped here: a
    // user `entry` glob can mark a component as an entry point without proving a
    // template renders it. Render-equivalence is established by the
    // selector-used / route / bootstrap / dynamic / public-API abstains instead.
    // A component not reachable at all is left to `unused-file`.
    let mut findings = Vec::new();
    for node in scan.graph.modules() {
        let Some(module) = angular_component_scan_target(
            node,
            scan.modules_by_id,
            scan.public_api,
            scan.public_api_entry_points,
        ) else {
            continue;
        };
        emit_angular_component_findings(node, module, scan, &mut findings);
    }

    findings
}

fn angular_component_scan_target<'a>(
    node: &ModuleNode,
    modules_by_id: &'a FxHashMap<FileId, &'a ModuleInfo>,
    public_api: &FxHashSet<FileId>,
    public_api_entry_points: &FxHashSet<FileId>,
) -> Option<&'a ModuleInfo> {
    if !node.is_reachable() {
        return None;
    }
    let module = modules_by_id.get(&node.file_id).copied()?;
    if module.angular_component_selectors().is_empty() {
        return None;
    }
    if public_api.contains(&node.file_id) || public_api_entry_points.contains(&node.file_id) {
        return None;
    }

    Some(module)
}

/// Project-wide Angular render signals, all built LIBERALLY: a selector or class
/// in either set credits a component toward "rendered".
struct AngularRenderSignals<'a> {
    used_selectors: FxHashSet<String>,
    entry_classes: FxHashSet<&'a str>,
}

/// Pass 1: union the project-wide used-selector and entry-class signals. Returns
/// `None` when ANY module dynamically renders a component (whole-project abstain).
fn build_angular_render_signals(modules: &[ModuleInfo]) -> Option<AngularRenderSignals<'_>> {
    let mut used_selectors: FxHashSet<String> = FxHashSet::default();
    let mut entry_classes: FxHashSet<&str> = FxHashSet::default();
    for module in modules {
        for selector in module.angular_used_selectors() {
            used_selectors.insert(selector.clone());
        }
        for class_name in module.angular_entry_component_refs() {
            entry_classes.insert(class_name.as_str());
        }
        if module.has_dynamic_component_render() {
            return None;
        }
    }
    Some(AngularRenderSignals {
        used_selectors,
        entry_classes,
    })
}

/// Emit one finding per genuinely-unrendered `@Component` on a node, applying the
/// per-component abstain ladder (element-selector scope, used-selector, route /
/// bootstrap entry, runtime value use outside Angular metadata, lazy-route
/// default-export credit, suppression).
fn emit_angular_component_findings(
    node: &ModuleNode,
    module: &ModuleInfo,
    scan: &AngularUnrenderedScan<'_>,
    findings: &mut Vec<UnrenderedComponent>,
) {
    // A lazily-routed component declared with the bare loadComponent /
    // loadChildren form (`loadComponent: () => import('./x')`, no
    // `.then(m => m.X)`) is loaded through its module's DEFAULT export, which
    // fallow's arrow-wrapped dynamic-import resolution credits as a `default`
    // reference. Such a form has NO class name in the route config for
    // `entry_classes` to capture, so the default-export reference is the only
    // render-equivalence signal. Abstain when this file's default export carries
    // any reference (or is side-effect registered): it is reached via a dynamic
    // import, a default import, or a default-import render site. A genuinely-orphan
    // component is a NAMED export (the `imports: [...]` registration is a named
    // import, the dead case this rule catches), so a referenced NAMED export does
    // NOT suppress it; only the default-export signal or a runtime value use
    // outside Angular metadata (`imports`/`declarations`/`exports`) does.
    let default_export_referenced = angular_default_export_referenced(node);
    for component in module.angular_component_selectors() {
        let has_value_use = angular_component_has_value_use(
            component,
            node,
            module,
            scan.graph,
            scan.modules_by_id,
        );
        if angular_component_render_abstains(
            component,
            scan.signals,
            default_export_referenced,
            has_value_use,
        ) {
            continue;
        }
        let (line, col) = byte_offset_to_line_col(
            scan.line_offsets_by_file,
            node.file_id,
            component.span_start,
        );
        if angular_component_suppressed(scan.suppressions, node.file_id, line) {
            continue;
        }
        findings.push(build_angular_unrendered_component(
            node, component, line, col,
        ));
    }
}

/// Whether `component`'s exported class has at least one reachable value-space
/// consumer outside Angular decorator metadata (`imports`, `declarations`,
/// `exports`). Covers dialog/drawer services (`modal.create({ nzContent: C })`,
/// `dialog.open(C)`), portals, and other dynamic runtime hosts.
fn angular_component_has_value_use(
    component: &AngularComponentSelector,
    node: &ModuleNode,
    module: &ModuleInfo,
    graph: &ModuleGraph,
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
) -> bool {
    let class_name = component.class_name.as_str();
    let exported_names: FxHashSet<&ExportName> = module
        .exports
        .iter()
        .filter(|export| !export.is_type_only() && export_local_name(export) == Some(class_name))
        .map(|export| &export.name)
        .collect();

    for export in &node.exports {
        if export.is_type_only {
            continue;
        }
        let matches_component = matches!(&export.name, ExportName::Named(name) if name == class_name)
            || exported_names.contains(&export.name);
        if !matches_component {
            continue;
        }
        for reference in &export.references {
            if reference.namespace != ExportNamespace::Value
                || reference.kind == ReferenceKind::ReExport
            {
                continue;
            }
            let Some(from_node) = graph.modules().get(reference.from_file.0 as usize) else {
                continue;
            };
            if !from_node.is_reachable() {
                continue;
            }
            let is_metadata_only =
                modules_by_id
                    .get(&reference.from_file)
                    .is_some_and(|ref_module| {
                        let metadata_only = ref_module.angular_metadata_only_refs();
                        if metadata_only.is_empty() {
                            return false;
                        }
                        ref_module
                            .imports
                            .iter()
                            .find(|imp| imp.span == reference.import_span)
                            .is_some_and(|imp| {
                                let local = imp.local_name();
                                !local.is_empty() && metadata_only.iter().any(|name| name == local)
                            })
                    });
            if !is_metadata_only {
                return true;
            }
        }
    }
    false
}

fn angular_default_export_referenced(node: &ModuleNode) -> bool {
    node.exports.iter().any(|export| {
        matches!(export.name, ExportName::Default)
            && (!export.references.is_empty() || export.is_side_effect_used)
    })
}

fn angular_component_render_abstains(
    component: &AngularComponentSelector,
    signals: &AngularRenderSignals<'_>,
    default_export_referenced: bool,
    has_value_use: bool,
) -> bool {
    // First-cut scope: every selector must be an element selector.
    if !component.selectors.iter().all(|s| is_element_selector(s)) {
        return true;
    }
    // Used if ANY selector is in the project-wide used set.
    if component
        .selectors
        .iter()
        .any(|s| signals.used_selectors.contains(&s.to_ascii_lowercase()))
    {
        return true;
    }
    // Referenced as a route / bootstrap entry point or same-file value.
    if signals
        .entry_classes
        .contains(component.class_name.as_str())
    {
        return true;
    }
    // Used as a runtime value outside Angular metadata (e.g. dialog/drawer service).
    if has_value_use {
        return true;
    }
    // Lazily routed via the bare `loadComponent` / `loadChildren` form.
    default_export_referenced
}

fn angular_component_suppressed(
    suppressions: &SuppressionContext<'_>,
    file_id: FileId,
    line: u32,
) -> bool {
    suppressions.is_suppressed(file_id, line, Rule::UnrenderedComponent)
        || suppressions.is_file_suppressed(file_id, Rule::UnrenderedComponent)
}

fn build_angular_unrendered_component(
    node: &ModuleNode,
    component: &AngularComponentSelector,
    line: u32,
    col: u32,
) -> UnrenderedComponent {
    UnrenderedComponent {
        path: node.path.clone(),
        component_name: component.class_name.clone(),
        framework: "angular".to_string(),
        reachable_via: None,
        line,
        col,
    }
}

/// Source files behind value bindings effectively exposed by public entries.
fn public_api_reexported_files(
    graph: &ModuleGraph,
    public_api_entry_points: &FxHashSet<FileId>,
) -> FxHashSet<FileId> {
    let mut files = FxHashSet::default();
    let mut visited = FxHashSet::default();
    let mut stack: Vec<_> = graph
        .public_export_bindings(public_api_entry_points)
        .into_iter()
        .collect();
    while let Some(binding) = stack.pop() {
        if !visited.insert(binding) {
            continue;
        }
        files.insert(binding.origin_file());
        if let Some(source) = binding.namespace_source() {
            stack.extend(graph.unique_export_bindings(source, ExportNamespace::Value));
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};
    use fallow_types::extract::{ImportInfo, ReExportInfo};
    use oxc_span::Span;

    use super::*;
    use crate::analyze::test_support::empty_module;
    use crate::resolve::{ResolveResult, ResolvedReExport};

    fn file(id: u32, path: &str) -> DiscoveredFile {
        DiscoveredFile {
            id: FileId(id),
            path: PathBuf::from(path),
            size_bytes: 1,
        }
    }

    fn import_widget(target: ResolveResult) -> ResolvedImport {
        ResolvedImport {
            info: ImportInfo::new(
                "virtual:auto-import:Widget".to_string(),
                ImportedName::Default,
                "Widget".to_string(),
            ),
            target,
        }
    }

    fn re_export_widget() -> ResolvedReExport {
        ResolvedReExport {
            info: ReExportInfo {
                source: "./Widget.vue".to_string(),
                imported_name: "default".to_string(),
                exported_name: "Widget".to_string(),
                is_type_only: false,
                span: Span::default(),
                statement_span: Span::new(0, 0),
                source_span: Span::new(0, 0),
                visibility: fallow_types::extract::VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(FileId(1)),
        }
    }

    fn graph_with_consumer_import(target: ResolveResult) -> (ModuleGraph, Vec<ResolvedModule>) {
        let files = vec![
            file(0, "/project/src/index.ts"),
            file(1, "/project/src/Widget.vue"),
            file(2, "/project/src/Page.vue"),
        ];
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: files[0].path.clone(),
                re_exports: vec![re_export_widget()],
                ..ResolvedModule::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: files[1].path.clone(),
                ..ResolvedModule::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: files[2].path.clone(),
                resolved_imports: vec![import_widget(target)],
                ..ResolvedModule::default()
            },
        ];
        let entry_points = vec![EntryPoint {
            path: files[0].path.clone(),
            source: EntryPointSource::ManualEntry,
        }];
        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        (graph, resolved_modules)
    }

    #[test]
    fn typed_synthetic_auto_import_credits_sfc_without_source_sentinel() {
        let mut declared_deps = FxHashSet::default();
        declared_deps.insert("vue".to_string());
        let modules = vec![
            ModuleInfo {
                file_id: FileId(0),
                ..empty_module()
            },
            ModuleInfo {
                file_id: FileId(1),
                ..empty_module()
            },
            ModuleInfo {
                file_id: FileId(2),
                ..empty_module()
            },
        ];
        let public_api_entry_points = FxHashSet::default();
        let suppressions = SuppressionContext::new(&modules);

        let (graph, resolved_modules) =
            graph_with_consumer_import(ResolveResult::InternalModule(FileId(1)));
        let findings = find_unrendered_components(
            &graph,
            &resolved_modules,
            &modules,
            &declared_deps,
            &public_api_entry_points,
            &suppressions,
        );
        assert_eq!(findings.len(), 1);

        let (graph, resolved_modules) =
            graph_with_consumer_import(ResolveResult::SyntheticAutoImport(FileId(1)));
        let findings = find_unrendered_components(
            &graph,
            &resolved_modules,
            &modules,
            &declared_deps,
            &public_api_entry_points,
            &suppressions,
        );
        assert!(findings.is_empty());
    }
}
