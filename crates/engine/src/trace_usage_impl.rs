//! Per-specifier usage of a dependency (`fallow trace --dependency`).
//!
//! The walk is syntactic. It reads the import bindings, call sites and
//! binding references that extraction keeps on each `ModuleInfo`, and it
//! follows one hop from a project wrapper to the files that import the
//! wrapper. Each use that it cannot resolve to a call gets a named reason, so
//! the counts never hide a gap.

use fallow_types::sort_rows;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use fallow_types::discover::FileId;
use fallow_types::extract::{
    ExportName, ImportBindingReference, ImportBindingReferenceKind, ImportedName, ModuleInfo,
    byte_offset_to_line_col,
};
use fallow_types::trace_usage::{
    ClosureFile, ConsumerClosure, DependencyUsage, DependencyUsageQuery,
    DependencyUsageSchemaVersion, FileLevelUnresolved, SpecifierUnresolved, SpecifierUsage,
    UsageConfidence, UsageSite, UsageSiteKind, UsageSitePage, UsageWrapper, WrapperShape,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::trace_impl::relativize;
use crate::graph::{ImportedNameRef, ModuleGraph};

/// The name of a bare namespace use.
const NAMESPACE_SPECIFIER: &str = "*";
/// The name of a default import.
const DEFAULT_SPECIFIER: &str = "default";
/// The version prefix of a site cursor.
const CURSOR_PREFIX: &str = "v1.";
/// The separator between the fields of a decoded cursor.
const CURSOR_SEPARATOR: char = '\0';
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

/// Why a usage query has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageError {
    /// The cursor does not decode, or it belongs to another query.
    InvalidCursor,
}

impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidCursor => {
                f.write_str("the cursor is not valid for this query; start again without --cursor")
            }
        }
    }
}

impl std::error::Error for UsageError {}

/// Compute the usage of `package_name` across `modules`.
///
/// `imported_by` is the root-relative importer list of the dependency trace.
/// It seeds the closure and finds the files that import the package through
/// a specifier that does not name it.
///
/// # Errors
///
/// Returns [`UsageError::InvalidCursor`] when the query carries a cursor that
/// does not decode or that belongs to another query.
pub fn dependency_usage(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    root: &Path,
    package_name: &str,
    imported_by: &[PathBuf],
    query: &DependencyUsageQuery,
) -> Result<DependencyUsage, UsageError> {
    let ctx = UsageContext::new(graph, modules, root, package_name);
    let mut scan = Scan::default();
    for module in modules {
        scan.scan_module(&ctx, module);
    }
    scan.follow_wrappers(&ctx);

    let selected = selected_specifiers(&query.specifiers);
    let mut unresolved = scan.file_level_unresolved();
    unresolved.unattributed_file = imported_by
        .iter()
        .filter(|path| {
            ctx.file_id(&path_key(path))
                .is_none_or(|id| !scan.attributed_files.contains(&id))
        })
        .count();
    let specifiers = scan.specifier_usages(selected.as_deref());
    let sites = match &query.sites {
        Some(request) => Some(site_page(
            &scan.sites,
            selected.as_deref(),
            package_name,
            request.limit,
            request.cursor.as_deref(),
        )?),
        None => None,
    };
    let closure = query.closure_depth.map(|depth| {
        let seeds = closure_seeds(&ctx, &scan, imported_by, selected.as_deref());
        consumer_closure(graph, root, &seeds, depth)
    });
    Ok(DependencyUsage {
        schema_version: DependencyUsageSchemaVersion::V1,
        confidence: UsageConfidence::Syntactic,
        specifiers,
        unresolved,
        sites,
        closure,
    })
}

/// The sorted, deduplicated specifier filter, or `None` for all names.
fn selected_specifiers(specifiers: &[String]) -> Option<Vec<String>> {
    if specifiers.is_empty() {
        return None;
    }
    let mut selected = specifiers.to_vec();
    selected.sort_unstable();
    selected.dedup();
    Some(selected)
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

struct UsageContext<'a> {
    graph: &'a ModuleGraph,
    root: &'a Path,
    package_name: &'a str,
    modules_by_id: FxHashMap<FileId, &'a ModuleInfo>,
    files_by_path: FxHashMap<String, FileId>,
}

impl<'a> UsageContext<'a> {
    fn new(
        graph: &'a ModuleGraph,
        modules: &'a [ModuleInfo],
        root: &'a Path,
        package_name: &'a str,
    ) -> Self {
        let modules_by_id = modules
            .iter()
            .map(|module| (module.file_id, module))
            .collect();
        let files_by_path = graph
            .modules()
            .iter()
            .map(|node| (relativize(&node.path, root), node.file_id))
            .collect();
        Self {
            graph,
            root,
            package_name,
            modules_by_id,
            files_by_path,
        }
    }

    fn file_id(&self, path: &str) -> Option<FileId> {
        self.files_by_path.get(path).copied()
    }

    fn file_path(&self, id: FileId) -> Option<String> {
        self.graph
            .modules()
            .get(id.0 as usize)
            .map(|node| relativize(&node.path, self.root))
    }

    /// Whether an import specifier names the package, after the same `npm:`
    /// normalization that the resolver uses.
    fn names_package(&self, source: &str) -> bool {
        if let Some(rest) = source.strip_prefix("npm:") {
            return fallow_graph::resolve::extract_package_name(
                &fallow_graph::resolve::normalize_npm_specifier(rest),
            ) == self.package_name;
        }
        source.starts_with(self.package_name)
            && fallow_graph::resolve::extract_package_name(source) == self.package_name
    }
}

/// A runtime import binding of the package in one file.
#[derive(Clone)]
enum BindingName {
    /// A named or default import: the imported name.
    Named(String),
    /// A namespace import: the name comes from the first member.
    Namespace,
}

