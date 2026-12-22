use fallow_config::PathMatcher;
use fallow_config::{ScopedUsedClassMemberRule, UsedClassMemberRule};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::OnceCell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::discover::FileId;
use crate::extract::{MemberInfo, MemberKind, ModuleInfo};
use crate::graph::{AmbiguityParticipants, ModuleGraph};
use crate::resolve::ResolvedModule;
use crate::results::UnusedMember;
use crate::suppress::{Rule, SuppressionContext};
use fallow_types::extract::{
    PlaywrightConditionalFixtureDefinitionFact, PlaywrightFixtureAliasFact,
    PlaywrightFixtureDefinitionFact, PlaywrightFixtureTypeFact, PlaywrightFixtureUseFact,
    PlaywrightTestBindingFact, SemanticFactView, ordinary_whole_object_uses,
};

use super::{LineOffsetsMap, byte_offset_to_line_col};

mod ancestor_heritage;
mod cloudflare_runtime;
mod declaration_file;
mod entry_surface;
mod export_aliases;
mod external_override;
mod fact_index;
mod factory;
mod fluent_chain;
mod heritage;
mod ignore_decorators;
mod instance;
mod lifecycle;
mod member_probe;
mod namespace;
mod package_contracts;
mod package_declarations;
mod playwright;
mod required_members;
mod typed_property;

use ancestor_heritage::{AncestorHeritage, build_ancestor_heritage, rule_matches_class_heritage};
use lifecycle::{
    is_angular_lifecycle_method, is_react_class_static_property, is_react_lifecycle_method,
    is_runtime_protocol_method, is_thenable_class_protocol_member,
};

use cloudflare_runtime::{
    build_cloudflare_runtime_subclass_handlers, is_cloudflare_runtime_handler,
};
use export_aliases::ClassExportAliases;
use external_override::credit_external_override_members;
use factory::*;
use fluent_chain::*;
use heritage::*;
use ignore_decorators::IgnoreDecoratorSet;
use instance::*;
use member_probe::propagate_member_name_probe_accesses;
use namespace::{
    class_member_credited_by_value_use, credit_constructed_loads, credit_holder_prototype_reads,
    credit_namespace_member_uses, drop_members_of_unused_namespaces, enum_member_credited,
    namespace_member_credited,
};
use package_contracts::{PackageContract, PackageContracts};
use playwright::*;
use required_members::RequiredTypeMemberIndex;
use typed_property::*;

const NATIVE_CUSTOM_ELEMENT_LIFECYCLE_MEMBERS: &[&str] = &[
    "connectedCallback",
    "disconnectedCallback",
    "attributeChangedCallback",
    "adoptedCallback",
    "connectedMoveCallback",
    "observedAttributes",
    "formAssociated",
    "formAssociatedCallback",
    "formDisabledCallback",
    "formResetCallback",
    "formStateRestoreCallback",
];

fn is_native_custom_element_lifecycle_method(member_name: &str, super_class: Option<&str>) -> bool {
    super_class == Some("HTMLElement")
        && NATIVE_CUSTOM_ELEMENT_LIFECYCLE_MEMBERS.contains(&member_name)
}

/// Native ECMAScript `Error` constructors whose subclasses treat `name` as
/// runtime-used.
const NATIVE_ERROR_BASE_NAMES: &[&str] = &[
    "Error",
    "TypeError",
    "RangeError",
    "SyntaxError",
    "ReferenceError",
    "EvalError",
    "URIError",
    "AggregateError",
];

/// Runtime-used members on error subclasses: the `Error` instance properties
/// that runtimes read to print and inspect an error. Kept narrow so unrelated
/// members on error classes still report.
const ERROR_SUBCLASS_RUNTIME_MEMBERS: &[&str] = &["name", "message", "stack", "cause"];

fn is_native_error_base_name(name: &str) -> bool {
    NATIVE_ERROR_BASE_NAMES.contains(&name)
}

/// `name` is runtime-used when its declaring class is in the error-subclass
/// closure.
fn is_error_subclass_runtime_member(
    member_name: &str,
    export_key: &ExportKey,
    error_subclass_keys: &FxHashSet<ExportKey>,
) -> bool {
    ERROR_SUBCLASS_RUNTIME_MEMBERS.contains(&member_name)
        && error_subclass_keys.contains(export_key)
}

/// Methods OpenLayers calls by convention on an `ol/interaction/*` subclass.
///
/// `handleEvent` is the dispatcher the `Interaction` base exposes and the map
/// invokes per browser event; the `handle*Event` / `stopDown` set is the
/// `PointerInteraction` template-method protocol a drag/pointer interaction
/// overrides. None has an explicit `instance.method()` call site, so they are
/// otherwise reported as unused. Verified against the OpenLayers
/// `interaction/Interaction.js` and `interaction/Pointer.js` sources.
const OL_INTERACTION_DISPATCHED_MEMBERS: &[&str] = &[
    "handleEvent",
    "handleDownEvent",
    "handleDragEvent",
    "handleMoveEvent",
    "handleUpEvent",
    "stopDown",
];

/// A `super_class` import source naming an OpenLayers interaction base.
///
/// Matches the per-class subpath imports (`ol/interaction/Pointer`,
/// `ol/interaction/Interaction`, ...) and the barrel named import
/// (`import {Pointer} from 'ol/interaction'`). Anything else (a same-named
/// LOCAL `Pointer` class, an unrelated package) is not an OpenLayers base, so
/// its dispatched-name members still report.
fn is_ol_interaction_import_source(source: &str) -> bool {
    source == "ol/interaction" || source.starts_with("ol/interaction/")
}

/// A dispatched method is runtime-used when its declaring class is in the
/// OpenLayers-interaction-subclass closure.
fn is_ol_interaction_dispatched_member(
    member_name: &str,
    export_key: &ExportKey,
    ol_interaction_subclass_keys: &FxHashSet<ExportKey>,
) -> bool {
    OL_INTERACTION_DISPATCHED_MEMBERS.contains(&member_name)
        && ol_interaction_subclass_keys.contains(export_key)
}

/// Find unused enum and class members in exported symbols.
///
/// Collects `Identifier.member` accesses, resolves imports, and filters out
/// members that are accessed or explicitly allowlisted.
#[derive(Default)]
struct ClassMemberAllowlist<'a> {
    global: FxHashSet<&'a str>,
    global_patterns: Vec<MemberPattern<'a>>,
    scoped: FxHashMap<&'a str, Vec<&'a ScopedUsedClassMemberRule>>,
    scoped_patterns: Vec<ScopedMemberPattern<'a>>,
}

struct MemberPattern<'a> {
    raw: &'a str,
    matcher: PathMatcher,
    matched: AtomicBool,
}

struct ScopedMemberPattern<'a> {
    raw: &'a str,
    matcher: PathMatcher,
    rule: &'a ScopedUsedClassMemberRule,
    matched: AtomicBool,
}

struct MemberSkipContext<'a> {
    export_key: &'a ExportKey,
    accessed_members: &'a FxHashMap<ExportKey, FxHashSet<String>>,
    file_self_accesses: Option<&'a FxHashSet<String>>,
    ignore_decorators: &'a IgnoreDecoratorSet,
    error_subclass_keys: &'a FxHashSet<ExportKey>,
    thenable_class_keys: &'a FxHashSet<ExportKey>,
    ol_interaction_subclass_keys: &'a FxHashSet<ExportKey>,
    cloudflare_runtime_handlers: &'a FxHashMap<ExportKey, &'static [&'static str]>,
    allowlist: &'a ClassMemberAllowlist<'a>,
    semantic_framework_candidates: &'a ClassMemberAllowlist<'a>,
    super_class: Option<&'a str>,
    implemented_interfaces: &'a [String],
    /// The heritage names of the project ancestors, for the scoped
    /// `usedClassMembers` rules.
    ancestor_heritage: Option<&'a AncestorHeritage>,
    is_public_api_class_export: bool,
    /// The namespace members of this export are never reported: the export
    /// is public API of an entry point, or the file is a declaration file.
    namespace_members_exempt: bool,
    lit_active: bool,
}

impl<'a> ClassMemberAllowlist<'a> {
    fn from_rules(rules: &'a [UsedClassMemberRule]) -> Self {
        let mut allowlist = Self::default();
        for rule in rules {
            match rule {
                UsedClassMemberRule::Name(name) => {
                    allowlist.insert_global(name);
                }
                UsedClassMemberRule::Scoped(rule) => {
                    for member in &rule.members {
                        allowlist.insert_scoped(member, rule);
                    }
                }
            }
        }
        allowlist
    }

