//! Proof factory provenance and explicitly configured producer ownership.

use std::path::{Path, PathBuf};

use fallow_config::{GDP_PACKAGE, RulePackRuleKind, RulePackSymbol};
use fallow_types::extract::{
    ArgAt, ArgFact, CallTarget, ImportedCallSite, ImportedName, LiteralValue, ModuleInfo,
    ReExportInfo,
};
use fallow_types::results::PolicyViolationSeverity;

use crate::discover::FileId;
use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule};
use crate::suppress::SuppressionContext;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    CompiledRule, PolicyCollectionInput, PolicyRuleKind, PolicyViolation, byte_offset_to_line_col,
    wire_severity,
};

/// A bounded DFS prevents untrusted projects from exhausting the call stack.
const MAX_PROVENANCE_DEPTH: usize = 128;

type SymbolKey = (FileId, Vec<String>);

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Origin {
    External(String, Vec<String>),
    Local(FileId, Vec<String>),
    Missing,
    Unknown,
}

impl Origin {
    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Missing, origin) | (origin, Self::Missing) => origin,
            (left, right) if left == right => left,
            _ => Self::Unknown,
        }
    }
}

/// The import and export edges that origin resolution follows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EdgeKinds {
    /// Value edges only: a type-only edge carries no runtime value.
    Values,
    /// Value and type-only edges, for the origin of a type reference.
    ValuesAndTypes,
}

impl EdgeKinds {
    /// Whether resolution follows an edge with this `is_type_only` flag.
    fn follows(self, is_type_only: bool) -> bool {
        !is_type_only || self == Self::ValuesAndTypes
    }
}

pub(super) struct ProofOrigins<'a> {
    modules: FxHashMap<FileId, &'a ResolvedModule>,
    edges: EdgeKinds,
    memo: FxHashMap<SymbolKey, Origin>,
    active: FxHashSet<SymbolKey>,
    sites: FxHashMap<SymbolKey, Origin>,
    /// The first resolved import of each specifier, by module. Built on the
    /// first lookup in a module.
    imports_by_source: FxHashMap<FileId, FxHashMap<&'a str, &'a ResolvedImport>>,
    /// The namespace that each export name forwards, by module and name.
    namespace_memo: FxHashMap<(FileId, String), NamespaceExport<'a>>,
    namespace_active: FxHashSet<(FileId, String)>,
}

/// What an export name of a module forwards, for the namespace scan of the
/// proof types.
#[derive(Clone, Copy)]
pub(super) enum NamespaceExport<'a> {
    /// The module does not export the name.
    Absent,
    /// The name forwards the namespace of the module that this specifier
    /// resolves to.
    Namespace(&'a str, &'a ResolveResult),
    /// The name is another export, or its binding is not certain.
    Other,
}

impl NamespaceExport<'_> {
    /// Join two bindings of one name. The bindings must agree, as two
    /// stars that forward different bindings of a name forward none.
    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Absent, found) | (found, Self::Absent) => found,
            (Self::Namespace(source, target), Self::Namespace(other_source, other_target))
                if same_namespace(source, target, other_source, other_target) =>
            {
                self
            }
            _ => Self::Other,
        }
    }
}

/// Whether two namespace forwards name the same module: the same project
/// file, or the same package specifier.
fn same_namespace(
    source: &str,
    target: &ResolveResult,
    other_source: &str,
    other_target: &ResolveResult,
) -> bool {
    match (target.internal_file_id(), other_target.internal_file_id()) {
        (Some(file_id), Some(other)) => file_id == other,
        (None, None) => {
            source == other_source
                && names_npm_package(source, target)
                && names_npm_package(other_source, other_target)
        }
        _ => false,
    }
}

impl<'a> ProofOrigins<'a> {
    pub(super) fn new(modules: &'a [ResolvedModule], edges: EdgeKinds) -> Self {
        Self {
            modules: modules
                .iter()
                .map(|module| (module.file_id, module))
                .collect(),
            edges,
            memo: FxHashMap::default(),
            active: FxHashSet::default(),
            sites: FxHashMap::default(),
            imports_by_source: FxHashMap::default(),
            namespace_memo: FxHashMap::default(),
            namespace_active: FxHashSet::default(),
        }
    }