impl BindingName {
    /// The specifier and the remaining member of a use with `member_path`.
    fn split(&self, member_path: &str) -> (String, Option<String>) {
        match self {
            Self::Named(name) => (name.clone(), non_empty(member_path)),
            Self::Namespace => match member_path.split_once('.') {
                Some((first, rest)) => (first.to_owned(), non_empty(rest)),
                None if member_path.is_empty() => (NAMESPACE_SPECIFIER.to_owned(), None),
                None => (member_path.to_owned(), None),
            },
        }
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

/// What one file holds for one specifier.
#[derive(Default)]
struct FileSpecifier {
    runtime_binding: bool,
    type_binding: bool,
}

/// A wrapper found in the scan. The counts of a wrapper come from its sites.
struct Wrapper {
    file_id: FileId,
    file: String,
    export: String,
    /// The local name of the declarator in its own module.
    declared: String,
    /// Whether this entry owns the uses of the declarator in its own module.
    /// A declarator with more than one export name has one owner, so a use
    /// counts once.
    owns_module_uses: bool,
    specifier: String,
    shape: WrapperShape,
    line: u32,
}

impl Wrapper {
    fn via(&self) -> String {
        format!("{}:{}", self.file, self.export)
    }
}

/// The counts of one wrapper under one specifier.
#[derive(Default)]
struct WrapperCounts<'w> {
    wrapper: Option<&'w Wrapper>,
    calls: usize,
    files: FxHashSet<FileId>,
}

/// One site with the file that holds it.
struct RawSite {
    file_id: FileId,
    site: UsageSite,
    /// A call wrapper definition is a real call of the package export, so it
    /// counts in `call_site_count`.
    counts_as_call: bool,
}

/// A site that goes through a wrapper.
struct ViaSite<'a> {
    kind: UsageSiteKind,
    offset: u32,
    local_name: &'a str,
    member: Option<String>,
}

/// One use of a wrapper in a consumer module or in its own module.
#[derive(Clone, Copy)]
enum WrapperUse {
    /// An admitted call of the wrapper binding.
    Call,
    /// A binding reference of this kind.
    Reference(ImportBindingReferenceKind),
}

#[derive(Default)]
struct Scan {
    sites: Vec<RawSite>,
    /// Per file and specifier: the bindings that count toward `file_count`.
    file_specifiers: FxHashMap<(FileId, String), FileSpecifier>,
    /// Files and specifiers with at least one site.
    sited: FxHashSet<(FileId, String)>,
    wrappers: Vec<Wrapper>,
    /// Files with an import, re-export, dynamic import or `require` that
    /// names the package.
    attributed_files: FxHashSet<FileId>,
}

/// The fixed inputs of one module scan.
struct ModuleScan<'m> {
    module: &'m ModuleInfo,
    file: String,
    /// Runtime bindings of the package by import index.
    bindings: FxHashMap<u32, BindingName>,
    /// Import index by local binding name, for the runtime bindings.
    locals: FxHashMap<&'m str, u32>,
    /// The index of the first site of this module in `Scan::sites`.
    first_site: usize,
}

impl ModuleScan<'_> {
    fn position(&self, offset: u32) -> (u32, u32) {
        byte_offset_to_line_col(&self.module.line_offsets, offset)
    }
}

/// Fields of a site that the caller chooses.
struct SiteSpec {
    offset: u32,
    specifier: Option<String>,
    local_name: Option<String>,
    member: Option<String>,
    kind: UsageSiteKind,
    via: Option<String>,
    counts_as_call: bool,
}

impl Scan {
    fn push_site(&mut self, scan: &ModuleScan<'_>, spec: SiteSpec) {
        let (line, col) = scan.position(spec.offset);
        if let Some(specifier) = &spec.specifier {
            self.sited.insert((scan.module.file_id, specifier.clone()));
        }
        self.sites.push(RawSite {
            file_id: scan.module.file_id,
            counts_as_call: spec.counts_as_call,
            site: UsageSite {
                file: scan.file.clone(),
                line,
                col,
                specifier: spec.specifier,
                local_name: spec.local_name,
                member: spec.member,
                kind: spec.kind,
                via: spec.via,
            },
        });
    }

    fn file_level_site(&mut self, scan: &ModuleScan<'_>, offset: u32, kind: UsageSiteKind) {
        self.push_site(
            scan,
            SiteSpec {
                offset,
                specifier: None,
                local_name: None,
                member: None,
                kind,
                via: None,
                counts_as_call: false,
            },
        );
    }

    fn note_binding(&mut self, file_id: FileId, specifier: &str, type_only: bool) {
        let entry = self
            .file_specifiers
            .entry((file_id, specifier.to_owned()))
            .or_default();
        if type_only {
            entry.type_binding = true;
        } else {
            entry.runtime_binding = true;
        }
    }

    fn scan_module(&mut self, ctx: &UsageContext<'_>, module: &ModuleInfo) {
        let Some(file) = ctx.file_path(module.file_id) else {
            return;
        };
        let mut scan = ModuleScan {
            module,
            file,
            bindings: FxHashMap::default(),
            locals: FxHashMap::default(),
            first_site: self.sites.len(),
        };
        self.scan_imports(ctx, &mut scan);
        self.scan_calls(&scan);
        let first_wrapper = self.wrappers.len();
        self.scan_binding_references(&scan);
        self.scan_module_wrapper_uses(&scan, first_wrapper);
        self.scan_file_level_forms(ctx, &scan);
        self.close_namespace_bindings(&scan);
    }

    fn scan_imports(&mut self, ctx: &UsageContext<'_>, scan: &mut ModuleScan<'_>) {
        let file_id = scan.module.file_id;
        for (index, import) in scan.module.imports.iter().enumerate() {
            if !ctx.names_package(&import.source) {
                continue;
            }
            self.attributed_files.insert(file_id);
            let Ok(index) = u32::try_from(index) else {
                break;
            };
            let name = match import.imported_name() {
                ImportedName::SideEffect => {
                    self.file_level_site(scan, import.span.start, UsageSiteKind::SideEffectImport);
                    continue;
                }
                ImportedName::Named(name) => BindingName::Named(name.to_owned()),
                ImportedName::Default => BindingName::Named(DEFAULT_SPECIFIER.to_owned()),
                ImportedName::Namespace => BindingName::Namespace,
            };
            match &name {
                BindingName::Named(specifier) => {
                    let type_only = import.is_type_only
                        || is_type_position_only(scan.module, import.local_name());
                    self.note_binding(file_id, specifier, type_only);
                }
                BindingName::Namespace
                    if import.is_type_only
                        || is_type_position_only(scan.module, import.local_name()) =>
                {
                    self.note_binding(file_id, NAMESPACE_SPECIFIER, true);
                }
                BindingName::Namespace => {}
            }
            if !import.is_type_only && !import.local_name().is_empty() {
                scan.bindings.insert(index, name);
                scan.locals.insert(import.local_name(), index);
            }
        }
    }