    fn insert_global(&mut self, member: &'a str) {
        if let Some(pattern) = compile_member_pattern(member) {
            self.global_patterns.push(MemberPattern {
                raw: member,
                matcher: pattern,
                matched: AtomicBool::new(false),
            });
        } else {
            self.global.insert(member);
        }
    }

    fn insert_scoped(&mut self, member: &'a str, rule: &'a ScopedUsedClassMemberRule) {
        if let Some(pattern) = compile_member_pattern(member) {
            self.scoped_patterns.push(ScopedMemberPattern {
                raw: member,
                matcher: pattern,
                rule,
                matched: AtomicBool::new(false),
            });
        } else {
            self.scoped.entry(member).or_default().push(rule);
        }
    }

    fn matches(
        &self,
        member_name: &str,
        super_class: Option<&str>,
        implemented_interfaces: &[String],
        ancestors: Option<&AncestorHeritage>,
    ) -> bool {
        self.global.contains(member_name)
            || self
                .global_patterns
                .iter()
                .any(|pattern| pattern.matches(member_name))
            || self.scoped.get(member_name).is_some_and(|rules| {
                rules.iter().any(|rule| {
                    rule_matches_class_heritage(
                        rule,
                        super_class,
                        implemented_interfaces,
                        ancestors,
                    )
                })
            })
            || self.scoped_patterns.iter().any(|pattern| {
                pattern.matches(member_name, super_class, implemented_interfaces, ancestors)
            })
    }

    fn warn_unmatched_patterns(&self) {
        for pattern in self
            .global_patterns
            .iter()
            .filter(|pattern| !pattern.matched.load(Ordering::Relaxed))
        {
            tracing::warn!(
                "usedClassMembers glob pattern '{}' did not match any class member",
                pattern.raw
            );
        }

        for pattern in self
            .scoped_patterns
            .iter()
            .filter(|pattern| !pattern.matched.load(Ordering::Relaxed))
        {
            tracing::warn!(
                "{}",
                unmatched_scoped_pattern_message(pattern.raw, pattern.rule)
            );
        }
    }
}

impl MemberPattern<'_> {
    fn matches(&self, member_name: &str) -> bool {
        let matches = self.matcher.is_match(member_name);
        if matches {
            self.matched.store(true, Ordering::Relaxed);
        }
        matches
    }
}

impl ScopedMemberPattern<'_> {
    fn matches(
        &self,
        member_name: &str,
        super_class: Option<&str>,
        implemented_interfaces: &[String],
        ancestors: Option<&AncestorHeritage>,
    ) -> bool {
        let matches = self.matcher.is_match(member_name)
            && rule_matches_class_heritage(
                self.rule,
                super_class,
                implemented_interfaces,
                ancestors,
            );
        if matches {
            self.matched.store(true, Ordering::Relaxed);
        }
        matches
    }
}

fn compile_member_pattern(member: &str) -> Option<PathMatcher> {
    if !member.contains('*') && !member.contains('?') {
        return None;
    }

    globset::Glob::new(member)
        .ok()
        .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ExportKey {
    pub(super) file_id: FileId,
    pub(super) export_name: String,
}

impl ExportKey {
    pub(super) fn new(file_id: FileId, export_name: impl Into<String>) -> Self {
        Self {
            file_id,
            export_name: export_name.into(),
        }
    }
}

fn imported_export_name(imported_name: crate::extract::ImportedName<&str>) -> Option<&str> {
    match imported_name {
        crate::extract::ImportedName::Named(name) => Some(name),
        crate::extract::ImportedName::Default => Some("default"),
        crate::extract::ImportedName::Namespace | crate::extract::ImportedName::SideEffect => None,
    }
}

fn push_local_export_key<'a>(
    local_to_export_keys: &mut FxHashMap<&'a str, Vec<ExportKey>>,
    local_name: &'a str,
    export_key: ExportKey,
) {
    let entry = local_to_export_keys.entry(local_name).or_default();
    if !entry.contains(&export_key) {
        entry.push(export_key);
    }
}

pub(super) fn build_local_to_export_keys(
    resolved: &ResolvedModule,
) -> FxHashMap<&str, Vec<ExportKey>> {
    let mut local_to_export_keys = FxHashMap::default();

    for import in resolved.all_resolved_imports() {
        let Some(imported_name) = imported_export_name(import.info.imported_name()) else {
            continue;
        };
        let Some(target_file_id) = import.target.internal_file_id() else {
            continue;
        };
        push_local_export_key(
            &mut local_to_export_keys,
            import.info.local_name(),
            ExportKey::new(target_file_id, imported_name),
        );
    }

    for export in resolved.exports.iter() {
        if let Some(local_name) = export.local_name() {
            push_local_export_key(
                &mut local_to_export_keys,
                local_name,
                ExportKey::new(resolved.file_id, export.name.to_string()),
            );
        }
    }

    local_to_export_keys
}

/// Resolve an exported name to its unique defining-site `ExportKey`.
///
/// Runtime bindings take precedence. Type resolution is used only when no
/// value binding exists, preserving interface/type member analysis without
/// allowing an ambiguous runtime binding to credit arbitrary declarations.
fn walk_re_export_origins(
    graph: &ModuleGraph,
    start_file: FileId,
    start_name: &str,
) -> Option<ExportKey> {
    use crate::graph::{EffectiveExportResolution, ExportNamespace};

    let origin = match graph.resolve_export(start_file, start_name, ExportNamespace::Value) {
        EffectiveExportResolution::Unique(binding) => graph.export_binding_origin(binding),
        EffectiveExportResolution::Missing => {
            graph.resolve_export_origin(start_file, start_name, ExportNamespace::Type)
        }
        EffectiveExportResolution::Ambiguous => return None,
    };
    origin.map(|origin| ExportKey::new(origin.file_id(), origin.export().name.to_string()))
}

/// Copy access sets from barrel `ExportKey`s to every defining-site
/// `ExportKey` reachable through re-export chains.
fn propagate_accesses_through_re_exports(
    graph: &ModuleGraph,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    let mut additions: Vec<(ExportKey, Vec<String>)> = Vec::new();
    for (key, members) in accessed_members.iter() {
        let Some(origin) = walk_re_export_origins(graph, key.file_id, &key.export_name) else {
            continue;
        };
        if origin == *key {
            continue;
        }
        additions.push((origin, members.iter().cloned().collect()));
    }
    for (origin, members) in additions {
        accessed_members.entry(origin).or_default().extend(members);
    }
}

/// Sibling of `propagate_accesses_through_re_exports` for whole-object use.
fn propagate_whole_object_through_re_exports(
    graph: &ModuleGraph,
    whole_object_used_exports: &mut FxHashSet<ExportKey>,
) {
    let mut additions: Vec<ExportKey> = Vec::new();
    for key in whole_object_used_exports.iter() {
        let Some(origin) = walk_re_export_origins(graph, key.file_id, &key.export_name) else {
            continue;
        };
        if origin != *key {
            additions.push(origin);
        }
    }
    whole_object_used_exports.extend(additions);
}

fn push_export_key(keys: &mut Vec<ExportKey>, key: ExportKey) {
    if !keys.contains(&key) {
        keys.push(key);
    }
}

pub(super) fn export_key_with_origins(graph: &ModuleGraph, key: &ExportKey) -> Vec<ExportKey> {
    let mut keys = Vec::new();
    push_export_key(&mut keys, key.clone());
    if let Some(origin) = walk_re_export_origins(graph, key.file_id, key.export_name.as_str()) {
        push_export_key(&mut keys, origin);
    }
    keys
}

pub(super) fn public_export_origin_keys(
    graph: &ModuleGraph,
    public_api_entry_points: &FxHashSet<FileId>,
) -> FxHashSet<ExportKey> {
    graph
        .public_export_origins(public_api_entry_points)
        .iter()
        .map(|origin| ExportKey::new(origin.file_id(), origin.export_name()))
        .collect()
}

fn export_has_class_members(export: &crate::graph::ExportSymbol) -> bool {
    export.members().iter().any(|member| {
        matches!(
            member.kind,
            MemberKind::ClassMethod | MemberKind::ClassProperty
        )
    })
}

fn is_entry_point_public_class_export(
    module: &crate::graph::ModuleNode,
    export: &crate::graph::ExportSymbol,
    public_class_exports: &FxHashSet<ExportKey>,
) -> bool {
    export_has_class_members(export)
        && public_class_exports.contains(&ExportKey::new(module.file_id, export.name.to_string()))
}

fn playwright_fixture_uses(resolved: &ResolvedModule) -> Vec<PlaywrightFixtureUseFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.playwright_fixture_uses()
}

