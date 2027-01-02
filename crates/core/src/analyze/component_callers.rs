//! Reachable callers of declared components, shared by the rules that review
//! what no caller supplies.

use super::{LineOffsetsMap, byte_offset_to_line_col};
use crate::discover::FileId;
use crate::graph::{
    EffectiveExportBinding, EffectiveExportResolution, ExportNamespace, ModuleGraph, ModuleNode,
};
use crate::plugins::package_major::vue_renders_native_is;
use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule};
use crate::results::ComponentPropCallSite;
use fallow_types::extract::{
    ComponentContractFacts, ComponentFramework, ComponentPropDeclaration, ComponentReference,
    ComponentSlotFacts, ExportName, ImportedName, ModuleInfo, angular_template_member_names,
};
use fallow_types::sort_rows;
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ComponentId {
    pub(super) file: FileId,
    name: String,
    span: u32,
}

pub(super) struct Consumer<'a> {
    file: FileId,
    span: u32,
    pub(super) supplied: &'a [String],
    pub(super) properties: &'a [String],
    pub(super) unknown: bool,
    fallthrough_root: bool,
    /// The slots that the caller fills, when all of them are known.
    pub(super) filled_slots: Option<&'a [String]>,
    /// The events that the directives of the caller name. `None` when the
    /// caller, or a component that clones its slot content, can listen to an
    /// event without a known name.
    pub(super) listened_events: Option<&'a [String]>,
}

/// The part of the component contract that a rule reviews.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReviewedContract {
    Props,
    /// The slots and the events of each Vue single-file component.
    VueComponent,
}

/// The reviewed inputs of one component.
#[derive(Default)]
pub(super) struct DeclaredInputs<'a> {
    pub(super) props: Vec<&'a ComponentPropDeclaration>,
    pub(super) slots: Option<&'a ComponentSlotFacts>,
}

impl DeclaredInputs<'_> {
    fn has_framework(&self, matches: impl Fn(ComponentFramework) -> bool) -> bool {
        self.props.iter().any(|prop| matches(prop.framework))
            || (self.slots.is_some() && matches(ComponentFramework::Vue))
    }
}

/// Inputs of the caller review.
pub(super) struct CallerInput<'a> {
    pub(super) graph: &'a ModuleGraph,
    pub(super) modules: &'a [ModuleInfo],
    pub(super) resolved_modules: &'a [ResolvedModule],
    pub(super) declared_deps: &'a FxHashSet<String>,
    pub(super) public_api_entry_points: &'a FxHashSet<FileId>,
    pub(super) line_offsets_by_file: &'a LineOffsetsMap<'a>,
    pub(super) root: &'a Path,
}

pub(super) struct ContractIndex<'a> {
    pub(super) input: &'a CallerInput<'a>,
    modules: FxHashMap<FileId, &'a ModuleInfo>,
    resolved: FxHashMap<FileId, &'a ResolvedModule>,
    pub(super) declarations: FxHashMap<ComponentId, DeclaredInputs<'a>>,
    selectors: FxHashMap<String, Vec<ComponentId>>,
    vue_names: FxHashMap<String, Vec<ComponentId>>,
}

/// Packages that compile Markdown files to Vue components. Fallow does not
/// read those files, so each of them can supply props or fill a slot without
/// a known caller.
const MARKDOWN_COMPILERS: &[&str] = &[
    "vitepress",
    "vuepress",
    "@slidev/cli",
    "@nuxt/content",
    "@nuxtjs/mdc",
    "docus",
    "unplugin-vue-markdown",
    "vite-plugin-vue-markdown",
    "vite-plugin-md",
];

/// Whether every Vue component in the project is ineligible because an
/// unread Markdown compiler or Nuxt global component registration can reach
/// any of them without a static import.
pub(super) fn vue_globally_blocked(input: &CallerInput<'_>) -> bool {
    if MARKDOWN_COMPILERS
        .iter()
        .any(|package| input.declared_deps.contains(*package))
    {
        return true;
    }
    input.declared_deps.contains("nuxt") && registers_global_components(input)
}

/// Whether a Nuxt configuration or module can register each component by name,
/// so that a dynamic `<component :is>` finds it without an import.
fn registers_global_components(input: &CallerInput<'_>) -> bool {
    input.modules.iter().any(|module| {
        module
            .component_contracts
            .as_ref()
            .is_some_and(|facts| facts.registers_global_components)
    })
}

/// Whether Nuxt registers the component by name because of its path.
fn is_global_component_path(path: &Path) -> bool {
    let in_global_directory = path.parent().is_some_and(|directory| {
        directory
            .components()
            .any(|component| component.as_os_str() == "global")
    });
    in_global_directory || path.to_string_lossy().ends_with(".global.vue")
}

const REACT_PACKAGES: &[&str] = &[
    "react",
    "react-dom",
    "react-native",
    "next",
    "@remix-run/react",
];

/// The frameworks that use JSX without React.
const JSX_ALTERNATIVES: &[ComponentFramework] = &[
    ComponentFramework::Preact,
    ComponentFramework::Solid,
    ComponentFramework::Qwik,
];

