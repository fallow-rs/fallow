//! Builds the heritage of exported classes from the classes that the file
//! declares locally.

use fallow_types::extract::{ClassHeritageInfo, ExportName, MemberAccess, SemanticFact};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{LocalClassExportInfo, ModuleInfoExtractor, TypedPropertyExpansion};

/// The most exports of one local class that get a copy of its members and
/// heritage.
///
/// Real code exports a class under one or two names. Each export of the class
/// gets its own copy of the member list, so many export names of a class with
/// many members cost their product. Exports past the cap keep no members and
/// no heritage.
const MAX_ENRICHED_EXPORTS_PER_CLASS: usize = 32;

impl ModuleInfoExtractor {
    /// Complete the class data of the file after the walk: the heritage of
    /// exported classes, and the base class reads of unexported classes.
    pub(super) fn finalize_local_class_heritage(&mut self) {
        self.enrich_local_class_exports();
        self.lift_unexported_local_base_classes();
        self.record_unexported_subclass_this_accesses();
        self.resolve_pending_static_super_accesses();
    }

    fn enrich_local_class_exports(&mut self) {
        if self.local_class_exports.is_empty() {
            return;
        }

        // Skip type-only exports (for example a merged `export interface Foo`
        // beside `export class Foo`) when a value export with the same export
        // name and local class already owns the class members.
        let value_exported_classes: Vec<(ExportName, &str)> = self
            .exports
            .iter()
            .filter(|export| !export.is_type_only())
            .filter_map(|export| {
                let local_name = export.local_name()?;
                self.local_class_exports
                    .get_key_value(local_name)
                    .map(|(class_name, _)| (export.name.clone(), class_name.as_str()))
            })
            .collect();

        let mut heritage_names: FxHashSet<String> = self
            .class_heritage
            .iter()
            .map(|heritage| heritage.export_name.clone())
            .collect();
        let mut enriched_exports: FxHashMap<&str, usize> = FxHashMap::default();
        for export in &mut self.exports {
            let Some(local_name) = export.local_name() else {
                continue;
            };
            let Some((class_name, local_class)) =
                self.local_class_exports.get_key_value(local_name)
            else {
                continue;
            };
            if export.is_type_only()
                && value_exported_classes
                    .iter()
                    .any(|(name, local)| *local == class_name.as_str() && name == &export.name)
            {
                continue;
            }
            let enriched = enriched_exports.entry(class_name.as_str()).or_insert(0);
            if *enriched == MAX_ENRICHED_EXPORTS_PER_CLASS {
                continue;
            }
            *enriched += 1;

            if export.members().is_empty() {
                export.set_members(local_class.members.clone());
            }
            if export.super_class().is_none()
                && let Some(name) = &local_class.super_class
            {
                export.set_super_class(name.clone());
            }

            let export_name = export.name.to_string();
            if !heritage_names.contains(&export_name)
                && (local_class.super_class.is_some()
                    || !local_class.implemented_interfaces.is_empty()
                    || !local_class.instance_bindings.is_empty()
                    || !local_class.generic_instance_bindings.is_empty())
            {
                heritage_names.insert(export_name.clone());
                self.class_heritage.push(ClassHeritageInfo {
                    export_name,
                    super_class: local_class.super_class.clone(),
                    implements: local_class.implemented_interfaces.clone(),
                    type_parameters: local_class.type_parameters.clone(),
                    instance_bindings: local_class.instance_bindings.clone(),
                    super_class_type_args: local_class.super_class_type_args.clone(),
                    generic_instance_bindings: local_class.generic_instance_bindings.clone(),
                    binding_super_class: None,
                    extends_root: None,
                    local_base_extends: Vec::new(),
                    local_base_implements: Vec::new(),
                });
            }
        }
    }