fn playwright_fixture_definitions(
    resolved: &ResolvedModule,
) -> Vec<PlaywrightFixtureDefinitionFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.playwright_fixture_definitions()
}

fn playwright_conditional_fixture_definitions(
    resolved: &ResolvedModule,
) -> Vec<PlaywrightConditionalFixtureDefinitionFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.playwright_conditional_fixture_definitions()
}

fn playwright_test_bindings(resolved: &ResolvedModule) -> Vec<PlaywrightTestBindingFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.playwright_test_bindings()
}

fn playwright_fixture_aliases(resolved: &ResolvedModule) -> Vec<PlaywrightFixtureAliasFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.playwright_fixture_aliases()
}

fn playwright_fixture_types(resolved: &ResolvedModule) -> Vec<PlaywrightFixtureTypeFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.playwright_fixture_types()
}

/// Whether an export named `name` in `module` is a class carrying members, the
/// final over-credit gate for cross-module factory-fn credit. A class records
/// `ClassMethod`/`ClassProperty` members; enums, namespaces, and stores use
/// other `MemberKind`s, so a wrong resolution onto one of those credits nothing.
fn export_is_class_with_members(module: &ResolvedModule, name: &str) -> bool {
    module.exports.iter().any(|export| {
        export.name.matches_str(name)
            && export.members().iter().any(|member| {
                member.kind == MemberKind::ClassMethod || member.kind == MemberKind::ClassProperty
            })
    })
}

/// Whether `name` is a class export with own members or with a parent class.
/// A subclass without own members still has the members that it inherits, so
/// a credit on it reaches the parent class (issue #5298).
fn export_is_class_with_members_or_parent(module: &ResolvedModule, name: &str) -> bool {
    export_is_class_with_members(module, name)
        || module
            .exports
            .iter()
            .any(|export| export.name.matches_str(name) && export.super_class().is_some())
}

/// Build the set of exported class `ExportKey`s whose heritage chain reaches a
/// native JavaScript `Error` constructor.
/// Expand `keys` in place with every transitive subclass reachable through
/// `parent_to_children`.
fn propagate_to_descendants(
    keys: &mut FxHashSet<ExportKey>,
    parent_to_children: &FxHashMap<ExportKey, Vec<ExportKey>>,
) {
    if keys.is_empty() {
        return;
    }

    let mut stack: Vec<ExportKey> = keys.iter().cloned().collect();
    while let Some(parent_key) = stack.pop() {
        if let Some(children) = parent_to_children.get(&parent_key) {
            for child in children {
                if keys.insert(child.clone()) {
                    stack.push(child.clone());
                }
            }
        }
    }
}

fn build_error_subclass_export_keys(
    parent_to_children: &FxHashMap<ExportKey, Vec<ExportKey>>,
    class_heritage_by_export: &FxHashMap<ExportKey, (Option<String>, Vec<String>)>,
) -> FxHashSet<ExportKey> {
    let mut error_keys: FxHashSet<ExportKey> = class_heritage_by_export
        .iter()
        .filter(|(_, (super_class, _))| {
            super_class
                .as_deref()
                .is_some_and(is_native_error_base_name)
        })
        .map(|(key, _)| key.clone())
        .collect();

    propagate_to_descendants(&mut error_keys, parent_to_children);
    error_keys
}

/// Build the set of exported class `ExportKey`s that implement the
/// `PromiseLike` thenable protocol: classes with an instance `then` member,
/// classes whose heritage chain reaches `Promise`, and subclasses of either.
fn build_thenable_class_export_keys(
    graph: &ModuleGraph,
    parent_to_children: &FxHashMap<ExportKey, Vec<ExportKey>>,
    class_heritage_by_export: &FxHashMap<ExportKey, (Option<String>, Vec<String>)>,
) -> FxHashSet<ExportKey> {
    let mut thenable_keys: FxHashSet<ExportKey> = FxHashSet::default();

    for module in graph.modules() {
        for export in &module.exports {
            let declares_instance_then = export.members().iter().any(|member| {
                is_class_member_kind(member.kind) && !member.is_static && member.name == "then"
            });
            if declares_instance_then {
                thenable_keys.insert(ExportKey::new(module.file_id, export.name.to_string()));
            }
        }
    }

    for (key, (super_class, _)) in class_heritage_by_export {
        if super_class.as_deref() == Some("Promise") {
            thenable_keys.insert(key.clone());
        }
    }

    propagate_to_descendants(&mut thenable_keys, parent_to_children);
    thenable_keys
}

/// Cross-file member-usage detection results, split by member kind. Store
/// members (Pinia `state` / `getters` / `actions` key, or a setup-store
/// returned key) are reported separately from enum and class members because
/// they default to `warn` (open declaration set) rather than `error`.
#[expect(
    clippy::struct_field_names,
    reason = "the `_members` suffix names the member kind and reads clearly at call sites"
)]
pub struct UnusedMemberResults {
    /// Unused TypeScript enum members.
    pub enum_members: Vec<UnusedMember>,
    /// Unused class methods / properties.
    pub class_members: Vec<UnusedClassMemberCandidate>,
    /// Unused store members (Pinia stores).
    pub store_members: Vec<UnusedMember>,
    /// Unused members of exported TypeScript namespaces.
    pub namespace_members: Vec<UnusedMember>,
    /// Unused `protected` class methods / properties.
    pub protected_class_members: Vec<UnusedMember>,
}

/// A class-member candidate plus whether it only exists for semantic
/// framework-contract validation.
pub struct UnusedClassMemberCandidate {
    /// The candidate reported by the member scan.
    pub member: UnusedMember,
    /// Whether syntactic analysis would otherwise suppress this member.
    pub semantic_only: bool,
}

/// Per-run memoized lookup maps shared across every member-propagation pass.
///
/// Almost every access-propagation pass independently rebuilds the same two
/// derived structures for every module: the per-module local-name -> export-key
/// map (O(imports + exports) per module) and a `module_by_id` index over all
/// modules. Building both once per scan and threading a shared reference through
/// the passes removes the redundant constant-factor rebuilds on one of the
/// hottest analysis paths. Keys borrow from the `resolved_modules` slice (via
/// `build_local_to_export_keys`), so the struct is built where that slice
/// outlives all passes (`find_unused_members_with_public_api_entry_points` holds
/// `input` for the whole scan).
struct MemberPassIndexes<'a> {
    module_by_id: FxHashMap<FileId, &'a ResolvedModule>,
    local_keys_by_file: FxHashMap<FileId, FxHashMap<&'a str, Vec<ExportKey>>>,
    exported_object_classes_by_property: FxHashMap<(FileId, &'a str, &'a str), Vec<&'a str>>,
    /// Named types with a property map in a global declaration file, keyed
    /// by type name. See [`is_global_declaration_file`].
    global_typed_property_modules: FxHashMap<&'a str, Vec<&'a ResolvedModule>>,
    has_exported_factory_returns: bool,
    has_exported_factory_return_object_shapes: bool,
    has_instance_returning_static: bool,
    facts: fact_index::MemberFactIndex<'a>,
    empty: FxHashMap<&'a str, Vec<ExportKey>>,
}

/// A declaration file (`.d.ts`, `.d.mts`, `.d.cts`) without exports and
/// without an import declaration is a global script: each top-level type in
/// it is visible in every file without an import. `wrangler types` writes the
/// Worker `Env` in such a file. A type reference such as `import("./room")`
/// has no local name and keeps the file global.
fn is_global_declaration_file(module: &ResolvedModule) -> bool {
    let is_declaration_file = module
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            [".d.ts", ".d.mts", ".d.cts"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
        });
    is_declaration_file
        && module.exports.is_empty()
        && module.re_exports.is_empty()
        && module
            .resolved_imports
            .iter()
            .all(|import| import.info.local_name().is_empty())
}

