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
    /// prefix. It resolves only against static bindings of that class and emits
    /// no instance `ClassThisMemberAccess` / `ClassThisWholeObjectUse` fact
    /// (issue #7995).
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
        let prefix = format!("this@{scope_id}.");
        let class_local_name = class
            .id
            .as_ref()
            .map_or_else(|| "default".to_string(), |id| id.name.to_string());

        let member_facts = self.member_accesses[member_access_start..]
            .iter()
            .filter_map(|access| {
                let rest = access.object.strip_prefix(&prefix)?;
                Some(SemanticFact::ClassThisMemberAccess(
                    ClassThisMemberAccessFact {
                        class_local_name: class_local_name.clone(),
                        object: format!("this.{rest}"),
                        member: access.member.clone(),
                    },
                ))
            });
        self.semantic_facts.extend(member_facts);

        let whole_object_facts = self.whole_object_uses[whole_object_start..]
            .iter()
            .filter_map(|object| {
                let rest = object.strip_prefix(&prefix)?;
                Some(SemanticFact::ClassThisWholeObjectUse(
                    ClassThisWholeObjectUseFact {
                        class_local_name: class_local_name.clone(),
                        object: format!("this.{rest}"),
                    },
                ))
            });
        self.semantic_facts.extend(whole_object_facts);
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