/// The packages that show that a project uses the framework.
fn framework_packages(framework: ComponentFramework) -> &'static [&'static str] {
    match framework {
        ComponentFramework::React => REACT_PACKAGES,
        ComponentFramework::Preact => &["preact"],
        ComponentFramework::Solid => &["solid-js", "@solidjs/start"],
        ComponentFramework::Qwik => &["@builder.io/qwik", "@qwik.dev/core"],
        ComponentFramework::Vue => &["vue", "@vue/runtime-core", "nuxt"],
        ComponentFramework::Svelte => &["svelte", "@sveltejs/kit"],
        ComponentFramework::Astro => &["astro"],
        ComponentFramework::Angular => &["@angular/core"],
        ComponentFramework::Lit => &["lit", "lit-element", "@lit/reactive-element"],
        ComponentFramework::Ember => &["ember-source", "@glimmer/component", "@glimmer/core"],
    }
}

/// Each name that can find a Vue component without an import: the file or
/// directory name, and the `name` option. The names are in lowercase, without
/// hyphens.
fn vue_names(
    input: &CallerInput<'_>,
    declarations: &FxHashMap<ComponentId, DeclaredInputs<'_>>,
) -> FxHashMap<String, Vec<ComponentId>> {
    let option_names: FxHashMap<FileId, &[String]> = input
        .modules
        .iter()
        .filter_map(|module| {
            let facts = module.component_contracts.as_ref()?;
            Some((module.file_id, facts.vue_component_names.as_slice()))
        })
        .collect();
    let mut names: FxHashMap<String, Vec<ComponentId>> = FxHashMap::default();
    for (id, inputs) in declarations {
        if !inputs.has_framework(|declared| declared == ComponentFramework::Vue) {
            continue;
        }
        let name = if id.name.is_empty() {
            input
                .graph
                .module(id.file)
                .and_then(|node| file_component_name(&node.path))
        } else {
            Some(id.name.as_str())
        };
        let options = option_names.get(&id.file).copied().unwrap_or_default();
        for name in name.into_iter().chain(options.iter().map(String::as_str)) {
            if !name.is_empty() {
                names
                    .entry(kebab_to_camel(name).to_ascii_lowercase())
                    .or_default()
                    .push(id.clone());
            }
        }
    }
    names
}

/// The name of a single-file component: the file stem, or the directory name
/// of an `index` file.
fn file_component_name(path: &Path) -> Option<&str> {
    let stem = strip_vue_mode_suffix(path.file_stem()?.to_str()?);
    if stem.eq_ignore_ascii_case("index") {
        path.parent()?.file_name()?.to_str()
    } else {
        Some(stem)
    }
}

impl<'a> ContractIndex<'a> {
    pub(super) fn new(input: &'a CallerInput<'a>, contract: ReviewedContract) -> Self {
        let modules = input.modules.iter().map(|m| (m.file_id, m)).collect();
        let resolved = input
            .resolved_modules
            .iter()
            .map(|m| (m.file_id, m))
            .collect();
        let mut declarations: FxHashMap<ComponentId, DeclaredInputs<'a>> = FxHashMap::default();
        for module in input.modules {
            let Some(facts) = &module.component_contracts else {
                continue;
            };
            match contract {
                ReviewedContract::Props => {
                    for prop in &facts.declarations {
                        declarations
                            .entry(ComponentId {
                                file: module.file_id,
                                name: prop.component.clone(),
                                span: prop.component_span,
                            })
                            .or_default()
                            .props
                            .push(prop);
                    }
                }
                // A component without a named slot or an event is also an entry. Its
                // callers then resolve, and do not make the other exports of
                // the same barrel file ineligible.
                ReviewedContract::VueComponent => {
                    if let Some(slots) = &facts.slots {
                        declarations
                            .entry(ComponentId {
                                file: module.file_id,
                                name: String::new(),
                                span: 0,
                            })
                            .or_default()
                            .slots = Some(slots);
                    }
                }
            }
        }
        let mut identities: FxHashMap<(FileId, &str), Vec<ComponentId>> = FxHashMap::default();
        for id in declarations.keys() {
            identities
                .entry((id.file, id.name.as_str()))
                .or_default()
                .push(id.clone());
        }
        let mut selectors: FxHashMap<String, Vec<ComponentId>> = FxHashMap::default();
        for module in input.modules {
            for selector in module.angular_component_selectors() {
                let candidates = identities
                    .get(&(module.file_id, selector.class_name.as_str()))
                    .cloned()
                    .unwrap_or_else(|| {
                        vec![ComponentId {
                            file: module.file_id,
                            name: selector.class_name.clone(),
                            span: selector.span_start,
                        }]
                    });
                for tag in &selector.selectors {
                    selectors
                        .entry(tag.clone())
                        .or_default()
                        .extend(candidates.iter().cloned());
                }
            }
            for registration in module.registered_custom_elements() {
                let candidates = identities
                    .get(&(module.file_id, registration.class_local_name.as_str()))
                    .cloned()
                    .unwrap_or_else(|| {
                        vec![ComponentId {
                            file: module.file_id,
                            name: registration.class_local_name.clone(),
                            span: registration.span_start,
                        }]
                    });
                selectors
                    .entry(registration.tag.clone())
                    .or_default()
                    .extend(candidates);
            }
        }
        for ids in selectors.values_mut() {
            ids.sort_by_key(|id| (id.file.0, id.span));
            ids.dedup();
        }
        let vue_names = vue_names(input, &declarations);
        Self {
            input,
            modules,
            resolved,
            declarations,
            selectors,
            vue_names,
        }
    }

