//! Import forwards, local export specifiers, Lit custom elements, and side-effect
//! registrations that the extractor resolves after the walk.

use super::*;

impl ModuleInfoExtractor {
    /// The named or default import that a top-level `local_name` binds, unless
    /// a local declaration of the same name owns the binding.
    fn forwardable_import(&self, local_name: &str) -> Option<ForwardableImport> {
        if self.local_declaration_names.contains(local_name) {
            return None;
        }
        self.imports_for_local(local_name).find_map(|import| {
            let imported_name = match import.imported_name() {
                ImportedName::Named(name) => name.to_owned(),
                ImportedName::Default => "default".to_string(),
                ImportedName::Namespace | ImportedName::SideEffect => return None,
            };
            Some(ForwardableImport {
                source: import.source.clone(),
                imported_name,
                is_type_only: import.is_type_only,
            })
        })
    }

    /// Record a re-export of `import` under `exported_name`.
    ///
    /// The unresolvable literal lives in the matching import statement, not in
    /// the export statement, so a cross-statement source anchor would smear
    /// suppression coverage across unrelated lines. Both extra spans stay
    /// empty and consumers fall back to the export span.
    fn push_import_forward(
        &mut self,
        import: ForwardableImport,
        exported_name: String,
        is_type_only: bool,
        span: Span,
    ) {
        self.re_exports.push(ReExportInfo {
            source: import.source,
            imported_name: import.imported_name,
            exported_name,
            is_type_only: is_type_only || import.is_type_only,
            span,
            ..Default::default()
        });
    }

    /// Record `name` as a top-level value name, and return it. A named
    /// `export default class` or `function` declares a value name that a
    /// local `export { X as Y }` can export again.
    pub(super) fn record_module_value_name(&mut self, name: &str) -> String {
        self.module_value_names.insert(name.to_string());
        name.to_string()
    }

    /// Whether a top-level `interface` or `type` alias declares `name`, and
    /// no top-level value declaration does.
    fn is_module_type_only_name(&self, name: &str) -> bool {
        self.module_type_names.contains(name) && !self.module_value_names.contains(name)
    }

    pub(crate) fn resolve_pending_local_export_specifiers(&mut self) {
        self.resolve_pending_binding_forwards();
        let pending = std::mem::take(&mut self.pending_local_export_specifiers);
        for spec in pending {
            let forward = self.forwardable_import(&spec.local_name).filter(|import| {
                spec.is_type_only
                    || import.is_type_only
                    || !self.flags.contains(VisitorFlags::SVELTE_INSTANCE_SCRIPT)
            });
            if let Some(import) = forward {
                self.push_import_forward(import, spec.exported_name, spec.is_type_only, spec.span);
            } else {
                let is_type_only =
                    spec.is_type_only || self.is_module_type_only_name(&spec.local_name);
                self.exports.push(
                    ExportInfo::new(
                        ExportName::Named(spec.exported_name),
                        is_type_only,
                        spec.span,
                    )
                    .with_local_name(Some(spec.local_name)),
                );
            }
        }
    }

    /// Turn `export default x` and `export = x` of an imported binding into a
    /// re-export of `default`, the same record that `export { x as default }`
    /// makes. The graph then credits the importers of this file to the
    /// original export (issue #3392).
    ///
    /// `export = x` also flags the file as carrying CommonJS exports: the
    /// whole module object is `x`, so a member read on a require binding of
    /// this file reads a member of the forwarded default export.
    fn resolve_pending_binding_forwards(&mut self) {
        let pending = std::mem::take(&mut self.pending_binding_forwards);
        for forward in pending {
            match forward {
                PendingBindingForward::ExportDefault { local_name } => {
                    let Some(import) = self.forwardable_import(&local_name) else {
                        continue;
                    };
                    let Some(index) = self.exports.iter().position(|export| {
                        matches!(export.name, ExportName::Default)
                            && export.local_name() == Some(local_name.as_str())
                    }) else {
                        continue;
                    };
                    let export = self.exports.remove(index);
                    self.push_import_forward(
                        import,
                        "default".to_string(),
                        export.is_type_only(),
                        export.span,
                    );
                }
                PendingBindingForward::ExportAssignment { local_name, span } => {
                    let Some(import) = self.forwardable_import(&local_name) else {
                        continue;
                    };
                    self.flags = self
                        .flags
                        .with(crate::visitor::VisitorFlags::HAS_CJS_EXPORTS);
                    self.push_import_forward(import, "default".to_string(), false, span);
                }
            }
        }
    }

