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

/// The property that holds the transport options, and the call that makes them.
const TRANSPORT_KEY: &str = "transport";

/// The property of transport options that holds a list of transports.
const TARGETS_KEY: &str = "targets";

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

/// The static `target` strings of a file, without the data of its log calls.
/// The imports of the file decide at the end whether they name transports.
#[derive(Debug, Default)]
pub(in crate::visitor) struct LogTransportTargets {
    /// Packages of a `target` in transport options: in a `transport` property
    /// or in the argument of a `transport()` call.
    transports: Vec<String>,
    /// Packages of each `target` property.
    properties: Vec<String>,
    /// Whether transport options come from another expression, such as a
    /// constant or a helper call.
    has_indirect_options: bool,
    /// The arguments of the last outermost log call. The visitor walks in
    /// source order, so one span is enough.
    log_data: Span,
}

impl ModuleInfoExtractor {
    /// Record a `target` property, or the transports of a `transport` property.
    pub(in crate::visitor) fn record_log_transport_target(&mut self, prop: &ObjectProperty<'_>) {
        let Some(key) = prop.key.static_name() else {
            return;
        };
        let is_transport = key == TRANSPORT_KEY;
        if !(is_transport || key == TARGET_KEY) || self.is_log_data(prop.span) {
            return;
        }
        if is_transport {
            self.record_transports(&prop.value);
        } else {
            let packages = self.target_packages(&prop.value);
            self.log_transports.properties.extend(packages);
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
        let (Some(first), Some(last)) = (call.arguments.first(), call.arguments.last()) else {
            return;
        };
        let data = Span::new(first.span().start, last.span().end);
        if self.is_log_data(data) {
            return;
        }
        if name == TRANSPORT_KEY {
            if let Some(options) = first.as_expression() {
                self.record_transports(options);
            }
        } else if LOG_METHODS.contains(&name) {
            self.log_transports.log_data = data;
        }
    }

    fn is_log_data(&self, span: Span) -> bool {
        let data = self.log_transports.log_data;
        data.start <= span.start && span.end <= data.end
    }

    /// Record the `target` of each transport in `options`: the object itself,
    /// its `targets`, the items of an array and the branches of a conditional.
    fn record_transports(&mut self, options: &Expression<'_>) {
        match options.get_inner_expression() {
            Expression::ObjectExpression(object) => {
                for property in &object.properties {
                    let ObjectPropertyKind::ObjectProperty(property) = property else {
                        continue;
                    };
                    let Some(key) = property.key.static_name() else {
                        continue;
                    };
                    if key == TARGET_KEY {
                        let packages = self.target_packages(&property.value);
                        self.log_transports.transports.extend(packages);
                    } else if key == TARGETS_KEY {
                        self.record_transports(&property.value);
                    }
                }
            }
            Expression::ArrayExpression(array) => {
                for item in &array.elements {
                    if let ArrayExpressionElement::SpreadElement(spread) = item {
                        self.record_transports(&spread.argument);
                    } else if let Some(item) = item.as_expression() {
                        self.record_transports(item);
                    }
                }
            }
            Expression::ConditionalExpression(conditional) => {
                self.record_transports(&conditional.consequent);
                self.record_transports(&conditional.alternate);
            }
            Expression::LogicalExpression(logical) => {
                if logical.operator != LogicalOperator::And {
                    self.record_transports(&logical.left);
                }
                self.record_transports(&logical.right);
            }
            Expression::Identifier(ident) if ident.name == "undefined" => {}
            Expression::Identifier(_)
            | Expression::CallExpression(_)
            | Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_) => {
                self.log_transports.has_indirect_options = true;
            }
            _ => {}
        }
    }

    fn target_packages(&self, value: &Expression<'_>) -> Vec<String> {
        let mut packages = Vec::new();
        self.collect_target_packages(value, &mut packages);
        packages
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
                // The left side of `&&` is a result only when it is falsy.
                if logical.operator != LogicalOperator::And {
                    self.collect_target_packages(&logical.left, packages);
                }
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
    /// A target in transport options counts in a file that imports pino, a
    /// wrapper or a framework of pino. Any other `target` can be the options
    /// object of a constant or a helper. It counts in a file that imports pino
    /// or a wrapper, and in a file that passes such an object to a framework.
    /// A type-only import counts, because an options module often imports only
    /// the `LoggerOptions` type.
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
        if imports_pino || targets.has_indirect_options {
            self.push_package_path_references(targets.properties);
        }
    }
}
