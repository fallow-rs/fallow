//! Proof factory provenance and explicitly configured producer ownership.

use std::path::{Path, PathBuf};

use fallow_config::{RulePackRuleKind, RulePackSymbol};
use fallow_types::extract::{ImportedCallSite, ImportedName, ReExportInfo};
use fallow_types::results::PolicyViolationSeverity;

use crate::discover::FileId;
use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    CompiledRule, PolicyCollectionInput, PolicyRuleKind, PolicyViolation, byte_offset_to_line_col,
    wire_severity,
};

/// A bounded DFS prevents untrusted projects from exhausting the call stack.
const MAX_PROVENANCE_DEPTH: usize = 128;

type SymbolKey = (FileId, Vec<String>);

#[derive(Clone, PartialEq, Eq)]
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

pub(super) struct ProofOrigins<'a> {
    modules: FxHashMap<FileId, &'a ResolvedModule>,
    /// Factory packages whose own workspace package counts as the external package.
    packages: FxHashSet<String>,
    memo: FxHashMap<SymbolKey, Origin>,
    active: FxHashSet<SymbolKey>,
    sites: FxHashMap<SymbolKey, Origin>,
}

impl<'a> ProofOrigins<'a> {
    pub(super) fn new(modules: &'a [ResolvedModule], packages: FxHashSet<String>) -> Self {
        Self {
            modules: modules
                .iter()
                .map(|module| (module.file_id, module))
                .collect(),
            packages,
            memo: FxHashMap::default(),
            active: FxHashSet::default(),
            sites: FxHashMap::default(),
        }
    }