    /// The first resolved import of `source` in `file_id`.
    pub(super) fn import_by_source(
        &mut self,
        file_id: FileId,
        source: &str,
    ) -> Option<&'a ResolvedImport> {
        let module = self.modules.get(&file_id).copied()?;
        self.imports_by_source
            .entry(file_id)
            .or_insert_with(|| {
                let mut index = FxHashMap::default();
                for import in &module.resolved_imports {
                    index.entry(import.info.source.as_str()).or_insert(import);
                }
                index
            })
            .get(source)
            .copied()
    }

    /// What the export `name` of `file_id` forwards when it is a namespace: a
    /// namespace re-export (`export * as N from './m'`), an exported
    /// namespace import (`import * as N from './m'; export { N }`), or a
    /// named re-export, an import or a star re-export of such an export. The
    /// resolution follows the export rules of TypeScript: a name that the
    /// module exports itself shadows each star, a star never forwards
    /// `default`, and two stars that forward different bindings of the name
    /// forward none. A star of a package or of an unresolved module can
    /// forward any name, so the name is [`NamespaceExport::Other`] then.
    pub(super) fn namespace_export(&mut self, file_id: FileId, name: &str) -> NamespaceExport<'a> {
        self.namespace_export_at(file_id, name, 0)
    }

    fn namespace_export_at(
        &mut self,
        file_id: FileId,
        name: &str,
        depth: usize,
    ) -> NamespaceExport<'a> {
        if depth > MAX_PROVENANCE_DEPTH || name == "*" {
            return NamespaceExport::Other;
        }
        let key = (file_id, name.to_owned());
        if let Some(found) = self.namespace_memo.get(&key) {
            return *found;
        }
        if !self.namespace_active.insert(key.clone()) {
            return NamespaceExport::Other;
        }
        let found = self
            .modules
            .get(&file_id)
            .copied()
            .map_or(NamespaceExport::Other, |module| {
                self.resolve_namespace_export(module, name, depth)
            });
        self.namespace_active.remove(&key);
        self.namespace_memo.insert(key, found);
        found
    }

    fn resolve_namespace_export(
        &mut self,
        module: &'a ResolvedModule,
        name: &str,
        depth: usize,
    ) -> NamespaceExport<'a> {
        let edges = self.edges;
        let mut found = NamespaceExport::Absent;
        let mut declared = false;
        for re_export in module.re_exports.iter().filter(|re_export| {
            edges.follows(re_export.info.is_type_only) && re_export.info.exported_name == name
        }) {
            declared = true;
            let next = if is_whole_module_reexport(&re_export.info) {
                NamespaceExport::Namespace(&re_export.info.source, &re_export.target)
            } else {
                self.forwarded_namespace(&re_export.target, &re_export.info.imported_name, depth)
            };
            found = found.merge(next);
        }
        for export in module
            .exports
            .iter()
            .filter(|export| edges.follows(export.is_type_only) && export.name.matches_str(name))
        {
            declared = true;
            let local = export.local_name.as_deref().unwrap_or(name);
            let next = self.imported_namespace(module, local, depth);
            found = found.merge(next);
        }
        if declared {
            return match found {
                NamespaceExport::Absent => NamespaceExport::Other,
                found => found,
            };
        }
        if name == "default" {
            return NamespaceExport::Absent;
        }
        let stars: Vec<&'a ResolveResult> = module
            .re_exports
            .iter()
            .filter(|re_export| {
                edges.follows(re_export.info.is_type_only)
                    && is_whole_module_reexport(&re_export.info)
                    && re_export.info.exported_name == "*"
            })
            .map(|re_export| &re_export.target)
            .collect();
        for target in stars {
            let next = match target.internal_file_id() {
                Some(target) => self.namespace_export_at(target, name, depth + 1),
                None => NamespaceExport::Other,
            };
            found = found.merge(next);
        }
        found
    }

    /// The namespace that the export `imported` of the module `target`
    /// forwards.
    fn forwarded_namespace(
        &mut self,
        target: &ResolveResult,
        imported: &str,
        depth: usize,
    ) -> NamespaceExport<'a> {
        target
            .internal_file_id()
            .map_or(NamespaceExport::Other, |file_id| {
                self.namespace_export_at(file_id, imported, depth + 1)
            })
    }

    /// The namespace that the binding `local` of `module` holds: a namespace
    /// import, or an import of an export that forwards a namespace. A local
    /// declaration is [`NamespaceExport::Other`].
    fn imported_namespace(
        &mut self,
        module: &'a ResolvedModule,
        local: &str,
        depth: usize,
    ) -> NamespaceExport<'a> {
        let edges = self.edges;
        let mut found = NamespaceExport::Absent;
        for import in module.resolved_imports.iter().filter(|import| {
            import.info.local_name == local && edges.follows(import.info.is_type_only)
        }) {
            let next = match &import.info.imported_name {
                ImportedName::Namespace => {
                    NamespaceExport::Namespace(&import.info.source, &import.target)
                }
                ImportedName::Named(imported) => {
                    self.forwarded_namespace(&import.target, imported, depth)
                }
                ImportedName::Default => self.forwarded_namespace(&import.target, "default", depth),
                ImportedName::SideEffect => NamespaceExport::Other,
            };
            found = found.merge(next);
        }
        match found {
            NamespaceExport::Absent => NamespaceExport::Other,
            found => found,
        }
    }

    /// The resolved module of `file_id`.
    pub(super) fn module(&self, file_id: FileId) -> Option<&'a ResolvedModule> {
        self.modules.get(&file_id).copied()
    }

    /// Every resolved module, in file order.
    pub(super) fn sorted_modules(&self) -> Vec<&'a ResolvedModule> {
        let mut modules: Vec<&'a ResolvedModule> = self.modules.values().copied().collect();
        modules.sort_unstable_by_key(|module| module.file_id.0);
        modules
    }

    pub(super) fn site_origin(&mut self, file_id: FileId, site: &ImportedCallSite) -> Origin {
        self.reference_origin(file_id, &site.local_name, &site.member_path)
    }

    /// The origin of a reference in `file_id` to the binding `local`, with a
    /// dot-separated `member_path` that can be empty.
    pub(super) fn reference_origin(
        &mut self,
        file_id: FileId,
        local: &str,
        member_path: &str,
    ) -> Origin {
        let mut path = vec![local.to_owned()];
        if !member_path.is_empty() {
            path.extend(member_path.split('.').map(str::to_owned));
        }
        let key = (file_id, path);
        if let Some(origin) = self.sites.get(&key) {
            return origin.clone();
        }
        let origin = self
            .modules
            .get(&file_id)
            .copied()
            .map_or(Origin::Unknown, |module| {
                self.local_import_origin(module, local, &key.1[1..], 0)
            });
        self.sites.insert(key, origin.clone());
        origin
    }

    /// The origin of an export of a project module, followed through re-exports.
    pub(super) fn module_export_origin(&mut self, file_id: FileId, symbol: &[String]) -> Origin {
        self.export_origin(file_id, symbol, 0)
    }

    fn local_import_origin(
        &mut self,
        module: &ResolvedModule,
        local: &str,
        member: &[String],
        depth: usize,
    ) -> Origin {
        let edges = self.edges;
        let mut imports = module.resolved_imports.iter().filter(|import| {
            import.info.local_name == local && edges.follows(import.info.is_type_only)
        });
        let Some(first) = imports.next() else {
            return Origin::Local(module.file_id, symbol_path(local, member));
        };
        let origin = self.import_origin(first, member, depth);
        // Embedded script blocks can repeat one written binding name. The merged
        // facts establish an origin only when every block resolves to it.
        for import in imports {
            if self.import_origin(import, member, depth) != origin {
                return Origin::Unknown;
            }
        }
        origin
    }

    /// The origin of `symbol` in the module that `import` resolves to, such
    /// as the target of an import type `import("./proofs").Admin`.
    pub(super) fn resolved_import_symbol_origin(
        &mut self,
        import: &ResolvedImport,
        symbol: &[String],
    ) -> Origin {
        self.target_origin(&import.info.source, &import.target, symbol, 0)
    }

    fn import_origin(
        &mut self,
        import: &ResolvedImport,
        member: &[String],
        depth: usize,
    ) -> Origin {
        let symbol = match &import.info.imported_name {
            ImportedName::Named(name) => symbol_path(name, member),
            ImportedName::Default => symbol_path("default", member),
            ImportedName::Namespace if !member.is_empty() => member.to_vec(),
            ImportedName::Namespace | ImportedName::SideEffect => return Origin::Unknown,
        };
        self.target_origin(&import.info.source, &import.target, &symbol, depth)
    }

    fn target_origin(
        &mut self,
        source: &str,
        target: &ResolveResult,
        symbol: &[String],
        depth: usize,
    ) -> Origin {
        // The `@gdp-ts/core` repository imports its own package API. This
        // keeps the origin that `gdp-proof-producer` has always matched.
        if matches!(target, ResolveResult::InternalPackageModule { package_name, .. } if source == GDP_PACKAGE && package_name == GDP_PACKAGE)
        {
            return Origin::External(source.to_owned(), symbol.to_vec());
        }
        if let Some(file_id) = target.internal_file_id() {
            return self.export_origin(file_id, symbol, depth + 1);
        }
        // External files can be path mappings or unsupported module forms,
        // so their raw written package name alone cannot prove provenance.
        if names_npm_package(source, target) {
            Origin::External(source.to_owned(), symbol.to_vec())
        } else {
            Origin::Unknown
        }
    }

    /// The origins of `symbol` in each workspace or self package module that
    /// an import or re-export of the exact `specifier` reaches. A factory
    /// named by a package that the project builds itself has these origins,
    /// because fallow traces such imports into the package source. A project
    /// file that only a tsconfig `paths` entry maps the specifier to is not
    /// a package module: another compilation can map the same name.
    pub(super) fn workspace_package_origins(
        &mut self,
        specifier: &str,
        symbol: &[String],
    ) -> Vec<Origin> {
        let mut files: Vec<FileId> = self
            .modules
            .values()
            .flat_map(|module| {
                let imports = module
                    .resolved_imports
                    .iter()
                    .map(|import| (&import.info.source, &import.target));
                let re_exports = module
                    .re_exports
                    .iter()
                    .map(|re_export| (&re_export.info.source, &re_export.target));
                imports.chain(re_exports)
            })
            .filter_map(|(source, target)| match target {
                ResolveResult::InternalPackageModule { file_id, .. } if source == specifier => {
                    Some(*file_id)
                }
                _ => None,
            })
            .collect();
        files.sort_unstable_by_key(|file_id| file_id.0);
        files.dedup();
        let mut found = Vec::new();
        for file_id in files {
            let origin = self.export_origin(file_id, symbol, 0);
            if matches!(origin, Origin::External(..) | Origin::Local(..))
                && !found.contains(&origin)
            {
                found.push(origin);
            }
        }
        found
    }

    fn export_origin(&mut self, file_id: FileId, symbol: &[String], depth: usize) -> Origin {
        if depth > MAX_PROVENANCE_DEPTH {
            return Origin::Unknown;
        }
        let key = (file_id, symbol.to_vec());
        if let Some(origin) = self.memo.get(&key) {
            return origin.clone();
        }
        if !self.active.insert(key.clone()) {
            return Origin::Unknown;
        }
        let origin = self
            .modules
            .get(&file_id)
            .copied()
            .map_or(Origin::Unknown, |module| {
                self.resolve_export(module, symbol, depth)
            });
        self.active.remove(&key);
        self.memo.insert(key, origin.clone());
        origin
    }

    fn resolve_export(
        &mut self,
        module: &ResolvedModule,
        symbol: &[String],
        depth: usize,
    ) -> Origin {
        let Some((name, member)) = symbol.split_first() else {
            return Origin::Unknown;
        };
        let edges = self.edges;
        // The existing edge shape cannot distinguish `export *` from
        // `export * as "*"`. Neither may invent a named-star object origin.
        if name == "*"
            && module.re_exports.iter().any(|edge| {
                edges.follows(edge.info.is_type_only)
                    && edge.info.exported_name == "*"
                    && is_whole_module_reexport(&edge.info)
            })
        {
            return Origin::Unknown;
        }
        let mut declared = Origin::Missing;
        let mut has_declared = false;
        for re_export in &module.re_exports {
            if !edges.follows(re_export.info.is_type_only) || re_export.info.exported_name != *name
            {
                continue;
            }
            has_declared = true;
            let imported = if is_whole_module_reexport(&re_export.info) {
                if member.is_empty() {
                    return Origin::Unknown;
                }
                member.to_vec()
            } else {
                symbol_path(&re_export.info.imported_name, member)
            };
            declared = declared.merge(self.target_origin(
                &re_export.info.source,
                &re_export.target,
                &imported,
                depth,
            ));
        }
        for export in module
            .exports
            .iter()
            .filter(|export| edges.follows(export.is_type_only) && export.name.matches_str(name))
        {
            has_declared = true;
            let local = export.local_name.as_deref().unwrap_or(name.as_str());
            // Anonymous default expressions do not name a lexically imported value.
            let origin = if name == "default" && export.local_name.is_none() {
                Origin::Local(module.file_id, symbol.to_vec())
            } else {
                self.local_import_origin(module, local, member, depth)
            };
            declared = declared.merge(origin);
        }
        if has_declared {
            return declared;
        }
        if name == "default" {
            return Origin::Missing;
        }
        module
            .re_exports
            .iter()
            .filter(|re_export| {
                edges.follows(re_export.info.is_type_only)
                    && is_whole_module_reexport(&re_export.info)
                    && re_export.info.exported_name == "*"
            })
            .fold(Origin::Missing, |origin, re_export| {
                origin.merge(self.target_origin(
                    &re_export.info.source,
                    &re_export.target,
                    symbol,
                    depth,
                ))
            })
    }
}