    /// The runtime binding of a local name.
    fn binding_of<'s>(scan: &'s ModuleScan<'_>, local_name: &str) -> Option<&'s BindingName> {
        scan.locals
            .get(local_name)
            .and_then(|index| scan.bindings.get(index))
    }

    fn scan_calls(&mut self, scan: &ModuleScan<'_>) {
        let wrapper_calls = wrapper_initializer_calls(scan);
        for call in scan.module.imported_call_sites.iter() {
            let Some(binding) = Self::binding_of(scan, &call.local_name) else {
                continue;
            };
            // The wrapper definition owns this offset (precedence rule).
            if wrapper_calls.contains(&call.span_start) {
                continue;
            }
            let (specifier, member) = binding.split(&call.member_path);
            self.note_namespace_use(scan, binding, &specifier);
            self.push_site(
                scan,
                SiteSpec {
                    offset: call.span_start,
                    specifier: Some(specifier),
                    local_name: Some(call.local_name.clone()),
                    member,
                    kind: UsageSiteKind::Call,
                    via: None,
                    counts_as_call: false,
                },
            );
        }
    }

    /// A namespace member use counts the file toward the member's
    /// `file_count`.
    fn note_namespace_use(&mut self, scan: &ModuleScan<'_>, binding: &BindingName, name: &str) {
        if matches!(binding, BindingName::Namespace) {
            self.note_binding(scan.module.file_id, name, false);
        }
    }

    fn scan_binding_references(&mut self, scan: &ModuleScan<'_>) {
        for reference in direct_references(scan.module) {
            let Some(binding) = scan.bindings.get(&reference.import_index) else {
                continue;
            };
            let Some(import) = scan.module.imports.get(reference.import_index as usize) else {
                continue;
            };
            let (specifier, member) = binding.split(&reference.member_path);
            let wrapper = wrapper_shape(reference, member.as_deref()).and_then(|shape| {
                let exports = wrapper_exports(scan.module, reference);
                (!exports.is_empty()).then_some((shape, exports))
            });
            let kind = match (reference.kind, &wrapper) {
                (_, Some(_)) => UsageSiteKind::WrapperDefinition,
                // A call site covers an initializer call that is no wrapper.
                (ImportBindingReferenceKind::InitializerCall, None) => continue,
                (ImportBindingReferenceKind::ValueAlias, None) => UsageSiteKind::ValueAlias,
                (ImportBindingReferenceKind::JsxElement, None) => UsageSiteKind::JsxElement,
                (ImportBindingReferenceKind::Other | ImportBindingReferenceKind::Call, None) => {
                    UsageSiteKind::NonCallReference
                }
            };
            let counts_as_call = matches!(&wrapper, Some((WrapperShape::Call, _)));
            if let Some((shape, exports)) = wrapper {
                let (line, _) = scan.position(reference.span_start);
                let declared = reference.declared_name.as_deref().unwrap_or_default();
                for (index, export) in exports.into_iter().enumerate() {
                    self.wrappers.push(Wrapper {
                        file_id: scan.module.file_id,
                        file: scan.file.clone(),
                        export,
                        declared: declared.to_owned(),
                        owns_module_uses: index == 0,
                        specifier: specifier.clone(),
                        shape,
                        line,
                    });
                }
            }
            self.note_namespace_use(scan, binding, &specifier);
            self.push_site(
                scan,
                SiteSpec {
                    offset: reference.span_start,
                    specifier: Some(specifier),
                    local_name: Some(import.local_name().to_owned()),
                    member,
                    kind,
                    via: None,
                    counts_as_call,
                },
            );
        }
    }

    /// Count the uses of each wrapper in the module that declares it.
    fn scan_module_wrapper_uses(&mut self, scan: &ModuleScan<'_>, first_wrapper: usize) {
        let wrappers = self.wrappers.split_off(first_wrapper);
        for wrapper in wrappers.iter().filter(|wrapper| wrapper.owns_module_uses) {
            let declared = wrapper.declared.clone();
            let uses = scan
                .module
                .import_binding_references
                .iter()
                .filter(|reference| reference.through.as_deref() == Some(declared.as_str()));
            for reference in uses {
                let member = non_empty(&reference.member_path);
                let Some(kind) = via_site_kind(
                    wrapper.shape,
                    WrapperUse::Reference(reference.kind),
                    member.as_deref(),
                    exports_declared_value(scan.module, reference),
                    false,
                ) else {
                    continue;
                };
                self.push_via_site(
                    scan,
                    wrapper,
                    ViaSite {
                        kind,
                        offset: reference.span_start,
                        local_name: &declared,
                        member,
                    },
                );
            }
        }
        self.wrappers.extend(wrappers);
    }

    /// Push a site that goes through `wrapper`.
    fn push_via_site(&mut self, scan: &ModuleScan<'_>, wrapper: &Wrapper, site: ViaSite<'_>) {
        let ViaSite {
            kind,
            offset,
            local_name,
            member,
        } = site;
        // A wrapper of a whole namespace takes its specifier from the member.
        let (specifier, member) = if wrapper.specifier == NAMESPACE_SPECIFIER {
            BindingName::Namespace.split(member.as_deref().unwrap_or_default())
        } else {
            (wrapper.specifier.clone(), member)
        };
        self.push_site(
            scan,
            SiteSpec {
                offset,
                specifier: Some(specifier),
                local_name: Some(local_name.to_owned()),
                member,
                kind,
                via: Some(wrapper.via()),
                counts_as_call: false,
            },
        );
    }