impl<'a> MemberPassIndexes<'a> {
    /// Build the local-export-key map in parallel with the single-pass module
    /// and fact index scan, keeping borrow lifetimes simple across all passes.
    fn build(resolved_modules: &'a [ResolvedModule]) -> Self {
        let (
            local_keys_by_file,
            (
                module_by_id,
                exported_object_classes_by_property,
                global_typed_property_modules,
                has_exported_factory_returns,
                has_exported_factory_return_object_shapes,
                has_instance_returning_static,
                facts,
            ),
        ) = rayon::join(
            || {
                resolved_modules
                    .par_iter()
                    .map(|module| (module.file_id, build_local_to_export_keys(module)))
                    .collect::<FxHashMap<_, _>>()
            },
            || {
                let mut module_by_id: FxHashMap<FileId, &'a ResolvedModule> =
                    FxHashMap::with_capacity_and_hasher(
                        resolved_modules.len(),
                        rustc_hash::FxBuildHasher,
                    );
                let mut exported_object_classes_by_property = FxHashMap::default();
                let mut global_typed_property_modules: FxHashMap<&'a str, Vec<&'a ResolvedModule>> =
                    FxHashMap::default();
                let mut has_exported_factory_returns = false;
                let mut has_exported_factory_return_object_shapes = false;
                let mut has_instance_returning_static = false;
                let mut facts = fact_index::MemberFactIndex::default();
                for module in resolved_modules {
                    module_by_id.insert(module.file_id, module);
                    has_exported_factory_returns |= !module.exported_factory_returns.is_empty();
                    has_exported_factory_return_object_shapes |=
                        !module.exported_factory_return_object_shapes.is_empty();
                    if !has_instance_returning_static {
                        has_instance_returning_static = module.exports.iter().any(|export| {
                            export.members().iter().any(|member| {
                                member.is_instance_returning_static
                                    && member.kind == MemberKind::ClassMethod
                            })
                        });
                    }
                    if is_global_declaration_file(module) {
                        let mut type_names: Vec<&str> = module
                            .type_member_types
                            .iter()
                            .map(|entry| entry.type_name.as_str())
                            .collect();
                        type_names.dedup();
                        for type_name in type_names {
                            global_typed_property_modules
                                .entry(type_name)
                                .or_default()
                                .push(module);
                        }
                    }
                    facts.push_module(module, |property| {
                        exported_object_classes_by_property
                            .entry((
                                module.file_id,
                                property.export_name.as_str(),
                                property.property_path.as_str(),
                            ))
                            .or_insert_with(Vec::new)
                            .push(property.class_local_name.as_str());
                    });
                }
                (
                    module_by_id,
                    exported_object_classes_by_property,
                    global_typed_property_modules,
                    has_exported_factory_returns,
                    has_exported_factory_return_object_shapes,
                    has_instance_returning_static,
                    facts,
                )
            },
        );
        Self {
            module_by_id,
            local_keys_by_file,
            exported_object_classes_by_property,
            global_typed_property_modules,
            has_exported_factory_returns,
            has_exported_factory_return_object_shapes,
            has_instance_returning_static,
            facts,
            empty: FxHashMap::default(),
        }
    }

    /// The local-name -> export-key map for `file_id`, built once in `build`.
    /// Every module in `resolved_modules` is present; a `file_id` outside the
    /// slice (never reached by the passes, which only look up resolved modules)
    /// returns a shared empty map so callers stay branchless.
    fn local_keys(&self, file_id: FileId) -> &FxHashMap<&'a str, Vec<ExportKey>> {
        self.local_keys_by_file.get(&file_id).unwrap_or(&self.empty)
    }
}

#[derive(Clone, Copy)]
pub(super) struct UnusedMemberScanInput<'a> {
    pub(super) root: &'a Path,
    pub(super) graph: &'a ModuleGraph,
    pub(super) resolved_modules: &'a [ResolvedModule],
    pub(super) modules: &'a [ModuleInfo],
    pub(super) suppressions: &'a SuppressionContext<'a>,
    pub(super) line_offsets_by_file: &'a LineOffsetsMap<'a>,
    pub(super) user_class_member_allowlist: &'a [UsedClassMemberRule],
    /// Plugin rules withheld from syntactic suppression so the semantic pass
    /// can validate exact framework package provenance.
    pub(super) semantic_framework_candidates: &'a [UsedClassMemberRule],
    pub(super) ignore_decorators: &'a [String],
    pub(super) public_api_entry_points: &'a FxHashSet<FileId>,
    /// The config that gives `includeEntryExports` for each path. `None`
    /// means that the option is off everywhere.
    pub(super) entry_exports_config: Option<&'a fallow_config::ResolvedConfig>,
    /// Whether a Lit dependency is declared. When true, a `@state()`-decorated
    /// member on a direct `LitElement` / `ReactiveElement` subclass is made
    /// CHECKABLE (a never-read `@state` is dead internal reactive state). Other
    /// decorated members, and `@property` (the public attribute API), stay
    /// skipped.
    pub(super) lit_active: bool,
    /// Whether to warn about `usedClassMembers` and `ignoreDecorators` entries
    /// that match nothing. A second scan of the same run sets it to `false`,
    /// so each warning appears once.
    pub(super) report_unmatched_patterns: bool,
}

struct PreparedMemberScan<'a> {
    ambiguity: AmbiguityParticipants,
    class_aliases: ClassExportAliases,
    heritage_context: MemberHeritageContext<'a>,
    accessed_members: FxHashMap<ExportKey, FxHashSet<String>>,
    self_accessed_members: FxHashMap<FileId, FxHashSet<String>>,
    whole_object_used_exports: FxHashSet<ExportKey>,
    public_class_exports: FxHashSet<ExportKey>,
    /// The declarations whose enum members are public API: those that a
    /// public package entry publishes, without the entries whose exports need
    /// a consumer in the project. `None` means `public_class_exports`.
    public_enums: Option<FxHashSet<ExportKey>>,
    error_subclass_keys: FxHashSet<ExportKey>,
    thenable_class_keys: FxHashSet<ExportKey>,
    ol_interaction_subclass_keys: FxHashSet<ExportKey>,
    cloudflare_runtime_handlers: FxHashMap<ExportKey, &'static [&'static str]>,
    ancestor_heritage: FxHashMap<ExportKey, AncestorHeritage>,
    package_contracts: PackageContracts<'a>,
}

type MemberScanBuckets = (
    Vec<UnusedMember>,
    Vec<UnusedClassMemberCandidate>,
    Vec<UnusedMember>,
    Vec<UnusedMember>,
    Vec<UnusedMember>,
);

struct MemberReportContext<'a, 'scan> {
    input: UnusedMemberScanInput<'a>,
    allowlist: &'scan ClassMemberAllowlist<'a>,
    semantic_framework_candidates: &'scan ClassMemberAllowlist<'a>,
    ignore_decorators: &'scan IgnoreDecoratorSet,
    prepared: &'scan PreparedMemberScan<'a>,
}

pub(super) fn find_unused_members_with_public_api_entry_points(
    input: UnusedMemberScanInput<'_>,
) -> UnusedMemberResults {
    let mut unused_enum_members = Vec::new();
    let mut unused_class_members = Vec::new();
    let mut unused_store_members = Vec::new();
    let mut unused_namespace_members = Vec::new();
    let mut unused_protected_class_members = Vec::new();
    let allowlist = ClassMemberAllowlist::from_rules(input.user_class_member_allowlist);
    let semantic_framework_candidates =
        ClassMemberAllowlist::from_rules(input.semantic_framework_candidates);
    let ignore_decorators = IgnoreDecoratorSet::from_config(input.ignore_decorators);

    record_seen_ignore_decorators(input.graph, &ignore_decorators);

    let prepared = prepare_member_scan(input);
    let member_results = MemberReportContext {
        input,
        allowlist: &allowlist,
        semantic_framework_candidates: &semantic_framework_candidates,
        ignore_decorators: &ignore_decorators,
        prepared: &prepared,
    }
    .collect();

    for (enum_members, class_members, store_members, namespace_members, protected_members) in
        member_results
    {
        unused_enum_members.extend(enum_members);
        unused_class_members.extend(class_members);
        unused_store_members.extend(store_members);
        unused_namespace_members.extend(namespace_members);
        unused_protected_class_members.extend(protected_members);
    }

    if input.report_unmatched_patterns {
        allowlist.warn_unmatched_patterns();
        ignore_decorators.warn_unmatched();
    }

    UnusedMemberResults {
        enum_members: unused_enum_members,
        class_members: unused_class_members,
        store_members: unused_store_members,
        namespace_members: drop_members_of_unused_namespaces(unused_namespace_members),
        protected_class_members: unused_protected_class_members,
    }
}

impl MemberReportContext<'_, '_> {
    fn collect(&self) -> Vec<MemberScanBuckets> {
        self.input
            .graph
            .modules()
            .par_iter()
            .map(|module| self.collect_module(module))
            .collect()
    }

    fn collect_module(&self, module: &crate::graph::ModuleNode) -> MemberScanBuckets {
        let mut buckets = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        if !module.is_reachable() {
            return buckets;
        }

        // Only the store members of such an entry file are checked.
        let store_only_scan =
            entry_surface::exposes_entry_members(module, self.input.entry_exports_config);
        for export in &module.exports {
            self.collect_export(module, export, store_only_scan, &mut buckets);
        }
        buckets
    }

