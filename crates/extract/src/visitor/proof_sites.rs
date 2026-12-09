//! Facts for proof producer rules: top-level call declarators, the call of
//! `export default <call>`, and the type references that can forge a proof.
//!
//! The extractor records every type reference in a forging position. The
//! analysis resolves each one through imports and re-exports, and compares
//! the origin with the proof types of each rule.

use oxc_ast::ast::{
    Declaration, ExportDefaultDeclaration, Expression, FormalParameters, Function, Program,
    Statement, TSExternalModuleDeclaration, TSThisParameter, TSType, TSTypeName, TSTypeQuery,
    TSTypeReference, VariableDeclaration, VariableDeclarationKind,
};
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;

use fallow_types::extract::{CallDeclarator, ProofFacts, ProofTypeForm, ProofTypeSite};

use super::ModuleInfoExtractor;
use crate::js_text::JsText;

impl ModuleInfoExtractor {
    /// Record each top-level declarator whose whole initializer is a call,
    /// and the call of `export default <call>`.
    pub(super) fn record_program_proof_declarators(&mut self, program: &Program<'_>) {
        for statement in &program.body {
            let declaration = match statement {
                Statement::VariableDeclaration(declaration) => declaration,
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(declaration) => declaration,
                    _ => continue,
                },
                Statement::ExportDefaultDeclaration(export) => {
                    self.record_default_export_call(export);
                    continue;
                }
                _ => continue,
            };
            let is_const = declaration.kind == VariableDeclarationKind::Const;
            for declarator in &declaration.declarations {
                let (Some(id), Some(Expression::CallExpression(call))) = (
                    declarator.id.get_binding_identifier(),
                    declarator
                        .init
                        .as_ref()
                        .map(Expression::get_inner_expression),
                ) else {
                    continue;
                };
                self.proof_facts.call_declarators.push(CallDeclarator {
                    name: id.name.as_str().into(),
                    call_span_start: call.span.start,
                    is_const,
                });
            }
        }
    }

    fn record_default_export_call(&mut self, export: &ExportDefaultDeclaration<'_>) {
        if let Some(Expression::CallExpression(call)) = export
            .declaration
            .as_expression()
            .map(Expression::get_inner_expression)
        {
            self.proof_facts.default_export_call = Some(call.span.start);
        }
    }

    /// Record each type reference in `ty` as a site of `form`.
    pub(super) fn record_proof_type_sites(&mut self, form: ProofTypeForm, ty: &TSType<'_>) {
        let mut collector = TypeReferenceCollector {
            form,
            sites: &mut self.proof_facts.type_sites,
        };
        collector.visit_ts_type(ty);
    }

    /// Record the types of a definite assignment (`let x!: T`) and of an
    /// ambient variable (`declare const x: T`).
    pub(super) fn record_variable_proof_sites(&mut self, declaration: &VariableDeclaration<'_>) {
        for declarator in &declaration.declarations {
            let form = if declaration.declare {
                ProofTypeForm::DeclareVariable
            } else if declarator.definite {
                ProofTypeForm::DefiniteAssignment
            } else {
                continue;
            };
            if let Some(annotation) = &declarator.type_annotation {
                self.record_proof_type_sites(form, &annotation.type_annotation);
            }
        }
    }

    /// Record the return type of an ambient function:
    /// `declare function f(): T`.
    pub(super) fn record_function_proof_sites(&mut self, function: &Function<'_>) {
        if function.declare
            && let Some(annotation) = &function.return_type
        {
            self.record_proof_type_sites(
                ProofTypeForm::DeclareFunction,
                &annotation.type_annotation,
            );
        }
    }

    /// Record a module augmentation with a body:
    /// `declare module "specifier" { ... }`.
    pub(super) fn record_module_augmentation_site(
        &mut self,
        declaration: &TSExternalModuleDeclaration<'_>,
    ) {
        if declaration.body.is_none() {
            return;
        }
        self.proof_facts.type_sites.push(ProofTypeSite {
            form: ProofTypeForm::ModuleAugmentation,
            root_name: (&*declaration.id.value.text()).into(),
            member_path: Box::default(),
            span_start: declaration.span.start,
        });
    }
}

/// Collects the type references of one type. A parameter type of a function
/// type and a `typeof` query do not produce a value of the named type, so the
/// collector skips them.
struct TypeReferenceCollector<'s> {
    form: ProofTypeForm,
    sites: &'s mut Vec<ProofTypeSite>,
}

impl<'a> Visit<'a> for TypeReferenceCollector<'_> {
    fn visit_ts_type_reference(&mut self, reference: &TSTypeReference<'a>) {
        if let Some((root_name, member_path)) = type_name_parts(&reference.type_name)
            // `x as const` parses as a reference to the name `const`.
            && !(member_path.is_empty() && root_name == "const")
        {
            self.sites.push(ProofTypeSite {
                form: self.form,
                root_name: root_name.into(),
                member_path: member_path.into(),
                span_start: reference.type_name.span().start,
            });
        }
        if let Some(arguments) = &reference.type_arguments {
            self.visit_ts_type_parameter_instantiation(arguments);
        }
    }

    fn visit_formal_parameters(&mut self, _parameters: &FormalParameters<'a>) {}

    fn visit_ts_this_parameter(&mut self, _parameter: &TSThisParameter<'a>) {}

    fn visit_ts_type_query(&mut self, _query: &TSTypeQuery<'a>) {}
}

/// The root identifier and the dot-separated member path of a type name.
/// `None` for `this`.
fn type_name_parts<'n>(name: &'n TSTypeName<'_>) -> Option<(&'n str, String)> {
    match name {
        TSTypeName::IdentifierReference(identifier) => {
            Some((identifier.name.as_str(), String::new()))
        }
        TSTypeName::QualifiedName(qualified) => {
            let (root, mut members) = type_name_parts(&qualified.left)?;
            if !members.is_empty() {
                members.push('.');
            }
            members.push_str(qualified.right.name.as_str());
            Some((root, members))
        }
        TSTypeName::ThisExpression(_) => None,
    }
}

impl ModuleInfoExtractor {
    /// Append the proof facts of this script block to the module of an
    /// earlier block.
    pub(super) fn merge_proof_facts(&mut self, info: &mut fallow_types::extract::ModuleInfo) {
        let Some(facts) = module_facts(std::mem::take(&mut self.proof_facts)) else {
            return;
        };
        let merged = info.proof_facts.get_or_insert_with(Box::default);
        merged.call_declarators.extend(facts.call_declarators);
        merged.default_export_call = merged.default_export_call.or(facts.default_export_call);
        merged.type_sites.extend(facts.type_sites);
        merged.type_sites.sort_by_key(|site| site.span_start);
    }
}

/// The proof facts for `ModuleInfo`, with the type sites in source order.
/// `None` when every list is empty.
pub(super) fn module_facts(mut facts: ProofFacts) -> Option<Box<ProofFacts>> {
    if facts.is_empty() {
        return None;
    }
    facts.type_sites.sort_by_key(|site| site.span_start);
    Some(Box::new(facts))
}

/// Move every byte offset of the proof facts with `remap_start`.
pub(super) fn remap_starts(facts: &mut ProofFacts, remap_start: &mut impl FnMut(u32) -> u32) {
    for declarator in &mut facts.call_declarators {
        declarator.call_span_start = remap_start(declarator.call_span_start);
    }
    if let Some(start) = &mut facts.default_export_call {
        *start = remap_start(*start);
    }
    for site in &mut facts.type_sites {
        site.span_start = remap_start(site.span_start);
    }
}