    /// The extracted facts of the file that declares the component.
    pub(super) fn module(&self, id: &ComponentId) -> Option<&'a ModuleInfo> {
        self.modules.get(&id.file).copied()
    }

    /// Whether the component that receives a tag as a direct slot child can
    /// clone the tag with more listeners, as `cloneVNode` does.
    /// Only a Vue component of the project that renders its slots in place
    /// cannot.
    fn slot_host_can_clone(&self, file: FileId, host: &ComponentReference) -> bool {
        !self.declaring_file(file, host).is_some_and(|host| {
            self.modules
                .get(&host)
                .and_then(|module| module.component_contracts.as_ref()?.slots.as_ref())
                .is_some_and(|slots| slots.renders_in_place)
        })
    }

    /// The file that declares the value of an import reference. Unlike
    /// [`Self::reference`], it also finds a component without reviewed inputs.
    fn declaring_file(&self, file: FileId, reference: &ComponentReference) -> Option<FileId> {
        let (local, span_start, member) = match reference {
            ComponentReference::Import { local, span_start } => (local, *span_start, None),
            ComponentReference::NamespaceMember {
                local,
                span_start,
                member,
            } => (local, *span_start, Some(member.as_str())),
            _ => return None,
        };
        let import = self.import(file, local, span_start)?;
        let name = match (member, import.info.imported_name()) {
            (Some(member), _) => member,
            (None, ImportedName::Default) => "default",
            (None, ImportedName::Named(name)) => name,
            (None, ImportedName::Namespace | ImportedName::SideEffect) => return None,
        };
        match self.input.graph.resolve_export(
            import.target.internal_file_id()?,
            name,
            ExportNamespace::Value,
        ) {
            EffectiveExportResolution::Unique(binding) => Some(binding.origin_file()),
            _ => None,
        }
    }

    fn reference(
        &self,
        file: FileId,
        reference: &ComponentReference,
        visited: &mut FxHashSet<EffectiveExportBinding>,
    ) -> Option<ComponentId> {
        match reference {
            ComponentReference::Local { name, span_start } => {
                let id = ComponentId {
                    file,
                    name: name.clone(),
                    span: *span_start,
                };
                self.declarations.contains_key(&id).then_some(id)
            }
            ComponentReference::Import { local, span_start } => {
                let Some(import) = self.import(file, local, *span_start) else {
                    let ids = self
                        .selectors
                        .get(&local.to_ascii_lowercase())
                        .filter(|ids| ids.len() == 1)?;
                    let id = ids.first()?;
                    return self
                        .declarations
                        .get(id)
                        .is_some_and(|inputs| {
                            inputs.has_framework(|declared| declared == ComponentFramework::Lit)
                        })
                        .then(|| id.clone());
                };
                let name = match import.info.imported_name() {
                    ImportedName::Default => "default",
                    ImportedName::Named(name) => name,
                    ImportedName::Namespace | ImportedName::SideEffect => return None,
                };
                self.import_binding(import, name, visited)
            }
            ComponentReference::NamespaceMember {
                local,
                span_start,
                member,
            } => {
                let import = self.import(file, local, *span_start)?;
                if import.info.imported_name() != ImportedName::Namespace {
                    return None;
                }
                self.import_binding(import, member, visited)
            }
            ComponentReference::Selector(tag) => self
                .selectors
                .get(tag)
                .filter(|ids| ids.len() == 1)
                .and_then(|ids| ids.first())
                .cloned(),
            ComponentReference::Unknown => None,
        }
    }

    fn import_rows(
        &self,
        file: FileId,
        local: &str,
        span: u32,
    ) -> impl Iterator<Item = &'a ResolvedImport> {
        self.resolved
            .get(&file)
            .into_iter()
            .flat_map(|module| &module.resolved_imports)
            .filter(move |import| {
                import.info.local_name() == local
                    && (import.target.is_synthetic_auto_import()
                        || (import.info.span.start <= span && span < import.info.span.end))
            })
    }

    fn import(&self, file: FileId, local: &str, span: u32) -> Option<&'a ResolvedImport> {
        let mut matches = self.import_rows(file, local, span);
        let import = matches.next()?;
        if matches.next().is_none() {
            return Some(import);
        }
        let mut own_call = self
            .import_rows(file, local, span)
            .filter(|import| ends_at(import, span));
        let import = own_call.next()?;
        own_call.next().is_none().then_some(import)
    }

    /// A row of `local` at `span` when every row has the same target. The
    /// pattern `{ a: { b }, c: a } = require('./x')` gives two rows with the
    /// name `a`, so the export is not known, but the module is.
    fn shared_target_row(
        &self,
        file: FileId,
        local: &str,
        span: u32,
    ) -> Option<&'a ResolvedImport> {
        let own_call = self
            .import_rows(file, local, span)
            .any(|import| ends_at(import, span));
        let mut rows = self
            .import_rows(file, local, span)
            .filter(|import| !own_call || ends_at(import, span));
        let first = rows.next()?;
        rows.all(|row| row.target.internal_file_id() == first.target.internal_file_id())
            .then_some(first)
    }

    /// The component that an invocation renders. A framework can render a
    /// `require` module object only when the loader gives the default export
    /// in its place.
    fn rendered(&self, file: FileId, target: &ComponentReference) -> Option<ComponentId> {
        if let ComponentReference::Import { local, span_start } = target
            && let Some(import) = self.import(file, local, *span_start)
            && import.info.imported_name() == ImportedName::Namespace
            && matches!(
                import.target,
                ResolveResult::CommonJsInternalModule(_)
                    | ResolveResult::CommonJsInternalPackageModule { .. }
            )
        {
            return self.import_binding(import, "default", &mut FxHashSet::default());
        }
        self.reference(file, target, &mut FxHashSet::default())
    }

    fn import_binding(
        &self,
        import: &ResolvedImport,
        name: &str,
        visited: &mut FxHashSet<EffectiveExportBinding>,
    ) -> Option<ComponentId> {
        let target = import.target.internal_file_id()?;
        let EffectiveExportResolution::Unique(binding) =
            self.input
                .graph
                .resolve_export(target, name, ExportNamespace::Value)
        else {
            return None;
        };
        self.binding(binding, visited)
    }

    fn binding(
        &self,
        binding: EffectiveExportBinding,
        visited: &mut FxHashSet<EffectiveExportBinding>,
    ) -> Option<ComponentId> {
        if !visited.insert(binding) {
            return None;
        }
        let file = binding.origin_file();
        let facts = self.modules.get(&file)?.component_contracts.as_ref()?;
        let export = if binding.is_implicit_default() {
            facts
                .exports
                .iter()
                .find(|export| export.export_name == "default")?
        } else {
            let origin = self.input.graph.export_binding_origin(binding)?;
            let name = match &origin.export().name {
                ExportName::Default => "default",
                ExportName::Named(name) => name,
            };
            facts.exports.iter().find(|export| {
                export.export_name == name && export.export_span == origin.export().span.start
            })?
        };
        self.reference(file, &export.target, visited)
    }

    fn surface(&self, file: FileId, blocked: &mut FxHashSet<ComponentId>) {
        let mut stack: Vec<_> = self
            .input
            .graph
            .unique_export_bindings(file, ExportNamespace::Value)
            .into_iter()
            .collect();
        let mut visited = FxHashSet::default();
        while let Some(binding) = stack.pop() {
            if !visited.insert(binding) {
                continue;
            }
            if let Some(source) = binding.namespace_source() {
                stack.extend(
                    self.input
                        .graph
                        .unique_export_bindings(source, ExportNamespace::Value),
                );
            } else if let Some(id) = self.binding(binding, &mut FxHashSet::default()) {
                blocked.insert(id);
            }
        }
    }

    pub(super) fn framework(
        &self,
        file: FileId,
        framework: ComponentFramework,
    ) -> Option<ComponentFramework> {
        match framework {
            ComponentFramework::React if self.declares(REACT_PACKAGES) => {
                let mixed = JSX_ALTERNATIVES
                    .iter()
                    .any(|alternative| self.declares(framework_packages(*alternative)));
                (!mixed || self.imports_react(file)).then_some(framework)
            }
            ComponentFramework::React => {
                let mut enabled = JSX_ALTERNATIVES
                    .iter()
                    .copied()
                    .filter(|alternative| self.declares(framework_packages(*alternative)));
                let candidate = enabled.next()?;
                enabled.next().is_none().then_some(candidate)
            }
            _ => self
                .declares(framework_packages(framework))
                .then_some(framework),
        }
    }

    /// Whether the project declares one of `packages`.
    fn declares(&self, packages: &[&str]) -> bool {
        packages
            .iter()
            .any(|package| self.input.declared_deps.contains(*package))
    }

    fn imports_react(&self, file: FileId) -> bool {
        self.resolved.get(&file).is_some_and(|module| {
            module.resolved_imports.iter().any(|import| {
                matches!(
                    import.info.source.as_str(),
                    "react"
                        | "react-dom"
                        | "react-native"
                        | "react/jsx-runtime"
                        | "react/jsx-dev-runtime"
                )
            })
        })
    }

    fn block_framework(&self, framework: ComponentFramework, blocked: &mut FxHashSet<ComponentId>) {
        for (id, inputs) in &self.declarations {
            if inputs.has_framework(|declared| {
                self.framework(id.file, declared) == self.framework(id.file, framework)
                    || (framework == ComponentFramework::React
                        && matches!(
                            declared,
                            ComponentFramework::React
                                | ComponentFramework::Preact
                                | ComponentFramework::Solid
                                | ComponentFramework::Qwik
                        ))
            }) {
                blocked.insert(id.clone());
            }
        }
    }

    fn block_imported_surfaces(&self, file: FileId, blocked: &mut FxHashSet<ComponentId>) {
        let Some(module) = self.resolved.get(&file) else {
            return;
        };
        for import in &module.resolved_imports {
            if let Some(target) = import.target.internal_file_id() {
                self.surface(target, blocked);
            }
        }
    }

    fn block_imported_svelte_surfaces(&self, file: FileId, blocked: &mut FxHashSet<ComponentId>) {
        let mut surfaces = FxHashSet::default();
        self.block_imported_surfaces(file, &mut surfaces);
        blocked.extend(surfaces.into_iter().filter(|id| {
            self.declarations.get(id).is_some_and(|inputs| {
                inputs.has_framework(|declared| declared == ComponentFramework::Svelte)
            })
        }));
    }

    fn block_reference(
        &self,
        file: FileId,
        reference: &ComponentReference,
        framework: ComponentFramework,
        blocked: &mut FxHashSet<ComponentId>,
    ) {
        if let Some(id) = self.reference(file, reference, &mut FxHashSet::default()) {
            blocked.insert(id);
            return;
        }
        match reference {
            ComponentReference::Import { local, span_start }
            | ComponentReference::NamespaceMember {
                local, span_start, ..
            } => {
                if let Some(import) = self.import(file, local, *span_start) {
                    self.block_import(import, reference, framework, blocked);
                } else if let Some(row) = self.shared_target_row(file, local, *span_start) {
                    if let Some(target) = row.target.internal_file_id() {
                        self.surface(target, blocked);
                    }
                } else if framework == ComponentFramework::Vue
                    && matches!(reference, ComponentReference::Import { .. })
                    && !local.contains('.')
                {
                    self.block_vue_unresolved_tag(local, blocked);
                } else {
                    self.block_framework(framework, blocked);
                    self.block_imported_surfaces(file, blocked);
                }
            }
            ComponentReference::Selector(tag) => {
                if let Some(ids) = self.selectors.get(tag) {
                    blocked.extend(ids.iter().cloned());
                }
            }
            ComponentReference::Unknown => {
                blocked.extend(self.declarations.keys().cloned());
            }
            ComponentReference::Local { .. } => {}
        }
    }

    /// Block the components of an imported module whose reference has no single
    /// declaration. An ambiguous export can be any component of the framework.
    fn block_import(
        &self,
        import: &ResolvedImport,
        reference: &ComponentReference,
        framework: ComponentFramework,
        blocked: &mut FxHashSet<ComponentId>,
    ) {
        let Some(target) = import.target.internal_file_id() else {
            if import.info.source == "#components" {
                match import.info.imported_name() {
                    ImportedName::Named(name) => self.block_nuxt_component_name(name, blocked),
                    ImportedName::Namespace | ImportedName::Default => {
                        self.block_framework(ComponentFramework::Vue, blocked);
                    }
                    ImportedName::SideEffect => {}
                }
            }
            return;
        };
        let name = match reference {
            ComponentReference::NamespaceMember { member, .. } => Some(member.as_str()),
            _ => match import.info.imported_name() {
                ImportedName::Default => Some("default"),
                ImportedName::Named(name) => Some(name),
                _ => None,
            },
        };
        let ambiguous = name.is_some_and(|name| {
            self.input
                .graph
                .resolve_export(target, name, ExportNamespace::Value)
                == EffectiveExportResolution::Ambiguous
        });
        if ambiguous {
            self.block_framework(framework, blocked);
        }
        self.surface(target, blocked);
    }

    /// Block a Nuxt `#components` named export (including its `Lazy` prefix).
    fn block_nuxt_component_name(&self, name: &str, blocked: &mut FxHashSet<ComponentId>) {
        self.block_vue_unresolved_tag(name, blocked);
        if let Some(stripped) = name.strip_prefix("Lazy") {
            self.block_vue_unresolved_tag(stripped, blocked);
        }
    }

    /// Constrain an unresolved Vue template tag (such as `<router-view />` or
    /// an auto-imported tag) to matching custom-element selectors and Vue
    /// components whose normalized file or directory name matches the tag.
    fn block_vue_unresolved_tag(&self, tag: &str, blocked: &mut FxHashSet<ComponentId>) {
        if let Some(ids) = self.selectors.get(&tag.to_ascii_lowercase()) {
            blocked.extend(ids.iter().cloned());
        }
        let tag = kebab_to_camel(tag);
        for (start, first) in tag.char_indices() {
            if (start == 0 || first.is_ascii_uppercase())
                && let Some(ids) = self.vue_names.get(&tag[start..].to_ascii_lowercase())
            {
                blocked.extend(ids.iter().cloned());
            }
        }
    }

    /// The sorted, unique source positions of `callers`.
    pub(super) fn call_sites(&self, callers: &[Consumer<'_>]) -> Vec<ComponentPropCallSite> {
        let mut sites: Vec<_> = callers
            .iter()
            .filter_map(|caller| {
                let node = self.input.graph.module(caller.file)?;
                let (line, col) = byte_offset_to_line_col(
                    self.input.line_offsets_by_file,
                    caller.file,
                    caller.span,
                );
                Some(ComponentPropCallSite {
                    path: node.path.clone(),
                    line,
                    col,
                })
            })
            .collect();
        sort_rows(&mut sites, |a, b| {
            a.path
                .cmp(&b.path)
                .then(a.line.cmp(&b.line))
                .then(a.col.cmp(&b.col))
        });
        sites.dedup();
        sites
    }

    pub(super) fn angular_used(&self, id: &ComponentId, prop: &ComponentPropDeclaration) -> bool {
        if prop.is_used {
            return true;
        }
        let Some(facts) = self
            .modules
            .get(&id.file)
            .and_then(|module| module.component_contracts.as_deref())
        else {
            return false;
        };
        let Some(resolved) = self.resolved.get(&id.file) else {
            return false;
        };
        facts
            .external_templates
            .iter()
            .filter(|template| template.component_span == id.span)
            .any(|template| {
                let mut edges = resolved.resolved_imports.iter().filter(|import| {
                    import.info.source == template.source
                        && import.info.imported_name() == ImportedName::SideEffect
                });
                let Some(edge) = edges.next() else {
                    return false;
                };
                if edges.next().is_some() {
                    return false;
                }
                edge.target
                    .internal_file_id()
                    .and_then(|target| self.modules.get(&target))
                    .is_some_and(|template| {
                        angular_template_member_names(template).any(|name| name == prop.local)
                    })
            })
    }
}

