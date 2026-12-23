//! A strict pass over one program: the class or the factory that a class
//! field or a dynamic module namespace gives.
//!
//! The member reads of a module are matched by name. So this pass accepts a
//! name only when each binding of the name in the module agrees and nothing
//! writes to it. A class field counts only when each write to it in the module
//! gives the result of one and the same call, `null` or `undefined`. Every
//! other form gives no credit, so the member stays reported.
//!
//! The pass runs only for a program that has one of these forms. It allocates
//! one entry for each name, field and read, so its cost follows the size of the
//! program.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::agreed_factories::{BaseMemberRead, HeldCallRead};
use super::super::{ModuleInfoExtractor, join_dot};
use super::unwrap_static_expr;
use super::visit_source_paths::MAX_RECORDED_CHAIN_LINKS;
use crate::MemberAccess;
use crate::{NamespaceObjectMemberAccessFact, SemanticFact};

/// The most unexported base classes between a class and the base that declares
/// the member it reads.
const MAX_LOCAL_BASES: usize = 8;

/// A call or a constructed class by name: `make`, `ns.make`, `Store.create`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Target<'a> {
    root: &'a str,
    member: Option<&'a str>,
}

impl Target<'_> {
    fn name(self) -> String {
        self.member.map_or_else(
            || self.root.to_string(),
            |member| join_dot(self.root, member),
        )
    }
}

/// What an expression gives, as far as this pass follows it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Value<'a> {
    /// `null` or `undefined`, which has no members.
    Nullish,
    Call {
        callee: Target<'a>,
        awaited: bool,
    },
    New(Target<'a>),
    Unknown,
}

impl Value<'_> {
    /// The value of a place that holds `self` at one time and `other` at
    /// another time.
    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nullish, value) | (value, Self::Nullish) => value,
            (left, right) if left == right => left,
            _ => Self::Unknown,
        }
    }
}

/// What a name is bound to. Two bindings of one name agree when they are equal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding<'a> {
    /// A default or a named import.
    Import,
    /// `import * as ns`.
    NamespaceImport,
    /// `const ns = await import(source)`.
    Namespace {
        source: &'a str,
    },
    /// `const ns = require(source)`.
    RequiredNamespace {
        source: &'a str,
    },
    /// `const { export: name } = await import(source)`.
    DynamicExport {
        source: &'a str,
        export: &'a str,
    },
    /// The function or the class that starts at this offset.
    Declared(u32),
    Held(Value<'a>),
    Unknown,
}

/// A property name. `#store` and `store` are different fields.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Field<'a> {
    name: &'a str,
    private: bool,
}

/// The object of a member read.
enum Receiver<'a> {
    /// `this` of an instance of the class with this index.
    This(usize),
    /// `this.field` of an instance of the class with this index.
    Field(usize, Field<'a>),
    Name(&'a str),
    Value(Value<'a>),
    /// `root.path` with two or more segments in `path`.
    Path {
        root: &'a str,
        path: String,
    },
}

#[derive(Default)]
struct ClassScan<'a> {
    name: Option<&'a str>,
    extends: bool,
    base: Option<Target<'a>>,
    /// The value of each field that the class declares or writes. A method, an
    /// accessor and a constructor parameter have an unknown value.
    fields: FxHashMap<Field<'a>, Value<'a>>,
    /// Code writes to a field without a static name.
    has_open_write: bool,
}

#[derive(Default)]
struct AgreedValues<'a> {
    names: FxHashMap<&'a str, Binding<'a>>,
    classes: Vec<ClassScan<'a>>,
    /// The index of each class by the offset where it starts.
    class_starts: FxHashMap<u32, usize>,
    /// The class whose instance is `this`, for each function with its own
    /// `this`. `None` for a static method and for a plain function.
    this_classes: Vec<Option<usize>>,
    /// The fields that code writes on an object other than `this`.
    foreign_writes: FxHashSet<Field<'a>>,
    reads: Vec<(Receiver<'a>, &'a str)>,
    /// The locals that can hold a module namespace.
    namespaces: FxHashSet<String>,
}

/// Whether a class field with this value needs the pass.
pub(super) fn may_hold_call(value: &Expression<'_>) -> bool {
    !matches!(value_of(value), Value::Nullish | Value::Unknown)
}

