//! The references of a source text that the outline reads: each name, each
//! call that loads a module by a value, each export name that a dynamic
//! import gives to a pattern, and each static member of a name.

use oxc_ast::ast::{
    Argument, BindingPattern, Expression, FormalParameters, ImportExpression, ObjectPattern,
    PropertyKey, VariableDeclarator,
};
use oxc_ast_visit::Visit;

/// The names that the text references. A name in a TypeScript type is not a
/// value reference: the transform removes it, and an import whose names have
/// only such references does not load its module.
#[derive(Default)]
pub struct References {
    /// The offset, the name, and true for a value reference.
    pub names: Vec<(u32, String, bool)>,
    types: u32,
    /// The offset of each call that loads a module by a value.
    pub loads: Vec<u32>,
    /// The offset of each dynamic import that code takes apart, with the
    /// export names that it reads.
    pub reads: Vec<(u32, String)>,
    /// The offset of each name that is the object of a static member
    /// (`ns.a`) or of a pattern (`const { a } = ns`), with each member name.
    pub members: Vec<(u32, String)>,
    /// The depth of the mock factories of a `node:` module around the
    /// current node.
    builtin_mocks: u32,
    /// The offset of the `Function` of the last `Function.prototype`.
    function_prototype: Option<u32>,
    /// True when the text has a decorator. Decorator metadata can emit a
    /// type reference as a value.
    pub decorated: bool,
    /// The spans of the calls, identifiers and dynamic imports that read
    /// fewer exports than a load (see `outline_held`).
    pub bounded: rustc_hash::FxHashSet<(u32, u32)>,
    /// The offset of each `this`, with the static member that it reads, or
    /// `*` for another use.
    pub this_reads: Vec<(u32, String)>,
    /// The offsets of the `this` expressions that are the object of a
    /// static member.
    this_members: rustc_hash::FxHashSet<u32>,
    /// The offset of each name whose static member a call or a tagged
    /// template calls (`ns.run()`). The call gives the object of the name to
    /// the function as `this`.
    pub member_calls: rustc_hash::FxHashMap<u32, String>,
    /// For each function or class part around the current node: true when
    /// its `this` can be a module object. A call of a member of a module
    /// object can give it to a function or a method. A constructor, a
    /// field initializer and a static block get an instance or the class,
    /// and module code gets `undefined`. An arrow keeps the `this` around it.
    this_scopes: Vec<bool>,
    /// The start of the function of each constructor.
    constructors: rustc_hash::FxHashSet<u32>,
    /// The references of each import whose imported name is in
    /// [`LOAD_NAMES`], also under another local name
    /// (`import { createRequire as load } from 'node:module'`).
    pub load_imports: rustc_hash::FxHashSet<oxc_syntax::reference::ReferenceId>,
    /// The references of the local bindings named like a CommonJS wrapper
    /// value (see [`WRAPPER_NAMES`]). Such a binding is no wrapper value.
    pub wrapper_locals: rustc_hash::FxHashSet<oxc_syntax::reference::ReferenceId>,
}

/// The names in [`LOAD_NAMES`] of the values that a CommonJS wrapper gives.
/// A local binding of such a name holds another value, and the code that
/// gives it a module object is a load where it gets it. `eval` is excluded
/// because in non-strict code a parameter or local named `eval` still
/// performs a direct eval when called with `globalThis.eval`.
pub const WRAPPER_NAMES: [&str; 3] = ["require", "exports", "module"];

/// The offset of the object name and the member name of the callee
/// `callee` when the callee is a static member of a name.
fn member_object(callee: &Expression<'_>) -> Option<(u32, String)> {
    let mut callee = callee;
    // `(ns?.run)()`, `(ns.run as Run)()` and `ns.run!()` give `ns` as `this`
    // too.
    let member = loop {
        callee = match callee {
            Expression::ParenthesizedExpression(inner) => &inner.expression,
            Expression::TSAsExpression(inner) => &inner.expression,
            Expression::TSSatisfiesExpression(inner) => &inner.expression,
            Expression::TSNonNullExpression(inner) => &inner.expression,
            Expression::TSTypeAssertion(inner) => &inner.expression,
            Expression::TSInstantiationExpression(inner) => &inner.expression,
            Expression::ChainExpression(chain) => match &chain.expression {
                oxc_ast::ast::ChainElement::StaticMemberExpression(member) => break member,
                _ => return None,
            },
            Expression::StaticMemberExpression(member) => break member,
            _ => return None,
        };
    };
    let Expression::Identifier(object) = &member.object else {
        return None;
    };
    Some((object.span.start, member.property.name.to_string()))
}