/// Whether `import` is the row of the `require` call whose last byte is
/// `anchor`. In `require('a').b('./c')` the outer call also contains the
/// anchor of the inner call.
fn ends_at(import: &ResolvedImport, anchor: u32) -> bool {
    import.info.span.end == anchor + 1
}

impl ComponentId {
    /// The declaration name, or the file stem of a single-file component.
    pub(super) fn display_name(&self, node: &ModuleNode) -> String {
        if self.name.is_empty() {
            node.path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_string()
        } else {
            self.name.clone()
        }
    }
}

/// The callers of each component, and the components with a use that can hide
/// a caller.
pub(super) struct CallerReview<'a> {
    pub(super) consumers: FxHashMap<ComponentId, Vec<Consumer<'a>>>,
    pub(super) blocked: FxHashSet<ComponentId>,
}

impl<'a> CallerReview<'a> {
    /// The module and the callers of a reachable component, when it has a
    /// caller and no use that can hide another one.
    pub(super) fn closed_callers(
        &self,
        index: &ContractIndex<'a>,
        id: &ComponentId,
    ) -> Option<(&'a ModuleNode, &[Consumer<'a>])> {
        if self.blocked.contains(id) {
            return None;
        }
        let node = index.input.graph.module(id.file)?;
        if !node.is_runtime_reachable() {
            return None;
        }
        let callers = self.consumers.get(id)?;
        (!callers.is_empty()).then_some((node, callers.as_slice()))
    }
}

