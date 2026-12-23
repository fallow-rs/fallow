//! Security control classifier and declarative validation capture helpers.

use crate::visitor::VisitorFlags;
use oxc_ast::ast::*;
use oxc_span::Span;

use fallow_types::extract::{
    ORPC_INPUT_CONTROL, SecurityControlKind, SecurityControlSite, SinkLiteralValue,
    TRPC_INPUT_CONTROL,
};

use crate::template_usage::StaticSinkValue;

use super::visit_security_sinks::canonical_call::CallForm;
use super::{
    ModuleInfoExtractor, ReadShape, callee_leaf_name, expression_has_boundary_validation_keys,
    expression_has_fastify_schema, read_property, read_shape, unwrap_static_expr,
};

/// The most member and call steps that the walk of a procedure chain reads. The
/// visitor reads each last call of a chain, so a bound keeps nested chains linear.
const MAX_PROCEDURE_CHAIN_STEPS: usize = 64;

pub(super) fn security_control_kind_for_callee(callee_path: &str) -> Option<SecurityControlKind> {
    let lower = callee_path.to_ascii_lowercase();
    let leaf = lower.rsplit('.').next().unwrap_or(lower.as_str());
    if is_validation_control(&lower, leaf) {
        return Some(SecurityControlKind::Validation);
    }
    if is_authorization_control(leaf) {
        return Some(SecurityControlKind::Authorization);
    }
    if is_authentication_control(leaf) {
        return Some(SecurityControlKind::Authentication);
    }
    if is_sanitization_control(&lower, leaf) {
        return Some(SecurityControlKind::Sanitization);
    }
    None
}

fn is_validation_control(callee_path: &str, leaf: &str) -> bool {
    (matches!(
        leaf,
        "parse" | "safeparse" | "validate" | "validateasync" | "assert" | "check" | "is"
    ) && matches!(
        control_object(callee_path),
        Some("z" | "zod" | "joi" | "yup" | "valibot" | "v" | "superstruct" | "schema")
    )) || matches!(leaf, "validatesync" | "parseasync" | "safeparseasync")
}

fn is_authentication_control(leaf: &str) -> bool {
    leaf == "authenticate"
        || leaf == "ensureauthenticated"
        || leaf == "requireauth"
        || leaf == "requireuser"
        || leaf == "authguard"
        || leaf == "verifytoken"
        || leaf == "auth"
}

fn is_authorization_control(leaf: &str) -> bool {
    leaf == "authorize"
        || leaf == "requirepermission"
        || leaf == "requirepermissions"
        || leaf == "requirerole"
        || leaf == "can"
        || leaf == "permit"
        || leaf == "enforce"
}

fn is_sanitization_control(callee_path: &str, leaf: &str) -> bool {
    leaf == "sanitize"
        || leaf == "escape"
        || leaf == "escaperegexp"
        || callee_path.ends_with(".sanitize")
}

fn control_object(callee_path: &str) -> Option<&str> {
    callee_path
        .rsplit_once('.')
        .map(|(object, _)| object.rsplit('.').next().unwrap_or(object))
}

fn import_source_matches_package(source: &str, package: &str) -> bool {
    source == package
        || source
            .strip_prefix(package)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether a procedure `.input(...)` call takes one schema. The builders of
/// SQL drivers take a parameter name and a value: `request.input("id", id)`.
pub(super) fn has_schema_argument(call: &CallExpression<'_>) -> bool {
    matches!(
        call.arguments.as_slice(),
        [argument] if argument
            .as_expression()
            .is_some_and(|expr| !unwrap_static_expr(expr).is_literal())
    )
}

fn route_method_leaf(callee_path: &str) -> Option<&str> {
    let leaf = callee_path.rsplit('.').next()?;
    matches!(
        leaf,
        "route" | "get" | "post" | "put" | "patch" | "delete" | "all" | "head" | "options"
    )
    .then_some(leaf)
}

fn branch_exits_immediately(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(block) => {
            block.body.first().is_some_and(branch_exits_immediately)
        }
        _ => false,
    }
}

