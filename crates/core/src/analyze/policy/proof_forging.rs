//! Forged proof types of proof producer rules (`noProofForging`).
//!
//! A proof type is an export of a module in `allowedFiles`, also through
//! named, star and namespace re-exports (also of a package), or a library
//! type that the rule lists in `proofTypes`. Code outside `allowedFiles` can make a value of a proof
//! type without the check in four ways: a type assertion, a definite
//! assignment, an ambient declaration, and a module augmentation of the
//! declaring module. The extractor records the type references in those
//! positions. This pass resolves each reference through imports, re-exports
//! (also type-only ones), module-scope type aliases and import types, and
//! reports the references whose origin is a proof type of the rule or a
//! member of one, such as a type in a proof namespace.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;

use fallow_config::RulePackSymbol;
use fallow_types::extract::{ModuleInfo, ProofTypeForm, ProofTypeSite, ProofTypeTarget};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::FileId;
use crate::resolve::ResolvedImport;

use super::gdp::{Origin, ProofOrigins};
use super::{
    CompiledRule, PolicyCollectionInput, PolicyViolation, byte_offset_to_line_col, wire_severity,
};

/// The most type aliases that the resolution of one site follows in a row.
const MAX_ALIAS_DEPTH: usize = 16;

/// The most export names that the scan of the star re-exports of one
/// allowed module collects.
const MAX_STAR_NAMES: usize = 10_000;

/// The proof types of each rule that reports forged proof types.
pub(super) struct ProofTypes {
    /// Proof type origins by compiled rule index.
    by_rule: FxHashMap<usize, RuleProofTypes>,
    /// The targets of each module-scope type alias that names a type in a
    /// value position, by module and alias name.
    aliases: FxHashMap<AliasKey, Vec<ProofTypeTarget>>,
    /// The origins that each expanded alias reaches, by alias.
    alias_memo: RefCell<FxHashMap<AliasKey, Rc<[Origin]>>>,
}

struct RuleProofTypes {
    origins: FxHashSet<Origin>,
    /// The package specifiers that an allowed module forwards whole with a
    /// namespace re-export (`export * as N from 'pkg'`). Each type of such a
    /// package is a proof type.
    namespace_packages: FxHashSet<String>,
    /// The modules with a star re-export of a package (`export * from 'pkg'`)
    /// whose names an allowed module exports: the allowed module itself, or
    /// the target of a namespace re-export of it.
    package_star_hosts: Vec<FileId>,
}

impl RuleProofTypes {
    /// Whether `origin` is a proof type, or a member of one: a type in an
    /// exported proof namespace has the namespace as a path prefix.
    fn contains(&self, origin: &Origin, origins: &mut ProofOrigins<'_>) -> bool {
        if self.origins.contains(origin) {
            return true;
        }
        match origin {
            Origin::Local(file_id, path) => (1..path.len()).any(|end| {
                self.origins
                    .contains(&Origin::Local(*file_id, path[..end].to_vec()))
            }),
            Origin::External(package, path) => {
                self.namespace_packages.contains(package)
                    || (1..path.len()).any(|end| {
                        self.origins
                            .contains(&Origin::External(package.clone(), path[..end].to_vec()))
                    })
                    || self.star_forwards(package, path, origins)
            }
            Origin::Missing | Origin::Unknown => false,
        }
    }

    /// Whether a star re-export of an allowed module forwards the first name
    /// of `path` from `package`. The resolution of the name in the module
    /// must reach the package: a name that the module declares or exports
    /// itself shadows the star, a star never forwards `default`, and two
    /// stars that can forward the name make it ambiguous. Fallow does not
    /// read the export names of a package, so two package stars in one
    /// module make each name ambiguous.
    fn star_forwards(
        &self,
        package: &str,
        path: &[String],
        origins: &mut ProofOrigins<'_>,
    ) -> bool {
        let Some(name) = path.first() else {
            return false;
        };
        let symbol = std::slice::from_ref(name);
        self.package_star_hosts.iter().any(|host| {
            matches!(
                origins.module_export_origin(*host, symbol),
                Origin::External(forwarded, forwarded_path)
                    if forwarded == package && forwarded_path.as_slice() == symbol
            )
        })
    }
}

impl ProofTypes {
    pub(super) fn is_empty(&self) -> bool {
        self.by_rule.is_empty()
    }
}