    fn collect_export(
        &self,
        module: &crate::graph::ModuleNode,
        export: &crate::graph::ExportSymbol,
        store_only_scan: bool,
        buckets: &mut MemberScanBuckets,
    ) {
        let export_name = export.name.to_string();
        if self.export_member_scan_skipped(module, export, &export_name, store_only_scan) {
            return;
        }

        let export_key = ExportKey::new(module.file_id, export_name.clone());
        if self.reported_under_other_alias(module, &export_key, store_only_scan)
            || self
                .prepared
                .whole_object_used_exports
                .contains(&export_key)
        {
            return;
        }

        self.collect_export_members(
            &MemberScanTarget {
                module,
                export_name: &export_name,
                store_only_scan,
            },
            export,
            &export_key,
            buckets,
        );
    }

    /// Whether this export is skipped for member scanning: not member-scannable,
    /// or a store-only (entry-point) scan with no store members.
    fn export_member_scan_skipped(
        &self,
        module: &crate::graph::ModuleNode,
        export: &crate::graph::ExportSymbol,
        export_name: &str,
        store_only_scan: bool,
    ) -> bool {
        if self.prepared.ambiguity.contains_declaration(
            module.file_id,
            export_name,
            export.is_type_only,
        ) {
            return true;
        }
        if should_skip_export_member_scan(self.input.graph, module, export) {
            return true;
        }
        store_only_scan
            && !export
                .members()
                .iter()
                .any(|m| m.kind == MemberKind::StoreMember)
    }

    /// Build the shared per-export skip context and scan each declared member.
    fn collect_export_members(
        &self,
        target: &MemberScanTarget<'_>,
        export: &crate::graph::ExportSymbol,
        export_key: &ExportKey,
        buckets: &mut MemberScanBuckets,
    ) {
        let module = target.module;
        let file_self_accesses = self.prepared.self_accessed_members.get(&module.file_id);
        let is_public_api_class_export =
            is_entry_point_public_class_export(module, export, &self.prepared.public_class_exports);
        let is_declaration_file = crate::graph::is_declaration_file_path(&module.path);
        let namespace_members_exempt =
            is_declaration_file || self.prepared.public_class_exports.contains(export_key);
        let (super_class, implemented_interfaces) = self
            .prepared
            .heritage_context
            .class_heritage_by_export
            .get(export_key)
            .map_or((None, &[][..]), |(super_class, interfaces)| {
                (super_class.as_deref(), interfaces.as_slice())
            });

        let skip_context = MemberSkipContext {
            export_key,
            accessed_members: &self.prepared.accessed_members,
            file_self_accesses,
            ignore_decorators: self.ignore_decorators,
            error_subclass_keys: &self.prepared.error_subclass_keys,
            thenable_class_keys: &self.prepared.thenable_class_keys,
            ol_interaction_subclass_keys: &self.prepared.ol_interaction_subclass_keys,
            cloudflare_runtime_handlers: &self.prepared.cloudflare_runtime_handlers,
            allowlist: self.allowlist,
            semantic_framework_candidates: self.semantic_framework_candidates,
            super_class,
            implemented_interfaces,
            ancestor_heritage: self.prepared.ancestor_heritage.get(export_key),
            is_public_api_class_export,
            namespace_members_exempt,
            lit_active: self.input.lit_active,
        };
        let package_contract = OnceCell::new();
        for member in export.members() {
            if is_class_member_kind(member.kind)
                && (member.is_declaration_only || is_declaration_file)
            {
                continue;
            }
            self.collect_member(target, member, &skip_context, &package_contract, buckets);
        }
    }

    fn collect_member(
        &self,
        target: &MemberScanTarget<'_>,
        member: &MemberInfo,
        skip_context: &MemberSkipContext<'_>,
        package_contract: &OnceCell<PackageContract>,
        buckets: &mut MemberScanBuckets,
    ) {
        if target.store_only_scan && member.kind != MemberKind::StoreMember {
            return;
        }
        if member.kind == MemberKind::EnumMember
            && self
                .prepared
                .public_enums
                .as_ref()
                .unwrap_or(&self.prepared.public_class_exports)
                .contains(skip_context.export_key)
        {
            return;
        }
        if should_skip_member_for_unused_report(member, skip_context) {
            return;
        }
        // Last, because the first use of a package type reads its files.
        if is_class_member_kind(member.kind)
            && package_contract
                .get_or_init(|| {
                    self.prepared.package_contracts.for_class(
                        skip_context.export_key,
                        &self.prepared.heritage_context.required_type_members,
                    )
                })
                .keeps(member)
        {
            return;
        }

        let Some(unused) = build_unsuppressed_unused_member(
            target.module.file_id,
            &target.module.path,
            target.export_name,
            member,
            self.input.suppressions,
            self.input.line_offsets_by_file,
            self.input
                .entry_exports_config
                .is_none_or(|c| c.rules.unused_class_members != fallow_config::Severity::Off),
        ) else {
            return;
        };
        let semantic_only = skip_context.semantic_framework_candidates.matches(
            member.name.as_str(),
            skip_context.super_class,
            skip_context.implemented_interfaces,
            skip_context.ancestor_heritage,
        );
        if member.is_protected {
            buckets.4.push(unused);
            return;
        }
        push_unused_member(buckets, unused, member.kind, semantic_only);
    }
}

/// Shared per-export scan target: the module, the export's rendered name, and
/// whether this is an entry-point store-only scan.
struct MemberScanTarget<'a> {
    module: &'a crate::graph::ModuleNode,
    export_name: &'a str,
    store_only_scan: bool,
}

fn push_unused_member(
    buckets: &mut MemberScanBuckets,
    unused: UnusedMember,
    kind: MemberKind,
    semantic_only: bool,
) {
    match kind {
        MemberKind::EnumMember => buckets.0.push(unused),
        MemberKind::ClassMethod | MemberKind::ClassProperty => {
            buckets.1.push(UnusedClassMemberCandidate {
                member: unused,
                semantic_only,
            });
        }
        MemberKind::StoreMember => buckets.2.push(unused),
        MemberKind::NamespaceMember => buckets.3.push(unused),
    }
}