/// Inspect each reachable module for callers of the declared components, and
/// for uses that hide a caller.
pub(super) fn inspect_callers<'a>(index: &ContractIndex<'a>) -> CallerReview<'a> {
    let input = index.input;
    let mut blocked = FxHashSet::default();
    let mut consumers: FxHashMap<ComponentId, Vec<Consumer<'a>>> = FxHashMap::default();
    block_public_and_angular(index, &mut blocked);
    block_vue_external_and_global(index, &mut blocked);
    for module in input.modules {
        let Some(node) = input.graph.module(module.file_id) else {
            continue;
        };
        if !node.is_runtime_reachable() {
            continue;
        }
        if module.parse_error_count > 0 || module.parse_panicked() {
            blocked.extend(index.declarations.keys().cloned());
        }
        if module.has_opaque_module_load() {
            index.block_framework(ComponentFramework::Vue, &mut blocked);
        }
        block_nuxt_components_virtual_imports(index, module, &mut blocked);
        let Some(facts) = &module.component_contracts else {
            continue;
        };
        block_incomplete_frameworks(index, module.file_id, facts, &mut blocked);
        block_vue_2_native_is(index, node, facts, &mut blocked);
        for escape in &facts.escapes {
            index.block_reference(
                module.file_id,
                escape,
                ComponentFramework::React,
                &mut blocked,
            );
        }
        for export in &facts.exports {
            if let ComponentReference::Import { local, span_start } = &export.target
                && let Some(import) = index.import(module.file_id, local, *span_start)
                && import.info.imported_name() == ImportedName::Namespace
                && let Some(target) = import.target.internal_file_id()
            {
                index.surface(target, &mut blocked);
            }
        }
        collect_invocations(index, module.file_id, facts, &mut consumers, &mut blocked);
    }
    block_lazy_imports(index, &mut blocked);
    apply_vue_fallthrough_roots(index, &mut consumers, &blocked);
    block_entry_defaults(index, &mut blocked);
    CallerReview { consumers, blocked }
}

