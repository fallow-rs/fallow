//! Facts for proof producer rules: top-level call declarators, the call of
//! `export default <call>`, the type references that can forge a proof, and
//! the module-scope type aliases that name such types.
//!
//! The extractor records a type reference only in a position that makes a
//! value of the referenced type. The semantic pass then drops each reference
//! whose root resolves to an inner binding, such as a type parameter that
//! shadows an imported proof type. A root that no binding of the script
//! declares stays: another script block of the same component can import
//! it. The semantic pass also drops each reference inside a value wrapper
//! such as `Promise<T>` when a binding of the script declares the wrapper
//! name. The analysis resolves each remaining reference through imports,
//! re-exports and type aliases, and compares the origin with the proof
//! types of each rule.

use oxc_ast::ast::{
    CallExpression, Declaration, ExportDefaultDeclaration, Expression, Function, FunctionType,
    Program, Statement, TSExternalModuleDeclaration, TSImportType, TSImportTypeQualifier,
    TSNamespaceDeclaration, TSNamespaceDeclarationBody, TSTupleElement, TSType,
    TSTypeAliasDeclaration, TSTypeName, TSTypeOperatorOperator, TSTypeReference,
    VariableDeclaration, VariableDeclarationKind,
};
use oxc_span::Span;
use rustc_hash::FxHashSet;

use fallow_types::extract::{
    CallDeclarator, ProofFacts, ProofTypeAlias, ProofTypeForm, ProofTypeSite, ProofTypeTarget,
};

use super::ModuleInfoExtractor;
use crate::js_text::JsText;

/// Global generic types whose type arguments are the type of the value that
/// they hold or return. A type argument of any other generic type, such as a
/// consumer `Sink<T> = (value: T) => void`, does not make a value of the
/// argument type. A local or imported type with one of these names is not
/// the global type.
const VALUE_WRAPPERS: &[&str] = &[
    "Array",
    "Awaited",
    "NonNullable",
    "Promise",
    "PromiseLike",
    "Readonly",
    "ReadonlyArray",
];

/// The visitor state that the semantic pass reads to filter the proof facts.
#[derive(Default)]
pub(super) struct ProofScan {
    /// The identifier spans of the recorded type name roots and of the value
    /// wrapper names.
    candidates: FxHashSet<Span>,
    /// The value wrapper names around the type that the collection visits.
    wrappers: Vec<Span>,
    /// Each value wrapper name and the start of a recorded type inside it.
    /// The type stays only when the wrapper name is the global type.
    wrapped: Vec<(Span, u32)>,
    /// The start of each target of each type alias in `proof_facts`.
    alias_starts: Vec<Box<[u32]>>,
    /// Whether the program is a declaration file, where each declaration
    /// is ambient.
    ambient_file: bool,
    /// The number of `declare namespace` bodies around the visited node.
    /// Each declaration inside such a body is ambient.
    declared_namespace_depth: u32,
}