    /// Fold each base class that the file declares but does not export into
    /// the heritage of its exported subclasses (issue #4199). The analysis
    /// finds a base class through its export key, so a class without an
    /// export name stops the walk up the `extends` chain. The subclass takes
    /// the instance bindings of the base (its own bindings win). The walk for
    /// inherited bindings continues at the base's own `extends` target, at any
    /// depth, through `binding_super_class`. The declared `super_class` stays,
    /// because the scoped `usedClassMembers` rules and the framework base
    /// checks match the declared name.
    ///
    /// A generic base stops the fold, because its bindings need the type
    /// arguments of the subclass. A name that the file also imports or
    /// exports stops the fold, because the analysis resolves that name itself.
    /// The walk for `extends_root` reads only names, so it also passes a
    /// generic base.
    fn lift_unexported_local_base_classes(&mut self) {
        if self.local_class_exports.is_empty() || self.class_heritage.is_empty() {
            return;
        }
        let exported_locals: FxHashSet<&str> = self
            .exports
            .iter()
            .filter_map(|export| export.local_name())
            .collect();
        let imported_locals: FxHashSet<&str> = self
            .imports
            .iter()
            .map(|import| import.local_name())
            .collect();

        for heritage in &mut self.class_heritage {
            heritage.extends_root = extends_root(
                heritage.super_class.as_deref(),
                &self.local_class_exports,
                &exported_locals,
                &imported_locals,
            );
            collect_local_base_names(
                heritage,
                &self.local_class_exports,
                &exported_locals,
                &imported_locals,
            );
            let mut visited: FxHashSet<String> = FxHashSet::default();
            let mut next = heritage.super_class.clone();
            let mut next_type_args = heritage.super_class_type_args.clone();
            let mut folded = false;
            while let Some(base_name) = next.clone() {
                if exported_locals.contains(base_name.as_str())
                    || imported_locals.contains(base_name.as_str())
                    || !visited.insert(base_name.clone())
                {
                    break;
                }
                let Some(base) = self.local_class_exports.get(&base_name) else {
                    break;
                };
                if !base.type_parameters.is_empty() {
                    break;
                }
                inherit_base_bindings(heritage, &base.instance_bindings);
                folded = true;
                next.clone_from(&base.super_class);
                next_type_args.clone_from(&base.super_class_type_args);
            }
            if folded && let Some(outer) = next {
                heritage.binding_super_class = Some((outer, next_type_args));
            }
        }
    }

    /// Record a `this` read of an unexported class also on the base class
    /// that declares the member: `this.find()?.setVip()` in
    /// `class Viewer extends Floor` gives `Floor.find().setVip`. The analysis
    /// resolves an exported class through its heritage, but an unexported
    /// class has no heritage, so the read reaches no return type without this
    /// access (issue #4312). The analysis then credits `setVip` on the
    /// declared return type of `Floor.find()`.
    ///
    /// The walk passes unexported local base classes. A class on the way that
    /// declares the member itself stops the walk, because its own declaration
    /// overrides the base. The walk ends at the first base that is not an
    /// unexported local class: an exported local class, an import, or any
    /// other name. A namespace base (`ns.Base`) gives no access.
    fn record_unexported_subclass_this_accesses(&mut self) {
        if self.local_class_exports.is_empty() {
            return;
        }
        let exported_locals: FxHashSet<&str> = self
            .exports
            .iter()
            .filter_map(|export| export.local_name())
            .collect();
        let mut accesses = Vec::new();
        for fact in &self.semantic_facts {
            let SemanticFact::ClassThisMemberAccess(access) = fact else {
                continue;
            };
            if exported_locals.contains(access.class_local_name.as_str()) {
                continue;
            }
            let Some(path) = access.object.strip_prefix("this.") else {
                continue;
            };
            let root = path.split_once('.').map_or(path, |(root, _)| root);
            let root = root.strip_suffix("()").unwrap_or(root);
            if root.is_empty() || root.contains(['(', ')', '#']) {
                continue;
            }
            if let Some(base) =
                self.member_declaring_base(&access.class_local_name, root, &exported_locals)
            {
                accesses.push(MemberAccess {
                    object: format!("{base}.{path}"),
                    member: access.member.clone(),
                });
            }
        }
        self.member_accesses.extend(accesses);
    }