/// Block Vue components exposed through Nuxt `#components` namespace imports,
/// re-exports, or dynamic `import('#components')`.
fn block_nuxt_components_virtual_imports(
    index: &ContractIndex<'_>,
    module: &ModuleInfo,
    blocked: &mut FxHashSet<ComponentId>,
) {
    if let Some(resolved) = index.resolved.get(&module.file_id) {
        for import in &resolved.resolved_imports {
            if import.info.source == "#components"
                && matches!(
                    import.info.imported_name(),
                    ImportedName::Namespace | ImportedName::Default
                )
            {
                index.block_framework(ComponentFramework::Vue, blocked);
            }
        }
        for import in &resolved.resolved_dynamic_imports {
            if import.info.source == "#components" {
                index.block_framework(ComponentFramework::Vue, blocked);
            }
        }
    }
    for re_export in &module.re_exports {
        if re_export.source != "#components" {
            continue;
        }
        if re_export.imported_name == "*" {
            index.block_framework(ComponentFramework::Vue, blocked);
        } else {
            index.block_nuxt_component_name(&re_export.imported_name, blocked);
        }
    }
}

/// Mark Vue sole-root component invocations as unknown when their enclosing
/// component can receive fallthrough attributes (any non-entry component, or
/// an entry component that is also called, escaped, or imported).
fn apply_vue_fallthrough_roots(
    index: &ContractIndex<'_>,
    consumers: &mut FxHashMap<ComponentId, Vec<Consumer<'_>>>,
    non_entry_blocked: &FxHashSet<ComponentId>,
) {
    let mut external_files: FxHashSet<FileId> =
        non_entry_blocked.iter().map(|id| id.file).collect();
    external_files.extend(consumers.keys().map(|id| id.file));
    for resolved in index.input.resolved_modules {
        if !index
            .input
            .graph
            .module(resolved.file_id)
            .is_some_and(ModuleNode::is_runtime_reachable)
        {
            continue;
        }
        for import in &resolved.resolved_imports {
            if let Some(target) = import.target.internal_file_id() {
                external_files.insert(target);
            }
        }
    }
    for callers in consumers.values_mut() {
        for caller in callers {
            if caller.fallthrough_root {
                let is_entry = index
                    .input
                    .graph
                    .module(caller.file)
                    .is_some_and(ModuleNode::is_entry_point);
                if !is_entry || external_files.contains(&caller.file) {
                    caller.unknown = true;
                }
            }
        }
    }
}

