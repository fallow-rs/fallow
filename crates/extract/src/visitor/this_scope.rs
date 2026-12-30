//! Class scope qualifiers and class facts of `this` receivers (issue #1821).

use super::ModuleInfoExtractor;
use crate::js_text::JsText;
use crate::{ClassThisMemberAccessFact, ClassThisWholeObjectUseFact, SemanticFact};
use oxc_ast::ast::{BindingPattern, Class, ClassElement};
use rustc_hash::FxHashSet;

/// Collect the non-static member names declared directly by `class` (methods,
/// getters, setters, fields, accessor properties, and constructor parameter
/// properties) so `this.<member>` in a subclass does not credit a superclass
/// member with the same name.
pub(super) fn collect_class_own_instance_members(class: &Class<'_>) -> FxHashSet<String> {
    let mut members = FxHashSet::default();
    for element in &class.body.body {
        match element {
            ClassElement::MethodDefinition(method) if !method.r#static => {
                if method.kind == oxc_ast::ast::MethodDefinitionKind::Constructor {
                    for param in &method.value.params.items {
                        if (param.accessibility.is_some() || param.readonly)
                            && let BindingPattern::BindingIdentifier(id) = &param.pattern
                        {
                            members.insert(id.name.to_string());
                        }
                    }
                } else if let Some(name) = method.key.static_name() {
                    members.insert(name.text().into_owned());
                }
            }
            ClassElement::PropertyDefinition(prop) if !prop.r#static => {
                if let Some(name) = prop.key.static_name() {
                    members.insert(name.text().into_owned());
                }
            }
            ClassElement::AccessorProperty(prop) if !prop.r#static => {
                if let Some(name) = prop.key.static_name() {
                    members.insert(name.text().into_owned());
                }
            }
            _ => {}
        }
    }
    members
}

/// Collect the static member names declared directly by `class` (methods,
/// getters, setters, fields, and accessor properties) so a static `this.<name>`
/// fallback to a superclass skips members that the subclass itself defines.
fn collect_class_own_static_members(class: &Class<'_>) -> FxHashSet<String> {
    let mut members = FxHashSet::default();
    for element in &class.body.body {
        match element {
            ClassElement::MethodDefinition(method) if method.r#static => {
                if let Some(name) = method.key.static_name() {
                    members.insert(name.text().into_owned());
                }
            }
            ClassElement::PropertyDefinition(prop) if prop.r#static => {
                if let Some(name) = prop.key.static_name() {
                    members.insert(name.text().into_owned());
                }
            }
            ClassElement::AccessorProperty(prop) if prop.r#static => {
                if let Some(name) = prop.key.static_name() {
                    members.insert(name.text().into_owned());
                }
            }
            _ => {}
        }
    }
    members
}

/// Resolution outcome for a `this@<scope>` spelling inside `record_class_this_facts`.
enum ClassThisFactResolution<'a> {
    /// Emit `ClassThisMemberAccess` / `ClassThisWholeObjectUse` with `this.<path>`.
    ClassFact(&'a str),
    /// The class declares an own instance member with the same root name (so a
    /// `ClassThis*` fact would resolve to the instance type), does not declare
    /// an own static member with that name, and extends a superclass: forward
    /// the access directly to `<super_local>.<path>`.
    SuperFallback(&'a str),
    /// Suppress emission to avoid crediting a same-named instance member.
    Skip,
}

/// Classify a `this@<scope>` spelling inside `record_class_this_facts`.
/// The analysis keeps one binding per name for static and instance members, so
/// a static read of a name that the class declares as an instance member would
/// resolve to the instance type (issue #7995). When the class extends a base
/// class and declares no static member with that name, forward the read to the
/// base class so inherited static members keep their credit.
fn classify_class_this_spelling<'a>(
    spelling: &'a str,
    instance_prefix: &str,
    static_prefix: &str,
    has_super_local: bool,
    own_instance_members: &std::cell::LazyCell<
        FxHashSet<String>,
        impl FnOnce() -> FxHashSet<String>,
    >,
    own_static_members: &std::cell::LazyCell<FxHashSet<String>, impl FnOnce() -> FxHashSet<String>>,
) -> ClassThisFactResolution<'a> {
    if let Some(path) = spelling.strip_prefix(static_prefix) {
        let mut root = path.split('.').next().unwrap_or(path);
        while let Some(stripped) = root.strip_suffix("()").or_else(|| root.strip_suffix("[]")) {
            root = stripped;
        }
        if own_instance_members.contains(root) {
            if has_super_local && !root.starts_with('#') && !own_static_members.contains(root) {
                return ClassThisFactResolution::SuperFallback(path);
            }
            return ClassThisFactResolution::Skip;
        }
        ClassThisFactResolution::ClassFact(path)
    } else if let Some(path) = spelling.strip_prefix(instance_prefix) {
        ClassThisFactResolution::ClassFact(path)
    } else {
        ClassThisFactResolution::Skip
    }
}