fn symbol_path(symbol: &str, members: &[String]) -> Vec<String> {
    std::iter::once(symbol.to_owned())
        .chain(members.iter().cloned())
        .collect()
}

/// Whether `target` is the npm package that the bare specifier `source`
/// names, also with a subpath.
pub(super) fn names_npm_package(source: &str, target: &ResolveResult) -> bool {
    matches!(target, ResolveResult::NpmPackage(package) if source
        .strip_prefix(package.as_str())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
}

/// Whole-module export declarations retain the declaration span; quoted named
/// `"*"` exports retain a narrower specifier span. Missing synthesized spans
/// cannot establish which syntax produced the edge.
pub(super) fn is_whole_module_reexport(info: &ReExportInfo) -> bool {
    info.imported_name == "*"
        && info.statement_span.start < info.statement_span.end
        && info.span == info.statement_span
}

/// One configured factory resolved to the origin that its calls must reach.
pub(super) struct FactoryTarget {
    /// The origins that a call of the factory reaches. A `package` factory
    /// has the npm package origin, plus the declaring module when the
    /// project builds the package itself. Empty when a `module` factory does
    /// not resolve to one export: the target then only names ambiguous calls
    /// for `strictProvenance`.
    origins: Vec<Origin>,
    label: String,
    /// Last segment of the export path, compared with ambiguous callees.
    last_segment: String,
}

/// The resolved factories of every proof producer rule, by compiled rule index.
pub(super) struct ProducerTargets {
    pub(super) by_rule: FxHashMap<usize, Vec<FactoryTarget>>,
    /// Modules that declare a `module` factory. Calls inside such a module are
    /// not imported calls, so the scan reads them from the call facts.
    declaring_files: FxHashSet<FileId>,
}

impl ProducerTargets {
    /// Whether `file_id` declares a `module` factory of a rule.
    pub(super) fn declares_factory(&self, file_id: FileId) -> bool {
        self.declaring_files.contains(&file_id)
    }
}

/// Resolve the factories of every proof producer rule. A `module` factory is
/// followed through re-exports, so a call that reaches the declaring module
/// through another barrel still matches.
pub(super) fn resolve_producer_targets(
    rules: &[CompiledRule<'_>],
    origins: &mut ProofOrigins<'_>,
    files_by_path: &FxHashMap<String, FileId>,
) -> ProducerTargets {
    let mut by_rule = FxHashMap::default();
    for (index, rule) in rules.iter().enumerate() {
        if !rule.rule.kind.is_proof_producer() {
            continue;
        }
        let targets: Vec<FactoryTarget> = rule
            .rule
            .proof_factories()
            .iter()
            .filter_map(|factory| resolve_factory(rule, factory, origins, files_by_path))
            .collect();
        by_rule.insert(index, targets);
    }
    let declaring_files = by_rule
        .values()
        .flatten()
        .flat_map(|target| &target.origins)
        .filter_map(|origin| match origin {
            Origin::Local(file_id, _) => Some(*file_id),
            _ => None,
        })
        .collect();
    ProducerTargets {
        by_rule,
        declaring_files,
    }
}

fn resolve_factory(
    rule: &CompiledRule<'_>,
    factory: &RulePackSymbol,
    origins: &mut ProofOrigins<'_>,
    files_by_path: &FxHashMap<String, FileId>,
) -> Option<FactoryTarget> {
    let symbol = factory.export_path();
    let found_origins = match (&factory.package, &factory.module) {
        (Some(package), _) => {
            let mut found = vec![Origin::External(package.clone(), symbol.clone())];
            // `gdp-proof-producer` keeps its findings: it matches only the
            // package origin.
            if rule.rule.kind == RulePackRuleKind::ProofProducer {
                found.extend(origins.workspace_package_origins(package, &symbol));
            }
            found
        }
        (None, Some(_)) => {
            let origin = factory
                .normalized_module()
                .and_then(|module| files_by_path.get(&module).copied())
                .map_or(Origin::Missing, |file_id| {
                    origins.module_export_origin(file_id, &symbol)
                });
            if matches!(origin, Origin::External(..) | Origin::Local(..)) {
                vec![origin]
            } else {
                tracing::warn!(
                    "rule pack '{}': rule '{}' names factory `{}`, which fallow cannot resolve to \
                     one analyzed export; the rule checks only ambiguous calls of this factory \
                     when `strictProvenance` is on",
                    rule.pack,
                    rule.rule.id,
                    factory.label()
                );
                Vec::new()
            }
        }
        (None, None) => return None,
    };
    Some(FactoryTarget {
        origins: found_origins,
        label: factory.label(),
        last_segment: symbol.last().cloned().unwrap_or_default(),
    })
}

/// A factory call with a static proof kind, kept for the duplicate check that
/// runs after every file has been scanned.
pub(super) struct KindSite {
    rule: usize,
    file_id: FileId,
    kind: String,
    label: String,
    path: PathBuf,
    relative: String,
    line: u32,
    col: u32,
    severity: Option<PolicyViolationSeverity>,
}

/// How a call site relates to the factories of one rule.
pub(super) enum SiteMatch<'t> {
    Factory(&'t FactoryTarget),
    Ambiguous,
    None,
}

fn match_site<'t>(
    targets: &'t [FactoryTarget],
    origin: &Origin,
    site: &ImportedCallSite,
) -> SiteMatch<'t> {
    if let Some(target) = targets
        .iter()
        .find(|target| target.origins.contains(origin))
    {
        return SiteMatch::Factory(target);
    }
    if *origin == Origin::Unknown {
        let written_last = site
            .member_path
            .rsplit('.')
            .next()
            .filter(|segment| !segment.is_empty())
            .unwrap_or(site.local_name.as_str());
        if targets
            .iter()
            .any(|target| target.last_segment == written_last)
        {
            return SiteMatch::Ambiguous;
        }
    }
    SiteMatch::None
}

