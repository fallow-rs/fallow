use oxc_ast::ast::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::{ModuleInfoExtractor, ParamObjectFrame, VisitorFlags};
use super::visit_expression_shapes::unwrap_parens;
use super::visit_helpers::{ORPC_INPUT_SOURCE, callee_method_name};
use super::visit_node_runtime::{
    OrpcBindingKind, ScopedApiBinding, top_level_orpc_expression_kind,
};
use super::visit_security_routes::{is_trpc_procedure_callee, is_trpc_procedure_method};
use super::visit_source_paths::{collect_source_paths_into_with, is_request_read};

/// How a module-scope named RPC callback receives its `input` parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum NamedRpcHandlerKind {
    /// First parameter is `{ input }` or a parameter object `opts` with `opts.input`.
    InputObject(&'static str),
    /// Second parameter is `input` directly (oRPC `.use` / `.middleware`).
    SecondParam(&'static str),
}

/// The callback identifier that `call` passes to a tRPC procedure method, such
/// as `run` in `t.procedure.mutation(run)`. The argument test comes first,
/// because it rejects most calls without a read of the callee.
pub(super) fn trpc_named_handler<'b>(call: &'b CallExpression<'_>) -> Option<&'b str> {
    let Expression::Identifier(handler) = unwrap_parens(call.arguments.last()?.as_expression()?)
    else {
        return None;
    };
    let method = callee_method_name(&call.callee, None)?;
    (is_trpc_procedure_method(method) && is_trpc_procedure_callee(&call.callee, method))
        .then_some(handler.name.as_str())
}

/// Classification of a call against top-level oRPC builders during the
/// pre-walk `ProgramNameFacts` pass. Returning `OrpcIgnored` prevents an oRPC
/// call with a shadowed or inline callback from falling through to tRPC.
pub(super) enum OrpcNamedHandlerMatch<'b> {
    /// Not a procedure or middleware call on a top-level oRPC builder.
    NotOrpc,
    /// Call on a top-level oRPC builder with no unshadowed named callback.
    OrpcIgnored,
    /// Call on a top-level oRPC builder passing an unshadowed named callback.
    Handler(&'b str, NamedRpcHandlerKind),
}

/// Classify `call` for oRPC named procedure/middleware callbacks
/// (`os.handler(run)`, `os.route(spec, run)`, `os.use(mw)`,
/// `os.middleware(mw)`).
pub(super) fn classify_orpc_named_handler<'b>(
    call: &'b CallExpression<'_>,
    orpc_bindings: &FxHashMap<String, Vec<ScopedApiBinding<OrpcBindingKind>>>,
    is_shadowed: &impl Fn(&str) -> bool,
) -> OrpcNamedHandlerMatch<'b> {
    if orpc_bindings.is_empty() {
        return OrpcNamedHandlerMatch::NotOrpc;
    }
    let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() else {
        return OrpcNamedHandlerMatch::NotOrpc;
    };
    let (arg, kind) = match member.property.name.as_str() {
        "handler" | "route" => (
            call.arguments.last().and_then(Argument::as_expression),
            NamedRpcHandlerKind::InputObject(ORPC_INPUT_SOURCE),
        ),
        "use" | "middleware" => (
            call.arguments.first().and_then(Argument::as_expression),
            NamedRpcHandlerKind::SecondParam(ORPC_INPUT_SOURCE),
        ),
        _ => return OrpcNamedHandlerMatch::NotOrpc,
    };
    if top_level_orpc_expression_kind(orpc_bindings, is_shadowed, &member.object)
        != Some(OrpcBindingKind::Builder)
    {
        return OrpcNamedHandlerMatch::NotOrpc;
    }
    let Some(Expression::Identifier(handler)) = arg.map(unwrap_parens) else {
        return OrpcNamedHandlerMatch::OrpcIgnored;
    };
    if is_shadowed(handler.name.as_str()) {
        return OrpcNamedHandlerMatch::OrpcIgnored;
    }
    OrpcNamedHandlerMatch::Handler(handler.name.as_str(), kind)
}

fn inline_handler<'b, 'a>(arg: &'b Argument<'a>) -> Option<(&'b FormalParameters<'a>, u32)> {
    match unwrap_parens(arg.as_expression()?) {
        Expression::ArrowFunctionExpression(arrow) => Some((&*arrow.params, arrow.span.start)),
        Expression::FunctionExpression(func) => Some((&*func.params, func.span.start)),
        _ => None,
    }
}