impl ModuleInfoExtractor {
    /// Ask for the pass when a class field can hold the result of a call.
    pub(super) fn note_agreed_field_value(&mut self, value: Option<&Expression<'_>>) {
        self.needs_agreed_values |= value.is_some_and(may_hold_call);
    }

    /// Ask for the pass when `class` can inherit a member, and record the
    /// static factories of a class at module scope.
    pub(super) fn note_agreed_class(&mut self, class: &Class<'_>) {
        self.needs_agreed_values |= class.heritage.is_some();
        if self.is_module_scope() {
            self.record_static_factories(class);
        }
    }

    /// Run the pass when the walk found a form that needs it.
    pub(super) fn record_agreed_values(&mut self, program: &Program<'_>) {
        self.drop_replaced_singletons(program);
        let mut namespaces = self.dynamic_namespaces();
        if !std::mem::take(&mut self.needs_agreed_values)
            && namespaces.is_empty()
            && !self.reads_through_namespace_object()
        {
            return;
        }
        namespaces.extend(self.namespace_import_locals.iter().cloned());
        let mut scan = AgreedValues {
            namespaces,
            ..AgreedValues::default()
        };
        scan.visit_program(program);
        scan.finish(self);
    }

    /// The locals that a dynamic import or a `require` call binds.
    fn dynamic_namespaces(&self) -> FxHashSet<String> {
        let imports = self
            .dynamic_imports
            .iter()
            .filter_map(|import| import.local_name.as_ref());
        let requires = self
            .require_calls
            .iter()
            .filter(|call| !call.is_type_only)
            .filter_map(|call| call.local_name.as_ref());
        imports.chain(requires).cloned().collect()
    }

    /// Whether the module reads a member through an object of a static
    /// namespace import: `ns.registry.client.send()`.
    fn reads_through_namespace_object(&self) -> bool {
        if self.namespace_import_locals.is_empty() {
            return false;
        }
        // The walk defers the reads that need the scope of the namespace.
        let deferred = self
            .shadowed_reads
            .namespace_member_accesses
            .iter()
            .map(|(_, access, _)| access);
        self.member_accesses.iter().chain(deferred).any(|access| {
            access.object.split_once('.').is_some_and(|(root, path)| {
                path.contains('.') && self.namespace_import_locals.contains(root)
            })
        })
    }
}

impl<'a> AgreedValues<'a> {
    fn bind(&mut self, name: &'a str, binding: Binding<'a>) {
        self.names
            .entry(name)
            .and_modify(|known| {
                if *known != binding {
                    *known = Binding::Unknown;
                }
            })
            .or_insert(binding);
    }

    fn this_class(&self) -> Option<usize> {
        self.this_classes.last().copied().flatten()
    }

    fn write_field(&mut self, class: usize, field: Field<'a>, value: Value<'a>) {
        self.classes[class]
            .fields
            .entry(field)
            .and_modify(|known| *known = known.merge(value))
            .or_insert(value);
    }

    /// Record a write that gives `expr` a value that this pass does not know.
    fn write_unknown(&mut self, expr: &Expression<'a>) {
        let expr = unwrap_static_expr(expr);
        if let Expression::Identifier(id) = expr {
            self.names.insert(id.name.as_str(), Binding::Unknown);
        } else if let Some((object, field)) = field_access(expr) {
            self.write_unknown_field(object, field);
        } else if let Expression::ComputedMemberExpression(member) = expr
            && is_this(&member.object)
            && let Some(class) = self.this_class()
        {
            self.classes[class].has_open_write = true;
        }
    }

    fn write_unknown_field(&mut self, object: &Expression<'a>, field: Field<'a>) {
        match self.this_class().filter(|_| is_this(object)) {
            Some(class) => self.write_field(class, field, Value::Unknown),
            None => {
                self.foreign_writes.insert(field);
            }
        }
    }