fn prepare_member_scan(input: UnusedMemberScanInput<'_>) -> PreparedMemberScan<'_> {
    // Build the shared local-export-key and module-index maps once per scan; the
    // passes below all borrow them instead of rebuilding per module.
    let indexes = MemberPassIndexes::build(input.resolved_modules);
    let (heritage_context, (parent_to_children, class_aliases)) = rayon::join(
        || {
            build_member_heritage_context(
                input.graph,
                input.resolved_modules,
                input.modules,
                &indexes,
            )
        },
        || {
            rayon::join(
                || build_parent_to_children(input.graph, input.resolved_modules, &indexes),
                || ClassExportAliases::build(input.resolved_modules),
            )
        },
    );
    let MemberAccessCollections {
        accessed_members,
        self_accessed_members,
        whole_object_used_exports,
    } = collect_propagated_member_accesses(
        input,
        &heritage_context,
        &parent_to_children,
        &indexes,
        &class_aliases,
    );

    let mut public_class_exports =
        entry_surface::public_declaration_keys(input.graph, input.public_api_entry_points);
    class_aliases.unify_keys(&mut public_class_exports);
    let public_enums = entry_surface::public_member_entries(
        input.graph,
        input.public_api_entry_points,
        input.entry_exports_config,
    )
    .map(|entries| entry_surface::public_declaration_keys(input.graph, &entries));

    let error_subclass_keys = build_error_subclass_export_keys(
        &parent_to_children,
        &heritage_context.class_heritage_by_export,
    );

    let mut thenable_class_keys = build_thenable_class_export_keys(
        input.graph,
        &parent_to_children,
        &heritage_context.class_heritage_by_export,
    );
    class_aliases.unify_keys(&mut thenable_class_keys);

    let ol_interaction_subclass_keys =
        build_ol_interaction_subclass_keys(input.resolved_modules, &parent_to_children);

    let cloudflare_runtime_handlers = build_cloudflare_runtime_subclass_handlers(
        input.resolved_modules,
        input.modules,
        &parent_to_children,
    );

    let has_scoped_rule = input
        .user_class_member_allowlist
        .iter()
        .chain(input.semantic_framework_candidates)
        .any(|rule| matches!(rule, UsedClassMemberRule::Scoped(_)));
    let ancestor_heritage = if has_scoped_rule {
        build_ancestor_heritage(input.graph, input.modules, &indexes, &parent_to_children)
    } else {
        FxHashMap::default()
    };

    let package_contracts = PackageContracts::new(
        input.root,
        input.graph,
        input.modules,
        indexes,
        parent_to_children,
        input
            .user_class_member_allowlist
            .iter()
            .chain(input.semantic_framework_candidates),
    );

    PreparedMemberScan {
        ambiguity: input.graph.ambiguity_participants(),
        class_aliases,
        heritage_context,
        accessed_members,
        self_accessed_members,
        whole_object_used_exports,
        public_class_exports,
        public_enums,
        error_subclass_keys,
        thenable_class_keys,
        ol_interaction_subclass_keys,
        cloudflare_runtime_handlers,
        ancestor_heritage,
        package_contracts,
    }
}

/// Build the set of exported class `ExportKey`s whose heritage chain reaches an
/// OpenLayers interaction base, verified by the `super_class` local name
/// resolving through the module's imports to an `ol/interaction/*` specifier.
///
/// Seeds direct subclasses (the imported base is an external package, never a
/// local export, so `parent_to_children` cannot reach it), then walks
/// `parent_to_children` downward so a transitive local subclass
/// (`class B extends A` where `A extends PointerInteraction`) is covered too.
fn build_ol_interaction_subclass_keys(
    resolved_modules: &[ResolvedModule],
    parent_to_children: &FxHashMap<ExportKey, Vec<ExportKey>>,
) -> FxHashSet<ExportKey> {
    let mut ol_keys: FxHashSet<ExportKey> = FxHashSet::default();

    for resolved in resolved_modules {
        let ol_import_locals: FxHashSet<&str> = resolved
            .resolved_imports
            .iter()
            .filter(|import| is_ol_interaction_import_source(&import.info.source))
            .map(|import| import.info.local_name())
            .collect();
        if ol_import_locals.is_empty() {
            continue;
        }

        for export in resolved.exports.iter() {
            if let Some(super_local) = export.super_class()
                && ol_import_locals.contains(super_local)
            {
                ol_keys.insert(ExportKey::new(resolved.file_id, export.name.to_string()));
            }
        }
    }

    propagate_to_descendants(&mut ol_keys, parent_to_children);
    ol_keys
}

/// Merge member access sets from `additions` into `target`.
fn merge_accessed_members(
    target: &mut FxHashMap<ExportKey, FxHashSet<String>>,
    additions: FxHashMap<ExportKey, FxHashSet<String>>,
) {
    for (key, members) in additions {
        match target.entry(key) {
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                entry.get_mut().extend(members);
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(members);
            }
        }
    }
}

#[derive(Default)]
struct PropagatedMemberDelta {
    accessed_members: FxHashMap<ExportKey, FxHashSet<String>>,
    whole_object_used_exports: FxHashSet<ExportKey>,
}

fn collect_typed_and_aux_member_accesses(
    input: UnusedMemberScanInput<'_>,
    heritage_context: &MemberHeritageContext<'_>,
    indexes: &MemberPassIndexes<'_>,
) -> (PropagatedMemberDelta, PropagatedMemberDelta) {
    let class_heritage_by_file = &heritage_context.class_heritage_by_file;
    let interface_to_implementers = &heritage_context
        .interface_implementations
        .implementers_by_interface;
    rayon::join(
        || {
            let mut delta = PropagatedMemberDelta::default();
            propagate_typed_property_accesses(
                input.graph,
                indexes,
                class_heritage_by_file,
                interface_to_implementers,
                &mut delta.accessed_members,
            );
            propagate_accesses_through_typed_instance_bindings(
                input.graph,
                input.resolved_modules,
                input.modules,
                indexes,
                &mut delta.accessed_members,
                &mut delta.whole_object_used_exports,
            );
            delta
        },
        || {
            let mut delta = PropagatedMemberDelta::default();
            propagate_computed_enum_key_accesses(input.graph, indexes, &mut delta.accessed_members);
            propagate_member_name_probe_accesses(
                input.graph,
                input.resolved_modules,
                indexes,
                &mut delta.accessed_members,
            );
            propagate_playwright_fixture_accesses(
                input.graph,
                input.resolved_modules,
                input.modules,
                indexes,
                &mut delta.accessed_members,
            );
            propagate_factory_call_accesses(input.graph, indexes, &mut delta.accessed_members);
            propagate_factory_fn_accesses(input, indexes, &mut delta.accessed_members);
            propagate_factory_return_object_accesses(
                input.graph,
                input.resolved_modules,
                indexes,
                class_heritage_by_file,
                &mut delta.accessed_members,
            );
            propagate_exported_object_instance_accesses(
                input.graph,
                input.resolved_modules,
                indexes,
                &mut delta.accessed_members,
                &mut delta.whole_object_used_exports,
            );
            propagate_fluent_chain_accesses(input.graph, indexes, &mut delta.accessed_members);
            propagate_fluent_chain_new_accesses(input.graph, indexes, &mut delta.accessed_members);
            credit_constructed_loads(indexes, &mut delta.whole_object_used_exports);
            propagate_factory_fn_whole_object_uses(
                input.graph,
                indexes,
                &mut delta.whole_object_used_exports,
            );
            delta
        },
    )
}

/// Collect direct member accesses and run every access-propagation pass
/// (fixtures, factory/fluent chains, typed instances, re-exports, instance
/// exports, interfaces, Angular templates, class inheritance) into one populated
/// `MemberAccessCollections`.
fn collect_propagated_member_accesses(
    input: UnusedMemberScanInput<'_>,
    heritage_context: &MemberHeritageContext<'_>,
    parent_to_children: &FxHashMap<ExportKey, Vec<ExportKey>>,
    indexes: &MemberPassIndexes<'_>,
    class_aliases: &ClassExportAliases,
) -> MemberAccessCollections {
    let interface_to_implementers = &heritage_context
        .interface_implementations
        .implementers_by_interface;

    // Direct accesses, typed-instance/property passes, and factory/Playwright
    // passes read immutable graph and index slices independently. Run the three
    // groups in parallel and merge their deltas before the dependent passes.
    let (
        MemberAccessCollections {
            mut accessed_members,
            mut self_accessed_members,
            mut whole_object_used_exports,
        },
        (typed, aux),
    ) = rayon::join(
        || collect_direct_member_accesses(input.graph, input.resolved_modules, indexes),
        || collect_typed_and_aux_member_accesses(input, heritage_context, indexes),
    );

    merge_accessed_members(&mut accessed_members, typed.accessed_members);
    merge_accessed_members(&mut accessed_members, aux.accessed_members);
    whole_object_used_exports.extend(typed.whole_object_used_exports);
    whole_object_used_exports.extend(aux.whole_object_used_exports);

    // After every pass above that credits a member on a type, so a member
    // credited on a union alias (`type Table = RectTable | RoundTable`) also
    // reaches each class of the union. The typed instance pass credits such
    // an alias for an inherited `this.find()` (issue #4183).
    propagate_type_alias_surface_accesses(indexes, &mut accessed_members);
    propagate_accesses_through_re_exports(input.graph, &mut accessed_members);
    propagate_whole_object_through_re_exports(input.graph, &mut whole_object_used_exports);
    let instance_targets = build_instance_export_targets(input.graph, indexes);
    propagate_accesses_through_instance_exports(
        &instance_targets,
        &mut accessed_members,
        &mut whole_object_used_exports,
    );

    for (implementer, required) in &heritage_context
        .interface_implementations
        .required_members_by_implementer
    {
        accessed_members
            .entry(implementer.clone())
            .or_default()
            .extend(required.iter().cloned());
    }

    propagate_interface_member_accesses(interface_to_implementers, &mut accessed_members);

    credit_external_override_members(input.resolved_modules, input.modules, &mut accessed_members);

    propagate_angular_template_member_accesses(
        input.graph,
        input.resolved_modules,
        heritage_context,
        indexes,
        &mut accessed_members,
        &mut self_accessed_members,
    );

    // Before the inheritance pass, so each name of a class passes the same
    // accesses to its subclasses. After it, so an inherited credit reaches
    // each name of the class.
    class_aliases.unify_accesses(&mut accessed_members);
    class_aliases.unify_keys(&mut whole_object_used_exports);
    propagate_class_inheritance(
        parent_to_children,
        &mut accessed_members,
        &mut self_accessed_members,
    );
    class_aliases.unify_accesses(&mut accessed_members);

    MemberAccessCollections {
        accessed_members,
        self_accessed_members,
        whole_object_used_exports,
    }
}