fn written_callee(site: &ImportedCallSite) -> String {
    if site.member_path.is_empty() {
        site.local_name.clone()
    } else {
        format!("{}.{}", site.local_name, site.member_path)
    }
}

pub(super) fn output_kind(kind: RulePackRuleKind) -> PolicyRuleKind {
    if kind == RulePackRuleKind::GdpProofProducer {
        PolicyRuleKind::GdpProofProducer
    } else {
        PolicyRuleKind::ProofProducer
    }
}

fn quoted_argument(site: &ImportedCallSite) -> String {
    site.first_argument.as_ref().map_or_else(
        || "...".to_owned(),
        |kind| serde_json::Value::String(kind.clone()).to_string(),
    )
}

/// The `matched` text and default message of a call outside allowed files.
/// `target` is `None` for a call whose origin fallow cannot trace.
fn ownership_text(
    target: Option<&FactoryTarget>,
    site: &ImportedCallSite,
    allowed_files: &[String],
) -> (String, String) {
    let argument = quoted_argument(site);
    let allowed = allowed_files.join(", ");
    match target {
        Some(target) => (
            format!("{}({argument})", target.label),
            format!("Create proof {argument} only in allowed producer files: {allowed}."),
        ),
        None => (
            format!("unresolved {}({argument})", written_callee(site)),
            format!(
                "Fallow cannot trace this call to one origin. Import the proof factory \
                 directly, or call it only in allowed producer files: {allowed}."
            ),
        ),
    }
}