    fn scan_file_level_forms(&mut self, ctx: &UsageContext<'_>, scan: &ModuleScan<'_>) {
        let file_id = scan.module.file_id;
        for re_export in &scan.module.re_exports {
            if !ctx.names_package(&re_export.source) {
                continue;
            }
            self.attributed_files.insert(file_id);
            if re_export.imported_name == NAMESPACE_SPECIFIER {
                self.file_level_site(scan, re_export.span.start, UsageSiteKind::StarReExport);
                continue;
            }
            self.note_binding(file_id, &re_export.imported_name, re_export.is_type_only);
            if re_export.is_type_only {
                continue;
            }
            self.push_site(
                scan,
                SiteSpec {
                    offset: re_export.span.start,
                    specifier: Some(re_export.imported_name.clone()),
                    local_name: Some(re_export.imported_name.clone()),
                    member: None,
                    kind: UsageSiteKind::ReExport,
                    via: None,
                    counts_as_call: false,
                },
            );
        }
        // A local loader helper expands to one `DynamicImportInfo` per call
        // site with the same non-empty `(span.start, span.end, source)`.
        // Deduplicate those expansions so one `import(...)` expression counts
        // once, while distinct spans, distinct sources on the same span, and
        // synthetic empty spans stay separate.
        let mut seen_dynamic: FxHashSet<(u32, u32, &str)> = FxHashSet::default();
        for dynamic in &scan.module.dynamic_imports {
            if dynamic.is_speculative || !ctx.names_package(&dynamic.source) {
                continue;
            }
            if dynamic.span.start < dynamic.span.end
                && !seen_dynamic.insert((
                    dynamic.span.start,
                    dynamic.span.end,
                    dynamic.source.as_str(),
                ))
            {
                continue;
            }
            self.attributed_files.insert(file_id);
            self.file_level_site(scan, dynamic.span.start, UsageSiteKind::DynamicImport);
        }
        for require in &scan.module.require_calls {
            if !ctx.names_package(&require.source) {
                continue;
            }
            self.attributed_files.insert(file_id);
            self.file_level_site(scan, require.span.start, UsageSiteKind::Require);
        }
    }

    /// A runtime namespace binding with no member use is a bare binding of
    /// `*`, so it counts toward `binding_without_site`.
    fn close_namespace_bindings(&mut self, scan: &ModuleScan<'_>) {
        let file_id = scan.module.file_id;
        for (index, binding) in &scan.bindings {
            if !matches!(binding, BindingName::Namespace) {
                continue;
            }
            let Some(import) = scan.module.imports.get(*index as usize) else {
                continue;
            };
            if is_type_position_only(scan.module, import.local_name()) {
                continue;
            }
            let used = self
                .sites
                .get(scan.first_site..)
                .unwrap_or_default()
                .iter()
                .any(|raw| raw.site.local_name.as_deref() == Some(import.local_name()));
            if !used {
                self.note_binding(file_id, NAMESPACE_SPECIFIER, false);
            }
        }
    }

    /// Follow one hop from each wrapper to the files that import it.
    fn follow_wrappers(&mut self, ctx: &UsageContext<'_>) {
        let wrappers = std::mem::take(&mut self.wrappers);
        let star_owners = star_re_export_owners(&wrappers);
        for (index, wrapper) in wrappers.iter().enumerate() {
            for (consumer_id, local_name, prefix) in wrapper_consumers(ctx.graph, wrapper) {
                let Some(consumer) = ctx.modules_by_id.get(&consumer_id) else {
                    continue;
                };
                let Some(file) = ctx.file_path(consumer_id) else {
                    continue;
                };
                let scan = ModuleScan {
                    module: consumer,
                    file,
                    bindings: FxHashMap::default(),
                    locals: FxHashMap::default(),
                    first_site: self.sites.len(),
                };
                self.scan_consumer(&scan, wrapper, &local_name, prefix.as_deref());
            }
            self.scan_barrels(ctx, wrapper, star_owners.contains(&index));
        }
        self.wrappers = wrappers;
    }

    /// A project re-export of a wrapper is one `re_export` site through the
    /// wrapper. The consumers of the barrel are not followed. An `export *`
    /// statement gives one site for each declarator, so only the entry that
    /// `owns_star` emits it.
    fn scan_barrels(&mut self, ctx: &UsageContext<'_>, wrapper: &Wrapper, owns_star: bool) {
        let mut importers: Vec<FileId> = ctx.graph.importers_of(wrapper.file_id).to_vec();
        importers.sort_unstable_by_key(|id| id.0);
        importers.dedup();
        for importer in importers {
            let (Some(node), Some(module), Some(file)) = (
                ctx.graph.module(importer),
                ctx.modules_by_id.get(&importer),
                ctx.file_path(importer),
            ) else {
                continue;
            };
            let scan = ModuleScan {
                module,
                file,
                bindings: FxHashMap::default(),
                locals: FxHashMap::default(),
                first_site: self.sites.len(),
            };
            for re_export in &node.re_exports {
                let names_wrapper = re_export.imported_name(ctx.graph) == wrapper.export
                    || (re_export.imports_star() && owns_star);
                // The graph adds re-exports with an empty span for `export *`
                // chains. Only a written re-export is a site.
                let written = !(re_export.span.start == 0 && re_export.span.end == 0);
                if re_export.source_file != wrapper.file_id
                    || re_export.is_type_only
                    || !names_wrapper
                    || !written
                {
                    continue;
                }
                self.push_site(
                    &scan,
                    SiteSpec {
                        offset: re_export.span.start,
                        specifier: Some(wrapper.specifier.clone()),
                        local_name: Some(wrapper.export.clone()),
                        member: None,
                        kind: UsageSiteKind::ReExport,
                        via: Some(wrapper.via()),
                        counts_as_call: false,
                    },
                );
            }
        }
    }