impl ModuleInfoExtractor {
    /// Record each top-level declarator whose whole initializer is a call,
    /// the call of `export default <call>`, and each module-scope type alias
    /// that names a type in a value position.
    pub(super) fn record_program_proof_declarators(&mut self, program: &Program<'_>) {
        self.proof_scan.ambient_file = program.source_type.is_typescript_definition();
        for statement in &program.body {
            let declaration = match statement {
                Statement::VariableDeclaration(declaration) => declaration,
                Statement::TSTypeAliasDeclaration(alias) => {
                    self.record_proof_type_alias(alias);
                    continue;
                }
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(declaration) => declaration,
                    Declaration::TSTypeAliasDeclaration(alias) => {
                        self.record_proof_type_alias(alias);
                        continue;
                    }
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
                let (Some(id), Some(call)) = (
                    declarator.id.get_binding_identifier(),
                    declarator.init.as_ref().and_then(whole_call),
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
        if let Some(call) = export.declaration.as_expression().and_then(whole_call) {
            self.proof_facts.default_export_call = Some(call.span.start);
        }
    }

    fn record_proof_type_alias(&mut self, alias: &TSTypeAliasDeclaration<'_>) {
        let mut targets = Vec::new();
        let mut starts = Vec::new();
        self.collect_value_types(&alias.type_annotation, &mut |target, start| {
            targets.push(target);
            starts.push(start);
        });
        if !targets.is_empty() {
            self.proof_facts.type_aliases.push(ProofTypeAlias {
                name: alias.id.name.as_str().into(),
                targets,
            });
            self.proof_scan.alias_starts.push(starts.into());
        }
    }

    /// Record each type reference in a value position of `ty` as a site of
    /// `form`.
    pub(super) fn record_proof_type_sites(&mut self, form: ProofTypeForm, ty: &TSType<'_>) {
        let mut sites = Vec::new();
        self.collect_value_types(ty, &mut |target, span_start| {
            sites.push(ProofTypeSite {
                form,
                target,
                span_start,
            });
        });
        self.proof_facts.type_sites.extend(sites);
    }

    /// Record the types of a definite assignment (`let x!: T`) and of an
    /// ambient variable. A variable is ambient with `declare`, and without
    /// an initializer in an ambient context: a declaration file, a
    /// `declare namespace` body or a module augmentation. A `const` without
    /// an initializer is ambient too: TypeScript accepts it only in an
    /// ambient context.
    pub(super) fn record_variable_proof_sites(&mut self, declaration: &VariableDeclaration<'_>) {
        let uninitialized_is_ambient = self.proof_scan.ambient_file
            || self.proof_scan.declared_namespace_depth > 0
            || self.ambient_module_depth > 0
            || declaration.kind == VariableDeclarationKind::Const;
        for declarator in &declaration.declarations {
            let form =
                if declaration.declare || (declarator.init.is_none() && uninitialized_is_ambient) {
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

    /// Record the return type of a function declaration without a body:
    /// `declare function f(): T`, `function f(): T;` in a declaration file,
    /// and an overload signature. A method without a body, such as an
    /// abstract method, has another function type and is not recorded.
    pub(super) fn record_function_proof_sites(&mut self, function: &Function<'_>) {
        if (function.declare || function.r#type == FunctionType::TSDeclareFunction)
            && let Some(annotation) = &function.return_type
        {
            self.record_proof_type_sites(
                ProofTypeForm::DeclareFunction,
                &annotation.type_annotation,
            );
        }
    }

    /// Record a module augmentation with a body,
    /// `declare module "specifier" { ... }`, and the types that its body
    /// declares. TypeScript treats the syntax as an augmentation only in a
    /// module file. In a script file it declares an ambient module, which
    /// changes no existing type, so it is not recorded.
    pub(super) fn record_module_augmentation_site(
        &mut self,
        declaration: &TSExternalModuleDeclaration<'_>,
    ) {
        let Some(body) = &declaration.body else {
            return;
        };
        if !self.is_module_file || self.ambient_module_depth > 0 {
            return;
        }
        let mut declared = Vec::new();
        augmented_names(&body.body, "", 0, &mut declared);
        if declared.is_empty() {
            return;
        }
        self.proof_facts.type_sites.push(ProofTypeSite {
            form: ProofTypeForm::ModuleAugmentation,
            target: ProofTypeTarget::Augmentation {
                specifier: (&*declaration.id.value.text()).into(),
                declared,
            },
            span_start: declaration.span.start,
        });
    }

    /// Call `found` with each type that `ty` names in a position that makes
    /// a value of that type, and the start byte of the name. The positions
    /// are the type itself, the members of a union or an intersection, a
    /// parenthesized type, the element types of an array or a tuple, a
    /// `readonly` array, the return type of a function type, and the type
    /// arguments of [`VALUE_WRAPPERS`]. `keyof`, indexed access, `typeof`,
    /// conditional and mapped types, object type literals, parameter types
    /// and the type arguments of other generic types are not such
    /// positions. The root span of each name is a candidate for the
    /// module-scope check of the semantic pass.
    fn collect_value_types(
        &mut self,
        ty: &TSType<'_>,
        found: &mut impl FnMut(ProofTypeTarget, u32),
    ) {
        match ty {
            TSType::TSTypeReference(reference) => self.collect_type_reference(reference, found),
            TSType::TSImportType(import) => {
                self.record_wrapped(import.span.start);
                found(import_type_target(import), import.span.start);
            }
            TSType::TSUnionType(union) => {
                for member in &union.types {
                    self.collect_value_types(member, found);
                }
            }
            TSType::TSIntersectionType(intersection) => {
                for member in &intersection.types {
                    self.collect_value_types(member, found);
                }
            }
            TSType::TSParenthesizedType(parenthesized) => {
                self.collect_value_types(&parenthesized.type_annotation, found);
            }
            TSType::TSArrayType(array) => self.collect_value_types(&array.element_type, found),
            TSType::TSTupleType(tuple) => {
                for element in &tuple.element_types {
                    self.collect_tuple_element(element, found);
                }
            }
            TSType::TSNamedTupleMember(member) => {
                self.collect_tuple_element(&member.element_type, found);
            }
            TSType::TSTypeOperatorType(operator)
                if operator.operator == TSTypeOperatorOperator::Readonly =>
            {
                self.collect_value_types(&operator.type_annotation, found);
            }
            TSType::TSFunctionType(function) => {
                self.collect_value_types(&function.return_type.type_annotation, found);
            }
            _ => {}
        }
    }

    fn collect_tuple_element(
        &mut self,
        element: &TSTupleElement<'_>,
        found: &mut impl FnMut(ProofTypeTarget, u32),
    ) {
        match element {
            TSTupleElement::TSOptionalType(optional) => {
                self.collect_value_types(&optional.type_annotation, found);
            }
            TSTupleElement::TSRestType(rest) => {
                self.collect_value_types(&rest.type_annotation, found);
            }
            _ => {
                if let Some(ty) = element.as_ts_type() {
                    self.collect_value_types(ty, found);
                }
            }
        }
    }

    fn collect_type_reference(
        &mut self,
        reference: &TSTypeReference<'_>,
        found: &mut impl FnMut(ProofTypeTarget, u32),
    ) {
        let Some((root, root_span, member_path)) = type_name_parts(&reference.type_name) else {
            return;
        };
        // `x as const` parses as a reference to the name `const`.
        if member_path.is_empty() && root == "const" {
            return;
        }
        if member_path.is_empty()
            && VALUE_WRAPPERS.contains(&root)
            && let Some(arguments) = &reference.type_arguments
        {
            self.proof_scan.wrappers.push(root_span);
            for argument in &arguments.params {
                self.collect_value_types(argument, found);
            }
            self.proof_scan.wrappers.pop();
        }
        self.proof_scan.candidates.insert(root_span);
        self.record_wrapped(root_span.start);
        found(
            ProofTypeTarget::Name {
                root: root.into(),
                member_path: member_path.into(),
                root_start: root_span.start,
            },
            root_span.start,
        );
    }

    /// Note that the type at `start` is inside each value wrapper that the
    /// collection visits.
    fn record_wrapped(&mut self, start: u32) {
        let scan = &mut self.proof_scan;
        scan.wrapped
            .extend(scan.wrappers.iter().map(|wrapper| (*wrapper, start)));
    }

    /// Enter (`true`) or leave (`false`) a namespace body. A `declare
    /// namespace` body makes each declaration inside it ambient.
    pub(super) fn track_declared_namespace(
        &mut self,
        namespace: &TSNamespaceDeclaration<'_>,
        enter: bool,
    ) {
        if !namespace.declare {
            return;
        }
        let depth = &mut self.proof_scan.declared_namespace_depth;
        if enter {
            *depth += 1;
        } else {
            *depth = depth.saturating_sub(1);
        }
    }

    /// The identifier spans of the recorded type name roots and of the value
    /// wrapper names, for the scope check of the semantic pass.
    pub(crate) fn proof_root_candidates(&self) -> &FxHashSet<Span> {
        &self.proof_scan.candidates
    }

    /// Drop each recorded type name whose root resolves to an inner binding,
    /// and each recorded type inside a value wrapper whose name a binding
    /// declares. `module_scope` holds the candidate spans that resolve to a
    /// module-scope binding, and `unresolved` the candidate spans that no
    /// binding of the script declares. A type parameter, a local type
    /// declaration, or another inner binding that shadows an imported proof
    /// type names another type. An unresolved root can name an import of
    /// another script block of the same component.
    pub(crate) fn retain_module_scope_proof_roots(
        &mut self,
        module_scope: &FxHashSet<Span>,
        unresolved: &FxHashSet<Span>,
    ) {
        let scan = std::mem::take(&mut self.proof_scan);
        if scan.candidates.is_empty() {
            return;
        }
        let kept: FxHashSet<u32> = scan
            .candidates
            .iter()
            .filter(|span| module_scope.contains(*span) || unresolved.contains(*span))
            .map(|span| span.start)
            .collect();
        let dropped: FxHashSet<u32> = scan
            .wrapped
            .iter()
            .filter(|(wrapper, _)| !unresolved.contains(wrapper))
            .map(|(_, start)| *start)
            .collect();
        let keeps = |target: &ProofTypeTarget, start: u32| {
            !dropped.contains(&start)
                && match target {
                    ProofTypeTarget::Name { root_start, .. } => kept.contains(root_start),
                    ProofTypeTarget::Import { .. } | ProofTypeTarget::Augmentation { .. } => true,
                }
        };
        self.proof_facts
            .type_sites
            .retain(|site| keeps(&site.target, site.span_start));
        for (alias, starts) in self
            .proof_facts
            .type_aliases
            .iter_mut()
            .zip(&scan.alias_starts)
        {
            let mut starts = starts.iter();
            alias
                .targets
                .retain(|target| starts.next().is_some_and(|start| keeps(target, *start)));
        }
        self.proof_facts
            .type_aliases
            .retain(|alias| !alias.targets.is_empty());
    }
}

/// The call that is the whole expression, after parentheses and TypeScript
/// expression wrappers. `None` for a call whose callee starts with another
/// call, such as `defineProof("A").prove(x)`: the outer call starts at the
/// same byte as the inner call, so the start does not name one call.
fn whole_call<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e CallExpression<'a>> {
    let Expression::CallExpression(call) = expression.get_inner_expression() else {
        return None;
    };
    (!starts_with_call(&call.callee)).then_some(&**call)
}

/// Whether the leftmost operand of `expression` is a call, so that the
/// expression starts at the same byte as that call.
fn starts_with_call(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::CallExpression(_) => true,
        Expression::StaticMemberExpression(member) => starts_with_call(&member.object),
        Expression::ComputedMemberExpression(member) => starts_with_call(&member.object),
        Expression::PrivateFieldExpression(member) => starts_with_call(&member.object),
        Expression::ChainExpression(chain) => chain
            .expression
            .as_member_expression()
            .map(|member| starts_with_call(member.object()))
            .unwrap_or(matches!(
                chain.expression,
                oxc_ast::ast::ChainElement::CallExpression(_)
            )),
        Expression::TSNonNullExpression(inner) => starts_with_call(&inner.expression),
        Expression::TSAsExpression(inner) => starts_with_call(&inner.expression),
        Expression::TSSatisfiesExpression(inner) => starts_with_call(&inner.expression),
        Expression::TSInstantiationExpression(inner) => starts_with_call(&inner.expression),
        Expression::TaggedTemplateExpression(tagged) => starts_with_call(&tagged.tag),
        _ => false,
    }
}

/// The most namespace levels that the name scan of a module augmentation
/// enters.
const MAX_AUGMENTATION_DEPTH: usize = 16;

/// Push the qualified name of each interface, type alias and namespace that
/// `statements` declare, also inside the namespaces, with `prefix` before
/// each name.
fn augmented_names(
    statements: &[Statement<'_>],
    prefix: &str,
    depth: usize,
    names: &mut Vec<Box<str>>,
) {
    if depth > MAX_AUGMENTATION_DEPTH {
        return;
    }
    for statement in statements {
        let declaration = match statement {
            Statement::ExportDeclaration(export) => Some(&export.declaration),
            _ => statement.as_declaration(),
        };
        match declaration {
            Some(Declaration::TSInterfaceDeclaration(interface)) => {
                names.push(qualified(prefix, &interface.id.name));
            }
            Some(Declaration::TSTypeAliasDeclaration(alias)) => {
                names.push(qualified(prefix, &alias.id.name));
            }
            Some(Declaration::TSNamespaceDeclaration(namespace)) => {
                augmented_namespace_names(namespace, prefix, depth, names);
            }
            _ => {}
        }
    }
}

fn augmented_namespace_names(
    namespace: &TSNamespaceDeclaration<'_>,
    prefix: &str,
    depth: usize,
    names: &mut Vec<Box<str>>,
) {
    let name = qualified(prefix, &namespace.id.name);
    match &namespace.body {
        TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            augmented_names(&block.body, &name, depth + 1, names);
        }
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(child) => {
            if depth < MAX_AUGMENTATION_DEPTH {
                augmented_namespace_names(child, &name, depth + 1, names);
            }
        }
    }
    names.push(name);
}

fn qualified(prefix: &str, name: &str) -> Box<str> {
    if prefix.is_empty() {
        name.into()
    } else {
        format!("{prefix}.{name}").into()
    }
}

/// The specifier and the qualified member path of an import type.
fn import_type_target(import: &TSImportType<'_>) -> ProofTypeTarget {
    let mut member_path = String::new();
    if let Some(qualifier) = &import.qualifier {
        push_qualifier(qualifier, &mut member_path);
    }
    ProofTypeTarget::Import {
        specifier: (&*import.source.value.text()).into(),
        member_path: member_path.into(),
    }
}

fn push_qualifier(qualifier: &TSImportTypeQualifier<'_>, path: &mut String) {
    let name = match qualifier {
        TSImportTypeQualifier::Identifier(identifier) => identifier.name.as_str(),
        TSImportTypeQualifier::QualifiedName(qualified) => {
            push_qualifier(&qualified.left, path);
            qualified.right.name.as_str()
        }
    };
    if !path.is_empty() {
        path.push('.');
    }
    path.push_str(name);
}

/// The root identifier, its span, and the dot-separated member path of a
/// type name. `None` for `this`.
fn type_name_parts<'n>(name: &'n TSTypeName<'_>) -> Option<(&'n str, Span, String)> {
    match name {
        TSTypeName::IdentifierReference(identifier) => {
            Some((identifier.name.as_str(), identifier.span, String::new()))
        }
        TSTypeName::QualifiedName(qualified) => {
            let (root, span, mut members) = type_name_parts(&qualified.left)?;
            if !members.is_empty() {
                members.push('.');
            }
            members.push_str(qualified.right.name.as_str());
            Some((root, span, members))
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
        merged.type_aliases.extend(facts.type_aliases);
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
        remap_target(&mut site.target, remap_start);
    }
    for alias in &mut facts.type_aliases {
        for target in &mut alias.targets {
            remap_target(target, remap_start);
        }
    }
}

fn remap_target(target: &mut ProofTypeTarget, remap_start: &mut impl FnMut(u32) -> u32) {
    if let ProofTypeTarget::Name { root_start, .. } = target {
        *root_start = remap_start(*root_start);
    }
}