fn is_origin_property(expression: &Expression<'_>) -> bool {
    read_property(expression).is_some_and(|(_, property)| property == "origin")
}

impl ModuleInfoExtractor {
    /// Record comparison syntax for verification, without claiming URL provenance
    /// or that this branch protects a particular input or sink.
    pub(super) fn capture_origin_guard_observation(&mut self, statement: &IfStatement<'_>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        let Expression::BinaryExpression(comparison) = unwrap_static_expr(&statement.test) else {
            return;
        };
        let mismatch_exits = match comparison.operator {
            BinaryOperator::StrictInequality => branch_exits_immediately(&statement.consequent),
            BinaryOperator::StrictEquality => statement
                .alternate
                .as_ref()
                .is_some_and(branch_exits_immediately),
            _ => false,
        };
        if !mismatch_exits {
            return;
        }
        let expected = if is_origin_property(&comparison.left) {
            &comparison.right
        } else if is_origin_property(&comparison.right) {
            &comparison.left
        } else {
            return;
        };
        if !matches!(
            self.static_sink_value(expected),
            Some(StaticSinkValue::Known(SinkLiteralValue::String(_)) | StaticSinkValue::Long)
        ) {
            return;
        }
        self.record_validation_control_site("origin-equality-guard", statement.span);
    }

    fn record_validation_control_site(&mut self, callee_path: &str, span: Span) {
        self.security_control_sites.push(SecurityControlSite {
            kind: SecurityControlKind::Validation,
            callee_path: callee_path.to_string(),
            span_start: span.start,
            span_end: span.end,
        });
    }

    fn has_package_evidence(&self, package: &str) -> bool {
        (self.has_import_flag(crate::visitor::ImportPresenceFlags::HAS_SECURITY_VALIDATION_PKG)
            && self.imports.iter().any(|import| {
                !import.is_type_only && import_source_matches_package(&import.source, package)
            }))
            || self
                .require_calls
                .iter()
                .any(|require| import_source_matches_package(&require.source, package))
    }

    pub(super) fn capture_declarative_validation_control(&mut self, expr: &CallExpression<'_>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        let Some(callee_path) = self
            .canonical_call(&expr.callee, &expr.arguments, CallForm::Call, expr.span)
            .map(|call| call.path)
            .or_else(|| callee_leaf_name(&expr.callee))
        else {
            return;
        };

        if self.is_elysia_validation_route(&callee_path, expr) {
            self.record_validation_control_site("elysia.route.validation", expr.span);
            return;
        }

        if self.is_fastify_validation_route(&callee_path, expr) {
            self.record_validation_control_site("fastify.route.schema", expr.span);
            return;
        }

        if self.capture_procedure_input_control(&callee_path, expr) {
            return;
        }

        if self.is_hono_validation_middleware(&callee_path, expr) {
            self.record_validation_control_site("hono.validator", expr.span);
            return;
        }

        if self.is_nest_validation_pipe_call(&callee_path) {
            self.record_validation_control_site("nestjs.validation-pipe", expr.span);
            return;
        }

        if self.is_express_validator_control(&callee_path, expr) {
            self.record_validation_control_site("express-validator.middleware", expr.span);
        }
    }

    pub(super) fn capture_declarative_validation_new_expression(
        &mut self,
        expr: &NewExpression<'_>,
    ) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        let Some(call) =
            self.canonical_call(&expr.callee, &expr.arguments, CallForm::New, expr.span)
        else {
            return;
        };
        if call.method().unwrap_or(&call.path) == "ValidationPipe"
            && self.has_package_evidence("@nestjs/common")
        {
            self.record_validation_control_site("nestjs.validation-pipe", expr.span);
        }
    }

    fn is_elysia_validation_route(&self, callee_path: &str, expr: &CallExpression<'_>) -> bool {
        route_method_leaf(callee_path).is_some()
            && self.has_package_evidence("elysia")
            && expr
                .arguments
                .iter()
                .skip(1)
                .filter_map(Argument::as_expression)
                .any(expression_has_boundary_validation_keys)
    }

    fn is_fastify_validation_route(&self, callee_path: &str, expr: &CallExpression<'_>) -> bool {
        route_method_leaf(callee_path).is_some()
            && self.has_package_evidence("fastify")
            && expr
                .arguments
                .iter()
                .filter_map(Argument::as_expression)
                .any(expression_has_fastify_schema)
    }

    /// Record the `.input(schema)` validation of an oRPC or tRPC procedure.
    ///
    /// Real projects import the procedure builder from a shared module, so
    /// this file often has no import of the framework. The site is recorded on
    /// the shape of the chain, and the security analysis drops it when the
    /// project does not use the framework
    /// ([`fallow_types::extract::SecurityControlSite::framework_packages`]).
    fn capture_procedure_input_control(
        &mut self,
        callee_path: &str,
        expr: &CallExpression<'_>,
    ) -> bool {
        match callee_path.rsplit('.').next() {
            Some("handler") if !expr.arguments.is_empty() => {
                self.capture_chain_inputs(&expr.callee, ORPC_INPUT_CONTROL);
                false
            }
            Some("input" | "$input") if has_schema_argument(expr) => {
                // The visitor reads the last call of a chain first, so the
                // site of this call can already be there.
                if self.procedure_input_call_ends.contains(&expr.span.end) {
                    return true;
                }
                let control = if self.chain_root_is_orpc_import(callee_path) {
                    ORPC_INPUT_CONTROL
                } else if callee_path.to_ascii_lowercase().contains("procedure") {
                    TRPC_INPUT_CONTROL
                } else {
                    return false;
                };
                self.record_validation_control_site(control, expr.span);
                true
            }
            _ => false,
        }
    }

    /// Record each `.input(schema)` and `.$input(schema)` call in the chain of
    /// `callee`, the last call of a procedure, as a site of `control`.
    pub(super) fn capture_chain_inputs(&mut self, callee: &Expression<'_>, control: &'static str) {
        let mut expr = callee;
        for _ in 0..MAX_PROCEDURE_CHAIN_STEPS {
            expr = match read_shape(expr) {
                ReadShape::Member(member) => member.object(),
                ReadShape::Call(call) => {
                    if has_schema_argument(call)
                        && matches!(
                            callee_leaf_name(&call.callee).as_deref(),
                            Some("input" | "$input")
                        )
                        && self.procedure_input_call_ends.insert(call.span.end)
                    {
                        self.record_validation_control_site(control, call.span);
                    }
                    &call.callee
                }
                ReadShape::Other(_) => return,
            };
        }
    }

    /// Whether the first segment of the chain is a value import from an oRPC
    /// package, such as `os` in `os.route({}).input`.
    fn chain_root_is_orpc_import(&self, callee_path: &str) -> bool {
        let root = callee_path.split('.').next().unwrap_or(callee_path);
        self.imports_for_local(root.trim_end_matches("()"))
            .any(|import| {
                !import.is_type_only
                    && ["@orpc/server", "@orpc/contract"]
                        .iter()
                        .any(|package| import_source_matches_package(&import.source, package))
            })
    }

    fn is_hono_validation_middleware(&self, callee_path: &str, expr: &CallExpression<'_>) -> bool {
        matches!(
            callee_path.rsplit('.').next(),
            Some("validator" | "zValidator")
        ) && !expr.arguments.is_empty()
            && (self.has_package_evidence("hono")
                || self.has_package_evidence("@hono/zod-validator"))
    }

    fn is_nest_validation_pipe_call(&self, callee_path: &str) -> bool {
        matches!(
            callee_path.rsplit('.').next(),
            Some("UsePipes" | "ValidationPipe")
        ) && self.has_package_evidence("@nestjs/common")
    }

    fn is_express_validator_control(&self, callee_path: &str, expr: &CallExpression<'_>) -> bool {
        matches!(
            callee_path.rsplit('.').next(),
            Some("body" | "param" | "query" | "check")
        ) && !expr.arguments.is_empty()
            && self.has_package_evidence("express-validator")
    }
}