    fn scan_consumer(
        &mut self,
        scan: &ModuleScan<'_>,
        wrapper: &Wrapper,
        local_name: &str,
        prefix: Option<&str>,
    ) {
        let indexes: FxHashSet<u32> = scan
            .module
            .imports
            .iter()
            .enumerate()
            .filter(|(_, import)| import.local_name() == local_name && !import.is_type_only)
            .filter_map(|(index, _)| u32::try_from(index).ok())
            .collect();
        let references: Vec<(&ImportBindingReference, Option<String>)> =
            direct_references(scan.module)
                .filter(|reference| indexes.contains(&reference.import_index))
                .filter_map(
                    |reference| match match_member_prefix(&reference.member_path, prefix) {
                        PrefixMatch::Member(member) => Some((reference, member)),
                        PrefixMatch::Outside => None,
                    },
                )
                .collect();
        // The binding reference owns the offset of an initializer call that
        // it reports itself.
        let owned_calls: FxHashSet<u32> = references
            .iter()
            .filter(|(reference, member)| {
                reference.kind == ImportBindingReferenceKind::InitializerCall
                    && via_site_kind(
                        wrapper.shape,
                        WrapperUse::Reference(reference.kind),
                        member.as_deref(),
                        exports_declared_value(scan.module, reference),
                        true,
                    )
                    .is_some()
            })
            .map(|(reference, _)| reference.span_start)
            .collect();
        for call in scan.module.imported_call_sites.iter() {
            if call.local_name != local_name || owned_calls.contains(&call.span_start) {
                continue;
            }
            let PrefixMatch::Member(member) = match_member_prefix(&call.member_path, prefix) else {
                continue;
            };
            let Some(kind) = via_site_kind(
                wrapper.shape,
                WrapperUse::Call,
                member.as_deref(),
                false,
                true,
            ) else {
                continue;
            };
            self.push_via_site(
                scan,
                wrapper,
                ViaSite {
                    kind,
                    offset: call.span_start,
                    local_name,
                    member,
                },
            );
        }
        for (reference, member) in references {
            let Some(kind) = via_site_kind(
                wrapper.shape,
                WrapperUse::Reference(reference.kind),
                member.as_deref(),
                exports_declared_value(scan.module, reference),
                true,
            ) else {
                continue;
            };
            self.push_via_site(
                scan,
                wrapper,
                ViaSite {
                    kind,
                    offset: reference.span_start,
                    local_name,
                    member,
                },
            );
        }
    }

    /// The counts of each wrapper per specifier, built from the sites. A
    /// wrapper has an entry under its own specifier and under each specifier
    /// that a site through it carries. Thus a wrapper of a whole namespace
    /// shows under each member name that its consumers use.
    fn wrapper_counts(&self) -> FxHashMap<(&str, String), WrapperCounts<'_>> {
        let by_via: FxHashMap<String, &Wrapper> = self
            .wrappers
            .iter()
            .map(|wrapper| (wrapper.via(), wrapper))
            .collect();
        let mut counts: FxHashMap<(&str, String), WrapperCounts<'_>> = FxHashMap::default();
        for wrapper in &self.wrappers {
            counts
                .entry((wrapper.specifier.as_str(), wrapper.via()))
                .or_default()
                .wrapper = Some(wrapper);
        }
        for raw in &self.sites {
            let (Some(name), Some(via)) = (raw.site.specifier.as_deref(), &raw.site.via) else {
                continue;
            };
            let entry = counts.entry((name, via.clone())).or_default();
            entry.wrapper = by_via.get(via).copied();
            if raw.site.kind == UsageSiteKind::Call {
                entry.calls += 1;
                entry.files.insert(raw.file_id);
            }
        }
        counts
    }

    fn file_level_unresolved(&self) -> FileLevelUnresolved {
        let mut unresolved = FileLevelUnresolved::default();
        for raw in &self.sites {
            match raw.site.kind {
                UsageSiteKind::DynamicImport => unresolved.dynamic_import += 1,
                UsageSiteKind::Require => unresolved.require += 1,
                UsageSiteKind::SideEffectImport => unresolved.side_effect_import += 1,
                UsageSiteKind::StarReExport => unresolved.star_re_export += 1,
                _ => {}
            }
        }
        unresolved
    }

    fn specifier_usages(&self, selected: Option<&[String]>) -> Vec<SpecifierUsage> {
        let mut usages: FxHashMap<String, SpecifierUsage> = FxHashMap::default();
        let entry = |usages: &mut FxHashMap<String, SpecifierUsage>, name: &str| {
            if usages.contains_key(name) {
                return;
            }
            usages.insert(name.to_owned(), empty_specifier_usage(name));
        };
        if let Some(selected) = selected {
            for name in selected {
                entry(&mut usages, name);
            }
        }
        let wanted = |name: &str| selected.is_none_or(|names| names.iter().any(|n| n == name));
        for ((file_id, name), state) in &self.file_specifiers {
            if !wanted(name) {
                continue;
            }
            entry(&mut usages, name);
            let Some(usage) = usages.get_mut(name) else {
                continue;
            };
            usage.file_count += 1;
            if state.type_binding && !state.runtime_binding {
                usage.type_only_file_count += 1;
            }
            if state.runtime_binding && !self.sited.contains(&(*file_id, name.clone())) {
                usage.unresolved.binding_without_site += 1;
            }
        }
        for raw in &self.sites {
            let Some(name) = raw.site.specifier.as_deref() else {
                continue;
            };
            if !wanted(name) {
                continue;
            }
            entry(&mut usages, name);
            if let Some(usage) = usages.get_mut(name) {
                count_site(usage, raw);
            }
        }
        for ((name, _), counts) in self.wrapper_counts() {
            let (Some(usage), Some(wrapper)) = (usages.get_mut(name), counts.wrapper) else {
                continue;
            };
            usage.wrappers.push(UsageWrapper {
                file: wrapper.file.clone(),
                export: wrapper.export.clone(),
                shape: wrapper.shape,
                line: wrapper.line,
                consumer_file_count: counts.files.len(),
                call_site_count: counts.calls,
            });
        }
        let mut usages: Vec<SpecifierUsage> = usages.into_values().collect();
        for usage in &mut usages {
            sort_rows(&mut usage.wrappers, |a, b| {
                a.file.cmp(&b.file).then_with(|| a.export.cmp(&b.export))
            });
        }
        sort_rows(&mut usages, |a, b| a.name.cmp(&b.name));
        usages
    }
}