    fn receiver_of(&self, expr: &Expression<'a>) -> Option<Receiver<'a>> {
        let expr = unwrap_static_expr(expr);
        match expr {
            Expression::ThisExpression(_) => self.this_class().map(Receiver::This),
            Expression::Identifier(id) => Some(Receiver::Name(id.name.as_str())),
            Expression::CallExpression(_)
            | Expression::AwaitExpression(_)
            | Expression::NewExpression(_) => {
                let value = value_of(expr);
                (value != Value::Unknown).then_some(Receiver::Value(value))
            }
            _ => {
                let (object, field) = field_access(expr)?;
                if is_this(object) {
                    return self.this_class().map(|class| Receiver::Field(class, field));
                }
                if self.namespaces.is_empty() {
                    return None;
                }
                let (root, properties) = object_path(expr)?;
                if properties.len() < 2 || !self.namespaces.contains(root) {
                    return None;
                }
                let path = properties.into_iter().rev().collect::<Vec<_>>().join(".");
                Some(Receiver::Path { root, path })
            }
        }
    }

    /// Bind the names of `const <pattern> = <init>`, and record the reads of an
    /// object pattern.
    fn bind_declarator(&mut self, pattern: &BindingPattern<'a>, init: &Expression<'a>) {
        let namespace = module_namespace(init);
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                let binding = namespace.unwrap_or_else(|| match unwrap_static_expr(init) {
                    Expression::ArrowFunctionExpression(function) => {
                        Binding::Declared(function.span.start)
                    }
                    Expression::FunctionExpression(function) => {
                        Binding::Declared(function.span.start)
                    }
                    Expression::ClassExpression(class) => Binding::Declared(class.span.start),
                    init => Binding::Held(value_of(init)),
                });
                self.bind(id.name.as_str(), binding);
            }
            BindingPattern::ObjectPattern(object) => {
                let receiver = self.receiver_of(init);
                for property in &object.properties {
                    let key = static_key(&property.key);
                    if let (
                        Some(key),
                        Some(Binding::Namespace { source }),
                        BindingPattern::BindingIdentifier(id),
                    ) = (key, namespace, &property.value)
                    {
                        self.bind(
                            id.name.as_str(),
                            Binding::DynamicExport {
                                source,
                                export: key.name,
                            },
                        );
                        continue;
                    }
                    if let (Some(key), Some(receiver)) = (key, &receiver) {
                        self.reads.push((receiver.clone_receiver(), key.name));
                    }
                    self.visit_binding_property(property);
                }
                if let Some(rest) = &object.rest {
                    self.visit_binding_rest_element(rest);
                }
            }
            _ => self.visit_binding_pattern(pattern),
        }
    }

    /// Visit the parameters and the body of a function in the current `this`.
    fn visit_function_parts(&mut self, function: &Function<'a>) {
        self.visit_formal_parameters(&function.params);
        if let Some(body) = &function.body {
            self.visit_function_body(body);
        }
    }

    fn with_this(&mut self, class: Option<usize>, visit: impl FnOnce(&mut Self)) {
        self.this_classes.push(class);
        visit(self);
        self.this_classes.pop();
    }

    fn visit_method(&mut self, class: usize, method: &MethodDefinition<'a>) {
        self.visit_decorators(&method.decorators);
        self.visit_property_key(&method.key);
        if method.kind == MethodDefinitionKind::Constructor {
            for param in &method.value.params.items {
                if param.accessibility.is_some() || param.readonly || param.r#override {
                    for id in param.pattern.get_binding_identifiers() {
                        let field = Field {
                            name: id.name.as_str(),
                            private: false,
                        };
                        self.write_field(class, field, Value::Unknown);
                    }
                }
            }
        } else if !method.r#static
            && let Some(field) = static_key(&method.key)
        {
            self.write_field(class, field, Value::Unknown);
        }
        self.with_this((!method.r#static).then_some(class), |scan| {
            scan.visit_function_parts(&method.value);
        });
    }

    fn visit_field(&mut self, class: usize, field: &FieldDefinition<'_, 'a>) {
        self.visit_decorators(field.decorators);
        self.visit_property_key(field.key);
        if !field.is_static {
            match static_key(field.key) {
                Some(key) => {
                    // A decorator can replace the value.
                    let value = if field.decorators.is_empty() {
                        field.value.map_or(Value::Nullish, value_of)
                    } else {
                        Value::Unknown
                    };
                    self.write_field(class, key, value);
                }
                None => self.classes[class].has_open_write = true,
            }
        }
        if let Some(value) = field.value {
            self.with_this((!field.is_static).then_some(class), |scan| {
                scan.visit_expression(value);
            });
        }
    }
}

/// The parts that a class property and an `accessor` property share.
struct FieldDefinition<'b, 'a> {
    decorators: &'b oxc_allocator::Vec<'a, Decorator<'a>>,
    key: &'b PropertyKey<'a>,
    value: Option<&'b Expression<'a>>,
    is_static: bool,
}