/// How a rule treats a call site: a traced factory call, an ambiguous call
/// that a `strictProvenance` rule reports, or `SiteMatch::None` when the rule
/// ignores the call.
pub(super) fn admitted_site<'t>(
    rule: &CompiledRule<'_>,
    targets: &'t [FactoryTarget],
    origin: &Origin,
    site: &ImportedCallSite,
) -> SiteMatch<'t> {
    let matched = match match_site(targets, origin, site) {
        SiteMatch::Ambiguous if !rule.rule.strict_provenance => return SiteMatch::None,
        matched => matched,
    };
    let kinds = &rule.rule.proof_kinds;
    let kind_admitted = kinds.is_empty()
        || site
            .first_argument
            .as_ref()
            .is_some_and(|kind| kinds.contains(kind));
    if kind_admitted {
        matched
    } else {
        SiteMatch::None
    }
}

/// The calls of the factories that a module declares itself. They are not
/// imported calls, so they come from the call facts of the module.
pub(super) fn local_factory_sites(
    module: &ModuleInfo,
    file_id: FileId,
) -> Vec<(ImportedCallSite, Origin)> {
    let Some(facts) = module.function_contracts.as_deref() else {
        return Vec::new();
    };
    facts
        .call_sites()
        .filter_map(|(target, _, site)| {
            let CallTarget::Local(index) = target else {
                return None;
            };
            let declaration = facts.declarations.get(usize::try_from(index).ok()?)?;
            let name = declaration.binding_name.to_string();
            let first_argument = match site.arg_at(0) {
                ArgAt::Fact(ArgFact::Literal(LiteralValue::String(kind))) => Some(kind.to_string()),
                _ => None,
            };
            let call = ImportedCallSite {
                local_name: name.clone(),
                member_path: String::new(),
                first_argument,
                span_start: site.span_start,
            };
            Some((call, Origin::Local(file_id, vec![name])))
        })
        .collect()
}

