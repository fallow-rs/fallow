//! Reads of non-public env vars for the security `client-server-leak` rule.
//!
//! The rule needs the location of each read: the finding points at the read,
//! and the React Router route split decides per read whether client code
//! makes it. Three forms count:
//!
//! - `process.env.X` and `import.meta.env.X`;
//! - `process.env['X']` with a static key;
//! - `const { X } = process.env`, also with a rename or a default value.
//!
//! A computed key without a static name and a rest element name no var, so
//! they give no read. A public var (`NEXT_PUBLIC_X`, or a Vite built-in such
//! as `import.meta.env.DEV`) gives no read.

use oxc_ast::ast::{
    BindingPattern, CallExpression, ChainElement, ComputedMemberExpression, Expression,
    StaticMemberExpression, VariableDeclarator,
};
use oxc_span::{GetSpan, Span};

use fallow_types::extract::{EnvRead, EnvReadForm, is_public_env_read};

use super::super::super::ModuleInfoExtractor;
use crate::js_text::JsText;

/// `Object.prototype` methods that do not read an environment variable when
/// called directly on `process.env` or `import.meta.env`.
const OBJECT_PROTOTYPE_METHODS: &[&str] = &[
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

fn is_object_prototype_method(name: &str) -> bool {
    OBJECT_PROTOTYPE_METHODS.contains(&name)
}

/// `process.env` or `import.meta.env` when `object` is one of them.
fn env_object(object: &Expression<'_>) -> Option<&'static str> {
    let Expression::StaticMemberExpression(env) = object.get_inner_expression() else {
        return None;
    };
    if env.property.name != "env" {
        return None;
    }
    match &env.object {
        Expression::Identifier(id) if id.name == "process" => Some("process.env"),
        Expression::ImportMeta(_) => Some("import.meta.env"),
        _ => None,
    }
}

impl ModuleInfoExtractor {
    /// Return the callee span when a call invokes an `Object.prototype` method
    /// directly on `process.env` or `import.meta.env`.
    pub(crate) fn env_method_callee_span(expr: &CallExpression<'_>) -> Option<Span> {
        match expr.callee.get_inner_expression() {
            Expression::StaticMemberExpression(member) => (env_object(&member.object).is_some()
                && is_object_prototype_method(member.property.name.as_str()))
            .then_some(member.span),
            Expression::ComputedMemberExpression(member) => (env_object(&member.object).is_some()
                && member
                    .static_property_name()
                    .is_some_and(|key| is_object_prototype_method(&key.text())))
            .then_some(member.span),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(member) => (env_object(&member.object)
                    .is_some()
                    && is_object_prototype_method(member.property.name.as_str()))
                .then_some(member.span),
                ChainElement::ComputedMemberExpression(member) => (env_object(&member.object)
                    .is_some()
                    && member
                        .static_property_name()
                        .is_some_and(|key| is_object_prototype_method(&key.text())))
                .then_some(member.span),
                _ => None,
            },
            _ => None,
        }
    }

    fn push_env_read(&mut self, object: &str, var: &str, span_start: u32, form: EnvReadForm) {
        if is_public_env_read(object, var) {
            return;
        }
        self.env_reads.push(EnvRead {
            name: format!("{object}.{var}"),
            span_start,
            form,
        });
    }

    /// Record `process.env.X` and `import.meta.env.X`.
    pub(crate) fn record_dotted_env_read(&mut self, expr: &StaticMemberExpression<'_>) {
        if self.skipped_env_callee_span == Some(expr.span) {
            return;
        }
        if let Some(object) = env_object(&expr.object) {
            self.push_env_read(
                object,
                &expr.property.name,
                expr.property.span.start,
                EnvReadForm::Dotted,
            );
        }
    }

    /// Record `process.env['X']` with a static key.
    pub(crate) fn record_computed_env_read(&mut self, expr: &ComputedMemberExpression<'_>) {
        if self.skipped_env_callee_span == Some(expr.span) {
            return;
        }
        let Some(object) = env_object(&expr.object) else {
            return;
        };
        if let Some(key) = expr.static_property_name() {
            self.push_env_read(
                object,
                &key.text(),
                expr.expression.span().start,
                EnvReadForm::Computed,
            );
        }
    }

    /// Record each statically named key of `const { X, Y: y } = process.env`.
    pub(crate) fn record_destructured_env_reads(&mut self, declarator: &VariableDeclarator<'_>) {
        let Some(init) = &declarator.init else {
            return;
        };
        let Some(object) = env_object(init) else {
            return;
        };
        let BindingPattern::ObjectPattern(pattern) = &declarator.id else {
            return;
        };
        for property in &pattern.properties {
            if let Some(name) = property.key.static_name() {
                self.push_env_read(
                    object,
                    &name.text(),
                    property.key.span().start,
                    EnvReadForm::Destructured,
                );
            }
        }
    }
}