/// Block Vue components that external markup or global registration can render
/// without an explicit import in the caller.
fn block_vue_external_and_global(index: &ContractIndex<'_>, blocked: &mut FxHashSet<ComponentId>) {
    if vue_globally_blocked(index.input) {
        index.block_framework(ComponentFramework::Vue, blocked);
        return;
    }
    let nuxt = index.input.declared_deps.contains("nuxt");
    for (id, inputs) in &index.declarations {
        if !inputs.has_framework(|declared| declared == ComponentFramework::Vue) {
            continue;
        }
        let Some(node) = index.input.graph.module(id.file) else {
            continue;
        };
        // Nuxt registers components in `global/` and `*.global.vue` by name.
        // `defineCustomElement` (`*.ce.vue`) renders custom elements that HTML
        // outside the project can supply attributes and slots to.
        if (nuxt && is_global_component_path(&node.path))
            || node.path.to_string_lossy().ends_with(".ce.vue")
        {
            blocked.insert(id.clone());
        }
    }
}

/// Block the components that a module can render in a way that Fallow does
/// not read.
fn block_incomplete_frameworks(
    index: &ContractIndex<'_>,
    file: FileId,
    facts: &ComponentContractFacts,
    blocked: &mut FxHashSet<ComponentId>,
) {
    for framework in &facts.incomplete_frameworks {
        if *framework != ComponentFramework::Vue || facts.has_unreadable_vue_markup {
            index.block_framework(*framework, blocked);
        }
    }
    // A DOM query, `innerHTML`, or an unsafe Lit directive marks only Lit as
    // incomplete. Such a call can reach custom elements. The Lit block
    // covers Lit elements. A Svelte component can compile to a custom
    // element through `<svelte:options>`, so imported Svelte surfaces stay
    // blocked. Such a call cannot supply props to other imported components.
    if facts
        .incomplete_frameworks
        .iter()
        .any(|framework| *framework != ComponentFramework::Lit)
    {
        if facts
            .incomplete_frameworks
            .contains(&ComponentFramework::Vue)
        {
            block_vue_dynamic_tag(index, file, blocked);
        } else {
            index.block_imported_surfaces(file, blocked);
        }
    } else if !facts.incomplete_frameworks.is_empty() {
        index.block_imported_svelte_surfaces(file, blocked);
    }
    if !facts.incomplete_frameworks.is_empty() {
        index.block_framework(ComponentFramework::Lit, blocked);
    }
}