/// The per-file state that the producer scan shares across rules.
struct SiteScan<'s, 'i> {
    input: &'s mut PolicyCollectionInput<'i>,
    kind_sites: &'s mut Vec<KindSite>,
    relative: &'s str,
}

pub(super) fn collect_producer_violations(
    input: &mut PolicyCollectionInput<'_>,
    origins: &mut ProofOrigins<'_>,
    targets: &ProducerTargets,
    kind_sites: &mut Vec<KindSite>,
    root: &Path,
) {
    if !input
        .in_scope
        .iter()
        .any(|(index, _)| targets.by_rule.contains_key(index))
    {
        return;
    }
    let Ok(relative) = input.node.path.strip_prefix(root) else {
        return;
    };
    let relative = relative.to_string_lossy().replace('\\', "/");
    let file_id = input.node.file_id;
    let local_sites = if targets.declares_factory(file_id) {
        local_factory_sites(input.module, file_id)
    } else {
        Vec::new()
    };
    let mut sites: Vec<(&ImportedCallSite, Origin)> = input
        .module
        .imported_call_sites
        .iter()
        .map(|site| (site, origins.site_origin(file_id, site)))
        .collect();
    sites.extend(
        local_sites
            .iter()
            .map(|(site, origin)| (site, origin.clone())),
    );
    let in_scope = input.in_scope;
    let mut scan = SiteScan {
        input,
        kind_sites,
        relative: &relative,
    };
    for (site, origin) in &sites {
        if matches!(origin, Origin::Missing) {
            continue;
        }
        for (index, rule) in in_scope {
            if let Some(rule_targets) = targets.by_rule.get(index) {
                check_rule_site(&mut scan, *index, rule, rule_targets, site, origin);
            }
        }
    }
}