impl ModuleInfoExtractor {
    /// Credit a `super.<member>` or inherited `this.<member>` read against the
    /// enclosing class's `extends` target. Skips `this.<member>` in static
    /// contexts and for members declared directly by the subclass so overrides
    /// and own fields do not credit dead superclass members.
    pub(super) fn record_superclass_member_access(
        &mut self,
        object: &oxc_ast::ast::Expression<'_>,
        member: &str,
    ) {
        if matches!(object, oxc_ast::ast::Expression::Super(_))
            && let Some(Some(entry)) = self.class_super_stack.last().cloned()
        {
            self.member_accesses.push(crate::MemberAccess {
                object: entry.super_local.clone(),
                member: member.to_string(),
            });
            if let Some(target_reference_span) = entry.origin {
                self.pending_subclass_member_accesses
                    .push(super::PendingSubclassMemberAccess {
                        proof: super::SubclassAccessProof::Known(super::BindingClassProof {
                            builtin_containers: std::sync::Arc::default(),
                            target_name: entry.super_local,
                            target_reference_span,
                            requirements: super::BindingRequirements::Empty,
                        }),
                        member: member.to_string(),
                    });
            }
        } else if matches!(object, oxc_ast::ast::Expression::ThisExpression(_))
            && self.independent_this_depth == 0
            && self.static_class_member_depth == 0
            && let Some(Some(entry)) = self.class_super_stack.last()
            && !entry.own_instance_members.contains(member)
        {
            self.member_accesses.push(crate::MemberAccess {
                object: entry.super_local.clone(),
                member: member.to_string(),
            });
        }
    }

    /// Build the class-scoped `binding_target_names` key for a `this.<suffix>`
    /// member in the active receiver context (instance or static). Inside a
    /// class body, instance members use `this@<id>.<suffix>` and static members
    /// use `this@<id>:static.<suffix>` so two classes in one module with a
    /// same-named field do not collide in the module-flat map (issue #1821,
    /// Fix B) and static `this` does not resolve against same-named instance
    /// bindings (issue #7995). Module-level `this` keeps the plain
    /// `this.<suffix>` spelling. `strip_this_scope_qualifiers` removes the
    /// qualifier before a spelling reaches `ModuleInfo`.
    pub(super) fn this_member_key(&self, suffix: &str) -> String {
        self.this_member_key_for(suffix, self.static_class_member_depth > 0)
    }

    /// Build the class-scoped `binding_target_names` key for a `this.<suffix>`
    /// member with an explicit static flag, for class pre-seeding where
    /// `static_class_member_depth` does not reflect the member being seeded.
    pub(super) fn this_member_key_for(&self, suffix: &str, is_static: bool) -> String {
        match self.class_scope_stack.last() {
            Some(id) if is_static => format!("this@{id}:static.{suffix}"),
            Some(id) => format!("this@{id}.{suffix}"),
            None => format!("this.{suffix}"),
        }
    }

    /// Qualify a `this.`-rooted access / whole-object / iteration-receiver
    /// spelling with the enclosing class scope id so it resolves against the
    /// same class's qualified `binding_target_names` keys (issue #1821). A no-op
    /// for the bare `this` object (single segment, so the per-file self-access
    /// credit keyed on `object == "this"` is untouched), any non-`this`
    /// spelling, an already-qualified `this@<id>.` spelling, and module-level
    /// `this` (no active class scope). Paired with `strip_this_scope_qualifiers`
    /// at emission.
    ///
    /// A `function` or an object-literal method inside a class method has its
    /// own `this`, which is not the class instance. There the spelling gets
    /// `INDEPENDENT_THIS_SCOPE_ID`, which no class scope uses. So the access
    /// gives no class `this` fact and resolves through no class binding key
    /// (issue #4351).
    ///
    /// Inside a static method, static getter/setter, static field initializer,
    /// static accessor, or static block, `this` refers to the class itself
    /// rather than an instance, so the spelling gets the `this@<id>:static.`
    /// prefix. It resolves only against static bindings of that class.
    /// `record_class_this_facts` gives no fact when the class declares an
    /// instance member with the same name (issue #7995).
    pub(super) fn qualify_this_scope(&self, spelling: &str) -> String {
        if let Some(id) = self.class_scope_stack.last()
            && let Some(rest) = spelling.strip_prefix("this.")
        {
            if self.independent_this_depth > 0 {
                return format!("this@{INDEPENDENT_THIS_SCOPE_ID}.{rest}");
            }
            if self.static_class_member_depth > 0 {
                return format!("this@{id}:static.{rest}");
            }
            return format!("this@{id}.{rest}");
        }
        spelling.to_string()
    }