    /// The first base of `class_name` that is not an unexported local class,
    /// from which the class inherits `member`, or `None` when a local class
    /// on the way declares `member`.
    fn member_declaring_base(
        &self,
        class_name: &str,
        member: &str,
        exported_locals: &FxHashSet<&str>,
    ) -> Option<String> {
        let mut visited: FxHashSet<&str> = FxHashSet::default();
        let mut current = class_name;
        loop {
            if !visited.insert(current) {
                return None;
            }
            let class = self.local_class_exports.get(current)?;
            if class.members.iter().any(|declared| declared.name == member) {
                return None;
            }
            let base = class.super_class.as_deref()?;
            if base.contains('.') {
                return None;
            }
            if exported_locals.contains(base) || !self.local_class_exports.contains_key(base) {
                return Some(base.to_string());
            }
            current = base;
        }
    }

    /// Resolve static `this.<path>` reads recorded by `record_class_this_facts`
    /// for subclasses whose own instance member shares the root name. Walks
    /// through unexported local base classes to resolve bindings declared on
    /// them directly, or emits `<base>.<path>` against the first exported or
    /// imported base class.
    fn resolve_pending_static_super_accesses(&mut self) {
        let pending_members = std::mem::take(&mut self.pending_static_super_member_accesses);
        let pending_whole = std::mem::take(&mut self.pending_static_super_whole_object_uses);
        if pending_members.is_empty() && pending_whole.is_empty() {
            return;
        }
        let exported_locals: FxHashSet<String> = self
            .exports
            .iter()
            .filter_map(|export| export.local_name().map(str::to_string))
            .collect();
        let imported_locals: FxHashSet<String> = self
            .imports
            .iter()
            .map(|import| import.local_name().to_string())
            .collect();

        let mut additional_accesses = Vec::new();
        let mut additional_typed_property_facts = Vec::new();
        for (super_local, path, member) in pending_members {
            for target in self.resolve_static_super_targets(
                &super_local,
                &path,
                &exported_locals,
                &imported_locals,
            ) {
                match self.expand_typed_property_compound(&target, None) {
                    TypedPropertyExpansion::Resolved(terminal, _, _) => {
                        additional_accesses.push(MemberAccess {
                            object: terminal,
                            member: member.clone(),
                        });
                    }
                    TypedPropertyExpansion::CrossModule {
                        type_name,
                        property_path,
                        ..
                    } => {
                        additional_typed_property_facts.push((
                            type_name,
                            property_path,
                            member.clone(),
                        ));
                    }
                    TypedPropertyExpansion::Opaque => {}
                }
                additional_accesses.push(MemberAccess {
                    object: target,
                    member: member.clone(),
                });
            }
        }
        self.member_accesses.extend(additional_accesses);
        for (type_name, property_path, member) in additional_typed_property_facts {
            self.record_typed_property_member_fact(type_name, property_path, member);
        }

        let mut additional_whole = Vec::new();
        for (super_local, path) in pending_whole {
            for target in self.resolve_static_super_targets(
                &super_local,
                &path,
                &exported_locals,
                &imported_locals,
            ) {
                if let TypedPropertyExpansion::Resolved(terminal, _, _) =
                    self.expand_typed_property_compound(&target, None)
                {
                    additional_whole.push(terminal);
                }
                additional_whole.push(target);
            }
        }
        self.whole_object_uses.extend(additional_whole);
    }

