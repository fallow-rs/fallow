//! Names that version 3 gave to functions of decorated class members.
//!
//! Version 3 lost the name of a member when a decorator above it held a
//! function or an object. In `@Query(() => [Recipe]) recipes() {}` the
//! callback was `recipes` and the method was `<anonymous>`. A health baseline
//! from version 3 has these names, and version 4 reports others.

use std::path::Path;

use fallow_extract::JsText;
use fallow_types::extract::{ANONYMOUS_ARROW_NAME, ANONYMOUS_FUNCTION_NAME};
use oxc_ast::ast::{
    ArrowFunctionExpression, ClassElement, Decorator, Expression, Function, ObjectProperty,
    PropertyKey,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::ScopeFlags;
use rustc_hash::FxHashSet;

/// The version 3 names in `source` that belong to another function, or to no
/// function, in version 4. A file that does not parse has none.
#[must_use]
pub fn v3_names_that_changed(path: &Path, source: &str) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    if let Some(sections) = fallow_extract::embedded_script_sections(path, source) {
        for section in &sections {
            names.extend(changed_names(&section.extraction.body, section.source_type));
        }
    } else if let Ok(source_type) = oxc_span::SourceType::from_path(path) {
        names = changed_names(source, source_type);
    }
    names
}

fn changed_names(source: &str, source_type: oxc_span::SourceType) -> FxHashSet<String> {
    fallow_extract::parse_bounded_or_default(source, source_type, |parsed| {
        let mut members = Members::default();
        members.visit_program(&parsed.program);
        members.names
    })
}

#[derive(Default)]
struct Members {
    names: FxHashSet<String>,
}

impl Members {
    /// `placeholder` is the version 3 name of the function of the member
    /// after it lost its own name.
    fn member(
        &mut self,
        decorators: &[Decorator<'_>],
        key: &PropertyKey<'_>,
        placeholder: Option<&str>,
    ) {
        let mut taker = NameTaker::default();
        for decorator in decorators {
            taker.visit_decorator(decorator);
        }
        let Some(callback) = taker.first else {
            return;
        };
        let name = match key {
            PropertyKey::PrivateIdentifier(private) => Some(format!("#{}", private.name)),
            _ => key.static_name().map(|name| name.text().into_owned()),
        };
        let Some(name) = name else {
            return;
        };
        self.names.extend(placeholder.map(str::to_owned));
        if callback == Taker::AnonymousFunction {
            self.names.insert(name);
        }
    }
}

impl<'a> Visit<'a> for Members {
    fn visit_class_element(&mut self, element: &ClassElement<'a>) {
        match element {
            ClassElement::MethodDefinition(method) => {
                let placeholder = method
                    .value
                    .body
                    .is_some()
                    .then_some(ANONYMOUS_FUNCTION_NAME);
                self.member(&method.decorators, &method.key, placeholder);
            }
            ClassElement::PropertyDefinition(field) => {
                self.member(
                    &field.decorators,
                    &field.key,
                    placeholder_of(field.value.as_ref()),
                );
            }
            ClassElement::AccessorProperty(accessor) => {
                // Version 3 never read the name of an accessor field.
                self.names
                    .extend(placeholder_of(accessor.value.as_ref()).map(str::to_owned));
            }
            _ => {}
        }
        walk::walk_class_element(self, element);
    }
}

fn placeholder_of(value: Option<&Expression<'_>>) -> Option<&'static str> {
    match value?.without_parentheses() {
        Expression::ArrowFunctionExpression(_) => Some(ANONYMOUS_ARROW_NAME),
        Expression::FunctionExpression(function) if function.id.is_none() => {
            Some(ANONYMOUS_FUNCTION_NAME)
        }
        _ => None,
    }
}

/// The first node in a decorator that took the member name from version 3.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Taker {
    /// The function had the member name.
    AnonymousFunction,
    /// The node has a name of its own, and the member name was lost.
    Named,
}

#[derive(Default)]
struct NameTaker {
    first: Option<Taker>,
}

impl<'a> Visit<'a> for NameTaker {
    fn visit_arrow_function_expression(&mut self, _arrow: &ArrowFunctionExpression<'a>) {
        self.first.get_or_insert(Taker::AnonymousFunction);
    }

    fn visit_function(&mut self, function: &Function<'a>, _flags: ScopeFlags) {
        let taker = if function.id.is_none() {
            Taker::AnonymousFunction
        } else {
            Taker::Named
        };
        self.first.get_or_insert(taker);
    }

    fn visit_object_property(&mut self, _property: &ObjectProperty<'a>) {
        self.first.get_or_insert(Taker::Named);
    }

    fn visit_object_method_property(&mut self, _property: &oxc_ast::ast::ObjectMethodProperty<'a>) {
        self.first.get_or_insert(Taker::Named);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_member_that_lost_its_name_gives_a_version_3_name() {
        for (member, expected) in [
            ("@Q(() => X) load(a) {}", vec!["<anonymous>", "load"]),
            ("@Q({ nullable: true }) load(a) {}", vec!["<anonymous>"]),
            ("@Q(function pick() {}) load(a) {}", vec!["<anonymous>"]),
            ("@Q(() => X) load = (a) => a;", vec!["<arrow>", "load"]),
            (
                "@Q(() => X) load = function () {};",
                vec!["<anonymous>", "load"],
            ),
            ("@Q(() => X) load: X;", vec!["load"]),
            ("@Q(() => X) accessor load = () => 1;", vec!["<arrow>"]),
            ("@Q() load() {} other = f((a) => a);", vec![]),
        ] {
            let source = format!("export class A {{ {member} }}");
            let mut names: Vec<_> = v3_names_that_changed(Path::new("a.ts"), &source)
                .into_iter()
                .collect();
            names.sort_unstable();
            assert_eq!(names, expected, "{member}");
        }
    }
}