/// True when the first argument of `call` is a `node:` specifier.
fn names_builtin(call: &oxc_ast::ast::CallExpression<'_>) -> bool {
    matches!(
        call.arguments.first(),
        Some(Argument::StringLiteral(literal))
            if literal.value.as_str().is_some_and(|value| value.starts_with("node:"))
    )
}

/// The export names that an object pattern takes, or `None` when a rest
/// element or a computed key can take each export.
fn pattern_names(pattern: &ObjectPattern<'_>) -> Option<Vec<String>> {
    if pattern.rest.is_some() {
        return None;
    }
    pattern
        .properties
        .iter()
        .map(|property| match &property.key {
            _ if property.computed => None,
            PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
            PropertyKey::StringLiteral(literal) => literal.value.as_str().map(str::to_owned),
            _ => None,
        })
        .collect()
}

/// The export names that `const { a, b: c } = await import('./m')` reads,
/// or `None` for another declarator.
fn destructured_import<'a>(
    declarator: &'a VariableDeclarator<'a>,
) -> Option<(&'a ImportExpression<'a>, Vec<String>)> {
    let Expression::AwaitExpression(wait) = declarator.init.as_ref()?.without_parentheses() else {
        return None;
    };
    let Expression::ImportExpression(import) = wait.argument.without_parentheses() else {
        return None;
    };
    let BindingPattern::ObjectPattern(pattern) = &declarator.id else {
        return None;
    };
    Some((import, pattern_names(pattern)?))
}

/// The parameters of a function argument, or `None` for another argument.
///
/// Only an arrow counts: a `function` gets its arguments through
/// `arguments` too, also without a parameter.
fn parameters<'a>(argument: &'a Argument<'a>) -> Option<&'a FormalParameters<'a>> {
    match argument {
        Argument::ArrowFunctionExpression(arrow) => Some(&arrow.params),
        _ => None,
    }
}

/// The export names that `import('./m').then(({ a }) => ...)` reads, or
/// `None` for another call.
fn then_import<'a>(
    call: &'a oxc_ast::ast::CallExpression<'a>,
) -> Option<(&'a ImportExpression<'a>, Vec<String>)> {
    let Expression::StaticMemberExpression(member) = call.callee.without_parentheses() else {
        return None;
    };
    let Expression::ImportExpression(import) = member.object.without_parentheses() else {
        return None;
    };
    if member.property.name != "then" {
        return None;
    }
    let params = parameters(call.arguments.first()?)?;
    let names = match params.items.first().map(|param| &param.pattern) {
        None if params.rest.is_none() => Vec::new(),
        Some(BindingPattern::ObjectPattern(pattern)) => pattern_names(pattern)?,
        _ => return None,
    };
    Some((import, names))
}

/// True for a mock call whose factory can get the original module: a
/// factory with a parameter, or a factory that is not a function literal.
fn mock_gets_original(call: &oxc_ast::ast::CallExpression<'_>) -> bool {
    let Some(factory) = call.arguments.get(1) else {
        return false;
    };
    parameters(factory).is_none_or(|params| !params.items.is_empty() || params.rest.is_some())
}

/// The names of a value that loads a module or reads the exports of a module,
/// or that runs text as code: `require`, the `importOriginal` argument of a
/// mock factory, `createRequire`, the mock helpers when code takes them out
/// of `vi` or `jest`, the `exports` and `module` objects of a CommonJS
/// wrapper, and `eval`. A reference counts, not only a call, because code
/// can call the function under another name.
pub const LOAD_NAMES: [&str; 10] = [
    "require",
    "importOriginal",
    "createRequire",
    "importActual",
    "importMock",
    "requireActual",
    "requireMock",
    "exports",
    "module",
    "eval",
];