    fn site_origin(&mut self, file_id: FileId, site: &ImportedCallSite) -> Origin {
        let mut path = vec![site.local_name.clone()];
        if !site.member_path.is_empty() {
            path.extend(site.member_path.split('.').map(str::to_owned));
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
                self.local_import_origin(module, &site.local_name, &key.1[1..], 0)
            });
        self.sites.insert(key, origin.clone());
        origin
    }

    /// The origin of an export of a project module, followed through re-exports.
    fn module_export_origin(&mut self, file_id: FileId, symbol: &[String]) -> Origin {
        self.export_origin(file_id, symbol, 0)
    }

    fn local_import_origin(
        &mut self,
        module: &ResolvedModule,
        local: &str,
        member: &[String],
        depth: usize,
    ) -> Origin {
        let mut imports = module
            .resolved_imports
            .iter()
            .filter(|import| import.info.local_name == local && !import.info.is_type_only);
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
        if matches!(target, ResolveResult::InternalPackageModule { package_name, .. } if package_name == source && self.packages.contains(source))
        {
            return Origin::External(source.to_owned(), symbol.to_vec());
        }
        if let Some(file_id) = target.internal_file_id() {
            return self.export_origin(file_id, symbol, depth + 1);
        }
        match target {
            ResolveResult::NpmPackage(package)
                if source
                    .strip_prefix(package.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/')) =>
            {
                Origin::External(source.to_owned(), symbol.to_vec())
            }
            // External files can be path mappings or unsupported module forms,
            // so their raw written package name alone cannot prove provenance.
            _ => Origin::Unknown,
        }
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
        // The existing edge shape cannot distinguish `export *` from
        // `export * as "*"`. Neither may invent a named-star object origin.
        if name == "*"
            && module.re_exports.iter().any(|edge| {
                !edge.info.is_type_only
                    && edge.info.exported_name == "*"
                    && is_whole_module_reexport(&edge.info)
            })
        {
            return Origin::Unknown;
        }
        let mut declared = Origin::Missing;
        let mut has_declared = false;
        for re_export in &module.re_exports {
            if re_export.info.is_type_only || re_export.info.exported_name != *name {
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
            .filter(|export| !export.is_type_only && export.name.matches_str(name))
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
                !re_export.info.is_type_only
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

/// Whole-module export declarations retain the declaration span; quoted named
/// `"*"` exports retain a narrower specifier span. Missing synthesized spans
/// cannot establish which syntax produced the edge.
fn is_whole_module_reexport(info: &ReExportInfo) -> bool {
    info.imported_name == "*"
        && info.statement_span.start < info.statement_span.end
        && info.span == info.statement_span
}

/// One configured factory resolved to the origin that its calls must reach.
struct FactoryTarget {
    origin: Origin,
    label: String,
    /// Last segment of the export path, compared with ambiguous callees.
    last_segment: String,
}

/// The resolved factories of every proof producer rule, by compiled rule index.
pub(super) struct ProducerTargets {
    by_rule: FxHashMap<usize, Vec<FactoryTarget>>,
}

/// The packages that factories of the producer rules name.
pub(super) fn factory_packages(rules: &[CompiledRule<'_>]) -> FxHashSet<String> {
    rules
        .iter()
        .flat_map(|rule| rule.rule.proof_factories())
        .filter_map(|factory| factory.package)
        .collect()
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
        let targets = rule
            .rule
            .proof_factories()
            .iter()
            .filter_map(|factory| resolve_factory(rule, factory, origins, files_by_path))
            .collect();
        by_rule.insert(index, targets);
    }
    ProducerTargets { by_rule }
}

fn resolve_factory(
    rule: &CompiledRule<'_>,
    factory: &RulePackSymbol,
    origins: &mut ProofOrigins<'_>,
    files_by_path: &FxHashMap<String, FileId>,
) -> Option<FactoryTarget> {
    let symbol = factory.export_path();
    let origin = match (&factory.package, &factory.module) {
        (Some(package), _) => Origin::External(package.clone(), symbol.clone()),
        (None, Some(module)) => {
            let module = module.trim_start_matches("./").replace('\\', "/");
            let origin = files_by_path
                .get(&module)
                .map_or(Origin::Missing, |&file_id| {
                    origins.module_export_origin(file_id, &symbol)
                });
            if !matches!(origin, Origin::External(..) | Origin::Local(..)) {
                tracing::warn!(
                    "rule pack '{}': rule '{}' names factory `{}`, which fallow cannot resolve to \
                     one analyzed export; the rule does not check this factory",
                    rule.pack,
                    rule.rule.id,
                    factory.label()
                );
                return None;
            }
            origin
        }
        (None, None) => return None,
    };
    Some(FactoryTarget {
        origin,
        label: factory.label(),
        last_segment: symbol.last().cloned().unwrap_or_default(),
    })
}

/// A factory call with a static proof kind, kept for the duplicate check that
/// runs after every file has been scanned.
pub(super) struct KindSite {
    rule: usize,
    kind: String,
    label: String,
    path: PathBuf,
    relative: String,
    line: u32,
    col: u32,
    severity: Option<PolicyViolationSeverity>,
}

/// How a call site relates to the factories of one rule.
enum SiteMatch<'t> {
    Factory(&'t FactoryTarget),
    Ambiguous,
    None,
}

fn match_site<'t>(
    targets: &'t [FactoryTarget],
    origin: &Origin,
    site: &ImportedCallSite,
) -> SiteMatch<'t> {
    if let Some(target) = targets.iter().find(|target| target.origin == *origin) {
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

fn output_kind(kind: RulePackRuleKind) -> PolicyRuleKind {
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
    for site in input.module.imported_call_sites.iter() {
        let origin = origins.site_origin(input.node.file_id, site);
        if matches!(origin, Origin::Missing) {
            continue;
        }
        for (index, rule) in input.in_scope {
            let Some(rule_targets) = targets.by_rule.get(index) else {
                continue;
            };
            let target = match match_site(rule_targets, &origin, site) {
                SiteMatch::Factory(target) => Some(target),
                SiteMatch::Ambiguous if rule.rule.strict_provenance => None,
                SiteMatch::Ambiguous | SiteMatch::None => continue,
            };
            if !rule.rule.proof_kinds.is_empty()
                && !site
                    .first_argument
                    .as_ref()
                    .is_some_and(|kind| rule.rule.proof_kinds.contains(kind))
            {
                continue;
            }
            let (line, col) = byte_offset_to_line_col(
                input.line_offsets_by_file,
                input.node.file_id,
                site.span_start,
            );
            let severity = wire_severity(rule.effective_severity(input.master));
            let suppressed = input.suppressions.is_policy_suppressed(
                input.node.file_id,
                line,
                rule.pack,
                &rule.rule.id,
            );
            if let (Some(target), Some(kind)) = (target, &site.first_argument)
                && rule.rule.checks_unique_kinds()
            {
                kind_sites.push(KindSite {
                    rule: *index,
                    kind: kind.clone(),
                    label: target.label.clone(),
                    path: input.node.path.clone(),
                    relative: relative.clone(),
                    line,
                    col,
                    severity: severity.filter(|_| !suppressed),
                });
            }
            if rule
                .allowed_files
                .iter()
                .any(|matcher| matcher.is_match(&relative))
                || suppressed
            {
                continue;
            }
            let Some(severity) = severity else {
                continue;
            };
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
    }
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
                message: Some(format!(
                    "Proof kind {argument} is also created at {}. Create each proof kind in \
                     one place.",
                    others.join(", ")
                )),
            });
        }
    }
}