fn check_rule_site(
    scan: &mut SiteScan<'_, '_>,
    index: usize,
    rule: &CompiledRule<'_>,
    targets: &[FactoryTarget],
    site: &ImportedCallSite,
    origin: &Origin,
) {
    let target = match admitted_site(rule, targets, origin, site) {
        SiteMatch::Factory(target) => Some(target),
        SiteMatch::Ambiguous => None,
        SiteMatch::None => return,
    };
    let input = &mut *scan.input;
    let file_id = input.node.file_id;
    let (line, col) = byte_offset_to_line_col(input.line_offsets_by_file, file_id, site.span_start);
    let severity = wire_severity(rule.effective_severity(input.master));
    if let (Some(target), Some(kind)) = (target, &site.first_argument)
        && rule.rule.checks_unique_kinds()
    {
        scan.kind_sites.push(KindSite {
            rule: index,
            file_id,
            kind: kind.clone(),
            label: target.label.clone(),
            path: input.node.path.clone(),
            relative: scan.relative.to_owned(),
            line,
            col,
            severity,
        });
    }
    // An allowed call never reads a suppression, so a comment above it stays
    // stale for the stale-suppression check.
    if rule
        .allowed_files
        .iter()
        .any(|matcher| matcher.is_match(scan.relative))
    {
        return;
    }
    let Some(severity) = severity else {
        return;
    };
    if input
        .suppressions
        .is_policy_suppressed(file_id, line, rule.pack, &rule.rule.id)
    {
        return;
    }
    let (matched, default_message) = ownership_text(target, site, &rule.rule.allowed_files);
    input.violations.push(PolicyViolation {
        path: input.node.path.clone(),
        line,
        col,
        pack: rule.pack.to_owned(),
        rule_id: rule.rule.id.clone(),
        kind: output_kind(rule.rule.kind),
        matched,
        severity,
        message: rule.rule.message.clone().or(Some(default_message)),
    });
}