/// Whether a value import binding is read only in type positions, for example
/// `import { PayloadAction } from "pkg"` used as `action: PayloadAction<T>`.
/// TypeScript erases such a binding, so it counts as a type-only binding. A
/// binding with no reference at all (a template use in Vue, Svelte or Astro)
/// stays a runtime binding.
fn is_type_position_only(module: &ModuleInfo, local_name: &str) -> bool {
    let has = |names: &[String]| names.iter().any(|name| name == local_name);
    has(&module.type_referenced_import_bindings) && !has(&module.value_referenced_import_bindings)
}

fn empty_specifier_usage(name: &str) -> SpecifierUsage {
    SpecifierUsage {
        name: name.to_owned(),
        file_count: 0,
        type_only_file_count: 0,
        call_site_count: 0,
        unresolved: SpecifierUnresolved::default(),
        wrappers: Vec::new(),
    }
}

fn count_site(usage: &mut SpecifierUsage, raw: &RawSite) {
    let site = &raw.site;
    let unresolved = &mut usage.unresolved;
    match site.kind {
        UsageSiteKind::Call if site.via.is_none() => usage.call_site_count += 1,
        UsageSiteKind::WrapperDefinition if raw.counts_as_call => usage.call_site_count += 1,
        UsageSiteKind::ValueAlias => unresolved.value_alias += 1,
        UsageSiteKind::NonCallReference => unresolved.non_call_reference += 1,
        UsageSiteKind::JsxElement => unresolved.jsx_element += 1,
        UsageSiteKind::ReExport => unresolved.re_export += 1,
        UsageSiteKind::NestedWrapper => unresolved.nested_wrapper += 1,
        _ => {}
    }
}

/// The index of the wrapper entry that emits the site of an `export *`
/// statement, one entry for each declarator. A default export is not part of
/// `export *`, so the owner is the first entry with another export name.
fn star_re_export_owners(wrappers: &[Wrapper]) -> FxHashSet<usize> {
    let mut seen: FxHashSet<(FileId, &str)> = FxHashSet::default();
    wrappers
        .iter()
        .enumerate()
        .filter(|(_, wrapper)| wrapper.export != DEFAULT_SPECIFIER)
        .filter(|(_, wrapper)| seen.insert((wrapper.file_id, wrapper.declared.as_str())))
        .map(|(index, _)| index)
        .collect()
}

/// The start offsets of the initializer calls that define a wrapper.
fn wrapper_initializer_calls(scan: &ModuleScan<'_>) -> FxHashSet<u32> {
    direct_references(scan.module)
        .filter(|reference| {
            reference.kind == ImportBindingReferenceKind::InitializerCall
                && scan.bindings.contains_key(&reference.import_index)
                && exports_declared_value(scan.module, reference)
        })
        .map(|reference| reference.span_start)
        .collect()
}

/// The wrapper shape that a reference can define. An alias wrapper is the
/// bare binding or one static namespace member.
const fn wrapper_shape(
    reference: &ImportBindingReference,
    member: Option<&str>,
) -> Option<WrapperShape> {
    match reference.kind {
        ImportBindingReferenceKind::InitializerCall => Some(WrapperShape::Call),
        ImportBindingReferenceKind::ValueAlias if member.is_none() => Some(WrapperShape::Alias),
        _ => None,
    }
}

/// The references to an import binding itself, without the uses of a
/// wrapper in its own module.
fn direct_references(module: &ModuleInfo) -> impl Iterator<Item = &ImportBindingReference> {
    module
        .import_binding_references
        .iter()
        .filter(|reference| reference.through.is_none())
}

/// The exported names of the top-level declarator that `reference`
/// initializes, when the module exports it as a value. One declarator can
/// have more than one export name: `export { x as a, x as b }`.
fn wrapper_exports(module: &ModuleInfo, reference: &ImportBindingReference) -> Vec<String> {
    let Some(declared) = reference.declared_name.as_deref() else {
        return Vec::new();
    };
    module
        .exports
        .iter()
        .filter(|export| {
            !export.is_type_only()
                && match export.local_name() {
                    Some(local) => local == declared,
                    None => export.name.matches_str(declared),
                }
        })
        .map(|export| match &export.name {
            ExportName::Named(name) => name.clone(),
            ExportName::Default => DEFAULT_SPECIFIER.to_owned(),
        })
        .collect()
}

fn exports_declared_value(module: &ModuleInfo, reference: &ImportBindingReference) -> bool {
    !wrapper_exports(module, reference).is_empty()
}

/// The site kind of one use of a wrapper, or `None` when another record owns
/// the use.
///
/// `member` is the static member after the wrapper. A call wrapper returns a
/// value, so a use of a member of that value (`store.dispatch()`) is no call
/// of the package export. `has_call_entry` is true in a consumer module,
/// where an admitted call site records each call of the binding.
fn via_site_kind(
    shape: WrapperShape,
    wrapper_use: WrapperUse,
    member: Option<&str>,
    exported: bool,
    has_call_entry: bool,
) -> Option<UsageSiteKind> {
    let reads_result_member = shape == WrapperShape::Call && member.is_some();
    let call_kind = if reads_result_member {
        UsageSiteKind::NonCallReference
    } else {
        UsageSiteKind::Call
    };
    let kind = match wrapper_use {
        WrapperUse::Call | WrapperUse::Reference(ImportBindingReferenceKind::Call) => call_kind,
        WrapperUse::Reference(ImportBindingReferenceKind::InitializerCall) => {
            if exported && !reads_result_member {
                UsageSiteKind::NestedWrapper
            } else if has_call_entry {
                return None;
            } else {
                call_kind
            }
        }
        WrapperUse::Reference(ImportBindingReferenceKind::ValueAlias) => {
            if exported && !reads_result_member {
                UsageSiteKind::NestedWrapper
            } else {
                UsageSiteKind::ValueAlias
            }
        }
        WrapperUse::Reference(ImportBindingReferenceKind::JsxElement) => UsageSiteKind::JsxElement,
        WrapperUse::Reference(ImportBindingReferenceKind::Other) => UsageSiteKind::NonCallReference,
    };
    Some(kind)
}