    /// Resolve `(super_local, path)` by walking unexported local base classes
    /// until either a local base binds the leading segment of `path` or an
    /// exported/imported base is reached.
    fn resolve_static_super_targets(
        &self,
        super_local: &str,
        path: &str,
        exported_locals: &FxHashSet<String>,
        imported_locals: &FxHashSet<String>,
    ) -> Vec<String> {
        let (first, rest) = path
            .split_once('.')
            .map_or((path, None), |(first, rest)| (first, Some(rest)));
        let mut root = first;
        while let Some(stripped) = root.strip_suffix("()").or_else(|| root.strip_suffix("[]")) {
            root = stripped;
        }
        let mut visited: FxHashSet<&str> = FxHashSet::default();
        let mut current = super_local;
        loop {
            if current.contains('.') || !visited.insert(current) {
                return Vec::new();
            }
            if exported_locals.contains(current)
                || imported_locals.contains(current)
                || !self.local_class_exports.contains_key(current)
            {
                return vec![format!("{current}.{path}")];
            }
            let Some(base) = self.local_class_exports.get(current) else {
                return Vec::new();
            };
            let matched: Vec<String> = base
                .instance_bindings
                .iter()
                .filter(|(name, _)| name == first)
                .map(|(_, bound_type)| match rest {
                    Some(rest) => format!("{bound_type}.{rest}"),
                    None => bound_type.clone(),
                })
                .collect();
            if !matched.is_empty() {
                return matched;
            }
            if base
                .members
                .iter()
                .any(|declared| declared.is_static && declared.name == root)
            {
                return Vec::new();
            }
            let Some(next) = base.super_class.as_deref() else {
                return Vec::new();
            };
            current = next;
        }
    }
}

/// Add each binding of a base class that the subclass does not declare.
fn inherit_base_bindings(heritage: &mut ClassHeritageInfo, base_bindings: &[(String, String)]) {
    for (field, type_name) in base_bindings {
        let shadowed = heritage
            .instance_bindings
            .iter()
            .any(|(existing, _)| existing == field)
            || heritage
                .generic_instance_bindings
                .iter()
                .any(|(existing, _)| existing == field);
        if !shadowed {
            heritage
                .instance_bindings
                .push((field.clone(), type_name.clone()));
        }
    }
}

/// Record the `extends` and `implements` names of each base class that the
/// file declares but does not export, from `super_class` up the chain. The
/// walk stops at the first other name and at a cycle.
fn collect_local_base_names(
    heritage: &mut ClassHeritageInfo,
    local_classes: &FxHashMap<String, LocalClassExportInfo>,
    exported_locals: &FxHashSet<&str>,
    imported_locals: &FxHashSet<&str>,
) {
    let mut visited: FxHashSet<&str> = FxHashSet::default();
    let mut current = heritage.super_class.as_deref();
    while let Some(name) = current {
        if exported_locals.contains(name) || imported_locals.contains(name) {
            break;
        }
        let Some(base) = local_classes.get(name) else {
            break;
        };
        if !visited.insert(name) {
            break;
        }
        heritage
            .local_base_implements
            .extend(base.implemented_interfaces.iter().cloned());
        if let Some(next) = &base.super_class {
            heritage.local_base_extends.push(next.clone());
        }
        current = base.super_class.as_deref();
    }
}

/// The first `extends` target past the base classes that the file declares
/// but does not export, or `None` when `super_class` is not such a base. A
/// cycle of local bases gives `None`.
fn extends_root(
    super_class: Option<&str>,
    local_classes: &FxHashMap<String, LocalClassExportInfo>,
    exported_locals: &FxHashSet<&str>,
    imported_locals: &FxHashSet<&str>,
) -> Option<String> {
    let mut visited: FxHashSet<&str> = FxHashSet::default();
    let mut current = super_class?;
    loop {
        if exported_locals.contains(current) || imported_locals.contains(current) {
            break;
        }
        let Some(base) = local_classes.get(current) else {
            break;
        };
        if !visited.insert(current) {
            return None;
        }
        current = base.super_class.as_deref()?;
    }
    (!visited.is_empty()).then(|| current.to_string())
}