/// The member names of a mock call (`vi.mock`, `vi.doMock`, `jest.mock`,
/// `jest.doMock`, `jest.unstable_mockModule`). A factory with a parameter
/// gets the original module under any parameter name.
const MOCK_MEMBERS: [&str; 3] = ["mock", "doMock", "unstable_mockModule"];

/// The member names of a call that loads a module by a value:
/// `module.require`, `vi.importActual`, `vi.importMock`, `jest.requireActual`,
/// `jest.requireMock`, `import.meta.glob`, `module.createRequire`.
const LOAD_MEMBERS: [&str; 7] = [
    "require",
    "importActual",
    "importMock",
    "requireActual",
    "requireMock",
    "glob",
    "createRequire",
];

impl<'a> Visit<'a> for References {
    fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
        let original = self.builtin_mocks > 0 && it.name == "importOriginal";
        // `Function` runs text as code under any name, except as the object
        // of `Function.prototype`.
        let function = it.name == "Function" && self.function_prototype != Some(it.span.start);
        let load_import = it
            .reference_id
            .get()
            .is_some_and(|id| self.load_imports.contains(&id));
        let bounded = self.bounded.contains(&(it.span.start, it.span.end))
            || it
                .reference_id
                .get()
                .is_some_and(|id| self.wrapper_locals.contains(&id));
        if self.types == 0
            && !original
            && !bounded
            && (function || load_import || LOAD_NAMES.contains(&it.name.as_str()))
        {
            self.loads.push(it.span.start);
        }
        self.names
            .push((it.span.start, it.name.to_string(), self.types == 0));
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        // `const { a } = ns` reads only `a` of the object.
        if let (Some(Expression::Identifier(object)), BindingPattern::ObjectPattern(pattern)) = (
            it.init.as_ref().map(Expression::without_parentheses),
            &it.id,
        ) && let Some(names) = pattern_names(pattern)
        {
            if names.is_empty() {
                self.members.push((object.span.start, "*".to_owned()));
            }
            self.members
                .extend(names.into_iter().map(|name| (object.span.start, name)));
        }
        let Some((import, names)) = destructured_import(it) else {
            oxc_ast_visit::walk::walk_variable_declarator(self, it);
            return;
        };
        // The import reads only the named exports, so it is no load of
        // each export.
        self.reads
            .extend(names.into_iter().map(|name| (import.span.start, name)));
        self.visit_binding_pattern(&it.id);
        self.visit_expression(&import.source);
        if let Some(options) = &import.options {
            self.visit_expression(options);
        }
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        let builtin = matches!(
            &it.source,
            Expression::StringLiteral(literal)
                if literal.value.as_str().is_some_and(|value| value.starts_with("node:"))
        );
        if !builtin && !self.bounded.contains(&(it.span.start, it.span.end)) {
            self.loads.push(it.span.start);
        }
        oxc_ast_visit::walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &oxc_ast::ast::CallExpression<'a>) {
        self.member_calls.extend(member_object(&it.callee));
        if let Some((import, names)) = then_import(it) {
            // The callback reads only the named exports of the module.
            self.reads
                .extend(names.into_iter().map(|name| (import.span.start, name)));
            self.visit_expression(&import.source);
            if let Some(options) = &import.options {
                self.visit_expression(options);
            }
            for argument in &it.arguments {
                self.visit_argument(argument);
            }
            return;
        }
        if matches!(it.callee.without_parentheses(), Expression::Identifier(id) if id.name == "Function")
        {
            self.loads.push(it.span.start);
        }
        if let Expression::StaticMemberExpression(member) = it.callee.without_parentheses() {
            let property = member.property.name.as_str();
            let factory = MOCK_MEMBERS.contains(&property) && mock_gets_original(it);
            let bounded = self.bounded.contains(&(it.span.start, it.span.end));
            if (factory || LOAD_MEMBERS.contains(&property)) && !names_builtin(it) && !bounded {
                self.loads.push(it.span.start);
            }
            if factory && names_builtin(it) {
                // The factory of a `node:` module gets that module, not a
                // project module.
                self.builtin_mocks += 1;
                oxc_ast_visit::walk::walk_call_expression(self, it);
                self.builtin_mocks -= 1;
                return;
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, it);
    }

