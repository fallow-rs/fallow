//! Security control classifier and declarative validation capture helpers.

use crate::visitor::VisitorFlags;
use oxc_ast::ast::*;
use oxc_span::Span;

use fallow_types::extract::{SecurityControlKind, SecurityControlSite, SinkLiteralValue};

use crate::template_usage::StaticSinkValue;

use super::visit_security_sinks::canonical_call::CallForm;
use super::{
    ModuleInfoExtractor, callee_leaf_name, expression_has_boundary_validation_keys,
    expression_has_fastify_schema, unwrap_static_expr,
};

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
    matches!(unwrap_static_expr(expression), Expression::StaticMemberExpression(member)
        if member.property.name == "origin")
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

        if self.is_orpc_input_call(expr) {
            self.record_validation_control_site("orpc.procedure.input", expr.span);
            return;
        }

        if self.is_trpc_input_control(&callee_path, expr) {
            self.record_validation_control_site("trpc.procedure.input", expr.span);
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

    fn is_trpc_input_control(&self, callee_path: &str, expr: &CallExpression<'_>) -> bool {
        if expr.arguments.is_empty()
            || !callee_path
                .rsplit('.')
                .next()
                .is_some_and(|leaf| leaf.eq_ignore_ascii_case("input"))
        {
            return false;
        }

        callee_path.to_ascii_lowercase().contains("procedure")
            && self.has_package_evidence("@trpc/server")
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
