//! Packages that pino loads by name as a log transport.
//!
//! A pino transport runs in a worker thread, so the options name its package
//! as a string: `transport: { target: 'pino-pretty' }`. The options object is
//! often built away from the logger call, in a constant, a helper function or
//! an option of a framework that wraps pino. The credit never makes an
//! undeclared package an `unlisted-dependency`.

use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};

use super::super::super::ModuleInfoExtractor;
use super::super::visit_package_resolution::package_from_resolution_specifier;

const TARGET_KEY: &str = "target";

/// Properties that hold one transport or a list of transports.
const TRANSPORT_KEYS: &[&str] = &["transport", "targets"];

/// Pino, and the packages that only wrap pino.
const PINO_PACKAGES: &[&str] = &[
    "pino",
    "pino-http",
    "nestjs-pino",
    "hono-pino",
    "koa-pino-logger",
    "express-pino-logger",
];

/// Frameworks with an option that holds pino options.
const PINO_FRAMEWORKS: &[&str] = &["fastify", "@nestjs/platform-fastify"];

/// Methods of a logger that take the data of a log line as an object.
const LOG_METHODS: &[&str] = &["trace", "debug", "info", "warn", "error", "fatal"];

/// The static `target` strings of a file. The imports of the file decide at
/// the end whether they name transports.
#[derive(Debug, Default)]
pub(in crate::visitor) struct LogTransportTargets {
    /// Packages of a `target` in a transport position: in a `transport` or
    /// `targets` property, or in the argument of a `transport()` call.
    transports: Vec<String>,
    /// Packages of each `target` property, with the span of the property.
    properties: Vec<(Span, Vec<String>)>,
    /// Arguments of log calls. Their `target` is data of a log line.
    log_data: Vec<Span>,
}

impl ModuleInfoExtractor {
    /// Record a `target` property, or the transports of a `transport` or
    /// `targets` property.
    pub(in crate::visitor) fn record_log_transport_target(&mut self, prop: &ObjectProperty<'_>) {
        let Some(key) = prop.key.static_name() else {
            return;
        };
        if key == TARGET_KEY {
            let mut packages = Vec::new();
            self.collect_target_packages(&prop.value, &mut packages);
            if !packages.is_empty() {
                self.log_transports.properties.push((prop.span, packages));
            }
        } else if TRANSPORT_KEYS.iter().any(|name| key == *name) {
            self.record_transports(&prop.value);
        }
    }

    /// Record the transports of `pino.transport({ ... })`, and the data of a
    /// log call such as `logger.info({ ... })`.
    pub(in crate::visitor) fn record_log_transport_call(&mut self, call: &CallExpression<'_>) {
        let name = match call.callee.get_inner_expression() {
            Expression::Identifier(ident) => ident.name.as_str(),
            Expression::StaticMemberExpression(member) => member.property.name.as_str(),
            _ => return,
        };
        if name == "transport" {
            if let Some(options) = call.arguments.first().and_then(Argument::as_expression) {
                self.record_transports(options);
            }
        } else if LOG_METHODS.contains(&name) {
            self.log_transports
                .log_data
                .extend(call.arguments.iter().map(GetSpan::span));
        }
    }

    /// Record the `target` of each transport object in `value`: the object
    /// itself, the items of an array and the branches of a conditional.
    fn record_transports(&mut self, value: &Expression<'_>) {
        match value.get_inner_expression() {
            Expression::ObjectExpression(object) => {
                let mut packages = Vec::new();
                for property in &object.properties {
                    if let ObjectPropertyKind::ObjectProperty(property) = property
                        && property
                            .key
                            .static_name()
                            .is_some_and(|key| key == TARGET_KEY)
                    {
                        self.collect_target_packages(&property.value, &mut packages);
                    }
                }
                self.log_transports.transports.extend(packages);
            }
            Expression::ArrayExpression(array) => {
                for item in &array.elements {
                    match item {
                        ArrayExpressionElement::SpreadElement(spread) => {
                            self.record_transports(&spread.argument);
                        }
                        item => {
                            if let Some(item) = item.as_expression() {
                                self.record_transports(item);
                            }
                        }
                    }
                }
            }
            Expression::ConditionalExpression(conditional) => {
                self.record_transports(&conditional.consequent);
                self.record_transports(&conditional.alternate);
            }
            Expression::LogicalExpression(logical) => {
                self.record_transports(&logical.left);
                self.record_transports(&logical.right);
            }
            _ => {}
        }
    }

    /// Collect the packages that a `target` value names: a string, a `const`
    /// string, and each of these in a branch of a conditional.
    fn collect_target_packages(&self, value: &Expression<'_>, packages: &mut Vec<String>) {
        match value.get_inner_expression() {
            Expression::ConditionalExpression(conditional) => {
                self.collect_target_packages(&conditional.consequent, packages);
                self.collect_target_packages(&conditional.alternate, packages);
            }
            Expression::LogicalExpression(logical) => {
                self.collect_target_packages(&logical.left, packages);
                self.collect_target_packages(&logical.right, packages);
            }
            leaf => {
                let mut sources = Vec::new();
                self.collect_dynamic_import_specifiers(leaf, &mut sources);
                packages.extend(
                    sources
                        .iter()
                        .filter_map(|source| package_from_resolution_specifier(source)),
                );
            }
        }
    }

    /// Credit the packages of the recorded targets.
    ///
    /// A target in a transport position counts in a file that imports pino, a
    /// wrapper or a framework of pino. Any other `target` can be the options
    /// object of a constant or a helper, so it counts only in a file that
    /// imports pino or a wrapper. A type-only import counts, because an
    /// options module often imports only the `LoggerOptions` type.
    pub(in crate::visitor) fn finalize_log_transport_targets(&mut self) {
        let targets = std::mem::take(&mut self.log_transports);
        if targets.transports.is_empty() && targets.properties.is_empty() {
            return;
        }
        let imports_one_of = |packages: &[&str]| {
            self.imports
                .iter()
                .map(|import| import.source.as_str())
                .chain(self.require_calls.iter().map(|call| call.source.as_str()))
                .chain(
                    self.dynamic_imports
                        .iter()
                        .map(|import| import.source.as_str()),
                )
                .any(|source| packages.contains(&source))
        };
        let imports_pino = imports_one_of(PINO_PACKAGES);
        if !imports_pino && !imports_one_of(PINO_FRAMEWORKS) {
            return;
        }
        self.push_package_path_references(targets.transports);
        if imports_pino {
            let is_log_data = |span: Span| {
                targets
                    .log_data
                    .iter()
                    .any(|data| data.start <= span.start && span.end <= data.end)
            };
            let packages = targets
                .properties
                .into_iter()
                .filter(|(span, _)| !is_log_data(*span))
                .flat_map(|(_, packages)| packages)
                .collect::<Vec<_>>();
            self.push_package_path_references(packages);
        }
    }
}