    /// Preserve exact enclosing-class provenance before internal `this@<id>`
    /// qualifiers are removed for legacy consumers.
    pub(super) fn record_class_this_facts(
        &mut self,
        class: &oxc_ast::ast::Class<'_>,
        scope_id: u32,
        member_access_start: usize,
        whole_object_start: usize,
    ) {
        let instance_prefix = format!("this@{scope_id}.");
        let static_prefix = format!("this@{scope_id}:static.");
        let super_local = self
            .class_super_stack
            .last()
            .and_then(|entry| entry.as_ref())
            .map(|entry| entry.super_local.clone())
            .filter(|name| !name.contains('.'));
        let own_instance_members =
            std::cell::LazyCell::new(|| collect_class_own_instance_members(class));
        let own_static_members =
            std::cell::LazyCell::new(|| collect_class_own_static_members(class));
        let has_super_local = super_local.is_some();
        let class_local_name = class
            .id
            .as_ref()
            .map_or_else(|| "default".to_string(), |id| id.name.to_string());

        for access in &self.member_accesses[member_access_start..] {
            match classify_class_this_spelling(
                &access.object,
                &instance_prefix,
                &static_prefix,
                has_super_local,
                &own_instance_members,
                &own_static_members,
            ) {
                ClassThisFactResolution::ClassFact(path) => {
                    self.semantic_facts
                        .push(SemanticFact::ClassThisMemberAccess(
                            ClassThisMemberAccessFact {
                                class_local_name: class_local_name.clone(),
                                object: format!("this.{path}"),
                                member: access.member.clone(),
                            },
                        ));
                }
                ClassThisFactResolution::SuperFallback(path) => {
                    if let Some(base) = super_local.as_deref() {
                        self.pending_static_super_member_accesses.push((
                            base.to_string(),
                            path.to_string(),
                            access.member.clone(),
                        ));
                    }
                }
                ClassThisFactResolution::Skip => {}
            }
        }

        for object in &self.whole_object_uses[whole_object_start..] {
            match classify_class_this_spelling(
                object,
                &instance_prefix,
                &static_prefix,
                has_super_local,
                &own_instance_members,
                &own_static_members,
            ) {
                ClassThisFactResolution::ClassFact(path) => {
                    self.semantic_facts
                        .push(SemanticFact::ClassThisWholeObjectUse(
                            ClassThisWholeObjectUseFact {
                                class_local_name: class_local_name.clone(),
                                object: format!("this.{path}"),
                            },
                        ));
                }
                ClassThisFactResolution::SuperFallback(path) => {
                    if let Some(base) = super_local.as_deref() {
                        self.pending_static_super_whole_object_uses
                            .push((base.to_string(), path.to_string()));
                    }
                }
                ClassThisFactResolution::Skip => {}
            }
        }
    }

    /// Give credit to the held bare `this` reads (issue #4351), then strip the
    /// scope qualifiers. Called last, before any spelling is emitted.
    pub(super) fn finish_this_reads(&mut self) {
        self.resolve_independent_this_reads();
        self.strip_this_scope_qualifiers();
    }

    /// Rewrite every internal `this@<id>.` scope qualifier (issue #1821) back to
    /// a plain `this.` across the emitted `member_accesses` and
    /// `whole_object_uses`, so no persisted spelling and no downstream consumer
    /// (core member self-access `== "this"`, heritage `!= "this"`,
    /// `unused_component_output` `this.<name>`, SFC template `starts_with("this.")`)
    /// ever sees the qualifier. Called last in `finalize_resolution_phase`, after
    /// every resolution pass that relies on the per-class keys, so the strip is
    /// invariant across the `into_module_info` and `merge_into` (SFC) paths.
    fn strip_this_scope_qualifiers(&mut self) {
        for access in &mut self.member_accesses {
            strip_this_scope_qualifier(&mut access.object);
        }
        for whole in &mut self.whole_object_uses {
            strip_this_scope_qualifier(whole);
        }
    }
}

/// The `this@<id>` scope id of a `this` receiver in a function with its own
/// `this` inside a class body. Class scope ids start at 1, so no class uses it.
const INDEPENDENT_THIS_SCOPE_ID: u32 = 0;

/// Strip a leading `this@<id>` scope qualifier back to `this` (issue #1821),
/// leaving any non-`this@` spelling untouched. `@` cannot appear in a JS
/// identifier or dotted member path, so the marker is unambiguous, and it is
/// only ever produced for multi-segment `this.<path>` spellings, so a `.`
/// always follows the id. The `else` arm is defensive and unreachable in
/// practice.
fn strip_this_scope_qualifier(spelling: &mut String) {
    let Some(rest) = spelling.strip_prefix("this@") else {
        return;
    };
    if let Some(dot) = rest.find('.') {
        let mut rebuilt = String::with_capacity("this".len() + rest.len() - dot);
        rebuilt.push_str("this");
        rebuilt.push_str(&rest[dot..]);
        *spelling = rebuilt;
    } else {
        *spelling = "this".to_string();
    }
}