impl<'a> Receiver<'a> {
    fn clone_receiver(&self) -> Self {
        match self {
            Self::This(class) => Self::This(*class),
            Self::Field(class, field) => Self::Field(*class, *field),
            Self::Name(name) => Self::Name(name),
            Self::Value(value) => Self::Value(*value),
            Self::Path { root, path } => Self::Path {
                root,
                path: path.clone(),
            },
        }
    }
}

impl<'a> Visit<'a> for AgreedValues<'a> {
    // Types bind no value.
    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_parameter_declaration(&mut self, _: &TSTypeParameterDeclaration<'a>) {}
    fn visit_ts_type_parameter_instantiation(&mut self, _: &TSTypeParameterInstantiation<'a>) {}
    fn visit_ts_interface_declaration(&mut self, _: &TSInterfaceDeclaration<'a>) {}
    fn visit_ts_type_alias_declaration(&mut self, _: &TSTypeAliasDeclaration<'a>) {}

    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.bind(id.name.as_str(), Binding::Unknown);
    }

    fn visit_import_declaration(&mut self, import: &ImportDeclaration<'a>) {
        if import.import_kind.is_type() {
            return;
        }
        for specifier in import.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named) => {
                    if !named.import_kind.is_type() {
                        self.bind(named.local.name.as_str(), Binding::Import);
                    }
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                    self.bind(default.local.name.as_str(), Binding::Import);
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) => {
                    self.bind(namespace.local.name.as_str(), Binding::NamespaceImport);
                }
            }
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let Some(init) = &declarator.init {
            self.bind_declarator(&declarator.id, init);
            self.visit_expression(init);
        } else {
            self.visit_binding_pattern(&declarator.id);
        }
    }

    fn visit_function(&mut self, function: &Function<'a>, _: ScopeFlags) {
        if let Some(id) = &function.id {
            let binding = if function.r#type == FunctionType::FunctionDeclaration {
                Binding::Declared(function.span.start)
            } else {
                Binding::Unknown
            };
            self.bind(id.name.as_str(), binding);
        }
        self.with_this(None, |scan| scan.visit_function_parts(function));
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        if let Some(id) = &class.id {
            let binding = if class.r#type == ClassType::ClassDeclaration {
                Binding::Declared(class.span.start)
            } else {
                Binding::Unknown
            };
            self.bind(id.name.as_str(), binding);
        }
        self.visit_decorators(&class.decorators);
        if let Some(heritage) = &class.heritage {
            self.visit_expression(&heritage.expression);
        }
        let index = self.classes.len();
        self.class_starts.insert(class.span.start, index);
        self.classes.push(ClassScan {
            name: class.id.as_ref().map(|id| id.name.as_str()),
            extends: class.heritage.is_some(),
            base: class
                .heritage
                .as_ref()
                .and_then(|heritage| target_of(&heritage.expression)),
            ..ClassScan::default()
        });
        for element in &class.body.body {
            match element {
                ClassElement::StaticBlock(block) => {
                    self.with_this(None, |scan| scan.visit_static_block(block));
                }
                ClassElement::MethodDefinition(method) => self.visit_method(index, method),
                ClassElement::PropertyDefinition(property) => self.visit_field(
                    index,
                    &FieldDefinition {
                        decorators: &property.decorators,
                        key: &property.key,
                        value: property.value.as_ref(),
                        is_static: property.r#static,
                    },
                ),
                ClassElement::AccessorProperty(property) => self.visit_field(
                    index,
                    &FieldDefinition {
                        decorators: &property.decorators,
                        key: &property.key,
                        value: property.value.as_ref(),
                        is_static: property.r#static,
                    },
                ),
                ClassElement::TSIndexSignature(_) => {}
            }
        }
    }

    fn visit_assignment_expression(&mut self, assign: &AssignmentExpression<'a>) {
        let target = match &assign.left {
            AssignmentTarget::StaticMemberExpression(member) if is_this(&member.object) => {
                Some(Field {
                    name: member.property.name.as_str(),
                    private: false,
                })
            }
            AssignmentTarget::PrivateFieldExpression(member) if is_this(&member.object) => {
                Some(Field {
                    name: member.field.name.as_str(),
                    private: true,
                })
            }
            _ => None,
        };
        if let (Some(field), Some(class)) = (target, self.this_class()) {
            let value = match assign.operator {
                AssignmentOperator::Assign
                | AssignmentOperator::LogicalNullish
                | AssignmentOperator::LogicalOr => value_of(&assign.right),
                _ => Value::Unknown,
            };
            self.write_field(class, field, value);
            self.visit_expression(&assign.right);
        } else {
            walk::walk_assignment_expression(self, assign);
        }
    }

    /// Every other write: a plain assignment, an update, a destructuring
    /// target and the head of a loop.
    fn visit_simple_assignment_target(&mut self, target: &SimpleAssignmentTarget<'a>) {
        match target {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.names.insert(id.name.as_str(), Binding::Unknown);
            }
            SimpleAssignmentTarget::StaticMemberExpression(member) => {
                let field = Field {
                    name: member.property.name.as_str(),
                    private: false,
                };
                self.write_unknown_field(&member.object, field);
            }
            SimpleAssignmentTarget::PrivateFieldExpression(member) => {
                let field = Field {
                    name: member.field.name.as_str(),
                    private: true,
                };
                self.write_unknown_field(&member.object, field);
            }
            SimpleAssignmentTarget::ComputedMemberExpression(member) => {
                if is_this(&member.object)
                    && let Some(class) = self.this_class()
                {
                    self.classes[class].has_open_write = true;
                }
            }
            SimpleAssignmentTarget::TSAsExpression(inner) => self.write_unknown(&inner.expression),
            SimpleAssignmentTarget::TSSatisfiesExpression(inner) => {
                self.write_unknown(&inner.expression);
            }
            SimpleAssignmentTarget::TSNonNullExpression(inner) => {
                self.write_unknown(&inner.expression);
            }
            SimpleAssignmentTarget::TSTypeAssertion(inner) => {
                self.write_unknown(&inner.expression);
            }
        }
        walk::walk_simple_assignment_target(self, target);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        // `Object.assign(this, values)` can write each field.
        if let Some(Target {
            root: "Object" | "Reflect",
            member: Some(_),
        }) = target_of(&call.callee)
            && call
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .is_some_and(is_this)
            && let Some(class) = self.this_class()
        {
            self.classes[class].has_open_write = true;
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if let Some(receiver) = self.receiver_of(&member.object) {
            self.reads.push((receiver, member.property.name.as_str()));
        }
        walk::walk_static_member_expression(self, member);
    }
}