/// How a member path relates to a required namespace prefix.
enum PrefixMatch {
    /// The path does not start with the prefix.
    Outside,
    /// The path starts with the prefix, with this member after it.
    Member(Option<String>),
}

/// Match a member path against the namespace prefix that names a wrapper.
fn match_member_prefix(member_path: &str, prefix: Option<&str>) -> PrefixMatch {
    let Some(prefix) = prefix else {
        return PrefixMatch::Member(non_empty(member_path));
    };
    if member_path == prefix {
        return PrefixMatch::Member(None);
    }
    member_path
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('.'))
        .map_or(PrefixMatch::Outside, |rest| {
            PrefixMatch::Member(non_empty(rest))
        })
}

/// The files that import a wrapper, with the local binding and, for a
/// namespace import, the member that names the wrapper.
fn wrapper_consumers(
    graph: &ModuleGraph,
    wrapper: &Wrapper,
) -> Vec<(FileId, String, Option<String>)> {
    let mut consumers = Vec::new();
    let mut seen: FxHashSet<(FileId, &str)> = FxHashSet::default();
    for &importer in graph.importers_of(wrapper.file_id) {
        for (target, symbols) in graph.outgoing_symbol_edges(importer) {
            if target != wrapper.file_id {
                continue;
            }
            for symbol in symbols {
                if symbol.is_type_only {
                    continue;
                }
                let prefix = match symbol.imported_name {
                    ImportedNameRef::Named(name) if name == wrapper.export => None,
                    ImportedNameRef::Default if wrapper.export == DEFAULT_SPECIFIER => None,
                    ImportedNameRef::Namespace => Some(wrapper.export.clone()),
                    _ => continue,
                };
                if seen.insert((importer, symbol.local_name)) {
                    consumers.push((importer, symbol.local_name.to_owned(), prefix));
                }
            }
        }
    }
    consumers
}

/// The sort key of a site: `file`, `line`, `col`, kind, `specifier`, `via`,
/// `local_name`, `member`. Two sites at one position can differ only in the
/// last two fields, so the key holds every field to keep pages exact.
type SiteKey<'a> = (
    &'a str,
    u32,
    u32,
    UsageSiteKind,
    &'a str,
    &'a str,
    &'a str,
    &'a str,
);

fn site_key(site: &UsageSite) -> SiteKey<'_> {
    (
        site.file.as_str(),
        site.line,
        site.col,
        site.kind,
        site.specifier.as_deref().unwrap_or(""),
        site.via.as_deref().unwrap_or(""),
        site.local_name.as_deref().unwrap_or(""),
        site.member.as_deref().unwrap_or(""),
    )
}

/// A decoded cursor: the key of the last item of the previous page plus its
/// 0-based ordinal among rows sharing the same [`SiteKey`].
struct CursorKey {
    file: String,
    line: u32,
    col: u32,
    kind: UsageSiteKind,
    specifier: String,
    via: String,
    local_name: String,
    member: String,
    occurrence: usize,
}

impl CursorKey {
    fn key(&self) -> SiteKey<'_> {
        (
            self.file.as_str(),
            self.line,
            self.col,
            self.kind,
            self.specifier.as_str(),
            self.via.as_str(),
            self.local_name.as_str(),
            self.member.as_str(),
        )
    }
}

fn site_page(
    sites: &[RawSite],
    selected: Option<&[String]>,
    package_name: &str,
    limit: u16,
    cursor: Option<&str>,
) -> Result<UsageSitePage, UsageError> {
    let hash = query_hash(package_name, selected.unwrap_or(&[]));
    let mut matching: Vec<&UsageSite> = sites
        .iter()
        .map(|raw| &raw.site)
        .filter(|site| match selected {
            None => true,
            Some(names) => site
                .specifier
                .as_deref()
                .is_some_and(|name| names.iter().any(|n| n == name)),
        })
        .collect();
    sort_rows(&mut matching, |a, b| site_key(a).cmp(&site_key(b)));
    // Pair each sorted row with its 0-based occurrence index among rows with an
    // equal `site_key` so pagination never skips distinct sites sharing a span.
    let mut indexed: Vec<(&UsageSite, usize)> = Vec::with_capacity(matching.len());
    let mut prev_key: Option<SiteKey<'_>> = None;
    let mut occurrence = 0usize;
    for site in matching {
        let key = site_key(site);
        if prev_key == Some(key) {
            occurrence += 1;
        } else {
            prev_key = Some(key);
            occurrence = 0;
        }
        indexed.push((site, occurrence));
    }
    let total = indexed.len();
    let start = match cursor {
        Some(token) => {
            let after = decode_cursor(token, hash)?;
            let after_key = (after.key(), after.occurrence);
            indexed.partition_point(|(site, occ)| (site_key(site), *occ) <= after_key)
        }
        None => 0,
    };
    let end = start.saturating_add(usize::from(limit)).min(total);
    let page_slice = indexed.get(start..end).unwrap_or_default();
    let items: Vec<UsageSite> = page_slice.iter().map(|(site, _)| (*site).clone()).collect();
    let next_cursor = (end < total)
        .then(|| {
            page_slice
                .last()
                .map(|(last, occ)| encode_cursor(hash, last, *occ))
        })
        .flatten();
    Ok(UsageSitePage {
        items,
        total,
        limit,
        next_cursor,
    })
}

/// A 64-bit FNV-1a hash of the package name and the sorted specifier filter.
fn query_hash(package_name: &str, selected: &[String]) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    };
    feed(package_name.as_bytes());
    for name in selected {
        feed(&[0]);
        feed(name.as_bytes());
    }
    hash
}