    fn is_lit_custom_element_decorator(&self, decorator: &LitCustomElementDecorator) -> bool {
        const LIT_DECORATOR_SOURCES: &[&str] =
            &["lit/decorators.js", "lit/decorators/custom-element.js"];

        if !self.has_import_flag(ImportPresenceFlags::HAS_LIT_DECORATOR) {
            return false;
        }
        let local_name = match decorator {
            LitCustomElementDecorator::Named { local_name }
            | LitCustomElementDecorator::Namespace { local_name } => local_name.as_str(),
        };
        self.imports_for_local(local_name).any(|import| {
            LIT_DECORATOR_SOURCES.contains(&import.source.as_str())
                && match decorator {
                    LitCustomElementDecorator::Named { .. } => matches!(
                        import.imported_name(),
                        ImportedName::Named(name) if name == "customElement"
                    ),
                    LitCustomElementDecorator::Namespace { .. } => {
                        matches!(import.imported_name(), ImportedName::Namespace)
                    }
                }
        })
    }

    pub(super) fn is_node_module_register(&self, local_name: &str, via_namespace: bool) -> bool {
        const NODE_MODULE_SOURCES: &[&str] = &["node:module", "module"];

        if !self.has_import_flag(ImportPresenceFlags::HAS_NODE_MODULE) {
            return false;
        }
        self.imports_for_local(local_name).any(|import| {
            NODE_MODULE_SOURCES.contains(&import.source.as_str())
                && if via_namespace {
                    matches!(import.imported_name(), ImportedName::Namespace)
                } else {
                    matches!(
                        import.imported_name(),
                        ImportedName::Named(name) if name == "register"
                    )
                }
        })
    }

    fn apply_lit_custom_element_candidates(&mut self) {
        if self.lit_custom_element_candidates.is_empty() {
            return;
        }

        let mut class_names = Vec::new();
        let mut anonymous_default_indices = Vec::new();
        let mut registrations = Vec::new();
        for candidate in &self.lit_custom_element_candidates {
            if !self.is_lit_custom_element_decorator(&candidate.decorator) {
                continue;
            }
            // Record the registration for the Lit `unrendered-component` arm, but
            // only when a static tag literal was recoverable (a computed tag is
            // not flaggable). The class-local name drives the public-API abstain.
            if let Some(tag) = &candidate.tag {
                let class_local_name = match &candidate.target {
                    SideEffectRegistrationTarget::LocalClass(name) => name.clone(),
                    SideEffectRegistrationTarget::AnonymousDefaultExport(_) => String::new(),
                };
                registrations.push(fallow_types::extract::RegisteredCustomElement {
                    tag: tag.clone(),
                    class_local_name,
                    span_start: candidate.span_start,
                });
            }
            match &candidate.target {
                SideEffectRegistrationTarget::LocalClass(class_name) => {
                    class_names.push(class_name.clone());
                }
                SideEffectRegistrationTarget::AnonymousDefaultExport(index) => {
                    anonymous_default_indices.push(*index);
                }
            }
        }

        self.registered_custom_elements.extend(registrations);
        self.side_effect_registered_class_names.extend(class_names);
        for index in anonymous_default_indices {
            if let Some(export) = self.exports.get_mut(index) {
                export.mark_side_effect_used();
            }
        }
    }

    pub(super) fn record_lit_custom_element_candidate(
        &mut self,
        decorator: LitCustomElementDecorator,
        target: SideEffectRegistrationTarget,
        tag: Option<String>,
        span_start: u32,
    ) {
        self.lit_custom_element_candidates
            .push(LitCustomElementCandidate {
                decorator,
                target,
                tag,
                span_start,
            });
    }

    pub(super) fn apply_side_effect_registrations(&mut self) {
        self.apply_lit_custom_element_candidates();
        if self.side_effect_registered_class_names.is_empty() {
            return;
        }
        for export in &mut self.exports {
            let Some(local_name) = export.local_name() else {
                continue;
            };
            if self.side_effect_registered_class_names.contains(local_name) {
                export.mark_side_effect_used();
            }
        }
    }
}