/// Resolve the proof types of every rule that reports forged proof types.
pub(super) fn collect_proof_types(
    rules: &[CompiledRule<'_>],
    origins: &mut ProofOrigins<'_>,
    modules: &[ModuleInfo],
    files_by_path: &FxHashMap<String, FileId>,
) -> ProofTypes {
    let mut by_rule = FxHashMap::default();
    for (index, rule) in rules.iter().enumerate() {
        if !rule.rule.checks_proof_forging() {
            continue;
        }
        let mut types = RuleProofTypes {
            origins: FxHashSet::default(),
            namespace_packages: FxHashSet::default(),
            package_star_hosts: Vec::new(),
        };
        let mut allowed: Vec<FileId> = files_by_path
            .iter()
            .filter(|(path, _)| {
                rule.allowed_files
                    .iter()
                    .any(|matcher| matcher.is_match(path.as_str()))
            })
            .map(|(_, file_id)| *file_id)
            .collect();
        allowed.sort_unstable_by_key(|file_id| file_id.0);
        for file_id in allowed {
            let exports = proof_exports(origins, file_id);
            for (base, name) in exports.names {
                insert_known(
                    &mut types.origins,
                    origins.module_export_origin(base, &[name]),
                );
            }
            types.namespace_packages.extend(exports.namespace_packages);
            types.package_star_hosts.extend(exports.package_star_hosts);
        }
        types
            .package_star_hosts
            .sort_unstable_by_key(|file_id| file_id.0);
        types.package_star_hosts.dedup();
        for symbol in rule.rule.library_proof_types() {
            add_library_type(&mut types, &symbol, origins, files_by_path);
        }
        by_rule.insert(index, types);
    }
    let aliases = if by_rule.is_empty() {
        FxHashMap::default()
    } else {
        type_aliases(modules)
    };
    ProofTypes {
        by_rule,
        aliases,
        alias_memo: RefCell::default(),
    }
}

fn type_aliases(modules: &[ModuleInfo]) -> FxHashMap<AliasKey, Vec<ProofTypeTarget>> {
    let mut aliases = FxHashMap::default();
    for module in modules {
        let Some(facts) = module.proof_facts.as_deref() else {
            continue;
        };
        for alias in &facts.type_aliases {
            aliases
                .entry((module.file_id, alias.name.clone()))
                .or_insert_with(Vec::new)
                .extend(alias.targets.iter().cloned());
        }
    }
    aliases
}

/// The exports of an allowed module, also through re-exports.
struct ProofExports {
    /// Each export name and the module that the name resolves from.
    names: Vec<(FileId, String)>,
    /// The package specifiers that a namespace re-export forwards whole.
    namespace_packages: Vec<String>,
    /// The modules whose names include the names of a package star.
    package_star_hosts: Vec<FileId>,
}

/// The names that a module exports, also through named re-exports, through
/// the modules that its star re-exports (`export *` and `export type *`)
/// reach, and through the modules of its namespace re-exports
/// (`export * as N`), also when a named export forwards such a namespace
/// from another module. A star re-export never forwards `default`. The
/// names of a namespace re-export resolve from its target module, so
/// `N.Part` has the origin of `Part` in that module. A namespace re-export of a
/// package forwards each export of the package. A star re-export of a
/// package forwards the names that the analysis checks one by one, because
/// fallow does not read the export names of a package.
fn proof_exports(origins: &ProofOrigins<'_>, file_id: FileId) -> ProofExports {
    let mut exports = ProofExports {
        names: Vec::new(),
        namespace_packages: Vec::new(),
        package_star_hosts: Vec::new(),
    };
    let mut visited: FxHashSet<(FileId, FileId)> = FxHashSet::default();
    let mut work: Vec<ExportScan> = vec![(file_id, file_id, true)];
    while let Some((current, base, with_default)) = work.pop() {
        if !visited.insert((current, base)) || exports.names.len() > MAX_STAR_NAMES {
            continue;
        }
        let Some(module) = origins.module(current) else {
            continue;
        };
        exports.names.extend(
            module
                .exports
                .iter()
                .map(|export| export.name.to_string())
                .chain(
                    module
                        .re_exports
                        .iter()
                        .filter(|re_export| re_export.info.exported_name != "*")
                        .map(|re_export| re_export.info.exported_name.clone()),
                )
                .filter(|name| with_default || name != "default")
                .map(|name| (base, name)),
        );
        forward_named_namespaces(origins, current, with_default, &mut work, &mut exports);
        forward_whole_modules(origins, current, base, &mut work, &mut exports);
    }
    exports
        .names
        .sort_unstable_by(|a, b| (a.0.0, &a.1).cmp(&(b.0.0, &b.1)));
    exports.names.dedup();
    exports
}

/// A module to scan for proof exports, the module that its names resolve
/// from, and whether the module forwards `default`.
type ExportScan = (FileId, FileId, bool);

/// Queue the target of each namespace that a named export of `current`
/// forwards: an exported namespace import, or a named re-export of a
/// namespace re-export.
fn forward_named_namespaces(
    origins: &ProofOrigins<'_>,
    current: FileId,
    with_default: bool,
    work: &mut Vec<ExportScan>,
    exports: &mut ProofExports,
) {
    let Some(module) = origins.module(current) else {
        return;
    };
    let named = module
        .exports
        .iter()
        .map(|export| export.name.to_string())
        .chain(
            module
                .re_exports
                .iter()
                .filter(|re_export| {
                    re_export.info.exported_name != "*"
                        && !super::gdp::is_whole_module_reexport(&re_export.info)
                })
                .map(|re_export| re_export.info.exported_name.clone()),
        );
    for name in named.filter(|name| with_default || name != "default") {
        let Some((source, target)) = origins.namespace_target(current, &name) else {
            continue;
        };
        if let Some(target) = target.internal_file_id() {
            work.push((target, target, true));
        } else if super::gdp::names_npm_package(source, target) {
            exports.namespace_packages.push(source.to_owned());
        }
    }
}

/// Queue the target of each star and namespace re-export of `current`, and
/// record the packages that they forward.
fn forward_whole_modules(
    origins: &ProofOrigins<'_>,
    current: FileId,
    base: FileId,
    work: &mut Vec<ExportScan>,
    exports: &mut ProofExports,
) {
    let Some(module) = origins.module(current) else {
        return;
    };
    for re_export in module
        .re_exports
        .iter()
        .filter(|re_export| super::gdp::is_whole_module_reexport(&re_export.info))
    {
        let is_star = re_export.info.exported_name == "*";
        if let Some(target) = re_export.target.internal_file_id() {
            work.push(if is_star {
                (target, base, false)
            } else {
                (target, target, true)
            });
        } else if super::gdp::names_npm_package(&re_export.info.source, &re_export.target) {
            if is_star {
                exports.package_star_hosts.push(base);
            } else {
                exports
                    .namespace_packages
                    .push(re_export.info.source.clone());
            }
        }
    }
}

fn insert_known(set: &mut FxHashSet<Origin>, origin: Origin) {
    if matches!(origin, Origin::External(..) | Origin::Local(..)) {
        set.insert(origin);
    }
}

fn add_library_type(
    types: &mut RuleProofTypes,
    symbol: &RulePackSymbol,
    origins: &mut ProofOrigins<'_>,
    files_by_path: &FxHashMap<String, FileId>,
) {
    let path = symbol.export_path();
    if let Some(package) = &symbol.package {
        // An import of a workspace package resolves to the package source,
        // so its types have local origins.
        types
            .origins
            .extend(origins.workspace_package_origins(package, &path));
        types
            .origins
            .insert(Origin::External(package.clone(), path));
    } else if let Some(file_id) = symbol
        .normalized_module()
        .and_then(|module| files_by_path.get(&module).copied())
    {
        insert_known(
            &mut types.origins,
            origins.module_export_origin(file_id, &path),
        );
    }
}

/// Report the forged proof types in one file.
pub(super) fn collect_forging_violations(
    input: &mut PolicyCollectionInput<'_>,
    origins: &mut ProofOrigins<'_>,
    proof_types: &ProofTypes,
    files_by_path: &FxHashMap<String, FileId>,
    relative: &str,
) {
    let Some(facts) = input.module.proof_facts.as_deref() else {
        return;
    };
    if facts.type_sites.is_empty() {
        return;
    }
    let file_id = input.node.file_id;
    let site_origins: Vec<Option<Vec<Origin>>> = facts
        .type_sites
        .iter()
        .map(|site| {
            (site.form != ProofTypeForm::ModuleAugmentation)
                .then(|| proof_types.site_origins(origins, file_id, &site.target))
        })
        .collect();
    for (index, rule) in input.in_scope {
        let Some(types) = proof_types.by_rule.get(index) else {
            continue;
        };
        if rule
            .allowed_files
            .iter()
            .any(|matcher| matcher.is_match(relative))
        {
            continue;
        }
        let Some(severity) = wire_severity(rule.effective_severity(input.master)) else {
            continue;
        };
        for (site, origin) in facts.type_sites.iter().zip(&site_origins) {
            let forged = match origin {
                Some(found) => found.iter().any(|origin| types.contains(origin, origins)),
                None => augments_proof_module(input, origins, types, files_by_path, relative, site),
            };
            if !forged {
                continue;
            }
            let (line, col) =
                byte_offset_to_line_col(input.line_offsets_by_file, file_id, site.span_start);
            if input
                .suppressions
                .is_policy_suppressed(file_id, line, rule.pack, &rule.rule.id)
            {
                continue;
            }
            let name = site.written_name();
            input.violations.push(PolicyViolation {
                path: input.node.path.clone(),
                line,
                col,
                pack: rule.pack.to_owned(),
                rule_id: rule.rule.id.clone(),
                kind: super::gdp::output_kind(rule.rule.kind),
                matched: format!("forged proof {name} ({})", form_label(site.form)),
                severity,
                message: rule.rule.message.clone().or_else(|| {
                    Some(format!(
                        "Do not forge the proof type `{name}` outside the allowed producer \
                         files: {}. Get the proof from its check function.",
                        rule.rule.allowed_files.join(", ")
                    ))
                }),
            });
        }
    }
}

/// A module-scope type alias: the declaring module and the alias name.
type AliasKey = (FileId, Box<str>);

impl ProofTypes {
    /// The origin of the type that a site names, and the origins of the
    /// types that a type alias with that origin names, followed through each
    /// alias in turn.
    fn site_origins(
        &self,
        origins: &mut ProofOrigins<'_>,
        file_id: FileId,
        target: &ProofTypeTarget,
    ) -> Vec<Origin> {
        let origin = target_origin(origins, file_id, target);
        let Some(alias) = self.alias_key(&origin) else {
            return vec![origin];
        };
        let reached = self.alias_origins(origins, alias);
        let mut found = Vec::with_capacity(reached.len() + 1);
        found.push(origin);
        found.extend(reached.iter().cloned());
        found
    }

    /// The alias that `origin` names, when it is a module-scope type alias
    /// with targets in value positions.
    fn alias_key(&self, origin: &Origin) -> Option<AliasKey> {
        let Origin::Local(file_id, path) = origin else {
            return None;
        };
        let [name] = path.as_slice() else {
            return None;
        };
        let key = (*file_id, Box::<str>::from(name.as_str()));
        self.aliases.contains_key(&key).then_some(key)
    }

    /// The origins of the types that the alias `root` names, followed
    /// through each alias in turn up to [`MAX_ALIAS_DEPTH`] aliases from the
    /// site. The walk is breadth first, so it reaches each alias at its
    /// smallest depth, and the order of the members of a union does not
    /// change the result. The result does not depend on the site, so each
    /// alias expands once per run.
    fn alias_origins(&self, origins: &mut ProofOrigins<'_>, root: AliasKey) -> Rc<[Origin]> {
        if let Some(reached) = self.alias_memo.borrow().get(&root) {
            return Rc::clone(reached);
        }
        let mut seen: FxHashSet<AliasKey> = FxHashSet::default();
        seen.insert(root.clone());
        let mut queue = VecDeque::from([(root.clone(), 1)]);
        let mut reached: FxHashSet<Origin> = FxHashSet::default();
        while let Some((alias, depth)) = queue.pop_front() {
            for target in self.aliases.get(&alias).into_iter().flatten() {
                let origin = target_origin(origins, alias.0, target);
                if depth < MAX_ALIAS_DEPTH
                    && let Some(next) = self.alias_key(&origin)
                    && seen.insert(next.clone())
                {
                    queue.push_back((next, depth + 1));
                }
                reached.insert(origin);
            }
        }
        let reached: Rc<[Origin]> = reached.into_iter().collect();
        self.alias_memo
            .borrow_mut()
            .insert(root, Rc::clone(&reached));
        reached
    }
}

/// The origin of the type that `target` names in `file_id`.
fn target_origin(
    origins: &mut ProofOrigins<'_>,
    file_id: FileId,
    target: &ProofTypeTarget,
) -> Origin {
    match target {
        ProofTypeTarget::Name {
            root, member_path, ..
        } => origins.reference_origin(file_id, root, member_path),
        ProofTypeTarget::Import {
            specifier,
            member_path,
        } => {
            if member_path.is_empty() {
                return Origin::Unknown;
            }
            let symbol: Vec<String> = member_path.split('.').map(str::to_owned).collect();
            origins
                .import_by_source(file_id, specifier)
                .map_or(Origin::Unknown, |import| {
                    origins.resolved_import_symbol_origin(import, &symbol)
                })
        }
        ProofTypeTarget::Augmentation { .. } => Origin::Unknown,
    }
}

const fn form_label(form: ProofTypeForm) -> &'static str {
    match form {
        ProofTypeForm::As => "as",
        ProofTypeForm::TypeAssertion => "type assertion",
        ProofTypeForm::DefiniteAssignment => "definite assignment",
        ProofTypeForm::DeclareVariable => "declare const",
        ProofTypeForm::DeclareFunction => "declare function",
        ProofTypeForm::ModuleAugmentation => "declare module",
    }
}

