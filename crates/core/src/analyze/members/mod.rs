use fallow_config::PathMatcher;
use fallow_config::{ScopedUsedClassMemberRule, UsedClassMemberRule};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::discover::FileId;
use crate::extract::{MemberInfo, MemberKind, ModuleInfo};
use crate::graph::{AmbiguityParticipants, ModuleGraph};
use crate::resolve::ResolvedModule;
use crate::results::UnusedMember;
use crate::suppress::{IssueKind, SuppressionContext};
use fallow_types::extract::{
    FactoryCallMemberAccessFact, FactoryFnMemberAccessFact, FactoryFnWholeObjectFact,
    FactoryReturnObjectPropertyAccessFact, FluentChainMemberAccessFact,
    FluentChainNewMemberAccessFact, InstanceExportBindingFact,
    PlaywrightConditionalFixtureDefinitionFact, PlaywrightFixtureAliasFact,
    PlaywrightFixtureDefinitionFact, PlaywrightFixtureTypeFact, PlaywrightFixtureUseFact,
    PlaywrightTestBindingFact, SemanticFactView, TypedPropertyMemberAccessFact,
    ordinary_whole_object_uses,
};

use super::{LineOffsetsMap, byte_offset_to_line_col};

mod cloudflare_runtime;
mod entry_surface;
mod export_aliases;
mod external_override;
mod factory;
mod fluent_chain;
mod heritage;
mod instance;
mod lifecycle;
mod member_probe;
mod namespace;
mod playwright;
mod required_members;
mod typed_property;

use lifecycle::{
    is_angular_lifecycle_method, is_react_class_static_property, is_react_lifecycle_method,
    is_runtime_protocol_method,
};

use cloudflare_runtime::{
    build_cloudflare_runtime_subclass_handlers, is_cloudflare_runtime_handler,
};
use export_aliases::ClassExportAliases;
use external_override::credit_external_override_members;
use factory::*;
use fluent_chain::*;
use heritage::*;
use instance::*;
use member_probe::propagate_member_name_probe_accesses;
use namespace::{
    class_member_credited_by_value_use, credit_holder_prototype_reads,
    credit_namespace_member_uses, drop_members_of_unused_namespaces, enum_member_credited,
    namespace_member_credited,
};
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