/// The reads that the module proves. Sets, because code repeats a read.
#[derive(Default)]
struct ProvenReads {
    calls: FxHashSet<HeldCallRead>,
    bases: FxHashSet<BaseMemberRead>,
    /// `(ns.Class, member)`
    instances: FxHashSet<(String, String)>,
    /// `(ns, path, member)`
    objects: FxHashSet<(String, String, String)>,
}

impl<'a> AgreedValues<'a> {
    fn finish(mut self, extractor: &mut ModuleInfoExtractor) {
        let shared_fields = self.fields_of_related_classes();
        let mut proven = ProvenReads::default();
        for (receiver, member) in std::mem::take(&mut self.reads) {
            match receiver {
                Receiver::This(class) => self.prove_base_read(class, member, &mut proven),
                Receiver::Field(class, field) => {
                    let scan = &self.classes[class];
                    if !scan.has_open_write
                        && !self.foreign_writes.contains(&field)
                        && !shared_fields.contains(&field)
                        && let Some(&value) = scan.fields.get(&field)
                    {
                        self.prove_value_read(value, member, true, &mut proven);
                    }
                }
                Receiver::Name(name) => {
                    if let Some(&Binding::Held(value)) = self.names.get(name) {
                        self.prove_value_read(value, member, false, &mut proven);
                    }
                }
                Receiver::Value(value) => self.prove_value_read(value, member, false, &mut proven),
                Receiver::Path { root, path } => {
                    if self.is_dynamic_namespace(root)
                        || self.names.get(root) == Some(&Binding::NamespaceImport)
                    {
                        proven
                            .objects
                            .insert((root.to_string(), path, member.to_string()));
                    }
                }
            }
        }
        proven.store(extractor);
    }

