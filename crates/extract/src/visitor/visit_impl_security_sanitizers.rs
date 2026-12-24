use crate::visitor::VisitorFlags;
use oxc_ast::ast::*;

use fallow_types::extract::{
    SanitizedSinkArg, SanitizerScope, SecurityControlKind, SecurityControlSite,
};

use super::super::{ModuleInfoExtractor, SecurityPathSinkBinding};
use super::visit_source_paths::value_operands::{same_address, value_operands};
use super::{
    extract_arrow_return_expr, extract_function_body_final_return_expr, flatten_callee_path,
    has_literal_same_origin_path_prefix, is_dompurify_source, static_string_literal_value,
    unwrap_parens, unwrap_static_expr,
};
use crate::js_text::JsText;

#[path = "visit_impl_trusted_paths.rs"]
mod trusted_paths;

#[path = "visit_impl_same_origin_paths.rs"]
mod same_origin_paths;

/// Packages that export the React Router `href` path builder.
const REACT_ROUTER_HREF_SOURCES: &[&str] = &["react-router", "react-router-dom"];

fn statement_exits_current_flow(stmt: &Statement<'_>) -> bool {
    match stmt {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(block) => {
            block.body.first().is_some_and(statement_exits_current_flow)
        }
        _ => false,
    }
}

