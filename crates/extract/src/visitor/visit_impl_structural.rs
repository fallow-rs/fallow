use oxc_ast::ast::{
    Argument, BindingIdentifier, BindingPattern, CallExpression, Declaration, Expression,
    FormalParameters, Program, Statement, TSType, TSTypeAliasDeclaration, TSTypeAnnotation,
    TSTypeParameterDeclaration, TSTypePredicateName, VariableDeclarator,
};
use rustc_hash::FxHashMap;

use super::visit_computed_keys::ComputedKeyPart;
use super::visit_factory_returns::FactoryReturnFunctionInput;
use super::visit_helpers::StructuralParamMemberCollector;
use crate::function_body::BodyRef;
use crate::visitor::helpers::{extract_type_annotation_name, is_builtin_constructor};
use crate::visitor::{
    ContextualParameterTypes, FunctionTypeAliasBinding, LocalStructuralFunction,
    ModuleInfoExtractor, StructuralCallArgument, StructuralClassCallCandidate,
    StructuralParameterUse,
};

fn type_is_shadowed(
    scopes: &[FxHashMap<String, FunctionTypeAliasBinding>],
    type_name: &str,
) -> bool {
    nearest_type_binding(scopes, type_name)
        .is_some_and(|binding| !matches!(binding, FunctionTypeAliasBinding::ClassSelf))
}

/// The binding of `type_name` in the nearest function or block scope.
pub(super) fn nearest_type_binding<'s>(
    scopes: &'s [FxHashMap<String, FunctionTypeAliasBinding>],
    type_name: &str,
) -> Option<&'s FunctionTypeAliasBinding> {
    scopes.iter().rev().find_map(|scope| scope.get(type_name))
}

#[derive(Default)]
struct ScopedStructuralUses {
    params: FxHashMap<usize, StructuralParameterUse>,
    typed_property_accesses: Vec<(String, String, String)>,
    /// Parameter types that a computed key reads as a whole object.
    whole_object_types: Vec<String>,
}