    /// The fields that two classes of the module write, when one of these
    /// classes extends another class. A subclass can then replace the value.
    fn fields_of_related_classes(&self) -> FxHashSet<Field<'a>> {
        let mut writers: FxHashMap<Field<'a>, (usize, bool)> = FxHashMap::default();
        for class in &self.classes {
            for &field in class.fields.keys() {
                let writer = writers.entry(field).or_default();
                writer.0 += 1;
                writer.1 |= class.extends;
            }
        }
        writers
            .into_iter()
            .filter(|(_, (count, extends))| *count > 1 && *extends)
            .map(|(field, _)| field)
            .collect()
    }

    fn is_dynamic_namespace(&self, name: &str) -> bool {
        match self.names.get(name) {
            Some(Binding::Namespace { .. }) => true,
            Some(Binding::RequiredNamespace { .. }) => match self.names.get("require") {
                None => true,
                // `const require = createRequire(import.meta.url)`
                Some(Binding::Held(Value::Call { callee, .. })) => {
                    callee.member.unwrap_or(callee.root) == "createRequire"
                }
                Some(_) => false,
            },
            _ => false,
        }
    }

    /// Record a read of `member` on `value`. The other passes follow a local
    /// that holds the call of an import, so only a field and a dynamic
    /// namespace count here.
    fn prove_value_read(
        &self,
        value: Value<'a>,
        member: &str,
        is_field: bool,
        proven: &mut ProvenReads,
    ) {
        match value {
            Value::Call { callee, awaited } => {
                let is_dynamic = self.is_dynamic_namespace(callee.root);
                if !is_dynamic && !is_field {
                    return;
                }
                let is_local = match self.names.get(callee.root) {
                    Some(Binding::Declared(_)) => true,
                    Some(
                        Binding::Import | Binding::NamespaceImport | Binding::DynamicExport { .. },
                    ) => false,
                    _ if is_dynamic => false,
                    _ => return,
                };
                proven.calls.insert(HeldCallRead {
                    callee: callee.name(),
                    awaited,
                    is_local,
                    member: member.to_string(),
                });
            }
            Value::New(class) => {
                if class.member.is_some() && self.is_dynamic_namespace(class.root) {
                    proven.instances.insert((class.name(), member.to_string()));
                }
            }
            Value::Nullish | Value::Unknown => {}
        }
    }

    /// Record `this.member` in a class that inherits `member`, on the first
    /// base that declares the member or that another module declares.
    fn prove_base_read(&self, class: usize, member: &'a str, proven: &mut ProvenReads) {
        let field = Field {
            name: member,
            private: false,
        };
        let Some(class_name) = self.classes[class].name else {
            return;
        };
        let mut current = &self.classes[class];
        for _ in 0..MAX_LOCAL_BASES {
            if current.has_open_write || current.fields.contains_key(&field) {
                return;
            }
            let Some(base) = current.base else {
                return;
            };
            let next = match (self.names.get(base.root), base.member) {
                (Some(Binding::Import | Binding::DynamicExport { .. }), None) => None,
                (Some(Binding::NamespaceImport), Some(_)) => None,
                (_, Some(_)) if self.is_dynamic_namespace(base.root) => None,
                (Some(&Binding::Declared(start)), None) => {
                    let Some(&index) = self.class_starts.get(&start) else {
                        return;
                    };
                    let next = &self.classes[index];
                    (!next.fields.contains_key(&field)).then_some(next)
                }
                _ => return,
            };
            let Some(next) = next else {
                proven.bases.insert(BaseMemberRead {
                    class_name: class_name.to_string(),
                    base: base.name(),
                    member: member.to_string(),
                });
                return;
            };
            current = next;
        }
    }
}

impl ProvenReads {
    /// Hand the reads to the extractor in a stable order.
    fn store(self, extractor: &mut ModuleInfoExtractor) {
        extractor.held_call_reads.extend(sorted(self.calls));
        extractor.base_member_reads.extend(sorted(self.bases));
        extractor.member_accesses.extend(
            sorted(self.instances)
                .into_iter()
                .map(|(object, member)| MemberAccess { object, member }),
        );
        extractor
            .semantic_facts
            .extend(sorted(self.objects).into_iter().map(
                |(namespace_local, property_path, member)| {
                    SemanticFact::NamespaceObjectMemberAccess(NamespaceObjectMemberAccessFact {
                        namespace_local,
                        property_path,
                        member,
                    })
                },
            ));
    }
}

fn sorted<T: Ord>(items: FxHashSet<T>) -> Vec<T> {
    let mut items: Vec<T> = items.into_iter().collect();
    items.sort_unstable();
    items
}

fn is_this(expr: &Expression<'_>) -> bool {
    matches!(unwrap_static_expr(expr), Expression::ThisExpression(_))
}