fn propagate_computed_enum_key_accesses(
    graph: &ModuleGraph,
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    if indexes.facts.computed_enum_key_uses.is_empty()
        || indexes.facts.string_enum_member_values.is_empty()
    {
        return;
    }
    let mut local_values: FxHashMap<(FileId, String, String), FxHashSet<String>> =
        FxHashMap::default();
    let mut exported_values: FxHashMap<(ExportKey, String), FxHashSet<String>> =
        FxHashMap::default();

    for &(module, fact) in &indexes.facts.string_enum_member_values {
        let local_keys = indexes.local_keys(module.file_id);
        local_values
            .entry((
                module.file_id,
                fact.enum_name.clone(),
                fact.member_name.clone(),
            ))
            .or_default()
            .insert(fact.value.clone());
        if let Some(keys) = local_keys.get(fact.enum_name.as_str()) {
            for key in keys {
                exported_values
                    .entry((key.clone(), fact.member_name.clone()))
                    .or_default()
                    .insert(fact.value.clone());
            }
        }
    }

    let mut used_property_names = FxHashSet::default();
    for &(module, fact) in &indexes.facts.computed_enum_key_uses {
        let local_keys = indexes.local_keys(module.file_id);
        let mut values = local_values
            .get(&(
                module.file_id,
                fact.key_object.clone(),
                fact.key_member.clone(),
            ))
            .cloned()
            .unwrap_or_default();

        if !module
            .unused_import_bindings
            .contains(fact.key_object.as_str())
            && let Some(keys) = local_keys.get(fact.key_object.as_str())
        {
            for key in keys {
                for origin in export_key_with_origins(graph, key) {
                    if let Some(found) = exported_values.get(&(origin, fact.key_member.clone())) {
                        values.extend(found.iter().cloned());
                    }
                }
            }
        }

        if values.len() == 1 {
            used_property_names.extend(values);
        }
    }

    if used_property_names.is_empty() {
        return;
    }
    for module in graph.modules() {
        for export in &module.exports {
            for member in export.members() {
                if matches!(
                    member.kind,
                    MemberKind::ClassMethod | MemberKind::ClassProperty
                ) && used_property_names.contains(member.name.as_str())
                {
                    accessed_members
                        .entry(ExportKey::new(module.file_id, export.name.to_string()))
                        .or_default()
                        .insert(member.name.clone());
                }
            }
        }
    }
}

fn propagate_type_alias_surface_accesses(
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    if indexes.facts.type_alias_surface_targets.is_empty() {
        return;
    }
    let mut targets_by_alias: FxHashMap<ExportKey, Vec<ExportKey>> = FxHashMap::default();
    for &(module, fact) in &indexes.facts.type_alias_surface_targets {
        let local_keys = indexes.local_keys(module.file_id);
        let (Some(alias_keys), Some(target_keys)) = (
            local_keys.get(fact.alias_name.as_str()),
            local_keys.get(fact.target_name.as_str()),
        ) else {
            continue;
        };
        for alias in alias_keys {
            targets_by_alias
                .entry(alias.clone())
                .or_default()
                .extend(target_keys.iter().cloned());
        }
    }

    let mut queue: std::collections::VecDeque<ExportKey> = targets_by_alias
        .keys()
        .filter(|alias| accessed_members.contains_key(*alias))
        .cloned()
        .collect();
    while let Some(alias) = queue.pop_front() {
        let Some(members) = accessed_members.get(&alias).cloned() else {
            continue;
        };
        let Some(targets) = targets_by_alias.get(&alias) else {
            continue;
        };
        for target in targets {
            let target_members = accessed_members.entry(target.clone()).or_default();
            let old_len = target_members.len();
            target_members.extend(members.iter().cloned());
            if target_members.len() != old_len && targets_by_alias.contains_key(target) {
                queue.push_back(target.clone());
            }
        }
    }
}

fn should_skip_export_member_scan(
    graph: &ModuleGraph,
    module: &crate::graph::ModuleNode,
    export: &crate::graph::ExportSymbol,
) -> bool {
    export.members().is_empty()
        || (export.references.is_empty()
            && !export.is_side_effect_used
            && !graph.has_namespace_import(module.file_id))
}

#[expect(
    clippy::too_many_arguments,
    reason = "member suppression check keeps rule activation explicit"
)]
fn build_unsuppressed_unused_member(
    file_id: FileId,
    path: &Path,
    export_name: &str,
    member: &MemberInfo,
    suppressions: &SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    class_member_rule_active: bool,
) -> Option<UnusedMember> {
    let (line, col) = byte_offset_to_line_col(line_offsets_by_file, file_id, member.span.start);
    let finding_kind = match member.kind {
        MemberKind::ClassMethod | MemberKind::ClassProperty if member.is_protected => {
            Rule::UnusedProtectedClassMember
        }
        MemberKind::EnumMember => Rule::UnusedEnumMember,
        MemberKind::ClassMethod | MemberKind::ClassProperty => Rule::UnusedClassMember,
        MemberKind::StoreMember => Rule::UnusedStoreMember,
        MemberKind::NamespaceMember => Rule::UnusedNamespaceMember,
    };
    let build = || UnusedMember {
        path: path.to_path_buf(),
        parent_name: export_name.to_string(),
        member_name: member.name.clone(),
        kind: member.kind,
        line,
        col,
    };
    let suppressed = if finding_kind == Rule::UnusedClassMember && class_member_rule_active {
        suppressions.suppress_refinable_candidate(file_id, line, finding_kind, None, || {
            crate::results::SuppressedSemanticCandidate::ClassMember(build())
        })
    } else {
        suppressions.is_suppressed(file_id, line, finding_kind)
    };
    if suppressed {
        return None;
    }

    Some(build())
}

fn should_skip_member_for_unused_report(member: &MemberInfo, ctx: &MemberSkipContext<'_>) -> bool {
    if matches!(member.kind, MemberKind::NamespaceMember) {
        return ctx.namespace_members_exempt
            || ctx
                .accessed_members
                .get(ctx.export_key)
                .is_some_and(|accessed| namespace_member_credited(accessed, &member.name));
    }

    if matches!(member.kind, MemberKind::EnumMember)
        && ctx
            .accessed_members
            .get(ctx.export_key)
            .is_some_and(|accessed| enum_member_credited(accessed, &member.name))
    {
        return true;
    }

    if is_class_member_kind(member.kind)
        && ctx
            .accessed_members
            .get(ctx.export_key)
            .is_some_and(|accessed| class_member_credited_by_value_use(accessed, member))
    {
        return true;
    }

    if ctx.is_public_api_class_export && is_class_member_kind(member.kind) {
        return true;
    }

    if ctx
        .accessed_members
        .get(ctx.export_key)
        .is_some_and(|s| s.contains(&member.name))
    {
        return true;
    }

    // Intra-store self-access credit: an option-store getter/action consumed
    // only by a sibling getter/action via `this.<member>` lands in the file's
    // self-access set. Without this, a store member used solely inside its own
    // store would be falsely flagged. Class members already credit this way;
    // store members must too. (Setup stores do not use `this`; the extractor
    // credits a returned key that the setup body reads, issue #3348.)
    if (is_class_member_kind(member.kind) || matches!(member.kind, MemberKind::StoreMember))
        && ctx
            .file_self_accesses
            .is_some_and(|accesses| accesses.contains(&member.name))
    {
        return true;
    }

    if member_decorator_requires_skip(member, ctx) {
        return true;
    }

    class_member_runtime_credit_applies(member, ctx)
}

/// Whether a member is a Lit `@state()` reactive property that should be CHECKED
/// for deadness (overriding the generic decorated-member skip). Lit `@state` is
/// INTERNAL reactive state, not a framework-reflected public API like
/// `@property` (which is settable via HTML attribute / parent property binding /
/// `setAttribute` / CSS, all invisible here). Gated on a Lit dependency + a
/// direct `LitElement` / `ReactiveElement` base, and requires `@state` to be the
/// member's ONLY decorator (a `@state` combined with another framework decorator
/// stays skipped).
fn is_lit_checkable_state_member(member: &MemberInfo, ctx: &MemberSkipContext<'_>) -> bool {
    ctx.lit_active
        && matches!(ctx.super_class, Some("LitElement" | "ReactiveElement"))
        && !member.decorator_names.is_empty()
        && member.decorator_names.iter().all(|name| name == "state")
}

fn member_decorator_requires_skip(member: &MemberInfo, ctx: &MemberSkipContext<'_>) -> bool {
    if is_lit_checkable_state_member(member, ctx) {
        return false;
    }
    let ignore_decorators = ctx.ignore_decorators;
    member.has_decorator
        && (member.decorator_names.is_empty()
            || ignore_decorators.is_empty()
            || member
                .decorator_names
                .iter()
                .any(|name| !ignore_decorators.matches(name)))
}