    fn visit_tagged_template_expression(
        &mut self,
        it: &oxc_ast::ast::TaggedTemplateExpression<'a>,
    ) {
        self.member_calls.extend(member_object(&it.tag));
        oxc_ast_visit::walk::walk_tagged_template_expression(self, it);
    }

    fn visit_new_expression(&mut self, it: &oxc_ast::ast::NewExpression<'a>) {
        // `new Function(text)` runs text as code. A member of `Function`,
        // such as `Function.prototype`, does not.
        if matches!(it.callee.without_parentheses(), Expression::Identifier(id) if id.name == "Function")
        {
            self.loads.push(it.span.start);
        }
        oxc_ast_visit::walk::walk_new_expression(self, it);
    }

    fn visit_ts_external_module_reference(
        &mut self,
        it: &oxc_ast::ast::TSExternalModuleReference<'a>,
    ) {
        // `import m = require('./m')` gives the whole module.
        self.loads.push(it.span.start);
        oxc_ast_visit::walk::walk_ts_external_module_reference(self, it);
    }

    fn visit_function(
        &mut self,
        it: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        let module_this = !self.constructors.contains(&it.span.start);
        self.this_scopes.push(module_this);
        oxc_ast_visit::walk::walk_function(self, it, flags);
        self.this_scopes.pop();
    }

    fn visit_method_definition(&mut self, it: &oxc_ast::ast::MethodDefinition<'a>) {
        if it.kind == oxc_ast::ast::MethodDefinitionKind::Constructor {
            self.constructors.insert(it.value.span.start);
        }
        oxc_ast_visit::walk::walk_method_definition(self, it);
    }

    fn visit_property_definition(&mut self, it: &oxc_ast::ast::PropertyDefinition<'a>) {
        self.visit_decorators(&it.decorators);
        self.visit_property_key(&it.key);
        if let Some(annotation) = &it.type_annotation {
            self.visit_ts_type_annotation(annotation);
        }
        if let Some(value) = &it.value {
            self.this_scopes.push(false);
            self.visit_expression(value);
            self.this_scopes.pop();
        }
    }

    fn visit_accessor_property(&mut self, it: &oxc_ast::ast::AccessorProperty<'a>) {
        self.visit_decorators(&it.decorators);
        self.visit_property_key(&it.key);
        if let Some(annotation) = &it.type_annotation {
            self.visit_ts_type_annotation(annotation);
        }
        if let Some(value) = &it.value {
            self.this_scopes.push(false);
            self.visit_expression(value);
            self.this_scopes.pop();
        }
    }

    fn visit_static_block(&mut self, it: &oxc_ast::ast::StaticBlock<'a>) {
        self.this_scopes.push(false);
        oxc_ast_visit::walk::walk_static_block(self, it);
        self.this_scopes.pop();
    }

    fn visit_this_expression(&mut self, it: &oxc_ast::ast::ThisExpression) {
        // `this` outside each function is `exports` in a CommonJS output of
        // the TypeScript compiler, so it can read each export.
        if self.this_scopes.is_empty() {
            self.loads.push(it.span.start);
        }
        let module_this = self.this_scopes.last() == Some(&true);
        if module_this && !self.this_members.contains(&it.span.start) {
            self.this_reads.push((it.span.start, "*".to_owned()));
        }
    }

    fn visit_static_member_expression(&mut self, it: &oxc_ast::ast::StaticMemberExpression<'a>) {
        if let Expression::ThisExpression(this) = &it.object {
            self.this_members.insert(this.span.start);
            if self.this_scopes.last() == Some(&true) {
                self.this_reads
                    .push((this.span.start, it.property.name.to_string()));
            }
        }
        if let Expression::Identifier(object) = &it.object {
            if object.name == "Function" && it.property.name == "prototype" {
                self.function_prototype = Some(object.span.start);
            }
            self.members
                .push((object.span.start, it.property.name.to_string()));
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, it);
    }

    fn visit_decorator(&mut self, it: &oxc_ast::ast::Decorator<'a>) {
        self.decorated = true;
        oxc_ast_visit::walk::walk_decorator(self, it);
    }

    fn visit_ts_type(&mut self, it: &oxc_ast::ast::TSType<'a>) {
        self.types += 1;
        oxc_ast_visit::walk::walk_ts_type(self, it);
        self.types -= 1;
    }
}