/// The parameters and the span start of the first inline function argument.
pub(super) fn first_inline_handler<'b, 'a>(
    args: &'b [Argument<'a>],
) -> Option<(&'b FormalParameters<'a>, u32)> {
    args.first().and_then(inline_handler)
}

/// The parameters and the span start of the last inline function argument.
pub(super) fn last_inline_handler<'b, 'a>(
    args: &'b [Argument<'a>],
) -> Option<(&'b FormalParameters<'a>, u32)> {
    args.iter().rev().find_map(inline_handler)
}

impl ModuleInfoExtractor {
    /// Reset the parameter-object source state of the previous program.
    pub(super) fn reset_param_object_sources(&mut self) {
        self.param_object_sources.clear();
        self.pending_param_object_sources.clear();
        self.named_rpc_handlers.clear();
    }

    /// Record the `input` of an RPC handler as `source_path`, for a destructured
    /// parameter and for a parameter object such as `opts.input`.
    pub(super) fn register_input_handler_params(
        &mut self,
        params: &FormalParameters<'_>,
        fn_span_start: u32,
        source_path: &'static str,
    ) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY) {
            return;
        }
        let Some(first) = params.items.first() else {
            return;
        };
        match &first.pattern {
            BindingPattern::ObjectPattern(_) => {
                self.record_named_param_source(params, &["input"], source_path);
            }
            BindingPattern::BindingIdentifier(id) => {
                self.pending_param_object_sources
                    .insert(fn_span_start, (id.name.to_string(), "input", source_path));
            }
            _ => {}
        }
    }

    fn register_named_rpc_handler_params(
        &mut self,
        params: &FormalParameters<'_>,
        fn_span_start: u32,
        kind: NamedRpcHandlerKind,
    ) {
        match kind {
            NamedRpcHandlerKind::InputObject(source_path) => {
                self.register_input_handler_params(params, fn_span_start, source_path);
            }
            NamedRpcHandlerKind::SecondParam(source_path) => {
                self.record_param_source_at_index(params, 1, source_path);
            }
        }
    }

    pub(super) fn register_named_rpc_handler_declarator(
        &mut self,
        name: &str,
        init: &Expression<'_>,
    ) {
        if self.function_depth != 0 {
            return;
        }
        let Some(kind) = self.named_rpc_handlers.get(name).copied() else {
            return;
        };
        match unwrap_parens(init) {
            Expression::ArrowFunctionExpression(arrow) => {
                self.register_named_rpc_handler_params(&arrow.params, arrow.span.start, kind);
            }
            Expression::FunctionExpression(func) => {
                self.register_named_rpc_handler_params(&func.params, func.span.start, kind);
            }
            _ => {}
        }
    }

    pub(super) fn enter_function_param_object_scope(&mut self, func: &Function<'_>) -> bool {
        if self.function_depth == 0
            && let Some(id) = func.id.as_ref()
            && let Some(kind) = self.named_rpc_handlers.get(id.name.as_str()).copied()
        {
            self.register_named_rpc_handler_params(&func.params, func.span.start, kind);
        }
        self.enter_param_object_scope(func.span.start, &func.params)
    }

    pub(super) fn enter_param_object_scope(
        &mut self,
        fn_span_start: u32,
        params: &FormalParameters<'_>,
    ) -> bool {
        let pending = self.pending_param_object_sources.remove(&fn_span_start);
        if pending.is_none() && self.param_object_sources.is_empty() {
            return false;
        }
        let mut frame = ParamObjectFrame {
            is_function: true,
            ..ParamObjectFrame::default()
        };
        for param in &params.items {
            for id in param.pattern.get_binding_identifiers() {
                frame.bindings.insert(id.name.to_string(), None);
            }
        }
        if let Some((param_name, prop_name, source_path)) = pending {
            frame
                .bindings
                .insert(param_name, Some((prop_name, source_path)));
        }
        self.param_object_sources.push(frame);
        true
    }

    /// Open a frame for a lexical scope, such as a block or a loop head, inside
    /// an active handler. Returns whether a frame was opened; pass it to
    /// [`Self::exit_param_object_scope`].
    pub(super) fn enter_param_object_block(&mut self) -> bool {
        self.enter_param_object_frame(false)
    }

    /// Open a frame for a class static block, which also owns its `var`
    /// declarations.
    pub(super) fn enter_param_object_static_block(&mut self) -> bool {
        self.enter_param_object_frame(true)
    }

    fn enter_param_object_frame(&mut self, is_function: bool) -> bool {
        let active = !self.param_object_sources.is_empty();
        if active {
            self.param_object_sources.push(ParamObjectFrame {
                is_function,
                ..ParamObjectFrame::default()
            });
        }
        active
    }

    pub(super) fn exit_param_object_scope(&mut self, pushed: bool) {
        if pushed {
            self.param_object_sources.pop();
        }
    }

    /// Hide an outer parameter object behind the names that `declarator`
    /// declares. A `var` belongs to the function, also from inside a block. A
    /// `var` without an initializer keeps the value of a parameter with the
    /// same name.
    pub(super) fn shadow_param_object_binding(
        &mut self,
        kind: VariableDeclarationKind,
        declarator: &VariableDeclarator<'_>,
    ) {
        let is_var = kind == VariableDeclarationKind::Var;
        let Some(frame) = self
            .param_object_sources
            .iter_mut()
            .rev()
            .find(|frame| !is_var || frame.is_function)
        else {
            return;
        };
        for id in declarator.id.get_binding_identifiers() {
            let binding = frame.bindings.entry(id.name.to_string());
            if is_var && declarator.init.is_none() {
                binding.or_insert(None);
            } else {
                binding.insert_entry(None);
            }
        }
    }

    /// Hide an outer parameter object behind the parameter of a `catch` clause.
    pub(super) fn shadow_param_object_catch(&mut self, clause: &CatchClause<'_>) {
        if let Some(param) = &clause.param
            && let Some(frame) = self.param_object_sources.last_mut()
        {
            for id in param.pattern.get_binding_identifiers() {
                frame.bindings.insert(id.name.to_string(), None);
            }
        }
    }

    pub(super) fn active_param_object_source(
        &self,
        ident: &str,
    ) -> Option<(&'static str, &'static str)> {
        for frame in self.param_object_sources.iter().rev() {
            if let Some(entry) = frame.bindings.get(ident) {
                return *entry;
            }
        }
        None
    }

    pub(super) fn rewrite_param_object_path(&self, path: &str) -> Option<&'static str> {
        if self.param_object_sources.is_empty() {
            return None;
        }
        let (root, rest) = path.split_once('.')?;
        let (prop_name, source_path) = self.active_param_object_source(root)?;
        if rest == prop_name
            || rest
                .strip_prefix(prop_name)
                .is_some_and(|tail| tail.starts_with('.'))
        {
            Some(source_path)
        } else {
            None
        }
    }

    pub(super) fn apply_param_object_sources(&self, paths: &mut Vec<String>) {
        if self.param_object_sources.is_empty() {
            return;
        }
        let mut added: Vec<&'static str> = Vec::new();
        for path in paths.iter() {
            if let Some(source) = self.rewrite_param_object_path(path)
                && !paths.iter().any(|p| p == source)
                && !added.contains(&source)
            {
                added.push(source);
            }
        }
        paths.extend(added.into_iter().map(str::to_owned));
    }

    /// True when an optional chain reads either a request property or an active
    /// parameter-object source property (such as `opts.input?.cmd`).
    pub(super) fn is_allowed_optional_source_read(
        &self,
        root: &str,
        properties_outermost_first: &[&str],
    ) -> bool {
        is_request_read(root, properties_outermost_first)
            || (!self.param_object_sources.is_empty()
                && self
                    .active_param_object_source(root)
                    .is_some_and(|(prop_name, _)| {
                        properties_outermost_first.last().copied() == Some(prop_name)
                    }))
    }

    pub(super) fn collect_source_paths_with_params_into(
        &self,
        expr: &Expression<'_>,
        out: &mut Vec<String>,
    ) {
        collect_source_paths_into_with(
            expr,
            &|root, props| self.is_allowed_optional_source_read(root, props),
            out,
        );
    }

    pub(super) fn collect_arg_source_paths_with_params(
        &self,
        expr: &Expression<'_>,
    ) -> Vec<String> {
        let mut paths = Vec::new();
        self.collect_source_paths_with_params_into(expr, &mut paths);
        self.apply_param_object_sources(&mut paths);
        paths
    }

    pub(super) fn collect_param_direct_roots(
        func_id: Option<&BindingIdentifier<'_>>,
        params: &FormalParameters<'_>,
    ) -> FxHashSet<String> {
        let mut roots = func_id
            .map(|id| FxHashSet::from_iter([id.name.to_string()]))
            .unwrap_or_default();
        for param in &params.items {
            roots.extend(
                param
                    .pattern
                    .get_binding_identifiers()
                    .into_iter()
                    .map(|id| id.name.to_string()),
            );
        }
        roots
    }
}