impl ModuleInfoExtractor {
    fn collect_structural_parameter_uses(
        params: &FormalParameters<'_>,
        body: BodyRef<'_, '_>,
        inferred_param_types: Option<&[Option<String>]>,
        return_type: Option<&TSTypeAnnotation<'_>>,
        implicit_receivers: Vec<(String, String)>,
        key_members: &dyn Fn(&[ComputedKeyPart]) -> Option<Vec<String>>,
    ) -> ScopedStructuralUses {
        let mut typed_params: Vec<(usize, String, String)> = params
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, param)| {
                let BindingPattern::BindingIdentifier(id) = &param.pattern else {
                    return None;
                };
                let type_name = param
                    .type_annotation
                    .as_deref()
                    .and_then(|annotation| {
                        // `ReturnType<typeof useFooStore>` names the store factory,
                        // not the `ReturnType` utility.
                        Self::store_factory_from_return_type(&annotation.type_annotation)
                            .or_else(|| extract_type_annotation_name(annotation))
                    })
                    .or_else(|| inferred_param_types?.get(index).and_then(Clone::clone))?;
                Some((index, id.name.to_string(), type_name))
            })
            .collect();
        if let Some(TSType::TSTypePredicate(predicate)) = return_type.map(|ty| &ty.type_annotation)
            && let TSTypePredicateName::Identifier(subject) = &predicate.parameter_name
            && let Some(type_name) = predicate
                .type_annotation
                .as_deref()
                .and_then(|annotation| {
                    crate::visitor::helpers::extract_type_reference_name(
                        &annotation.type_annotation,
                    )
                })
            && let Some((index, _)) = params.items.iter().enumerate().find(|(_, param)| {
                matches!(&param.pattern, BindingPattern::BindingIdentifier(id) if id.name == subject.name)
            })
            && !typed_params.iter().any(|(typed_index, _, _)| *typed_index == index)
        {
            let subject_name = subject.name.to_string();
            typed_params.push((index, subject_name, type_name));
        }
        if typed_params.is_empty() && implicit_receivers.is_empty() {
            return ScopedStructuralUses::default();
        }

        let target_params = typed_params
            .iter()
            .map(|(_, param_name, _)| param_name)
            .chain(implicit_receivers.iter().map(|(receiver, _)| receiver))
            .cloned()
            .collect();
        let mut collector = StructuralParamMemberCollector::new(target_params);
        collector.collect_function_body(body, key_members);

        let mut uses = ScopedStructuralUses::default();
        for (index, param_name, type_name) in typed_params {
            if collector.whole_object.contains(param_name.as_str()) {
                uses.whole_object_types.push(type_name.clone());
            }
            if let Some(members) = collector.members.remove(param_name.as_str())
                && !members.is_empty()
            {
                uses.params.insert(
                    index,
                    StructuralParameterUse {
                        type_name: Some(type_name.clone()),
                        members,
                    },
                );
            }
            if let Some(property_members) = collector.property_members.remove(param_name.as_str()) {
                uses.typed_property_accesses.extend(
                    property_members
                        .into_iter()
                        .map(|(property_path, member)| (type_name.clone(), property_path, member)),
                );
            }
        }
        for (receiver, type_name) in implicit_receivers {
            if let Some(property_members) = collector.property_members.remove(receiver.as_str()) {
                uses.typed_property_accesses.extend(
                    property_members
                        .into_iter()
                        .map(|(property_path, member)| (type_name.clone(), property_path, member)),
                );
            }
        }
        uses
    }

    /// The object that a use of a parameter typed as `type_name` credits.
    /// `type CounterStore = ReturnType<typeof useCounterStore>` credits the
    /// store factory, not the local alias. A nearer alias of the same name in
    /// a function body or block wins over the module alias. A nearer
    /// non-class binding of the name gives no object.
    fn structural_credit_object<'s>(&'s self, type_name: &'s str) -> Option<&'s str> {
        match nearest_type_binding(&self.function_type_alias_scopes, type_name) {
            Some(FunctionTypeAliasBinding::Store(factory)) => Some(factory.as_str()),
            Some(FunctionTypeAliasBinding::ClassSelf) | None => Some(
                self.type_alias_store_factory
                    .get(type_name)
                    .map_or(type_name, String::as_str),
            ),
            Some(_) => None,
        }
    }

    fn record_scoped_parameter_member_accesses(&mut self, uses: &ScopedStructuralUses) {
        let whole_objects: Vec<String> = uses
            .whole_object_types
            .iter()
            .filter_map(|type_name| self.structural_credit_object(type_name))
            .map(str::to_string)
            .collect();
        for object in whole_objects {
            self.push_whole_object_use(object);
        }
        let accesses: Vec<fallow_types::extract::MemberAccess> = uses
            .params
            .values()
            .filter_map(|param| {
                let object = self.structural_credit_object(param.type_name.as_deref()?)?;
                Some((param, object))
            })
            .flat_map(|(param, type_name)| {
                param
                    .members
                    .iter()
                    .map(move |member| fallow_types::extract::MemberAccess {
                        object: type_name.to_string(),
                        member: member.clone(),
                    })
            })
            .collect();
        self.member_accesses.extend(accesses);
        for (type_name, property_path, member) in &uses.typed_property_accesses {
            if type_is_shadowed(&self.function_type_alias_scopes, type_name) {
                continue;
            }
            self.record_typed_property_member_fact(
                type_name.clone(),
                property_path.clone(),
                member.clone(),
            );
        }
    }

    pub(super) fn record_scoped_typed_parameter_accesses(
        &mut self,
        params: &FormalParameters<'_>,
        body: Option<BodyRef<'_, '_>>,
        return_type: Option<&TSTypeAnnotation<'_>>,
    ) {
        let Some(body) = body else {
            return;
        };
        if self
            .scoped_typed_parameter_body_spans
            .contains(&body.span())
        {
            return;
        }
        let implicit_receivers = self.implicit_env_receivers(params, body);
        let key_scope = self.parameter_literal_key_scope(params);
        let uses = Self::collect_structural_parameter_uses(
            params,
            body,
            None,
            return_type,
            implicit_receivers,
            &|parts| self.computed_key_part_members(parts, Some(&key_scope)),
        );
        self.record_scoped_parameter_member_accesses(&uses);
    }

    pub(super) fn record_local_structural_function(
        &mut self,
        name: &str,
        params: &FormalParameters<'_>,
        body: Option<BodyRef<'_, '_>>,
        inferred_param_types: Option<&[Option<String>]>,
        return_type: Option<&TSTypeAnnotation<'_>>,
    ) {
        let uses =
            self.record_structural_function_uses(params, body, inferred_param_types, return_type);
        if uses.params.is_empty() {
            return;
        }
        self.local_structural_functions.insert(
            name.to_string(),
            LocalStructuralFunction {
                params: uses.params,
            },
        );
    }

    fn record_structural_function_uses(
        &mut self,
        params: &FormalParameters<'_>,
        body: Option<BodyRef<'_, '_>>,
        inferred_param_types: Option<&[Option<String>]>,
        return_type: Option<&TSTypeAnnotation<'_>>,
    ) -> ScopedStructuralUses {
        let Some(body) = body else {
            return ScopedStructuralUses::default();
        };
        let implicit_receivers = self.implicit_env_receivers(params, body);
        let key_scope = self.parameter_literal_key_scope(params);
        let mut uses = Self::collect_structural_parameter_uses(
            params,
            body,
            inferred_param_types,
            return_type,
            implicit_receivers,
            &|parts| self.computed_key_part_members(parts, Some(&key_scope)),
        );
        self.scoped_typed_parameter_body_spans.insert(body.span());
        if !uses.params.is_empty()
            || !uses.typed_property_accesses.is_empty()
            || !uses.whole_object_types.is_empty()
        {
            self.record_scoped_parameter_member_accesses(&uses);
        }
        for param in uses.params.values_mut() {
            if param.type_name.as_deref().is_some_and(|type_name| {
                type_is_shadowed(&self.function_type_alias_scopes, type_name)
            }) {
                param.type_name = None;
            }
        }
        uses
    }

    fn structural_call_argument(arg: &Argument<'_>) -> Option<StructuralCallArgument> {
        let expr = arg.as_expression()?;
        match expr {
            Expression::NewExpression(new_expr) => {
                let Expression::Identifier(callee) = &new_expr.callee else {
                    return None;
                };
                if is_builtin_constructor(callee.name.as_str()) {
                    return None;
                }
                Some(StructuralCallArgument::DirectClass(callee.name.to_string()))
            }
            Expression::Identifier(ident) => {
                Some(StructuralCallArgument::Binding(ident.name.to_string()))
            }
            _ => None,
        }
    }

    pub(super) fn record_structural_class_call_candidate(&mut self, call: &CallExpression<'_>) {
        let Expression::Identifier(callee) = &call.callee else {
            return;
        };

        let arguments: Vec<Option<StructuralCallArgument>> = call
            .arguments
            .iter()
            .map(Self::structural_call_argument)
            .collect();
        if arguments.iter().all(Option::is_none) {
            return;
        }

        self.structural_class_call_candidates
            .push(StructuralClassCallCandidate {
                callee_name: callee.name.to_string(),
                arguments,
            });
    }

    pub(super) fn record_local_structural_function_from_variable_declarator(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        let is_module_scope = self.is_module_scope();
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return;
        };
        let inferred_param_types = declarator
            .type_annotation
            .as_deref()
            .and_then(|annotation| self.resolve_function_type_alias_params(annotation));
        let type_parameters = match init {
            Expression::ArrowFunctionExpression(arrow) => arrow.type_parameters.as_deref(),
            Expression::FunctionExpression(function) => function.type_parameters.as_deref(),
            _ => None,
        };
        let type_scope_pushed = type_parameters
            .is_some_and(|parameters| self.push_function_type_parameter_scope(parameters));
        match init {
            Expression::ArrowFunctionExpression(arrow) => {
                if is_module_scope {
                    self.record_local_structural_function(
                        id.name.as_str(),
                        &arrow.params,
                        Some(BodyRef::arrow(&arrow.body)),
                        inferred_param_types
                            .as_ref()
                            .map(|types| types.parameters.as_slice()),
                        arrow.return_type.as_deref(),
                    );
                    self.record_factory_return_function(
                        id.name.as_str(),
                        FactoryReturnFunctionInput {
                            binding_span: id.span,
                            params: &arrow.params,
                            body: Some(BodyRef::arrow(&arrow.body)),
                            is_async: arrow.r#async,
                            is_generator: false,
                            return_type: arrow.return_type.as_deref(),
                        },
                    );
                } else if inferred_param_types.is_some() {
                    self.record_structural_function_uses(
                        &arrow.params,
                        Some(BodyRef::arrow(&arrow.body)),
                        inferred_param_types
                            .as_ref()
                            .map(|types| types.parameters.as_slice()),
                        arrow.return_type.as_deref(),
                    );
                }
            }
            Expression::FunctionExpression(function) => {
                if is_module_scope {
                    self.record_local_structural_function(
                        id.name.as_str(),
                        &function.params,
                        function.body.as_deref().map(BodyRef::Block),
                        inferred_param_types
                            .as_ref()
                            .map(|types| types.parameters.as_slice()),
                        function.return_type.as_deref(),
                    );
                    self.record_factory_return_function(
                        id.name.as_str(),
                        FactoryReturnFunctionInput {
                            binding_span: id.span,
                            params: &function.params,
                            body: function.body.as_deref().map(BodyRef::Block),
                            is_async: function.r#async,
                            is_generator: function.generator,
                            return_type: function.return_type.as_deref(),
                        },
                    );
                } else if inferred_param_types.is_some() {
                    self.record_structural_function_uses(
                        &function.params,
                        function.body.as_deref().map(BodyRef::Block),
                        inferred_param_types
                            .as_ref()
                            .map(|types| types.parameters.as_slice()),
                        function.return_type.as_deref(),
                    );
                }
            }
            _ => {}
        }
        if type_scope_pushed {
            self.pop_function_type_alias_scope();
        }
    }

    fn function_type_alias_params(
        alias: &TSTypeAliasDeclaration<'_>,
    ) -> Option<ContextualParameterTypes> {
        let TSType::TSFunctionType(function) = &alias.type_annotation else {
            return None;
        };
        Some(ContextualParameterTypes {
            parameters: function
                .params
                .items
                .iter()
                .map(|param| {
                    param
                        .type_annotation
                        .as_deref()
                        .and_then(extract_type_annotation_name)
                })
                .collect(),
            type_parameters: alias
                .type_parameters
                .as_deref()
                .into_iter()
                .flat_map(|parameters| &parameters.params)
                .map(|parameter| parameter.name.name.to_string())
                .collect(),
        })
    }

    fn statement_type_alias<'statement, 'ast>(
        statement: &'statement Statement<'ast>,
    ) -> Option<&'statement TSTypeAliasDeclaration<'ast>> {
        match statement {
            Statement::TSTypeAliasDeclaration(alias) => Some(alias.as_ref()),
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::TSTypeAliasDeclaration(alias) => Some(alias.as_ref()),
                _ => None,
            },
            _ => None,
        }
    }

    /// Record top-level function and store type aliases before the visit, so a
    /// use that comes before the alias declaration still resolves.
    pub(super) fn record_program_type_aliases(&mut self, program: &Program<'_>) {
        for statement in &program.body {
            let Some(alias) = Self::statement_type_alias(statement) else {
                continue;
            };
            if let Some(params) = Self::function_type_alias_params(alias) {
                self.function_type_alias_params
                    .insert(alias.id.name.to_string(), params);
            }
            if let Some(factory) = Self::store_factory_from_return_type(&alias.type_annotation) {
                self.type_alias_store_factory
                    .insert(alias.id.name.to_string(), factory);
            }
        }
    }

    pub(super) fn push_function_type_alias_scope<'ast>(
        &mut self,
        statements: impl IntoIterator<Item = &'ast Statement<'ast>>,
    ) -> bool {
        let mut scope = FxHashMap::default();
        for statement in statements {
            let (name, binding) = match statement {
                Statement::TSTypeAliasDeclaration(alias) => {
                    let binding = if let Some(factory) =
                        Self::store_factory_from_return_type(&alias.type_annotation)
                    {
                        FunctionTypeAliasBinding::Store(factory)
                    } else {
                        Self::function_type_alias_params(alias).map_or(
                            FunctionTypeAliasBinding::NonFunction,
                            FunctionTypeAliasBinding::Function,
                        )
                    };
                    (alias.id.name.as_str(), binding)
                }
                Statement::TSInterfaceDeclaration(interface) => (
                    interface.id.name.as_str(),
                    FunctionTypeAliasBinding::NonFunction,
                ),
                Statement::TSEnumDeclaration(r#enum) => (
                    r#enum.id.name.as_str(),
                    FunctionTypeAliasBinding::NonFunction,
                ),
                Statement::ClassDeclaration(class) => {
                    let Some(id) = class.id.as_ref() else {
                        continue;
                    };
                    (id.name.as_str(), FunctionTypeAliasBinding::LocalClass)
                }
                Statement::TSNamespaceDeclaration(namespace) => (
                    namespace.id.name.as_str(),
                    FunctionTypeAliasBinding::NonFunction,
                ),
                Statement::TSImportEqualsDeclaration(import) => (
                    import.id.name.as_str(),
                    FunctionTypeAliasBinding::NonFunction,
                ),
                _ => continue,
            };
            scope.insert(name.to_string(), binding);
        }
        if scope.is_empty() {
            return false;
        }
        self.function_type_alias_scopes.push(scope);
        true
    }

    pub(super) fn push_function_type_parameter_scope(
        &mut self,
        type_parameters: &TSTypeParameterDeclaration<'_>,
    ) -> bool {
        if self.namespace_depth > 0 {
            return false;
        }
        let scope = type_parameters
            .params
            .iter()
            .map(|parameter| {
                (
                    parameter.name.name.to_string(),
                    FunctionTypeAliasBinding::NonFunction,
                )
            })
            .collect();
        self.function_type_alias_scopes.push(scope);
        true
    }

    pub(super) fn push_class_type_scope(
        &mut self,
        id: Option<&BindingIdentifier<'_>>,
        type_parameters: Option<&TSTypeParameterDeclaration<'_>>,
    ) -> bool {
        if self.namespace_depth > 0 || (id.is_none() && type_parameters.is_none()) {
            return false;
        }
        let mut scope = FxHashMap::default();
        if let Some(id) = id {
            scope.insert(id.name.to_string(), FunctionTypeAliasBinding::ClassSelf);
        }
        if let Some(type_parameters) = type_parameters {
            scope.extend(type_parameters.params.iter().map(|parameter| {
                (
                    parameter.name.name.to_string(),
                    FunctionTypeAliasBinding::NonFunction,
                )
            }));
        }
        self.function_type_alias_scopes.push(scope);
        true
    }

    pub(super) fn pop_function_type_alias_scope(&mut self) {
        self.function_type_alias_scopes.pop();
    }

    fn resolve_function_type_alias(&self, name: &str) -> Option<&ContextualParameterTypes> {
        for scope in self.function_type_alias_scopes.iter().rev() {
            if let Some(binding) = scope.get(name) {
                return match binding {
                    FunctionTypeAliasBinding::Function(params) => Some(params),
                    FunctionTypeAliasBinding::Store(_)
                    | FunctionTypeAliasBinding::ClassSelf
                    | FunctionTypeAliasBinding::LocalClass
                    | FunctionTypeAliasBinding::NonFunction => None,
                };
            }
        }
        self.function_type_alias_params.get(name)
    }

    fn resolve_function_type_alias_params(
        &self,
        annotation: &oxc_ast::ast::TSTypeAnnotation<'_>,
    ) -> Option<ContextualParameterTypes> {
        let TSType::TSTypeReference(reference) = &annotation.type_annotation else {
            return None;
        };
        let oxc_ast::ast::TSTypeName::IdentifierReference(alias_name) = &reference.type_name else {
            return None;
        };
        let alias = self.resolve_function_type_alias(alias_name.name.as_str())?;
        if alias.type_parameters.is_empty() {
            if reference.type_arguments.is_some() {
                return None;
            }
            return Some(ContextualParameterTypes {
                parameters: alias.parameters.clone(),
                type_parameters: Vec::new(),
            });
        }

        let arguments = reference.type_arguments.as_deref()?;
        if arguments.params.len() != alias.type_parameters.len() {
            return None;
        }
        let substitutions: FxHashMap<&str, String> = alias
            .type_parameters
            .iter()
            .map(String::as_str)
            .zip(&arguments.params)
            .map(|(parameter, argument)| {
                let TSType::TSTypeReference(argument) = argument else {
                    return None;
                };
                let oxc_ast::ast::TSTypeName::IdentifierReference(argument_name) =
                    &argument.type_name
                else {
                    return None;
                };
                if argument.type_arguments.is_some()
                    || self
                        .function_type_alias_scopes
                        .iter()
                        .rev()
                        .find_map(|scope| scope.get(argument_name.name.as_str()))
                        .is_some_and(|binding| {
                            !matches!(binding, FunctionTypeAliasBinding::ClassSelf)
                        })
                {
                    return None;
                }
                Some((parameter, argument_name.name.to_string()))
            })
            .collect::<Option<_>>()?;
        let parameters = alias
            .parameters
            .iter()
            .map(|parameter| {
                parameter.as_ref().and_then(|name| {
                    substitutions
                        .get(name.as_str())
                        .cloned()
                        .or_else(|| (!alias.type_parameters.contains(name)).then(|| name.clone()))
                })
            })
            .collect();
        Some(ContextualParameterTypes {
            parameters,
            type_parameters: Vec::new(),
        })
    }
}