fn is_class_member_kind(kind: MemberKind) -> bool {
    matches!(kind, MemberKind::ClassMethod | MemberKind::ClassProperty)
}

fn class_member_runtime_credit_applies(member: &MemberInfo, ctx: &MemberSkipContext<'_>) -> bool {
    let semantic_framework_candidate = ctx.semantic_framework_candidates.matches(
        member.name.as_str(),
        ctx.super_class,
        ctx.implemented_interfaces,
        ctx.ancestor_heritage,
    );
    is_class_member_kind(member.kind)
        && (((is_react_lifecycle_method(&member.name)
            || is_angular_lifecycle_method(&member.name)
            || (member.is_static && is_react_class_static_property(&member.name)))
            && !semantic_framework_candidate)
            || is_runtime_protocol_method(&member.name)
            || is_thenable_class_protocol_member(member, ctx.export_key, ctx.thenable_class_keys)
            || member.pairs_with_symbol_dispose
            || is_native_custom_element_lifecycle_method(&member.name, ctx.super_class)
            || is_error_subclass_runtime_member(
                &member.name,
                ctx.export_key,
                ctx.error_subclass_keys,
            )
            || is_ol_interaction_dispatched_member(
                &member.name,
                ctx.export_key,
                ctx.ol_interaction_subclass_keys,
            )
            || is_cloudflare_runtime_handler(
                &member.name,
                ctx.export_key,
                ctx.cloudflare_runtime_handlers,
            )
            || ctx.allowlist.matches(
                member.name.as_str(),
                ctx.super_class,
                ctx.implemented_interfaces,
                ctx.ancestor_heritage,
            ))
}

fn record_seen_ignore_decorators(graph: &ModuleGraph, ignore_decorators: &IgnoreDecoratorSet) {
    if ignore_decorators.is_empty() {
        return;
    }
    for module in graph.modules() {
        for export in &module.exports {
            for member in export.members() {
                for decorator in &member.decorator_names {
                    ignore_decorators.record_seen(decorator);
                }
            }
        }
    }
}

struct MemberAccessCollections {
    accessed_members: FxHashMap<ExportKey, FxHashSet<String>>,
    self_accessed_members: FxHashMap<FileId, FxHashSet<String>>,
    whole_object_used_exports: FxHashSet<ExportKey>,
}

/// Project files that a namespace import (`import * as local`) of this module
/// resolves to.
fn namespace_import_targets<'r>(
    resolved: &'r ResolvedModule,
    local: &'r str,
) -> impl Iterator<Item = FileId> + 'r {
    resolved
        .all_resolved_imports()
        .filter(move |import| {
            import.info.local_name() == local
                && matches!(
                    import.info.imported_name(),
                    crate::extract::ImportedName::Namespace
                )
        })
        .filter_map(|import| import.target.internal_file_id())
}

/// Project files that an imported binding names through a namespace re-export
/// (`export * as Ns from "./x"`), also behind a chain of named re-exports.
fn namespace_re_export_targets(graph: &ModuleGraph, key: &ExportKey) -> Vec<FileId> {
    export_key_with_origins(graph, key)
        .iter()
        .filter_map(|origin| {
            graph
                .modules()
                .get(origin.file_id.0 as usize)
                .map(|m| (m, origin))
        })
        .flat_map(|(module, origin)| {
            module.re_exports.iter().filter(move |edge| {
                edge.imports_star() && edge.exported_name(graph) == origin.export_name
            })
        })
        .map(|edge| edge.source_file)
        .collect()
}

/// Resolves the root of a dotted receiver `Ns.Class` to the project files
/// that `Ns` names: a namespace import, or an imported `export * as Ns from`
/// binding. One level only: `Ns.Inner.Class` is not resolved. Results are
/// cached per root because the same root repeats across accesses in a file.
struct NamespaceRootTargets<'g, 'r> {
    graph: &'g ModuleGraph,
    resolved: &'r ResolvedModule,
    local_to_export_keys: &'g FxHashMap<&'g str, Vec<ExportKey>>,
    cache: FxHashMap<&'r str, Vec<FileId>>,
}

impl<'g, 'r> NamespaceRootTargets<'g, 'r> {
    fn new(
        graph: &'g ModuleGraph,
        resolved: &'r ResolvedModule,
        local_to_export_keys: &'g FxHashMap<&'g str, Vec<ExportKey>>,
    ) -> Self {
        Self {
            graph,
            resolved,
            local_to_export_keys,
            cache: FxHashMap::default(),
        }
    }

    /// Export keys for a dotted receiver, or an empty list when the receiver
    /// is not `Ns.Class` with a resolvable `Ns`.
    fn export_keys(&mut self, object: &'r str) -> Vec<ExportKey> {
        let Some((root, export_name)) = object.split_once('.') else {
            return Vec::new();
        };
        if root == "this" || export_name.contains('.') {
            return Vec::new();
        }
        let (graph, resolved, local_to_export_keys) =
            (self.graph, self.resolved, self.local_to_export_keys);
        self.cache
            .entry(root)
            .or_insert_with(|| {
                let re_export_targets = local_to_export_keys
                    .get(root)
                    .into_iter()
                    .flatten()
                    .flat_map(|key| namespace_re_export_targets(graph, key));
                namespace_import_targets(resolved, root)
                    .chain(re_export_targets)
                    .collect()
            })
            .iter()
            .map(|file_id| ExportKey::new(*file_id, export_name.to_string()))
            .collect()
    }
}

fn collect_direct_member_accesses(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    indexes: &MemberPassIndexes<'_>,
) -> MemberAccessCollections {
    let mut accessed_members: FxHashMap<ExportKey, FxHashSet<String>> = FxHashMap::default();
    let mut self_accessed_members: FxHashMap<FileId, FxHashSet<String>> = FxHashMap::default();
    let mut whole_object_used_exports: FxHashSet<ExportKey> = FxHashSet::default();

    for resolved in resolved_modules {
        if resolved.member_accesses.is_empty() && resolved.whole_object_uses.is_empty() {
            continue;
        }
        let local_to_export_keys = indexes.local_keys(resolved.file_id);
        if !resolved.member_accesses.is_empty() {
            let mut namespace_roots =
                NamespaceRootTargets::new(graph, resolved, local_to_export_keys);
            for access in resolved.member_accesses.iter() {
                if access.object == "this" {
                    self_accessed_members
                        .entry(resolved.file_id)
                        .or_default()
                        .insert(access.member.clone());
                    continue;
                }
                if let Some(export_keys) = local_to_export_keys.get(access.object.as_str()) {
                    for export_key in export_keys {
                        accessed_members
                            .entry(export_key.clone())
                            .or_default()
                            .insert(access.member.clone());
                    }
                    continue;
                }
                for export_key in namespace_roots.export_keys(&access.object) {
                    accessed_members
                        .entry(export_key)
                        .or_default()
                        .insert(access.member.clone());
                }
            }
        }

        for local_name in resolved.whole_object_uses.iter() {
            if let Some(export_keys) = local_to_export_keys.get(local_name.as_str()) {
                whole_object_used_exports.extend(export_keys.iter().cloned());
            }
            if let Some((namespace_local, export_name)) = local_name.split_once('.')
                && !export_name.contains('.')
            {
                for target_file_id in namespace_import_targets(resolved, namespace_local) {
                    whole_object_used_exports
                        .insert(ExportKey::new(target_file_id, export_name.to_string()));
                }
            }
            for target_file_id in namespace_import_targets(resolved, local_name) {
                let Some(target) = indexes.module_by_id.get(&target_file_id) else {
                    continue;
                };
                whole_object_used_exports.extend(
                    target
                        .exports
                        .iter()
                        .map(|export| ExportKey::new(target_file_id, export.name.to_string())),
                );
            }
        }
    }

    credit_namespace_member_uses(graph, indexes, &mut accessed_members);

    for &(resolved, access) in &indexes.facts.qualified_class_member_accesses {
        for target_file_id in namespace_import_targets(resolved, &access.namespace_local) {
            accessed_members
                .entry(ExportKey::new(
                    target_file_id,
                    access.class_export_name.clone(),
                ))
                .or_default()
                .insert(access.member.clone());
        }
    }

    credit_holder_prototype_reads(graph, indexes, &mut accessed_members);

    MemberAccessCollections {
        accessed_members,
        self_accessed_members,
        whole_object_used_exports,
    }
}

#[cfg(test)]
mod tests;