/// Whether a module augmentation declares a proof type of the rule in the
/// module that it names: an interface, a type alias or a namespace whose
/// name the module exports as a proof type, or as a member of one. A
/// declaration of another name in the same module adds to a type that is
/// not a proof type, so it forges no proof.
fn augments_proof_module(
    input: &PolicyCollectionInput<'_>,
    origins: &mut ProofOrigins<'_>,
    types: &RuleProofTypes,
    files_by_path: &FxHashMap<String, FileId>,
    relative: &str,
    site: &ProofTypeSite,
) -> bool {
    let ProofTypeTarget::Augmentation {
        specifier,
        declared,
    } = &site.target
    else {
        return false;
    };
    let file = augmented_file(input, origins, files_by_path, relative, specifier);
    declared.iter().any(|name| {
        let path: Vec<String> = name.split('.').map(str::to_owned).collect();
        let origin = match file {
            Some(file_id) => origins.module_export_origin(file_id, &path),
            None => Origin::External(specifier.to_string(), path),
        };
        types.contains(&origin, origins)
    })
}

/// The project file that a module augmentation names. The resolve stage
/// resolves the augmentation specifier with the import resolver, also for a
/// path alias. An import or a re-export of the same specifier in the file
/// gives the same target. Else a relative specifier resolves against the
/// directory of the file, with the TypeScript and JavaScript extensions.
fn augmented_file(
    input: &PolicyCollectionInput<'_>,
    origins: &ProofOrigins<'_>,
    files_by_path: &FxHashMap<String, FileId>,
    relative: &str,
    specifier: &str,
) -> Option<FileId> {
    if let Some(module) = origins.module(input.node.file_id) {
        let resolved = module
            .resolved_augmentations
            .iter()
            .chain(&module.resolved_imports)
            .filter(|import: &&ResolvedImport| import.info.source == specifier)
            .map(|import| &import.target)
            .chain(
                module
                    .re_exports
                    .iter()
                    .filter(|re_export| re_export.info.source == specifier)
                    .map(|re_export| &re_export.target),
            )
            .find_map(crate::resolve::ResolveResult::internal_file_id);
        if resolved.is_some() {
            return resolved;
        }
    }
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let directory = Path::new(relative)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let joined = normalize(
        &directory
            .join(specifier)
            .to_string_lossy()
            .replace('\\', "/"),
    )?;
    let stem = ["js", "jsx", "mjs", "cjs"]
        .iter()
        .find_map(|extension| joined.strip_suffix(&format!(".{extension}")))
        .unwrap_or(&joined);
    let mut candidates = vec![joined.clone()];
    for extension in ["ts", "tsx", "mts", "cts", "d.ts", "js", "jsx", "mjs", "cjs"] {
        candidates.push(format!("{stem}.{extension}"));
        candidates.push(format!("{joined}/index.{extension}"));
    }
    candidates
        .iter()
        .find_map(|candidate| files_by_path.get(candidate).copied())
}

/// The path without `.` segments and with each `..` applied. `None` when a
/// `..` leaves the project root.
fn normalize(path: &str) -> Option<String> {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            segment => segments.push(segment),
        }
    }
    Some(segments.join("/"))
}