/// Block the components that a dynamic Vue tag in `file` can render: those
/// that the file imports, and its own component, which can render itself by
/// its `name` option.
fn block_vue_dynamic_tag(
    index: &ContractIndex<'_>,
    file: FileId,
    blocked: &mut FxHashSet<ComponentId>,
) {
    index.block_imported_surfaces(file, blocked);
    blocked.extend(
        index
            .declarations
            .keys()
            .filter(|id| id.file == file)
            .cloned(),
    );
}

/// Block the components that native elements with an `is` attribute can render,
/// unless the file uses Vue 3.
fn block_vue_2_native_is(
    index: &ContractIndex<'_>,
    node: &ModuleNode,
    facts: &ComponentContractFacts,
    blocked: &mut FxHashSet<ComponentId>,
) {
    if facts.vue_2_native_is.is_empty()
        || !node
            .path
            .parent()
            .is_none_or(|dir| vue_renders_native_is(dir, index.input.root))
    {
        return;
    }
    block_vue_dynamic_tag(index, node.file_id, blocked);
    index.block_framework(ComponentFramework::Lit, blocked);
    for target in &facts.vue_2_native_is {
        if *target != ComponentReference::Unknown {
            index.block_reference(node.file_id, target, ComponentFramework::Vue, blocked);
        }
    }
}

/// Record each caller of a declared component, and block the components that
/// an unresolved tag can render.
fn collect_invocations<'a>(
    index: &ContractIndex<'a>,
    file: FileId,
    facts: &'a ComponentContractFacts,
    consumers: &mut FxHashMap<ComponentId, Vec<Consumer<'a>>>,
    blocked: &mut FxHashSet<ComponentId>,
) {
    for invocation in &facts.invocations {
        if let Some(id) = index.rendered(file, &invocation.target) {
            consumers.entry(id.clone()).or_default().push(Consumer {
                file,
                span: invocation.span_start,
                supplied: &invocation.supplied,
                properties: &invocation.supplied_properties,
                filled_slots: invocation.filled_slots.as_deref(),
                listened_events: invocation.listened_events.as_deref().filter(|_| {
                    !invocation
                        .slot_host
                        .as_ref()
                        .is_some_and(|host| index.slot_host_can_clone(file, host))
                }),
                fallthrough_root: invocation.fallthrough_root,
                unknown: invocation.unknown_props
                    || (invocation.framework != ComponentFramework::Lit
                        && index.declarations.get(&id).is_some_and(|inputs| {
                            inputs.has_framework(|declared| declared == ComponentFramework::Lit)
                        })),
            });
        } else {
            index.block_reference(file, &invocation.target, invocation.framework, blocked);
        }
    }
}

/// Block the components that a reachable module loads with `import()` or a
/// glob.
fn block_lazy_imports(index: &ContractIndex<'_>, blocked: &mut FxHashSet<ComponentId>) {
    for resolved in index.input.resolved_modules {
        if !index
            .input
            .graph
            .modules()
            .get(resolved.file_id.0 as usize)
            .is_some_and(|node| node.is_runtime_reachable())
        {
            continue;
        }
        for import in &resolved.resolved_dynamic_imports {
            if let Some(target) = import.target.internal_file_id() {
                index.surface(target, blocked);
            }
        }
        for (_, targets) in &resolved.resolved_dynamic_patterns {
            for target in targets {
                index.surface(*target, blocked);
            }
        }
    }
}

fn block_public_and_angular(index: &ContractIndex<'_>, blocked: &mut FxHashSet<ComponentId>) {
    for file in index.input.public_api_entry_points {
        index.surface(*file, blocked);
    }
    for module in index.input.modules {
        for name in module.angular_entry_component_refs() {
            blocked.extend(
                index
                    .declarations
                    .keys()
                    .filter(|id| id.name == *name)
                    .cloned(),
            );
        }
        if module.has_dynamic_component_render() {
            index.block_framework(ComponentFramework::Angular, blocked);
        }
    }
}

fn block_entry_defaults(index: &ContractIndex<'_>, blocked: &mut FxHashSet<ComponentId>) {
    for module in index.input.modules {
        if let Some(facts) = &module.component_contracts
            && index
                .input
                .graph
                .modules()
                .get(module.file_id.0 as usize)
                .is_some_and(|node| node.is_entry_point())
        {
            for export in &facts.exports {
                if export.export_name == "default"
                    && let Some(id) =
                        index.reference(module.file_id, &export.target, &mut FxHashSet::default())
                {
                    blocked.insert(id);
                }
            }
        }
    }
}

fn strip_vue_mode_suffix(stem: &str) -> &str {
    for suffix in [
        ".client", ".server", ".global", ".island", ".async", ".lazy",
    ] {
        if let Some(base) = stem.strip_suffix(suffix) {
            return base;
        }
    }
    stem
}

fn kebab_to_camel(tag: &str) -> String {
    let mut out = String::with_capacity(tag.len());
    let mut upper_next = false;
    for ch in tag.chars() {
        if ch == '-' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}