fn path_relative_starts_with_parent<'b>(expr: &'b Expression<'_>) -> Option<&'b str> {
    let Expression::CallExpression(call) = unwrap_parens(expr) else {
        return None;
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    if member.property.name != "startsWith" {
        return None;
    }
    let Expression::Identifier(relative) = &member.object else {
        return None;
    };
    let Some(Argument::StringLiteral(prefix)) = call.arguments.first() else {
        return None;
    };
    if prefix.value != ".." {
        return None;
    }
    Some(relative.name.as_str())
}

#[derive(Debug, Clone)]
struct ReplaceStep {
    pattern: String,
    replacement: String,
}

fn sanitizer_scope_for_local_helper(
    extractor: &ModuleInfoExtractor,
    params: &FormalParameters<'_>,
    expr: &Expression<'_>,
) -> Option<SanitizerScope> {
    if local_html_escape_helper_expr(params, expr)
        || matches!(unwrap_static_expr(expr), Expression::TemplateLiteral(template) if extractor.html_template_is_sanitized(template))
    {
        return Some(SanitizerScope::Html);
    }
    if local_sql_identifier_quote_helper_expr(params, expr) {
        return Some(SanitizerScope::SqlIdentifier);
    }
    None
}

fn simple_param_names<'a>(params: &'a FormalParameters<'a>) -> Vec<&'a str> {
    params
        .items
        .iter()
        .filter_map(|param| match &param.pattern {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        })
        .collect()
}

fn local_html_escape_helper_expr(params: &FormalParameters<'_>, expr: &Expression<'_>) -> bool {
    let names = simple_param_names(params);
    let [param] = names.as_slice() else {
        return false;
    };
    let Some(steps) = replace_chain_for_param(expr, param) else {
        return false;
    };
    has_replace_step(&steps, "&", &["&amp;"])
        && has_replace_step(&steps, "<", &["&lt;"])
        && has_replace_step(&steps, ">", &["&gt;"])
}

fn local_sql_identifier_quote_helper_expr(
    params: &FormalParameters<'_>,
    expr: &Expression<'_>,
) -> bool {
    let names = simple_param_names(params);
    let [param] = names.as_slice() else {
        return false;
    };
    let Expression::TemplateLiteral(template) = unwrap_static_expr(expr) else {
        return false;
    };
    if template.expressions.len() != 1 || template.quasis.len() != 2 {
        return false;
    }
    if template
        .quasis
        .iter()
        .any(|quasi| template_raw(quasi) != "\"")
    {
        return false;
    }
    let Some(steps) = replace_chain_for_param(&template.expressions[0], param) else {
        return false;
    };
    has_replace_step(&steps, "\"", &["\"\""])
}

fn replace_chain_for_param(expr: &Expression<'_>, param: &str) -> Option<Vec<ReplaceStep>> {
    let mut steps = Vec::new();
    let mut current = unwrap_static_expr(expr);
    loop {
        match current {
            Expression::CallExpression(call) => {
                let step = replace_step_from_call(call)?;
                let Expression::StaticMemberExpression(member) = unwrap_parens(&call.callee) else {
                    return None;
                };
                steps.push(step);
                current = unwrap_static_expr(&member.object);
            }
            Expression::Identifier(ident) if ident.name == param => return Some(steps),
            _ => return None,
        }
    }
}

fn replace_step_from_call(call: &CallExpression<'_>) -> Option<ReplaceStep> {
    let Expression::StaticMemberExpression(member) = unwrap_parens(&call.callee) else {
        return None;
    };
    if !matches!(member.property.name.as_str(), "replace" | "replaceAll") {
        return None;
    }
    Some(ReplaceStep {
        pattern: replace_pattern(call.arguments.first()?)?,
        replacement: argument_static_string(call.arguments.get(1)?)?,
    })
}

fn replace_pattern(arg: &Argument<'_>) -> Option<String> {
    match arg {
        Argument::RegExpLiteral(lit) => Some(lit.regex.pattern.text.to_string()),
        _ => argument_static_string(arg),
    }
}

fn argument_static_string(arg: &Argument<'_>) -> Option<String> {
    match arg {
        Argument::StringLiteral(lit) => Some(lit.value.text().into_owned()),
        _ => arg.as_expression().and_then(static_string_literal_value),
    }
}

fn has_replace_step(steps: &[ReplaceStep], pattern: &str, replacements: &[&str]) -> bool {
    steps.iter().any(|step| {
        pattern_matches(&step.pattern, pattern)
            && replacements
                .iter()
                .any(|replacement| step.replacement == *replacement)
    })
}

fn pattern_matches(actual: &str, expected: &str) -> bool {
    actual == expected || actual.strip_prefix('\\') == Some(expected)
}

fn template_raw<'a>(quasi: &'a TemplateElement<'_>) -> &'a str {
    quasi.value.raw.as_str()
}

fn html_template_interpolation_is_text(template: &TemplateLiteral<'_>, index: usize) -> bool {
    template
        .quasis
        .get(index)
        .map(template_raw)
        .is_some_and(html_raw_ends_in_text_context)
}

fn html_raw_ends_in_text_context(raw: &str) -> bool {
    let Some(last_lt) = raw.rfind('<') else {
        return true;
    };
    raw.rfind('>').is_some_and(|last_gt| last_gt > last_lt)
}

fn sql_identifier_template_context(raw: &str) -> bool {
    let lower = raw.trim_end().to_ascii_lowercase();
    [
        "select",
        " from",
        " join",
        " into",
        " update",
        " table",
        " by",
        "delete from",
        "alter table",
        "truncate table",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
}

impl ModuleInfoExtractor {
    fn record_sanitizer_function_helper(
        &mut self,
        name: &str,
        params: &FormalParameters<'_>,
        expr: &Expression<'_>,
    ) {
        if !self.is_module_scope() {
            return;
        }
        if let Some(scope) = sanitizer_scope_for_local_helper(self, params, expr) {
            self.module_sanitizer_helpers
                .insert(name.to_string(), scope);
        } else {
            self.module_sanitizer_helpers.remove(name);
        }
    }

    fn record_same_origin_path_helper(
        &mut self,
        name: &str,
        params: &FormalParameters<'_>,
        body: Option<&FunctionBody<'_>>,
    ) {
        if !self.is_module_scope() {
            return;
        }
        let helper = body.and_then(|body| {
            same_origin_paths::same_origin_path_helper(
                params,
                body,
                &self.react_router_href_bindings,
            )
        });
        match helper {
            Some(origin) => {
                let origin_arg = match origin {
                    same_origin_paths::HelperOrigin::Trusted => None,
                    same_origin_paths::HelperOrigin::Argument(index) => Some(index),
                };
                self.module_same_origin_path_helpers
                    .insert(name.to_string(), origin_arg);
            }
            None => {
                self.module_same_origin_path_helpers.remove(name);
            }
        }
    }

    /// Record the local name of each value import of `href` from React
    /// Router.
    pub(super) fn record_react_router_href_bindings(&mut self, program: &Program<'_>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        for statement in &program.body {
            let Statement::ImportDeclaration(decl) = statement else {
                continue;
            };
            if decl.import_kind.is_type()
                || !REACT_ROUTER_HREF_SOURCES.contains(&decl.source.value.text().as_ref())
            {
                continue;
            }
            for specifier in decl.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier
                    && !specifier.import_kind.is_type()
                    && specifier.imported.name() == "href"
                {
                    self.react_router_href_bindings
                        .push(specifier.local.name.to_string());
                }
            }
        }
    }

    pub(super) fn record_sanitizer_function_declaration(&mut self, function: &Function<'_>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        let (Some(id), Some(body)) = (function.id.as_ref(), function.body.as_deref()) else {
            return;
        };
        self.record_same_origin_path_helper(id.name.as_str(), &function.params, Some(body));
        let Some(expr) = extract_function_body_final_return_expr(body) else {
            self.module_sanitizer_helpers.remove(id.name.as_str());
            return;
        };
        self.record_sanitizer_function_helper(id.name.as_str(), &function.params, expr);
    }

    pub(super) fn record_sanitizer_helper_from_variable_declarator(
        &mut self,
        decl: &VariableDeclaration<'_>,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) || !self.is_module_scope() {
            return;
        }
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return;
        };
        if decl.kind != VariableDeclarationKind::Const {
            self.module_sanitizer_helpers.remove(id.name.as_str());
            self.module_same_origin_path_helpers
                .remove(id.name.as_str());
            return;
        }
        let helper_body = match init {
            Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => Some((&arrow.params, &**body)),
                _ => None,
            },
            Expression::FunctionExpression(function) => function
                .body
                .as_deref()
                .map(|body| (&function.params, body)),
            _ => None,
        };
        match helper_body {
            Some((params, body)) => {
                self.record_same_origin_path_helper(id.name.as_str(), params, Some(body));
            }
            None => {
                self.module_same_origin_path_helpers
                    .remove(id.name.as_str());
            }
        }
        let helper = match init {
            Expression::ArrowFunctionExpression(arrow) => {
                extract_arrow_return_expr(arrow).map(|expr| (&arrow.params, expr))
            }
            Expression::FunctionExpression(function) => function
                .body
                .as_deref()
                .and_then(extract_function_body_final_return_expr)
                .map(|expr| (&function.params, expr)),
            _ => None,
        };
        if let Some((params, expr)) = helper {
            self.record_sanitizer_function_helper(id.name.as_str(), params, expr);
        } else {
            self.module_sanitizer_helpers.remove(id.name.as_str());
        }
    }

    pub(super) fn record_dompurify_import_binding(
        &mut self,
        source: &str,
        local: &str,
        is_type_only: bool,
    ) {
        if !self.flags.contains(VisitorFlags::SKIP_SECURITY)
            && !is_type_only
            && self.is_module_scope()
            && is_dompurify_source(source)
        {
            self.dompurify_bindings.insert(local.to_string());
        }
    }

    pub(super) fn record_dompurify_require_binding(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        source: &str,
    ) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY)
            || !self.is_module_scope()
            || !is_dompurify_source(source)
        {
            return;
        }
        if let BindingPattern::BindingIdentifier(id) = &declarator.id {
            self.dompurify_bindings.insert(id.name.to_string());
        }
    }

    pub(super) fn sanitizer_scope_for_expr(&self, expr: &Expression<'_>) -> Option<SanitizerScope> {
        if self.is_same_origin_path_expr(expr) {
            return Some(SanitizerScope::Url);
        }
        let inner = unwrap_parens(expr);
        // `same_address` strips each `await`. A call of it at each layer of
        // `await await ... x` is quadratic.
        if !matches!(inner, Expression::AwaitExpression(_))
            && let Some(address) = same_address(inner)
        {
            return self.sanitizer_scope_for_expr(address).filter(|scope| {
                matches!(scope, SanitizerScope::Url | SanitizerScope::SameOriginPath)
            });
        }
        match inner {
            Expression::Identifier(ident) => self.sanitizer_scope_for_identifier(&ident.name),
            Expression::AwaitExpression(await_expr) => {
                self.sanitizer_scope_for_expr(&await_expr.argument)
            }
            Expression::CallExpression(call) if self.is_dompurify_sanitize_call(call) => {
                Some(SanitizerScope::Html)
            }
            Expression::CallExpression(call) => self.sanitizer_helper_scope_for_call(call),
            Expression::ObjectExpression(obj) => self.sanitizer_scope_for_object(obj),
            Expression::TemplateLiteral(template) if self.html_template_is_sanitized(template) => {
                Some(SanitizerScope::Html)
            }
            Expression::TemplateLiteral(template)
                if self.sql_identifier_template_is_sanitized(template) =>
            {
                Some(SanitizerScope::SqlIdentifier)
            }
            Expression::LogicalExpression(_) | Expression::ConditionalExpression(_) => {
                self.shared_sanitizer_scope(unwrap_parens(expr))
            }
            _ => None,
        }
    }

    /// The scope that every dynamic operand has. A static string is no input.
    fn shared_sanitizer_scope(&self, expr: &Expression<'_>) -> Option<SanitizerScope> {
        let mut shared = None;
        for operand in value_operands(expr).operands {
            if static_string_literal_value(operand).is_some() {
                continue;
            }
            let scope = self.sanitizer_scope_for_expr(operand)?;
            if shared.is_some_and(|known| known != scope) {
                return None;
            }
            shared = Some(scope);
        }
        shared
    }

    fn sanitizer_scope_for_object(&self, obj: &ObjectExpression<'_>) -> Option<SanitizerScope> {
        obj.properties.iter().find_map(|prop| {
            let ObjectPropertyKind::ObjectProperty(prop) = prop else {
                return None;
            };
            if prop.key.static_name().is_none_or(|name| name != "__html") {
                return None;
            }
            self.sanitizer_scope_for_expr(&prop.value)
        })
    }

    fn is_dompurify_sanitize_call(&self, call: &CallExpression<'_>) -> bool {
        let Some(callee_path) = flatten_callee_path(&call.callee) else {
            return false;
        };
        let Some((object, method)) = callee_path.rsplit_once('.') else {
            return false;
        };
        method == "sanitize"
            && self.dompurify_bindings.contains(object)
            && !self.nested_scope_shadows(object)
    }

    fn sanitizer_helper_scope_for_call(&self, call: &CallExpression<'_>) -> Option<SanitizerScope> {
        let Expression::Identifier(callee) = unwrap_parens(&call.callee) else {
            return None;
        };
        if self.nested_scope_shadows(&callee.name) || call.arguments.is_empty() {
            return None;
        }
        if let Some(origin_arg) = self
            .module_same_origin_path_helpers
            .get(callee.name.as_str())
        {
            let trusted = origin_arg.is_none_or(|index| {
                let index = index as usize;
                // A spread before the origin moves the argument positions.
                call.arguments
                    .iter()
                    .take(index)
                    .all(|arg| !matches!(arg, Argument::SpreadElement(_)))
                    && call
                        .arguments
                        .get(index)
                        .is_some_and(|arg| self.is_trusted_origin_arg(arg))
            });
            return trusted.then_some(SanitizerScope::Url);
        }
        self.module_sanitizer_helpers
            .get(callee.name.as_str())
            .copied()
    }

    fn html_template_is_sanitized(&self, template: &TemplateLiteral<'_>) -> bool {
        !template.expressions.is_empty()
            && template
                .expressions
                .iter()
                .enumerate()
                .all(|(index, expr)| {
                    html_template_interpolation_is_text(template, index)
                        && self.sanitizer_scope_for_expr(expr) == Some(SanitizerScope::Html)
                })
    }

    fn sql_identifier_template_is_sanitized(&self, template: &TemplateLiteral<'_>) -> bool {
        !template.expressions.is_empty()
            && template
                .expressions
                .iter()
                .enumerate()
                .all(|(index, expr)| {
                    let Some(raw) = template.quasis.get(index).map(template_raw) else {
                        return false;
                    };
                    sql_identifier_template_context(raw)
                        && self.sanitizer_scope_for_expr(expr)
                            == Some(SanitizerScope::SqlIdentifier)
                })
    }

    pub(super) fn record_sanitized_sink_arg(
        &mut self,
        span_start: u32,
        arg_index: u32,
        expr: &Expression<'_>,
    ) {
        let Some(scope) = self.sanitizer_scope_for_expr(expr).or_else(|| {
            has_literal_same_origin_path_prefix(expr, self)
                .then_some(SanitizerScope::SameOriginPath)
        }) else {
            return;
        };
        self.sanitized_sink_args.push(SanitizedSinkArg {
            span_start,
            arg_index,
            scope,
        });
        // A literal path prefix limits only the origin, not the value. Rows
        // other than redirects (command, file path, SSRF) still see a
        // dynamic value, so the module must not list a sanitization control.
        if scope == SanitizerScope::SameOriginPath {
            return;
        }
        self.security_control_sites.push(SecurityControlSite {
            kind: SecurityControlKind::Sanitization,
            callee_path: "sanitized-sink-argument".to_string(),
            span_start,
            span_end: span_start,
        });
    }

    fn record_guarded_path_sink_arg(&mut self, local: &str) {
        let Some(binding) = self.path_sink_binding(local) else {
            return;
        };
        // The guard checks the call result, so it covers every path segment.
        for arg_index in 0..binding.arg_count {
            self.sanitized_sink_args.push(SanitizedSinkArg {
                span_start: binding.span_start,
                arg_index,
                scope: SanitizerScope::Path,
            });
        }
    }

    pub(super) fn record_fail_closed_guard_after_statement(&mut self, stmt: &Statement<'_>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        let Statement::IfStatement(if_stmt) = stmt else {
            return;
        };
        if if_stmt.alternate.is_some() || !statement_exits_current_flow(&if_stmt.consequent) {
            return;
        }
        if let Some(target) = self.url_allowlist_guard_target(&if_stmt.test) {
            self.record_sanitizer_binding(&target, Some(SanitizerScope::Url));
        }
        if let Some(target) = self.path_containment_guard_target(&if_stmt.test) {
            self.record_sanitizer_binding(&target, Some(SanitizerScope::Path));
            self.record_guarded_path_sink_arg(&target);
        }
    }

    fn url_allowlist_guard_target(&self, expr: &Expression<'_>) -> Option<String> {
        let Expression::UnaryExpression(unary) = unwrap_parens(expr) else {
            return None;
        };
        if unary.operator != UnaryOperator::LogicalNot {
            return None;
        }
        let Expression::CallExpression(call) = unwrap_parens(&unary.argument) else {
            return None;
        };
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return None;
        };
        if !matches!(member.property.name.as_str(), "has" | "includes") {
            return None;
        }
        let Expression::Identifier(allowlist) = &member.object else {
            return None;
        };
        if !self.literal_allowlist_binding(&allowlist.name) {
            return None;
        }
        match unwrap_parens(call.arguments.first()?.as_expression()?) {
            Expression::Identifier(target) => Some(target.name.to_string()),
            // The host decides the address only for a parsed URL. In
            // `payload.host`, the client sets each field on its own.
            Expression::StaticMemberExpression(member)
                if matches!(
                    member.property.name.as_str(),
                    "host" | "hostname" | "origin"
                ) =>
            {
                match unwrap_parens(&member.object) {
                    Expression::Identifier(url) if self.is_parsed_url(&url.name) => {
                        Some(url.name.to_string())
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn path_containment_guard_target(&self, expr: &Expression<'_>) -> Option<String> {
        let Expression::LogicalExpression(logical) = unwrap_parens(expr) else {
            return None;
        };
        if logical.operator != LogicalOperator::Or {
            return None;
        }
        let left = path_relative_starts_with_parent(&logical.left)
            .or_else(|| self.path_is_absolute_relative_arg(&logical.left));
        let right = path_relative_starts_with_parent(&logical.right)
            .or_else(|| self.path_is_absolute_relative_arg(&logical.right));
        let (Some(left), Some(right)) = (left, right) else {
            return None;
        };
        if left != right {
            return None;
        }
        self.path_relative_binding(left).map(str::to_string)
    }

    fn path_is_absolute_relative_arg<'b>(&self, expr: &'b Expression<'_>) -> Option<&'b str> {
        let Expression::CallExpression(call) = unwrap_parens(expr) else {
            return None;
        };
        if !self.is_node_path_method_call(call, "isAbsolute") {
            return None;
        }
        let Some(Argument::Identifier(rel)) = call.arguments.first() else {
            return None;
        };
        Some(rel.name.as_str())
    }

    fn is_node_path_method_call(&self, call: &CallExpression<'_>, method: &str) -> bool {
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return false;
        };
        if member.property.name != method {
            return false;
        }
        let Expression::Identifier(object) = &member.object else {
            return false;
        };
        self.node_path_namespace_bindings
            .contains(object.name.as_str())
            && !self.nested_scope_shadows(object.name.as_str())
    }

    pub(super) fn path_sink_binding_for_expr(
        &self,
        expr: &Expression<'_>,
    ) -> Option<SecurityPathSinkBinding> {
        let Expression::CallExpression(call) = unwrap_parens(expr) else {
            return None;
        };
        if !["join", "normalize", "resolve"]
            .iter()
            .any(|method| self.is_node_path_method_call(call, method))
        {
            return None;
        }
        Some(SecurityPathSinkBinding {
            span_start: call.span.start,
            arg_count: u32::try_from(call.arguments.len()).unwrap_or(u32::MAX),
        })
    }

    pub(super) fn path_relative_target_for_expr(&self, expr: &Expression<'_>) -> Option<String> {
        let Expression::CallExpression(call) = unwrap_parens(expr) else {
            return None;
        };
        if !self.is_node_path_method_call(call, "relative") {
            return None;
        }
        let Some(Argument::Identifier(target)) = call.arguments.get(1) else {
            return None;
        };
        Some(target.name.to_string())
    }
}