fn duplicate_message(argument: &str, others: &[String], rule: &CompiledRule<'_>) -> String {
    let mut message = format!(
        "Proof kind {argument} is also created at {}. Create each proof kind in one place.",
        others.join(", ")
    );
    if let Some(custom) = &rule.rule.message {
        message.push(' ');
        message.push_str(custom);
    }
    message
}

/// Other sites named in one duplicate message, so a kind created at many
/// sites keeps a readable message.
const MAX_LISTED_DUPLICATES: usize = 3;

/// Report every call site of a proof kind that a rule mints at two or more
/// sites. TypeScript treats two proofs or brands with the same tag as one
/// type, so a second minting site can forge the first.
pub(super) fn collect_duplicate_kind_violations(
    rules: &[CompiledRule<'_>],
    mut kind_sites: Vec<KindSite>,
    suppressions: &SuppressionContext<'_>,
    violations: &mut Vec<PolicyViolation>,
) {
    kind_sites.sort_by(|a, b| {
        (a.rule, &a.kind, &a.relative, a.line, a.col).cmp(&(
            b.rule,
            &b.kind,
            &b.relative,
            b.line,
            b.col,
        ))
    });
    for group in kind_sites.chunk_by(|a, b| a.rule == b.rule && a.kind == b.kind) {
        if group.len() < 2 {
            continue;
        }
        let rule = &rules[group[0].rule];
        let argument = serde_json::Value::String(group[0].kind.clone()).to_string();
        for site in group {
            let Some(severity) = site.severity else {
                continue;
            };
            // A suppressed site still counts for the other sites of its kind.
            if suppressions.is_policy_suppressed(site.file_id, site.line, rule.pack, &rule.rule.id)
            {
                continue;
            }
            let mut others: Vec<String> = group
                .iter()
                .filter(|other| !std::ptr::eq(*other, site))
                .take(MAX_LISTED_DUPLICATES)
                .map(|other| format!("{}:{}", other.relative, other.line))
                .collect();
            let unlisted = group.len() - 1 - others.len();
            if unlisted > 0 {
                others.push(format!(
                    "and {unlisted} more site{}",
                    if unlisted == 1 { "" } else { "s" }
                ));
            }
            violations.push(PolicyViolation {
                path: site.path.clone(),
                line: site.line,
                col: site.col,
                pack: rule.pack.to_owned(),
                rule_id: rule.rule.id.clone(),
                kind: output_kind(rule.rule.kind),
                matched: format!("duplicate {}({argument})", site.label),
                severity,
                message: Some(duplicate_message(&argument, &others, rule)),
            });
        }
    }
}