/// Runtime-used members on error subclasses: the `Error` instance protocol
/// that runtimes read to print and to inspect an error, and `toString`, which
/// string conversion calls. Kept narrow so unrelated members on error classes
/// still report.
const ERROR_SUBCLASS_RUNTIME_MEMBERS: &[&str] = &["name", "message", "stack", "cause", "toString"];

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
    ol_interaction_subclass_keys: &'a FxHashSet<ExportKey>,
    cloudflare_runtime_handlers: &'a FxHashMap<ExportKey, &'static [&'static str]>,
    allowlist: &'a ClassMemberAllowlist<'a>,
    semantic_framework_candidates: &'a ClassMemberAllowlist<'a>,
    super_classes: &'a [String],
    implemented_interfaces: &'a [String],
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
        super_classes: &[String],
        implemented_interfaces: &[String],
    ) -> bool {
        self.global.contains(member_name)
            || self
                .global_patterns
                .iter()
                .any(|pattern| pattern.matches(member_name))
            || self.scoped.get(member_name).is_some_and(|rules| {
                rules
                    .iter()
                    .any(|rule| rule.matches_heritage(super_classes, implemented_interfaces))
            })
            || self
                .scoped_patterns
                .iter()
                .any(|pattern| pattern.matches(member_name, super_classes, implemented_interfaces))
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
        super_classes: &[String],
        implemented_interfaces: &[String],
    ) -> bool {
        let matches = self.matcher.is_match(member_name)
            && self
                .rule
                .matches_heritage(super_classes, implemented_interfaces);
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

/// User-supplied decorator names that should not count as reflective use.
///
/// Dotted entries match the full path; bare entries match the leftmost
/// segment. Unmatched entries are warned at end of run.
struct IgnoreDecoratorSet {
    entries: Vec<IgnoreDecoratorEntry>,
}

struct IgnoreDecoratorEntry {
    /// Original user input, after `@` strip + trim.
    raw: String,
    /// Whether the entry is dotted, which means exact-path matching.
    is_dotted: bool,
    matched: AtomicBool,
}

impl IgnoreDecoratorSet {
    fn from_config(ignore_decorators: &[String]) -> Self {
        let entries = ignore_decorators
            .iter()
            .filter_map(|raw| {
                let trimmed = raw.trim();
                let normalized = trimmed.strip_prefix('@').unwrap_or(trimmed);
                if normalized.is_empty() {
                    return None;
                }
                Some(IgnoreDecoratorEntry {
                    raw: normalized.to_string(),
                    is_dotted: normalized.contains('.'),
                    matched: AtomicBool::new(false),
                })
            })
            .collect();
        Self { entries }
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns true when `decorator_path` matches any ignore-list entry.
    /// Empty paths never match. Matching entries are marked as seen.
    fn matches(&self, decorator_path: &str) -> bool {
        if decorator_path.is_empty() {
            return false;
        }
        let leftmost = decorator_path
            .split_once('.')
            .map_or(decorator_path, |(head, _)| head);
        for entry in &self.entries {
            let hit = if entry.is_dotted {
                entry.raw == decorator_path
            } else {
                entry.raw == leftmost
            };
            if hit {
                entry.matched.store(true, Ordering::Relaxed);
                return true;
            }
        }
        false
    }

    /// Mark matching entries as seen without returning the predicate result.
    /// Used by the pre-pass so used members do not trigger false warnings.
    fn record_seen(&self, decorator_path: &str) {
        if decorator_path.is_empty() {
            return;
        }
        let leftmost = decorator_path
            .split_once('.')
            .map_or(decorator_path, |(head, _)| head);
        for entry in &self.entries {
            let hit = if entry.is_dotted {
                entry.raw == decorator_path
            } else {
                entry.raw == leftmost
            };
            if hit {
                entry.matched.store(true, Ordering::Relaxed);
            }
        }
    }

    fn warn_unmatched(&self) {
        for entry in &self.entries {
            if !entry.matched.load(Ordering::Relaxed) {
                tracing::warn!(
                    "ignoreDecorators entry '{}' did not match any decorator in the analyzed codebase; remove if no longer needed",
                    entry.raw
                );
            }
        }
    }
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

fn imported_export_name(imported_name: &crate::extract::ImportedName) -> Option<&str> {
    match imported_name {
        crate::extract::ImportedName::Named(name) => Some(name.as_str()),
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
        let Some(imported_name) = imported_export_name(&import.info.imported_name) else {
            continue;
        };
        let Some(target_file_id) = import.target.internal_file_id() else {
            continue;
        };
        push_local_export_key(
            &mut local_to_export_keys,
            import.info.local_name.as_str(),
            ExportKey::new(target_file_id, imported_name),
        );
    }

    for export in resolved.exports.iter() {
        if let Some(local_name) = export.local_name.as_deref() {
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
) -> Vec<ExportKey> {
    use crate::graph::{EffectiveExportResolution, ExportNamespace};

    let namespace = match graph.resolve_export(start_file, start_name, ExportNamespace::Value) {
        EffectiveExportResolution::Unique(_) => ExportNamespace::Value,
        EffectiveExportResolution::Missing => ExportNamespace::Type,
        EffectiveExportResolution::Ambiguous => return Vec::new(),
    };
    graph
        .resolve_export_origin(start_file, start_name, namespace)
        .map(|origin| ExportKey::new(origin.file_id(), origin.export().name.to_string()))
        .into_iter()
        .collect()
}

/// Copy access sets from barrel `ExportKey`s to every defining-site
/// `ExportKey` reachable through re-export chains.
fn propagate_accesses_through_re_exports(
    graph: &ModuleGraph,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    let snapshot: Vec<(ExportKey, Vec<String>)> = accessed_members
        .iter()
        .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
        .collect();
    for (key, members) in snapshot {
        let origins = walk_re_export_origins(graph, key.file_id, &key.export_name);
        for origin in origins {
            if origin == key {
                continue;
            }
            accessed_members
                .entry(origin)
                .or_default()
                .extend(members.iter().cloned());
        }
    }
}

/// Sibling of `propagate_accesses_through_re_exports` for whole-object use.
fn propagate_whole_object_through_re_exports(
    graph: &ModuleGraph,
    whole_object_used_exports: &mut FxHashSet<ExportKey>,
) {
    let snapshot: Vec<ExportKey> = whole_object_used_exports.iter().cloned().collect();
    for key in snapshot {
        let origins = walk_re_export_origins(graph, key.file_id, &key.export_name);
        for origin in origins {
            if origin == key {
                continue;
            }
            whole_object_used_exports.insert(origin);
        }
    }
}

fn push_export_key(keys: &mut Vec<ExportKey>, key: ExportKey) {
    if !keys.contains(&key) {
        keys.push(key);
    }
}

pub(super) fn export_key_with_origins(graph: &ModuleGraph, key: &ExportKey) -> Vec<ExportKey> {
    let mut keys = Vec::new();
    push_export_key(&mut keys, key.clone());
    for origin in walk_re_export_origins(graph, key.file_id, key.export_name.as_str()) {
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
    export.members.iter().any(|member| {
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

fn instance_export_bindings(resolved: &ResolvedModule) -> Vec<InstanceExportBindingFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.instance_export_bindings()
}

fn exported_object_instance_properties(
    module: &ResolvedModule,
) -> impl Iterator<Item = &fallow_types::extract::ExportedObjectInstancePropertyFact> {
    SemanticFactView::new(&module.semantic_facts, &module.member_accesses)
        .exported_object_instance_properties()
}

fn factory_call_member_accesses(resolved: &ResolvedModule) -> Vec<FactoryCallMemberAccessFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.factory_call_member_accesses()
}

fn factory_fn_whole_objects(resolved: &ResolvedModule) -> Vec<FactoryFnWholeObjectFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.factory_fn_whole_objects()
}

fn factory_return_object_property_accesses(
    resolved: &ResolvedModule,
) -> Vec<FactoryReturnObjectPropertyAccessFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.factory_return_object_property_accesses()
}

fn typed_property_member_accesses(resolved: &ResolvedModule) -> Vec<TypedPropertyMemberAccessFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.typed_property_member_accesses()
}

fn fluent_chain_member_accesses(resolved: &ResolvedModule) -> Vec<FluentChainMemberAccessFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.fluent_chain_member_accesses()
}

fn fluent_chain_new_member_accesses(
    resolved: &ResolvedModule,
) -> Vec<FluentChainNewMemberAccessFact> {
    let view = SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses);
    view.fluent_chain_new_member_accesses()
}

/// Whether an export named `name` in `module` is a class carrying members, the
/// final over-credit gate for cross-module factory-fn credit. A class records
/// `ClassMethod`/`ClassProperty` members; enums, namespaces, and stores use
/// other `MemberKind`s, so a wrong resolution onto one of those credits nothing.
fn export_is_class_with_members(module: &ResolvedModule, name: &str) -> bool {
    module.exports.iter().any(|export| {
        export.name.matches_str(name)
            && export.members.iter().any(|member| {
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
            .any(|export| export.name.matches_str(name) && export.super_class.is_some())
}

/// Build the set of exported class `ExportKey`s whose heritage chain reaches a
/// native JavaScript `Error` constructor.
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

    if error_keys.is_empty() {
        return error_keys;
    }

    let mut stack: Vec<ExportKey> = error_keys.iter().cloned().collect();
    while let Some(parent_key) = stack.pop() {
        if let Some(children) = parent_to_children.get(&parent_key) {
            for child in children {
                if error_keys.insert(child.clone()) {
                    stack.push(child.clone());
                }
            }
        }
    }

    error_keys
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
            .all(|import| import.info.local_name.is_empty())
}

impl<'a> MemberPassIndexes<'a> {
    /// Build both maps eagerly in one loop over `resolved_modules`. Eager (not
    /// lazy) because every pass iterates all modules anyway, and eager building
    /// keeps the borrow lifetimes simple.
    fn build(resolved_modules: &'a [ResolvedModule]) -> Self {
        let mut module_by_id: FxHashMap<FileId, &'a ResolvedModule> = FxHashMap::default();
        let mut local_keys_by_file: FxHashMap<FileId, FxHashMap<&'a str, Vec<ExportKey>>> =
            FxHashMap::default();
        let mut exported_object_classes_by_property = FxHashMap::default();
        let mut global_typed_property_modules: FxHashMap<&'a str, Vec<&'a ResolvedModule>> =
            FxHashMap::default();
        for module in resolved_modules {
            module_by_id.insert(module.file_id, module);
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
            local_keys_by_file.insert(module.file_id, build_local_to_export_keys(module));
            for property in exported_object_instance_properties(module) {
                exported_object_classes_by_property
                    .entry((
                        module.file_id,
                        property.export_name.as_str(),
                        property.property_path.as_str(),
                    ))
                    .or_insert_with(Vec::new)
                    .push(property.class_local_name.as_str());
            }
        }
        Self {
            module_by_id,
            local_keys_by_file,
            exported_object_classes_by_property,
            global_typed_property_modules,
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
    effective_heritage_by_export: FxHashMap<ExportKey, (Vec<String>, Vec<String>)>,
    accessed_members: FxHashMap<ExportKey, FxHashSet<String>>,
    self_accessed_members: FxHashMap<FileId, FxHashSet<String>>,
    whole_object_used_exports: FxHashSet<ExportKey>,
    public_class_exports: FxHashSet<ExportKey>,
    /// The declarations whose enum members are public API: those that a
    /// public package entry publishes, without the entries whose exports need
    /// a consumer in the project. `None` means `public_class_exports`.
    public_enums: Option<FxHashSet<ExportKey>>,
    error_subclass_keys: FxHashSet<ExportKey>,
    ol_interaction_subclass_keys: FxHashSet<ExportKey>,
    cloudflare_runtime_handlers: FxHashMap<ExportKey, &'static [&'static str]>,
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
                .members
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
        let namespace_members_exempt = crate::graph::is_declaration_file_path(&module.path)
            || self.prepared.public_class_exports.contains(export_key);
        let (super_classes, implemented_interfaces) = self
            .prepared
            .effective_heritage_by_export
            .get(export_key)
            .map_or((&[][..], &[][..]), |(super_classes, interfaces)| {
                (super_classes.as_slice(), interfaces.as_slice())
            });

        for member in &export.members {
            self.collect_member(
                target,
                member,
                &MemberSkipContext {
                    export_key,
                    accessed_members: &self.prepared.accessed_members,
                    file_self_accesses,
                    ignore_decorators: self.ignore_decorators,
                    error_subclass_keys: &self.prepared.error_subclass_keys,
                    ol_interaction_subclass_keys: &self.prepared.ol_interaction_subclass_keys,
                    cloudflare_runtime_handlers: &self.prepared.cloudflare_runtime_handlers,
                    allowlist: self.allowlist,
                    semantic_framework_candidates: self.semantic_framework_candidates,
                    super_classes,
                    implemented_interfaces,
                    is_public_api_class_export,
                    namespace_members_exempt,
                    lit_active: self.input.lit_active,
                },
                buckets,
            );
        }
    }

    fn collect_member(
        &self,
        target: &MemberScanTarget<'_>,
        member: &MemberInfo,
        skip_context: &MemberSkipContext<'_>,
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

        let Some(unused) = build_unsuppressed_unused_member(
            target.module.file_id,
            &target.module.path,
            target.export_name,
            member,
            self.input.suppressions,
            self.input.line_offsets_by_file,
        ) else {
            return;
        };
        let semantic_only = skip_context.semantic_framework_candidates.matches(
            member.name.as_str(),
            skip_context.super_classes,
            skip_context.implemented_interfaces,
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
    let heritage_context =
        build_member_heritage_context(input.graph, input.resolved_modules, input.modules, &indexes);
    let parent_to_children =
        build_parent_to_children(input.graph, input.resolved_modules, &indexes);
    let effective_heritage_by_export = build_effective_heritage_by_export(
        &heritage_context.class_heritage_by_export,
        &parent_to_children,
    );

    let class_aliases = ClassExportAliases::build(input.resolved_modules);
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

    let ol_interaction_subclass_keys =
        build_ol_interaction_subclass_keys(input.resolved_modules, &parent_to_children);

    let cloudflare_runtime_handlers = build_cloudflare_runtime_subclass_handlers(
        input.resolved_modules,
        input.modules,
        &parent_to_children,
    );

    PreparedMemberScan {
        ambiguity: input.graph.ambiguity_participants(),
        class_aliases,
        heritage_context,
        effective_heritage_by_export,
        accessed_members,
        self_accessed_members,
        whole_object_used_exports,
        public_class_exports,
        public_enums,
        error_subclass_keys,
        ol_interaction_subclass_keys,
        cloudflare_runtime_handlers,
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
            .map(|import| import.info.local_name.as_str())
            .collect();
        if ol_import_locals.is_empty() {
            continue;
        }

        for export in resolved.exports.iter() {
            if let Some(super_local) = &export.super_class
                && ol_import_locals.contains(super_local.as_str())
            {
                ol_keys.insert(ExportKey::new(resolved.file_id, export.name.to_string()));
            }
        }
    }

    if ol_keys.is_empty() {
        return ol_keys;
    }

    let mut stack: Vec<ExportKey> = ol_keys.iter().cloned().collect();
    while let Some(parent_key) = stack.pop() {
        if let Some(children) = parent_to_children.get(&parent_key) {
            for child in children {
                if ol_keys.insert(child.clone()) {
                    stack.push(child.clone());
                }
            }
        }
    }

    ol_keys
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
    let MemberAccessCollections {
        mut accessed_members,
        mut self_accessed_members,
        mut whole_object_used_exports,
    } = collect_direct_member_accesses(input.graph, input.resolved_modules, indexes);

    propagate_common_member_accesses(
        input,
        indexes,
        &heritage_context.class_heritage_by_file,
        &heritage_context
            .interface_implementations
            .implementers_by_interface,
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

    propagate_interface_member_accesses(
        &heritage_context
            .interface_implementations
            .implementers_by_interface,
        &mut accessed_members,
    );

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

fn propagate_common_member_accesses(
    input: UnusedMemberScanInput<'_>,
    indexes: &MemberPassIndexes<'_>,
    class_heritage_by_file: &FxHashMap<FileId, &[fallow_types::extract::ClassHeritageInfo]>,
    interface_to_implementers: &FxHashMap<ExportKey, Vec<ExportKey>>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
    whole_object_used_exports: &mut FxHashSet<ExportKey>,
) {
    propagate_computed_enum_key_accesses(
        input.graph,
        input.resolved_modules,
        indexes,
        accessed_members,
    );
    propagate_member_name_probe_accesses(input.graph, input.resolved_modules, accessed_members);
    propagate_playwright_fixture_accesses(
        input.graph,
        input.resolved_modules,
        input.modules,
        indexes,
        accessed_members,
    );
    propagate_factory_call_accesses(
        input.graph,
        input.resolved_modules,
        indexes,
        accessed_members,
    );
    propagate_factory_fn_accesses(
        input.graph,
        input.resolved_modules,
        indexes,
        accessed_members,
    );
    propagate_factory_return_object_accesses(
        input.graph,
        input.resolved_modules,
        indexes,
        class_heritage_by_file,
        accessed_members,
    );
    propagate_exported_object_instance_accesses(
        input.graph,
        input.resolved_modules,
        indexes,
        accessed_members,
        whole_object_used_exports,
    );
    propagate_typed_property_accesses(
        input.graph,
        input.resolved_modules,
        indexes,
        class_heritage_by_file,
        interface_to_implementers,
        accessed_members,
    );
    propagate_fluent_chain_accesses(
        input.graph,
        input.resolved_modules,
        indexes,
        accessed_members,
    );
    propagate_fluent_chain_new_accesses(
        input.graph,
        input.resolved_modules,
        indexes,
        accessed_members,
    );
    propagate_accesses_through_typed_instance_bindings(
        input.graph,
        input.resolved_modules,
        input.modules,
        indexes,
        accessed_members,
        whole_object_used_exports,
    );
    // After every pass above that credits a member on a type, so a member
    // credited on a union alias (`type Table = RectTable | RoundTable`) also
    // reaches each class of the union. The typed instance pass credits such
    // an alias for an inherited `this.find()` (issue #4183).
    propagate_type_alias_surface_accesses(input.resolved_modules, indexes, accessed_members);
    // Before the re-export propagation below, so a class suppressed through an
    // opaque destructure is suppressed at every name it is re-exported under.
    propagate_factory_fn_whole_object_uses(
        input.graph,
        input.resolved_modules,
        indexes,
        whole_object_used_exports,
    );
    propagate_accesses_through_re_exports(input.graph, accessed_members);
    propagate_whole_object_through_re_exports(input.graph, whole_object_used_exports);
    let instance_targets =
        build_instance_export_targets(input.graph, input.resolved_modules, indexes);
    propagate_accesses_through_instance_exports(
        &instance_targets,
        accessed_members,
        whole_object_used_exports,
    );
}

fn propagate_computed_enum_key_accesses(
    graph: &ModuleGraph,
    resolved_modules: &[ResolvedModule],
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    let mut local_values: FxHashMap<(FileId, String, String), FxHashSet<String>> =
        FxHashMap::default();
    let mut exported_values: FxHashMap<(ExportKey, String), FxHashSet<String>> =
        FxHashMap::default();

    for module in resolved_modules {
        let local_keys = indexes.local_keys(module.file_id);
        let view = SemanticFactView::new(&module.semantic_facts, &module.member_accesses);
        for fact in view.string_enum_member_values() {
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
    }

    let mut used_property_names = FxHashSet::default();
    for module in resolved_modules {
        let local_keys = indexes.local_keys(module.file_id);
        let view = SemanticFactView::new(&module.semantic_facts, &module.member_accesses);
        for fact in view.computed_enum_key_uses() {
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
                        if let Some(found) = exported_values.get(&(origin, fact.key_member.clone()))
                        {
                            values.extend(found.iter().cloned());
                        }
                    }
                }
            }

            if values.len() == 1 {
                used_property_names.extend(values);
            }
        }
    }

    if used_property_names.is_empty() {
        return;
    }
    for module in graph.modules() {
        for export in &module.exports {
            for member in &export.members {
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
    resolved_modules: &[ResolvedModule],
    indexes: &MemberPassIndexes<'_>,
    accessed_members: &mut FxHashMap<ExportKey, FxHashSet<String>>,
) {
    let mut targets_by_alias: FxHashMap<ExportKey, Vec<ExportKey>> = FxHashMap::default();
    for module in resolved_modules {
        let local_keys = indexes.local_keys(module.file_id);
        let view = SemanticFactView::new(&module.semantic_facts, &module.member_accesses);
        for fact in view.type_alias_surface_targets() {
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
    export.members.is_empty()
        || (export.references.is_empty()
            && !export.is_side_effect_used
            && !graph.has_namespace_import(module.file_id))
}

fn build_unsuppressed_unused_member(
    file_id: FileId,
    path: &Path,
    export_name: &str,
    member: &MemberInfo,
    suppressions: &SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> Option<UnusedMember> {
    let (line, col) = byte_offset_to_line_col(line_offsets_by_file, file_id, member.span.start);
    let issue_kind = match member.kind {
        MemberKind::ClassMethod | MemberKind::ClassProperty if member.is_protected => {
            IssueKind::UnusedProtectedClassMember
        }
        MemberKind::EnumMember => IssueKind::UnusedEnumMember,
        MemberKind::ClassMethod | MemberKind::ClassProperty => IssueKind::UnusedClassMember,
        MemberKind::StoreMember => IssueKind::UnusedStoreMember,
        MemberKind::NamespaceMember => IssueKind::UnusedNamespaceMember,
    };
    if suppressions.is_suppressed(file_id, line, issue_kind) {
        return None;
    }

    Some(UnusedMember {
        path: path.to_path_buf(),
        parent_name: export_name.to_string(),
        member_name: member.name.clone(),
        kind: member.kind,
        line,
        col,
    })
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
    );
    is_class_member_kind(member.kind)
        && (((is_react_lifecycle_method(&member.name)
            || is_angular_lifecycle_method(&member.name)
            || (member.is_static && is_react_class_static_property(&member.name)))
            && !semantic_framework_candidate)
            || is_runtime_protocol_method(&member.name)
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
                ctx.super_classes,
                ctx.implemented_interfaces,
            ))
}

fn record_seen_ignore_decorators(graph: &ModuleGraph, ignore_decorators: &IgnoreDecoratorSet) {
    if ignore_decorators.is_empty() {
        return;
    }
    for module in graph.modules() {
        for export in &module.exports {
            for member in &export.members {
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
            import.info.local_name == local
                && matches!(
                    import.info.imported_name,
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
                edge.imported_name == "*" && edge.exported_name == origin.export_name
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
        let local_to_export_keys = indexes.local_keys(resolved.file_id);
        let mut namespace_roots = NamespaceRootTargets::new(graph, resolved, local_to_export_keys);
        for access in SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses)
            .ordinary_member_accesses()
        {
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

        credit_namespace_member_uses(graph, resolved, local_to_export_keys, &mut accessed_members);

        for access in SemanticFactView::new(&resolved.semantic_facts, &resolved.member_accesses)
            .qualified_class_member_accesses()
        {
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

    credit_holder_prototype_reads(graph, resolved_modules, indexes, &mut accessed_members);

    MemberAccessCollections {
        accessed_members,
        self_accessed_members,
        whole_object_used_exports,
    }
}

#[cfg(test)]
mod tests;