fn encode_cursor(hash: u64, site: &UsageSite, occurrence: usize) -> String {
    let payload = [
        format!("{hash:016x}"),
        site.file.clone(),
        site.line.to_string(),
        site.col.to_string(),
        site.kind.as_str().to_owned(),
        site.specifier.clone().unwrap_or_default(),
        site.via.clone().unwrap_or_default(),
        site.local_name.clone().unwrap_or_default(),
        site.member.clone().unwrap_or_default(),
        occurrence.to_string(),
    ]
    .join(&CURSOR_SEPARATOR.to_string());
    let mut token = String::with_capacity(CURSOR_PREFIX.len() + payload.len() * 2);
    token.push_str(CURSOR_PREFIX);
    for byte in payload.as_bytes() {
        let _ = write!(token, "{byte:02x}");
    }
    token
}

fn decode_cursor(token: &str, expected_hash: u64) -> Result<CursorKey, UsageError> {
    let hex = token
        .strip_prefix(CURSOR_PREFIX)
        .ok_or(UsageError::InvalidCursor)?;
    if hex.len() % 2 != 0 {
        return Err(UsageError::InvalidCursor);
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|index| {
            hex.get(index..index + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect::<Option<Vec<u8>>>()
        .ok_or(UsageError::InvalidCursor)?;
    let payload = String::from_utf8(bytes).map_err(|_| UsageError::InvalidCursor)?;
    let fields: Vec<&str> = payload.split(CURSOR_SEPARATOR).collect();
    let (hash, file, line, col, kind, specifier, via, local_name, member, occurrence) =
        match fields.as_slice() {
            [
                hash,
                file,
                line,
                col,
                kind,
                specifier,
                via,
                local_name,
                member,
                occ,
            ] => (
                *hash,
                *file,
                *line,
                *col,
                *kind,
                *specifier,
                *via,
                *local_name,
                *member,
                occ.parse().map_err(|_| UsageError::InvalidCursor)?,
            ),
            [
                hash,
                file,
                line,
                col,
                kind,
                specifier,
                via,
                local_name,
                member,
            ] => (
                *hash,
                *file,
                *line,
                *col,
                *kind,
                *specifier,
                *via,
                *local_name,
                *member,
                0,
            ),
            _ => return Err(UsageError::InvalidCursor),
        };
    if u64::from_str_radix(hash, 16).ok() != Some(expected_hash) {
        return Err(UsageError::InvalidCursor);
    }
    Ok(CursorKey {
        file: file.to_owned(),
        line: line.parse().map_err(|_| UsageError::InvalidCursor)?,
        col: col.parse().map_err(|_| UsageError::InvalidCursor)?,
        kind: site_kind_from_str(kind).ok_or(UsageError::InvalidCursor)?,
        specifier: specifier.to_owned(),
        via: via.to_owned(),
        local_name: local_name.to_owned(),
        member: member.to_owned(),
        occurrence,
    })
}

fn site_kind_from_str(value: &str) -> Option<UsageSiteKind> {
    [
        UsageSiteKind::Call,
        UsageSiteKind::WrapperDefinition,
        UsageSiteKind::ValueAlias,
        UsageSiteKind::NonCallReference,
        UsageSiteKind::JsxElement,
        UsageSiteKind::ReExport,
        UsageSiteKind::NestedWrapper,
        UsageSiteKind::DynamicImport,
        UsageSiteKind::Require,
        UsageSiteKind::SideEffectImport,
        UsageSiteKind::StarReExport,
    ]
    .into_iter()
    .find(|kind| kind.as_str() == value)
}

/// The seed files of the closure: the importers of the package, or with a
/// specifier filter, the files with a site of a selected name.
fn closure_seeds(
    ctx: &UsageContext<'_>,
    scan: &Scan,
    imported_by: &[PathBuf],
    selected: Option<&[String]>,
) -> FxHashSet<FileId> {
    match selected {
        None => imported_by
            .iter()
            .filter_map(|path| ctx.file_id(&path_key(path)))
            .collect(),
        Some(names) => scan
            .sites
            .iter()
            .filter(|raw| {
                raw.site
                    .specifier
                    .as_deref()
                    .is_some_and(|name| names.iter().any(|n| n == name))
            })
            .map(|raw| raw.file_id)
            .collect(),
    }
}

/// Walk the importers of the seeds up to `depth` edges. The seeds are not
/// listed.
fn consumer_closure(
    graph: &ModuleGraph,
    root: &Path,
    seeds: &FxHashSet<FileId>,
    depth: u32,
) -> ConsumerClosure {
    let mut visited = seeds.clone();
    let mut frontier: Vec<FileId> = seeds.iter().copied().collect();
    frontier.sort_unstable_by_key(|id| id.0);
    let mut found: Vec<(FileId, u32)> = Vec::new();
    let mut reached = 0;
    for level in 1..=depth {
        let mut next = Vec::new();
        for file in &frontier {
            for &importer in graph.importers_of(*file) {
                if visited.insert(importer) {
                    next.push(importer);
                    found.push((importer, level));
                }
            }
        }
        frontier = next;
        if frontier.is_empty() {
            break;
        }
        reached = level;
    }
    let truncated = reached == depth
        && frontier.iter().any(|file| {
            graph
                .importers_of(*file)
                .iter()
                .any(|importer| !visited.contains(importer))
        });
    let mut files: Vec<ClosureFile> = found
        .into_iter()
        .filter_map(|(id, level)| {
            graph.module(id).map(|node| ClosureFile {
                file: relativize(&node.path, root),
                depth: level,
            })
        })
        .collect();
    sort_rows(&mut files, |a, b| {
        a.depth.cmp(&b.depth).then_with(|| a.file.cmp(&b.file))
    });
    ConsumerClosure {
        depth,
        file_count: files.len(),
        files,
        truncated,
    }
}

#[cfg(test)]
#[path = "trace_usage_impl_tests.rs"]
mod tests;