/// The object and the property of `object.name` and `object.#name`.
fn field_access<'b, 'a>(expr: &'b Expression<'a>) -> Option<(&'b Expression<'a>, Field<'a>)> {
    match expr {
        Expression::StaticMemberExpression(member) => Some((
            &member.object,
            Field {
                name: member.property.name.as_str(),
                private: false,
            },
        )),
        Expression::PrivateFieldExpression(member) => Some((
            &member.object,
            Field {
                name: member.field.name.as_str(),
                private: true,
            },
        )),
        _ => None,
    }
}

/// The name of a property key without a computed value.
fn static_key<'a>(key: &PropertyKey<'a>) -> Option<Field<'a>> {
    let (name, private) = match key {
        PropertyKey::StaticIdentifier(id) => (id.name.as_str(), false),
        PropertyKey::PrivateIdentifier(id) => (id.name.as_str(), true),
        PropertyKey::StringLiteral(literal) => (literal.value.as_str()?, false),
        _ => return None,
    };
    Some(Field { name, private })
}

/// The root and the properties of `root.a.b`, last property first. The visitor
/// asks at each link of a chain, so a chain past `MAX_RECORDED_CHAIN_LINKS`
/// gives `None`.
fn object_path<'a>(expr: &Expression<'a>) -> Option<(&'a str, Vec<&'a str>)> {
    let mut properties = Vec::new();
    let mut current = unwrap_static_expr(expr);
    loop {
        crate::cost::walk_step();
        match current {
            Expression::Identifier(root) => return Some((root.name.as_str(), properties)),
            Expression::StaticMemberExpression(member)
                if properties.len() < MAX_RECORDED_CHAIN_LINKS =>
            {
                properties.push(member.property.name.as_str());
                current = unwrap_static_expr(&member.object);
            }
            _ => return None,
        }
    }
}

fn target_of<'a>(expr: &Expression<'a>) -> Option<Target<'a>> {
    match unwrap_static_expr(expr) {
        Expression::Identifier(id) => Some(Target {
            root: id.name.as_str(),
            member: None,
        }),
        Expression::StaticMemberExpression(member) => {
            let Expression::Identifier(root) = unwrap_static_expr(&member.object) else {
                return None;
            };
            Some(Target {
                root: root.name.as_str(),
                member: Some(member.property.name.as_str()),
            })
        }
        _ => None,
    }
}

fn value_of<'a>(expr: &Expression<'a>) -> Value<'a> {
    let call = |expr: &Expression<'a>, awaited: bool| match unwrap_static_expr(expr) {
        Expression::CallExpression(call) if !call.optional => {
            target_of(&call.callee).map_or(Value::Unknown, |callee| Value::Call { callee, awaited })
        }
        _ => Value::Unknown,
    };
    match unwrap_static_expr(expr) {
        Expression::NullLiteral(_) => Value::Nullish,
        Expression::Identifier(id) if id.name == "undefined" => Value::Nullish,
        expr @ Expression::CallExpression(_) => call(expr, false),
        Expression::AwaitExpression(awaited) => call(&awaited.argument, true),
        Expression::NewExpression(new) => target_of(&new.callee).map_or(Value::Unknown, Value::New),
        Expression::ConditionalExpression(conditional) => {
            value_of(&conditional.consequent).merge(value_of(&conditional.alternate))
        }
        _ => Value::Unknown,
    }
}

/// The module namespace that `await import("source")` or `require("source")`
/// gives.
fn module_namespace<'a>(init: &Expression<'a>) -> Option<Binding<'a>> {
    match unwrap_static_expr(init) {
        Expression::AwaitExpression(awaited) => {
            let Expression::ImportExpression(import) = unwrap_static_expr(&awaited.argument) else {
                return None;
            };
            let Expression::StringLiteral(source) = &import.source else {
                return None;
            };
            Some(Binding::Namespace {
                source: source.value.as_str()?,
            })
        }
        Expression::CallExpression(call) if !call.optional => {
            let Expression::Identifier(callee) = &call.callee else {
                return None;
            };
            let [Argument::StringLiteral(source)] = call.arguments.as_slice() else {
                return None;
            };
            (callee.name == "require").then_some(())?;
            Some(Binding::RequiredNamespace {
                source: source.value.as_str()?,
            })
        }
        _ => None,
    }
}
