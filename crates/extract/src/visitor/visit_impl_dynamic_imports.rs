//! Dynamic import capture helpers for the visitor implementation.

use super::*;
use crate::js_text::JsText;
use crate::visitor::{
    LoaderImport, LocalImportLoader, all_static_import_branches, cache_busted_path,
    collect_loader_imports, collect_returned_imports, inline_module_url, module_url_operand,
    namespace_import,
};

/// The default-export contract of an imported component loader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum ComponentLoaderImport {
    Function,
    ReactNamespace,
    VueNamespace,
    NextDynamic,
}

/// Context of `new URL(path, import.meta.url)` edges in one file.
#[derive(Debug, Default)]
pub(in crate::visitor) struct NewUrlContext {
    /// Spans of URLs passed directly to a filesystem call or to
    /// `fileURLToPath`. The path names a file on disk, not a module the code
    /// loads, so the reference is speculative.
    filesystem_path_spans: FxHashSet<Span>,
    /// Spans of URLs passed directly to a `Worker` or `SharedWorker`
    /// constructor. A worker module runs as a script, so the edge credits the
    /// file and no export.
    worker_spans: FxHashSet<Span>,
    /// Spans of the string worker URLs, each with the global that receives it
    /// (`Worker`, `navigator`). A module-level binding of that name drops the
    /// URL.
    pub(in crate::visitor) worker_url_globals: Vec<(Span, &'static str)>,
    /// Spans of URLs that code passes to `import()` or to a framework function
    /// which loads the module. The record of that call holds the edge.
    pub(in crate::visitor) registered_spans: FxHashSet<Span>,
    /// Sources that `module.register()` loads as Node loader hooks. A URL
    /// edge to such a source credits only the hook exports.
    pub(in crate::visitor) register_loader_sources: FxHashSet<String>,
    /// The sources that each `import()` span loads from a module URL and that
    /// must not report a missing file. The edge of a `const` URL reports it,
    /// and a path without an extension can name a directory.
    silent_import_sources: FxHashMap<Span, Vec<String>>,
}

/// Constructors that run a module as a worker script.
const WORKER_CONSTRUCTORS: &[&str] = &["Worker", "SharedWorker"];

/// Globals that hold `navigator` as a property.
const WINDOW_GLOBALS: &[&str] = &["window", "self", "globalThis"];

/// Classes that register the service worker at their first argument, with the
/// package that exports each class.
const SERVICE_WORKER_CLASSES: &[(&str, &str)] = &[
    ("Workbox", "workbox-window"),
    ("Serwist", "@serwist/window"),
];

/// The global that a `navigator.serviceWorker.register` callee starts from:
/// `navigator`, or the window global in front of it. Optional chaining is
/// allowed.
fn service_worker_register_global(callee: &Expression<'_>) -> Option<&'static str> {
    let container = static_member_object(callee, "register")?;
    let navigator = static_member_object(container, "serviceWorker")?;
    if let Expression::Identifier(ident) = navigator.get_inner_expression() {
        return (ident.name == "navigator").then_some("navigator");
    }
    let Expression::Identifier(global) =
        static_member_object(navigator, "navigator")?.get_inner_expression()
    else {
        return None;
    };
    WINDOW_GLOBALS
        .iter()
        .copied()
        .find(|name| global.name == *name)
}

/// The site path of a URL that starts with the base URL of the app, such as
/// `${import.meta.env.BASE_URL}sw.js` or `process.env.PUBLIC_URL + "/sw.js"`.
/// The public directory serves its files below that base.
fn base_url_path(expr: &Expression<'_>) -> Option<String> {
    let (base, path) = match expr {
        Expression::TemplateLiteral(template) => {
            let ([base], [head, tail]) =
                (template.expressions.as_slice(), template.quasis.as_slice())
            else {
                return None;
            };
            if !head.value.raw.is_empty() {
                return None;
            }
            (base, tail.value.raw.to_string())
        }
        Expression::BinaryExpression(sum) if sum.operator == BinaryOperator::Addition => {
            (&sum.left, const_string_value(&sum.right)?)
        }
        _ => return None,
    };
    let Expression::StaticMemberExpression(member) = base.get_inner_expression() else {
        return None;
    };
    let is_base = match member.property.name.as_str() {
        "BASE_URL" => is_import_meta_env_object(&member.object),
        "PUBLIC_URL" => static_member_object(&member.object, "env").is_some_and(
            |object| matches!(object, Expression::Identifier(ident) if ident.name == "process"),
        ),
        _ => false,
    };
    is_base.then(|| format!("/{}", path.trim_start_matches('/')))
}

/// The object of `<object>.<property>` or `<object>?.<property>`.
fn static_member_object<'b, 'a>(
    expr: &'b Expression<'a>,
    property: &str,
) -> Option<&'b Expression<'a>> {
    let member = match expr.get_inner_expression() {
        Expression::StaticMemberExpression(member) => member,
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::StaticMemberExpression(member) => member,
            _ => return None,
        },
        _ => return None,
    };
    (member.property.name == property).then_some(&member.object)
}

/// The resolvable form of the string URL of a worker script, or `None` for a
/// URL that names no project file: an empty URL, a URL with a scheme
/// (`https:`, `blob:`, `data:`), a protocol-relative URL, a server template
/// placeholder and a path without a file extension. A browser fetches the URL
/// as written, so a path without an extension does not name `worker.js`.
/// The query and the fragment go, and a path that does not start with `.` or
/// `/` gets a `./` prefix: a browser reads `@app/task.js` as a relative path.
/// Percent-encoded bytes are decoded, so `my%20worker.js` names
/// `my worker.js`.
fn worker_script_url_source(url: &str) -> Option<String> {
    let url = url.trim();
    if crate::html::is_template_placeholder(url) || url.starts_with("//") {
        return None;
    }
    let path = url.split(['?', '#']).next().unwrap_or_default();
    if path.is_empty() || path.contains(':') || path.ends_with('/') {
        return None;
    }
    let path = percent_decode(path)?;
    std::path::Path::new(&path).extension()?;
    if path.starts_with('.') || path.starts_with('/') {
        Some(path)
    } else {
        Some(format!("./{path}"))
    }
}

/// Decode the `%XX` escapes of a URL path. `None` for an invalid escape or
/// for a decoded path that is not UTF-8.
fn percent_decode(path: &str) -> Option<String> {
    if !path.contains('%') {
        return Some(path.to_string());
    }
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = path.get(index + 1..index + 3)?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// The static value of a `const`.
#[derive(Debug)]
enum ConstSpecifier {
    /// A string.
    Text(String),
    /// A site path below the base URL of the app. Only a worker URL can name
    /// such a path, so an `import()` of the name gives no specifier.
    BaseUrlPath(String),
    /// The path of a module URL with a run-time query, see
    /// [`cache_busted_path`]. An `import()` or a worker URL loads the file
    /// without the query. A build entry point of the same text names no file.
    QueriedPath(String),
    /// The path of a module URL, or of its text. Only an `import()` reads it.
    ModuleUrl(String),
}

/// The `const` locals with a string value, such as `const pkg = 'pkg'`, that
/// a dynamic `import(pkg)` can name. `nested` holds one frame for each frame
/// of `nested_declaration_stack`, so the frame that declares a name also
/// tells whether that declaration is such a `const`.
#[derive(Debug, Default)]
pub(in crate::visitor) struct ConstSpecifierScopes {
    module: FxHashMap<String, ConstSpecifier>,
    nested: Vec<FxHashMap<String, ConstSpecifier>>,
    /// The bindings that hold a path below the directory of the current
    /// module, each with the number of nested scope frames and initializer span
    /// at its declaration. A binding leaves the map when its frame closes.
    pub(in crate::visitor) module_paths: FxHashMap<
        String,
        (
            usize,
            oxc_span::Span,
            crate::visitor::declarations::ModuleRelativePath,
        ),
    >,
    /// Bindings of Vite programmatic APIs or namespaces (`vite`, `rolldown-vite`,
    /// `vite-plus`), stored per local name as a stack of `(depth, kind)` entries
    /// aligned with `nested_declaration_stack`.
    pub(in crate::visitor) vite_api_bindings:
        FxHashMap<String, Vec<super::ScopedApiBinding<super::ViteBindingKind>>>,
    /// Bindings of `@babel/core` programmatic APIs or namespaces, stored per
    /// local name as a stack of scoped entries aligned with
    /// `nested_declaration_stack`.
    pub(in crate::visitor) babel_core_bindings:
        FxHashMap<String, Vec<super::ScopedApiBinding<super::BabelCoreBindingKind>>>,
    /// Bindings of `esbuild` programmatic APIs or namespaces, stored per local
    /// name as a stack of scoped entries aligned with
    /// `nested_declaration_stack`.
    pub(in crate::visitor) esbuild_bindings:
        FxHashMap<String, Vec<super::ScopedApiBinding<super::EsbuildBindingKind>>>,
    pub(in crate::visitor) express_bindings:
        FxHashMap<String, Vec<super::ScopedApiBinding<super::visit_node_runtime::ExpressBinding>>>,
    /// Bindings of a `createResolver` result, stored per local name as a stack
    /// of scoped entries aligned with `nested_declaration_stack`.
    pub(in crate::visitor) kit_resolver_bindings:
        FxHashMap<String, Vec<super::ScopedApiBinding<super::KitResolverBindingKind>>>,
    /// Bindings of `@orpc/server` procedure builders or namespaces, stored per
    /// local name as a stack of scoped entries aligned with
    /// `nested_declaration_stack`.
    pub(in crate::visitor) orpc_bindings:
        FxHashMap<String, Vec<super::ScopedApiBinding<super::visit_node_runtime::OrpcBindingKind>>>,
    /// The calls whose value an enclosing call reads as a directory or as the
    /// path of a file, by span.
    pub(in crate::visitor) kit_resolver_argument_uses:
        FxHashMap<oxc_span::Span, super::KitResolverArgumentUse>,
}

impl ConstSpecifierScopes {
    pub(in crate::visitor) fn push_frame(&mut self) {
        self.nested.push(FxHashMap::default());
    }

    pub(in crate::visitor) fn pop_frame(&mut self) {
        self.nested.pop();
        let open_frames = self.nested.len();
        if !self.module_paths.is_empty() {
            self.module_paths
                .retain(|_, (depth, _, _)| *depth <= open_frames);
        }
        if !self.vite_api_bindings.is_empty() {
            self.vite_api_bindings.retain(|_, entries| {
                entries.retain(|entry| entry.depth <= open_frames);
                !entries.is_empty()
            });
        }
        if !self.babel_core_bindings.is_empty() {
            self.babel_core_bindings.retain(|_, entries| {
                entries.retain(|entry| entry.depth <= open_frames);
                !entries.is_empty()
            });
        }
        if !self.esbuild_bindings.is_empty() {
            self.esbuild_bindings.retain(|_, entries| {
                entries.retain(|entry| entry.depth <= open_frames);
                !entries.is_empty()
            });
        }
        if !self.express_bindings.is_empty() {
            self.express_bindings.retain(|_, entries| {
                entries.retain(|entry| entry.depth <= open_frames);
                !entries.is_empty()
            });
        }
        if !self.kit_resolver_bindings.is_empty() {
            self.kit_resolver_bindings.retain(|_, entries| {
                entries.retain(|entry| entry.depth <= open_frames);
                !entries.is_empty()
            });
        }
        if !self.orpc_bindings.is_empty() {
            self.orpc_bindings.retain(|_, entries| {
                entries.retain(|entry| entry.depth <= open_frames);
                !entries.is_empty()
            });
        }
    }
}

/// The text of a string literal or of a template literal without
/// substitutions, under any parentheses and TypeScript assertions.
fn const_string_value(init: &Expression<'_>) -> Option<String> {
    match init.get_inner_expression() {
        Expression::StringLiteral(lit) => Some(lit.value.text().into_owned()),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            tpl.quasis.first().map(|quasi| quasi.value.raw.to_string())
        }
        _ => None,
    }
}

/// Whether the import has the attribute `type: "macro"`. The bundler runs the
/// target of such an import at build time and inlines the result.
fn is_macro_import(decl: &ImportDeclaration<'_>) -> bool {
    decl.with_clause.as_ref().is_some_and(|clause| {
        clause.with_entries.iter().any(|attribute| {
            attribute.key.as_js_str() == "type" && attribute.value.value == "macro"
        })
    })
}

impl<'a> ModuleInfoExtractor {
    /// Mark each binding of a macro import as a build-time import. Every
    /// binding of one declaration shares the source span of the declaration,
    /// and the bindings are the last imports recorded.
    pub(in crate::visitor) fn mark_macro_import_bindings(&mut self, decl: &ImportDeclaration<'_>) {
        if !is_macro_import(decl) {
            return;
        }
        let spans: Vec<Span> = self
            .imports
            .iter()
            .rev()
            .take_while(|import| import.source_span == decl.source.span)
            .map(|import| import.span)
            .collect();
        for span in spans {
            self.mark_import_load_kind(span, ImportLoadKind::BuildTime);
        }
    }

    /// Record `const name = 'specifier'` in the frame of the declaration.
    pub(in crate::visitor) fn record_const_specifier(
        &mut self,
        decl: &VariableDeclaration<'_>,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if decl.kind != VariableDeclarationKind::Const || self.namespace_depth > 0 {
            return;
        }
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return;
        };
        let value = match const_string_value(init) {
            Some(text) if text.is_empty() => None,
            Some(text) => Some(ConstSpecifier::Text(text)),
            None => cache_busted_path(init)
                .map(ConstSpecifier::QueriedPath)
                .or_else(|| {
                    base_url_path(init.get_inner_expression()).map(ConstSpecifier::BaseUrlPath)
                })
                .or_else(|| {
                    self.module_url(init)
                        .map(|(path, _)| ConstSpecifier::ModuleUrl(path))
                }),
        };
        let Some(value) = value else {
            return;
        };
        let frame = if self.is_module_scope() {
            &mut self.const_specifiers.module
        } else if let Some(frame) = self.const_specifiers.nested.last_mut() {
            frame
        } else {
            return;
        };
        frame.insert(id.name.to_string(), value);
    }

    /// Drop the path of a `const` module URL that `url.pathname = value` or
    /// `url.href = value` rewrites. An `import()` of it can then load any module.
    pub(super) fn forget_rewritten_module_url(&mut self, target: &AssignmentTarget<'_>) {
        let AssignmentTarget::StaticMemberExpression(member) = target else {
            return;
        };
        let Expression::Identifier(url) = member.object.get_inner_expression() else {
            return;
        };
        let name = url.name.as_str();
        if !matches!(member.property.name.as_str(), "href" | "pathname")
            || !matches!(self.const_value(name), Some(ConstSpecifier::ModuleUrl(_)))
        {
            return;
        }
        let nested = self.const_specifiers.nested.iter_mut().rev();
        if !nested.into_iter().any(|frame| frame.remove(name).is_some()) {
            self.const_specifiers.module.remove(name);
        }
    }

    /// The value of the `const` string that `name` refers to here. A nearer
    /// declaration of the same name, such as a parameter or a `let`, hides
    /// it, so the name then gives no specifier.
    pub(in crate::visitor) fn const_specifier(&self, name: &str) -> Option<&str> {
        match self.const_value(name)? {
            ConstSpecifier::Text(text) => Some(text),
            ConstSpecifier::BaseUrlPath(_)
            | ConstSpecifier::QueriedPath(_)
            | ConstSpecifier::ModuleUrl(_) => None,
        }
    }

    /// The specifier that `import(name)` loads.
    fn const_import_specifier(&self, name: &str) -> Option<&str> {
        match self.const_value(name)? {
            ConstSpecifier::Text(text) | ConstSpecifier::QueriedPath(text) => Some(text),
            ConstSpecifier::BaseUrlPath(_) | ConstSpecifier::ModuleUrl(_) => None,
        }
    }

    /// The path of the module URL that `expr` is, directly, as text or through
    /// a `const`. The span is the one of an inline `new URL()`.
    fn module_url(&self, expr: &Expression<'_>) -> Option<(String, Option<Span>)> {
        if let Some((path, span)) = inline_module_url(expr) {
            return Some((path, Some(span)));
        }
        let Expression::Identifier(ident) = module_url_operand(expr) else {
            return None;
        };
        match self.const_value(ident.name.as_str())? {
            ConstSpecifier::ModuleUrl(path) => Some((path.clone(), None)),
            _ => None,
        }
    }

    /// Give the `import()` at `span` the edge of the module URL at `path`, so
    /// that it follows the rules of `import('./x.js')`. A `const` URL, which
    /// has no `url_span`, keeps its own `default` edge, because other code can
    /// read the binding.
    fn claim_module_url(&mut self, path: String, url_span: Option<Span>, span: Span) {
        if let Some(url_span) = url_span {
            self.new_url_context.registered_spans.insert(url_span);
        }
        if url_span.is_none() || std::path::Path::new(&path).extension().is_none() {
            self.new_url_context
                .silent_import_sources
                .entry(span)
                .or_default()
                .push(path);
        }
    }

    /// Mark the loads of [`NewUrlContext::silent_import_sources`] as
    /// speculative, after the walk recorded each load.
    pub(super) fn finish_module_url_imports(&mut self) {
        let silent = &self.new_url_context.silent_import_sources;
        if silent.is_empty() {
            return;
        }
        for import in &mut self.dynamic_imports {
            if silent
                .get(&import.span)
                .is_some_and(|sources| sources.contains(&import.source))
            {
                import.is_speculative = true;
            }
        }
    }

    fn const_value(&self, name: &str) -> Option<&ConstSpecifier> {
        // A catch parameter is not in `nested_declaration_stack`, so any
        // enclosing catch parameter of the same name hides the `const`.
        if self.namespace_depth > 0 || self.is_catch_param_name(name) {
            return None;
        }
        if let Some(index) = self
            .nested_declaration_stack
            .iter()
            .rposition(|frame| frame.contains(name))
        {
            return self.const_specifiers.nested.get(index)?.get(name);
        }
        // These roots also hold the bindings that no frame of
        // `nested_declaration_stack` records, such as namespace locals.
        if self
            .scoped_direct_object_binding_roots
            .iter()
            .any(|roots| roots.contains(name))
        {
            return None;
        }
        self.const_specifiers.module.get(name)
    }

    /// Collect the static specifiers of a dynamic import source, including
    /// `const` identifiers in top-level, conditional, or logical branches:
    /// `const pkg = 'pkg'; await import(pkg)` loads `pkg`, and
    /// `import(flag ? './a.js' : pkg)` loads both `./a.js` and `pkg`. A module
    /// URL gives its path, see [`inline_module_url`].
    pub(in crate::visitor) fn collect_dynamic_import_specifiers(
        &self,
        source: &Expression<'_>,
        sources: &mut Vec<String>,
    ) {
        match source.get_inner_expression() {
            Expression::ConditionalExpression(cond) => {
                self.collect_dynamic_import_specifiers(&cond.consequent, sources);
                self.collect_dynamic_import_specifiers(&cond.alternate, sources);
            }
            Expression::LogicalExpression(logical) => {
                if logical.operator != LogicalOperator::And {
                    self.collect_dynamic_import_specifiers(&logical.left, sources);
                }
                self.collect_dynamic_import_specifiers(&logical.right, sources);
            }
            inner => {
                let held = match inner {
                    Expression::Identifier(ident) => self
                        .const_import_specifier(ident.name.as_str())
                        .map(str::to_string),
                    _ => None,
                };
                match held.or_else(|| self.module_url(inner).map(|(path, _)| path)) {
                    Some(value) if !sources.contains(&value) => sources.push(value),
                    Some(_) => {}
                    None => collect_static_import_specifiers(inner, sources),
                }
            }
        }
    }

    /// Record each `new URL(path, import.meta.url)` passed directly to a
    /// filesystem call, so `visit_new_expression` marks it speculative.
    pub(super) fn record_filesystem_path_new_url_arguments(&mut self, expr: &CallExpression<'_>) {
        if !is_filesystem_path_callee(&expr.callee) {
            return;
        }
        for arg in &expr.arguments {
            if let Argument::NewExpression(new_expr) = arg
                && new_url_import_source(new_expr).is_some()
            {
                self.new_url_context
                    .filesystem_path_spans
                    .insert(new_expr.span);
            }
        }
    }

    /// Record the script URL of a `Worker` or `SharedWorker` constructor.
    ///
    /// - A `new URL(path, import.meta.url)` argument resolves against the
    ///   module, so `visit_new_expression` records its edge. The edge credits
    ///   the worker file and no export.
    /// - A string argument resolves against the URL of the document that runs
    ///   the script. The resolver reads the `WorkerScriptUrl` fact and
    ///   resolves the URL from each HTML document that loads the module, or
    ///   from the public directory of the app.
    ///
    /// A class such as `Workbox` registers a service worker with a string URL.
    pub(super) fn record_worker_new_url_arguments(&mut self, expr: &NewExpression<'_>) {
        let Expression::Identifier(callee) = &expr.callee else {
            return;
        };
        if self.is_service_worker_class(callee.name.as_str()) {
            self.record_worker_script_urls(expr.arguments.first());
            return;
        }
        let Some(constructor) = WORKER_CONSTRUCTORS
            .iter()
            .copied()
            .find(|name| callee.name == *name && !self.is_shadowed_global(name))
        else {
            return;
        };
        let Some(argument) = expr
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .map(Expression::get_inner_expression)
        else {
            return;
        };
        if let Expression::NewExpression(new_expr) = argument
            && new_url_import_source(new_expr).is_some()
        {
            self.new_url_context.worker_spans.insert(new_expr.span);
            return;
        }
        if self.record_worker_script_urls(expr.arguments.first()) {
            self.new_url_context
                .worker_url_globals
                .push((argument.span(), constructor));
        }
    }

    /// Whether `local` is a service worker class, from an `import` declaration
    /// or from `const { Workbox } = await import("workbox-window")`.
    fn is_service_worker_class(&self, local: &str) -> bool {
        let is_class = |name: &str, source: &str| SERVICE_WORKER_CLASSES.contains(&(name, source));
        let is_imported = self.imports_for_local(local).any(|import| {
            matches!(import.imported_name(), ImportedName::Named(name)
                if is_class(name, import.source.as_str()))
        });
        if is_imported && !self.is_shadowed_global(local) {
            return true;
        }
        self.dynamic_imports.iter().any(|import| {
            import
                .destructured_locals
                .iter()
                .any(|(name, binding)| binding == local && is_class(name, &import.source))
        })
    }

    /// Whether a declaration in an enclosing function, block or namespace hides
    /// the module-level or global binding `name` here.
    fn is_shadowed_global(&self, name: &str) -> bool {
        self.nested_scope_shadows(name)
            || self.is_catch_param_name(name)
            || self
                .scoped_direct_object_binding_roots
                .iter()
                .any(|roots| roots.contains(name))
    }

    /// Record the script URL of `navigator.serviceWorker.register(url)`.
    pub(super) fn record_service_worker_registration(&mut self, expr: &CallExpression<'_>) {
        let Some(global) = service_worker_register_global(&expr.callee)
            .filter(|global| !self.is_shadowed_global(global))
        else {
            return;
        };
        let argument = expr.arguments.first();
        if self.record_worker_script_urls(argument)
            && let Some(url) = argument.and_then(Argument::as_expression)
        {
            self.new_url_context
                .worker_url_globals
                .push((url.get_inner_expression().span(), global));
        }
    }

    /// Collect the static URLs of a worker argument: a string, a `const`
    /// string, a path after the base URL of the app, and each of these in a
    /// branch of a conditional.
    fn collect_worker_urls(&self, expr: &Expression<'_>, urls: &mut Vec<String>) {
        match expr.get_inner_expression() {
            Expression::ConditionalExpression(conditional) => {
                self.collect_worker_urls(&conditional.consequent, urls);
                self.collect_worker_urls(&conditional.alternate, urls);
            }
            Expression::LogicalExpression(logical) => {
                // The left side of `&&` is a result only when it is falsy.
                if logical.operator != LogicalOperator::And {
                    self.collect_worker_urls(&logical.left, urls);
                }
                self.collect_worker_urls(&logical.right, urls);
            }
            leaf => {
                let mut sources = Vec::new();
                // The `new URL()` edge of a module URL already runs the worker.
                if self.module_url(leaf).is_none() {
                    self.collect_dynamic_import_specifiers(leaf, &mut sources);
                }
                urls.append(&mut sources);
                urls.extend(base_url_path(leaf));
                if let Expression::Identifier(ident) = leaf
                    && let Some(ConstSpecifier::BaseUrlPath(path)) =
                        self.const_value(ident.name.as_str())
                {
                    urls.push(path.clone());
                }
            }
        }
    }

    /// Record a `WorkerScriptUrl` fact for each static URL of `argument`.
    /// Returns whether it recorded one.
    fn record_worker_script_urls(&mut self, argument: Option<&Argument<'_>>) -> bool {
        let Some(argument) = argument
            .and_then(Argument::as_expression)
            .map(Expression::get_inner_expression)
        else {
            return false;
        };
        let mut urls = Vec::new();
        self.collect_worker_urls(argument, &mut urls);
        let span = argument.span();
        let facts = self.semantic_facts.len();
        self.semantic_facts.extend(
            urls.iter()
                .filter_map(|url| worker_script_url_source(url))
                .map(|source| {
                    SemanticFact::WorkerScriptUrl(fallow_types::extract::WorkerScriptUrlFact {
                        source,
                        span_start: span.start,
                        span_end: span.end,
                    })
                }),
        );
        if self.semantic_facts.len() == facts {
            return false;
        }
        self.mark_import_load_kind(span, ImportLoadKind::OutOfThread);
        true
    }

    /// Record the edge of a `new URL(path, import.meta.url)` expression.
    pub(super) fn record_new_url_edge(&mut self, expr: &NewExpression<'_>) {
        let Some(source) = new_url_import_source(expr) else {
            return;
        };
        if self.new_url_context.registered_spans.contains(&expr.span) {
            return;
        }
        // A speculative reference credits its target when it resolves, and
        // the resolver drops it silently when it does not. Two rules make a
        // `new URL(specifier, import.meta.url)` speculative:
        // - The specifier has no file extension, so it may name a directory
        //   (`new URL("./services", import.meta.url)`). See issue #840.
        // - The expression is a direct argument of a filesystem call or of
        //   `fileURLToPath`, so it names a file on disk. The file can be an
        //   output that does not exist yet, or a probe for an optional file.
        // Other specifiers with an extension (`new URL("./worker.js", ...)`) stay
        // not speculative, so a missing file is still an `unresolved-import`.
        let has_extension = std::path::Path::new(&source).extension().is_some();
        let is_speculative = !has_extension
            || self
                .new_url_context
                .filesystem_path_spans
                .contains(&expr.span);
        // A module path with an extension can name a runtime entry: a build
        // tool or a script runner loads the module by path and calls its
        // default export. So the edge credits `default`. A worker module runs
        // as a script and a directory URL names no module, so those edges
        // credit the file only.
        let destructured_names =
            if has_extension && !self.new_url_context.worker_spans.contains(&expr.span) {
                vec![NEW_URL_LOADER_EXPORT.to_string()]
            } else {
                Vec::new()
            };
        self.dynamic_imports.push(DynamicImportInfo {
            source,
            span: expr.span,
            destructured_names,
            destructured_locals: Vec::new(),
            local_name: None,
            is_speculative,
            value_escapes: false,
        });
        self.mark_import_load_kind(expr.span, ImportLoadKind::OutOfThread);
    }

    fn push_import_meta_glob_pattern(
        &mut self,
        prefix: String,
        excludes: &[String],
        imported_name: &ImportedName,
        span: Span,
    ) {
        if glob_start(&prefix).is_some() {
            self.dynamic_import_patterns.push(DynamicImportPattern {
                prefix,
                suffix: None,
                span,
                mechanism: ModuleLoadMechanism::EsModule,
                excludes: excludes.to_vec(),
                imported_name: imported_name.clone(),
                any_name: false,
            });
        }
    }

    pub(super) fn record_import_meta_glob_patterns(&mut self, expr: &CallExpression<'_>) {
        if let Expression::StaticMemberExpression(member) = &expr.callee
            && member.property.name == "glob"
            && matches!(
                member.object,
                Expression::ImportMeta(_) | Expression::NewTarget(_)
            )
            && let Some(first_arg) = expr.arguments.first()
        {
            let options = expr.arguments.get(1);
            if options.is_some_and(is_eager_glob_options) {
                self.mark_import_load_kind(expr.span, ImportLoadKind::Static);
            }
            let imported_name = glob_options_imported_name(options);
            match first_arg {
                Argument::StringLiteral(lit) => {
                    self.push_import_meta_glob_pattern(
                        lit.value.text().into_owned(),
                        &[],
                        &imported_name,
                        expr.span,
                    );
                }
                Argument::ArrayExpression(arr) => {
                    let texts: Vec<std::borrow::Cow<'_, str>> = arr
                        .elements
                        .iter()
                        .filter_map(|elem| match elem {
                            ArrayExpressionElement::StringLiteral(lit) => Some(lit.value.text()),
                            _ => None,
                        })
                        .collect();
                    let entries: Vec<&str> = texts.iter().map(|text| &**text).collect();
                    let excludes = import_meta_glob_excludes(&entries);
                    for entry in entries {
                        if !entry.starts_with('!') {
                            self.push_import_meta_glob_pattern(
                                entry.to_string(),
                                &excludes,
                                &imported_name,
                                expr.span,
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn record_require_context_pattern(&mut self, expr: &CallExpression<'_>) {
        if let Expression::StaticMemberExpression(member) = &expr.callee
            && member.property.name == "context"
            && let Expression::Identifier(obj) = &member.object
            && obj.name == "require"
            && let Some(Argument::StringLiteral(dir_lit)) = expr.arguments.first()
        {
            let dir = escape_glob_literal(&dir_lit.value.text());
            if dir.starts_with("./") || dir.starts_with("../") {
                let recursive = expr
                    .arguments
                    .get(1)
                    .is_some_and(|arg| matches!(arg, Argument::BooleanLiteral(b) if b.value));
                let prefix = if recursive {
                    format!("{dir}/**/")
                } else {
                    format!("{dir}/")
                };
                let suffix = expr.arguments.get(2).and_then(|arg| match arg {
                    Argument::RegExpLiteral(re) => regex_pattern_to_suffix(&re.regex.pattern.text),
                    _ => None,
                });
                self.dynamic_import_patterns.push(DynamicImportPattern {
                    prefix,
                    suffix,
                    span: expr.span,
                    mechanism: ModuleLoadMechanism::CommonJsRequire,
                    excludes: Vec::new(),
                    imported_name: ImportedName::Namespace,
                    any_name: false,
                });
            } else {
                self.mark_opaque_module_load(expr.span);
            }
        }
    }

    /// Push one `DynamicImportInfo` edge per statically-resolvable branch of a
    /// dynamic `import()`, every branch sharing the same span and bindings.
    /// Single choke point for the branch fan-out used by the declaration,
    /// bare-expression, `.then`, arrow-wrapped, and route-property paths.
    pub(in crate::visitor) fn push_dynamic_import_branches(
        &mut self,
        sources: &[String],
        span: Span,
        destructured_names: &[String],
        local_name: Option<&str>,
    ) {
        self.push_dynamic_import_branches_with_locals(
            sources,
            span,
            destructured_names,
            &[],
            local_name,
        );
    }

    /// Push one `DynamicImportInfo` edge per statically resolvable branch of a
    /// dynamic `import()`, keeping `(exported_name, local_name)` pairs for
    /// aliased destructuring patterns.
    pub(in crate::visitor) fn push_dynamic_import_branches_with_locals(
        &mut self,
        sources: &[String],
        span: Span,
        destructured_names: &[String],
        destructured_locals: &[(String, String)],
        local_name: Option<&str>,
    ) {
        for source in sources {
            self.dynamic_imports.push(DynamicImportInfo {
                source: source.clone(),
                span,
                destructured_names: destructured_names.to_vec(),
                destructured_locals: destructured_locals.to_vec(),
                local_name: local_name.map(str::to_string),
                is_speculative: false,
                value_escapes: false,
            });
        }
    }

    /// Push the edges of an `import()` without a binding. Only a discarded
    /// value is a plain load. Any other position hands the namespace to code
    /// that the walk does not follow, so the edge credits the whole module.
    pub(super) fn push_unbound_dynamic_import_branches(&mut self, sources: &[String], span: Span) {
        let value_escapes = !self.discarded_import_spans.contains(&span);
        self.push_bindingless_dynamic_import_branches(sources, span, value_escapes);
    }

    /// Push the edges of an `import()` whose value no name describes. With
    /// `value_escapes`, each edge credits the whole module, for example for a
    /// destructuring pattern with a rest element or a computed key. Without
    /// it, each edge is a plain load.
    pub(in crate::visitor) fn push_bindingless_dynamic_import_branches(
        &mut self,
        sources: &[String],
        span: Span,
        value_escapes: bool,
    ) {
        for source in sources {
            self.dynamic_imports.push(DynamicImportInfo {
                source: source.clone(),
                span,
                destructured_names: Vec::new(),
                destructured_locals: Vec::new(),
                local_name: None,
                is_speculative: false,
                value_escapes,
            });
        }
    }

    /// Mark each `import()` whose value an expression statement discards:
    /// `import('./x')`, `await import('./x')`, `void import('./x')`, a
    /// `.catch()`, `.finally()` or parameterless `.then()` handler on it,
    /// `await Promise.all([import('./x')])`, and the operands of `&&`, `||`,
    /// `??`, `?:` and `,`. These forms only load the module and read no export.
    pub(super) fn record_discarded_dynamic_import(&mut self, expression: &Expression<'_>) {
        match expression.without_parentheses() {
            Expression::ImportExpression(import_expr) => {
                self.discarded_import_spans.insert(import_expr.span);
            }
            Expression::AwaitExpression(await_expr) => {
                self.record_discarded_dynamic_import(&await_expr.argument);
            }
            Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::Void => {
                self.record_discarded_dynamic_import(&unary.argument);
            }
            Expression::SequenceExpression(sequence) => {
                for expr in &sequence.expressions {
                    self.record_discarded_dynamic_import(expr);
                }
            }
            Expression::LogicalExpression(logical) => {
                self.record_discarded_dynamic_import(&logical.left);
                self.record_discarded_dynamic_import(&logical.right);
            }
            Expression::ConditionalExpression(conditional) => {
                self.record_discarded_dynamic_import(&conditional.consequent);
                self.record_discarded_dynamic_import(&conditional.alternate);
            }
            Expression::CallExpression(call) => {
                if let Some(elements) = extract_promise_all_elements(expression) {
                    for element in elements {
                        if let Some(expr) = element.as_expression() {
                            self.record_discarded_dynamic_import(expr);
                        }
                    }
                } else if let Expression::StaticMemberExpression(member) = &call.callee
                    && matches!(member.property.name.as_str(), "catch" | "finally")
                {
                    self.record_discarded_dynamic_import(&member.object);
                } else if let Some(object) = parameterless_then_object(call) {
                    self.record_discarded_dynamic_import(object);
                }
            }
            _ => {}
        }
    }

    /// Mark the `import()` of `import('./x').then(() => ...)` as discarded in
    /// any position. The callback has no parameter, so it reads no export, and
    /// the chain resolves to the callback result, not to the namespace.
    pub(super) fn record_parameterless_then_import(&mut self, call: &CallExpression<'_>) {
        if let Some(Expression::ImportExpression(import_expr)) =
            parameterless_then_object(call).map(Expression::without_parentheses)
        {
            self.discarded_import_spans.insert(import_expr.span);
        }
    }

    /// Record a member read directly on an awaited dynamic import, such as
    /// `(await import('./x')).run()` or `new (await import('./x')).Cls()`.
    /// The read member is the only export the expression uses, so each
    /// statically resolvable branch credits that one name. The parent member
    /// expression is visited before the `import()` itself, so marking the span
    /// as handled stops `visit_import_expression` from adding a second edge.
    pub(super) fn record_awaited_dynamic_import_member(
        &mut self,
        object: &Expression<'_>,
        member: &str,
    ) {
        let Expression::AwaitExpression(await_expr) = object.without_parentheses() else {
            return;
        };
        let Some(import_expr) = namespace_import(await_expr.argument.without_parentheses()) else {
            return;
        };
        if self.handled_import_spans.contains(&import_expr.span) {
            return;
        }
        let mut sources = Vec::new();
        self.collect_dynamic_import_specifiers(&import_expr.source, &mut sources);
        if sources.is_empty() {
            return;
        }
        self.push_dynamic_import_branches_with_locals(
            &sources,
            import_expr.span,
            &[member.to_string()],
            &[(member.to_string(), String::new())],
            None,
        );
        self.handled_import_spans.insert(import_expr.span);
    }

    /// Record `new (await import('./x')).Cls()` or
    /// `new (await import('./x'))['Cls']()` as a direct constructor call on an
    /// awaited dynamic import member.
    pub(super) fn record_new_awaited_dynamic_import_member(&mut self, expr: &NewExpression<'_>) {
        let object = match expr.callee.get_inner_expression() {
            Expression::StaticMemberExpression(member) => &member.object,
            Expression::ComputedMemberExpression(member)
                if member.static_property_name().is_some() =>
            {
                &member.object
            }
            _ => return,
        };
        let Expression::AwaitExpression(await_expr) = object.without_parentheses() else {
            return;
        };
        let Some(import_expr) = namespace_import(await_expr.argument.without_parentheses()) else {
            return;
        };
        self.semantic_facts
            .push(SemanticFact::NewDynamicImportMember(import_expr.span.start));
    }

    pub(super) fn record_import_callback_dynamic_imports(&mut self, expr: &CallExpression<'_>) {
        if let Some(then_cb) = try_extract_import_then_callback(self, expr) {
            if let Some(local) = &then_cb.local_name {
                self.then_callback_namespace_bindings
                    .insert(then_cb.callback_start, local.clone());
            }
            self.handled_import_spans.insert(then_cb.import_span);
            if then_cb.reads_whole_module {
                self.push_bindingless_dynamic_import_branches(
                    &then_cb.sources,
                    then_cb.import_span,
                    true,
                );
                return;
            }
            self.push_dynamic_import_branches_with_locals(
                &then_cb.sources,
                then_cb.import_span,
                &then_cb.destructured_names,
                &then_cb.destructured_locals,
                then_cb.local_name.as_deref(),
            );
        }
    }

    /// Bind the namespace param of an `import('./x').then(m => ...)` callback
    /// in the callback scope, which the caller pushed before this call.
    pub(super) fn bind_then_callback_namespace(&mut self, start: u32) {
        if let Some(local) = self.then_callback_namespace_bindings.remove(&start) {
            self.record_namespace_binding_name(local);
        }
    }

    /// Record a namespace edge for a `<receiver>.ssrLoadModule('<literal>')`
    /// call whose result has no binding. A declaration such as
    /// `const m = await server.ssrLoadModule(...)` records the edge with its
    /// bindings first and marks the call span as handled.
    pub(super) fn record_ssr_load_module(&mut self, expr: &CallExpression<'_>) {
        if self.handled_import_spans.contains(&expr.span) {
            return;
        }
        if let Some(source) = ssr_load_module_source(expr) {
            self.push_dynamic_import_branches(&[source], expr.span, &[], None);
        }
    }

    /// Register runtime component-loader imports before visiting calls, including
    /// imports declared later in the file. Local lookalikes provide no contract.
    pub(super) fn record_program_component_loader_imports(&mut self, program: &Program<'_>) {
        self.component_loader_imports.clear();
        for statement in &program.body {
            let Statement::ImportDeclaration(decl) = statement else {
                continue;
            };
            if decl.import_kind.is_type() || decl.phase == Some(ImportPhase::Source) {
                continue;
            }
            for specifier in decl.specifiers.iter().flatten() {
                let imported = match specifier {
                    ImportDeclarationSpecifier::ImportSpecifier(named)
                        if !named.import_kind.is_type() =>
                    {
                        Some(named.imported.name())
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => Some("default".into()),
                    _ => None,
                };
                let contract = match (&*decl.source.value.text(), imported.as_deref(), specifier) {
                    ("react", Some("lazy"), _) | ("vue", Some("defineAsyncComponent"), _) => {
                        Some(ComponentLoaderImport::Function)
                    }
                    ("react", Some("default"), _)
                    | ("react", _, ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)) => {
                        Some(ComponentLoaderImport::ReactNamespace)
                    }
                    ("vue", _, ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)) => {
                        Some(ComponentLoaderImport::VueNamespace)
                    }
                    ("next/dynamic", Some("default"), _) => {
                        Some(ComponentLoaderImport::NextDynamic)
                    }
                    _ => None,
                };
                if let Some(contract) = contract {
                    self.component_loader_imports
                        .insert(specifier.local().name.to_string(), contract);
                }
            }
        }
    }

    fn component_loader_binding_is_shadowed(&self, name: &str) -> bool {
        // Exported namespaces do not maintain the ordinary declaration stack.
        // Other lexical roots also include catch bindings and local namespaces.
        self.namespace_depth > 0
            || self.nested_scope_shadows(name)
            || self
                .scoped_direct_object_binding_roots
                .iter()
                .any(|roots| roots.contains(name))
    }

    fn is_component_loader_call(&self, expr: &CallExpression<'_>) -> bool {
        match expr.callee.without_parentheses() {
            Expression::Identifier(callee) => {
                matches!(
                    self.component_loader_imports.get(callee.name.as_str()),
                    Some(ComponentLoaderImport::Function | ComponentLoaderImport::NextDynamic)
                ) && !self.component_loader_binding_is_shadowed(&callee.name)
            }
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(root) = member.object.without_parentheses() else {
                    return false;
                };
                matches!(
                    (
                        self.component_loader_imports.get(root.name.as_str()),
                        member.property.name.as_str()
                    ),
                    (Some(ComponentLoaderImport::ReactNamespace), "lazy")
                        | (
                            Some(ComponentLoaderImport::VueNamespace),
                            "defineAsyncComponent"
                        )
                ) && !self.component_loader_binding_is_shadowed(&root.name)
            }
            _ => false,
        }
    }

    pub(super) fn record_arrow_wrapped_dynamic_import(&mut self, expr: &CallExpression<'_>) {
        // Unknown callbacks can return a namespace to arbitrary code. Let the
        // ordinary import walk retain its escaping-value credit instead.
        if !self.is_component_loader_call(expr) {
            return;
        }
        self.record_loader_argument_dynamic_imports(expr);
        if let Some((import_expr, sources)) =
            try_extract_arrow_wrapped_import(self, &expr.arguments)
        {
            self.push_dynamic_import_branches(
                &sources,
                import_expr.span,
                &["default".to_string()],
                None,
            );
            self.handled_import_spans.insert(import_expr.span);

            // Record the `import()` span when this is a
            // `next/dynamic(() => import('./X'), { ssr: false })` call. ssr:false
            // is Next.js's sanctioned client-only escape hatch, so the security
            // `client-server-leak` BFS must not treat a server-only module reached
            // only through it as a leak.
            if self.is_next_dynamic_ssr_false_call(expr) {
                self.client_only_dynamic_import_spans
                    .push(import_expr.span.start);
            }
        }
    }

    /// Credit `default` for each argument that names a local loader function,
    /// the same credit an inline `() => import('./x')` argument gets
    /// (`const load = () => import('./x'); lazy(load)`).
    fn record_loader_argument_dynamic_imports(&mut self, expr: &CallExpression<'_>) {
        if self.local_import_loaders.is_empty() {
            return;
        }
        let Some(Argument::Identifier(ident)) = expr.arguments.first() else {
            return;
        };
        if !self.local_import_loaders.contains_key(ident.name.as_str())
            || self.component_loader_binding_is_shadowed(&ident.name)
        {
            return;
        }
        let Some(loader) = self.local_import_loaders.get_mut(ident.name.as_str()) else {
            return;
        };
        loader.credited_references += 1;
        let imports = loader.imports.clone();
        let is_client_only = self.is_next_dynamic_ssr_false_call(expr);
        for import in imports {
            self.push_dynamic_import_branches(
                &import.sources,
                import.span,
                &["default".to_string()],
                None,
            );
            if is_client_only {
                self.client_only_dynamic_import_spans
                    .push(import.span.start);
            }
        }
    }

    /// Bind `const m = await load()` and `const { a } = await load()` to the
    /// `import()` that the local loader `load` returns, the same way as
    /// `const m = await import('./x')`. Returns whether the declarator had
    /// this shape.
    pub(super) fn record_loader_call_declaration(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) -> bool {
        if self.local_import_loaders.is_empty()
            || !matches!(
                declarator.id,
                BindingPattern::ObjectPattern(_) | BindingPattern::BindingIdentifier(_)
            )
        {
            return false;
        }
        let Expression::AwaitExpression(await_expr) = init.without_parentheses() else {
            return false;
        };
        let Expression::CallExpression(call) = await_expr.argument.without_parentheses() else {
            return false;
        };
        let Expression::Identifier(callee) = &call.callee else {
            return false;
        };
        let Some(loader) = self.local_import_loaders.get_mut(callee.name.as_str()) else {
            return false;
        };
        loader.credited_references += 1;
        for import in loader.imports.clone() {
            self.handle_dynamic_import_declaration(&declarator.id, import.span, &import.sources);
        }
        true
    }

    /// Count one reference to a local loader function. The end of the program
    /// walk compares this count with the references that credit precise names.
    pub(super) fn count_local_import_loader_reference(&mut self, name: &str) {
        if let Some(loader) = self.local_import_loaders.get_mut(name) {
            loader.references += 1;
        }
    }

    /// Register the top-level local loader functions of `program` before the
    /// body walk. A loader is a `const` arrow or function expression, or a
    /// function declaration, that returns a static `import()`. The `import()`
    /// span is marked as handled: the loader references decide its credit.
    pub(super) fn record_program_local_import_loaders(&mut self, program: &Program<'_>) {
        self.local_import_loaders.clear();
        let mut exported_names: Vec<String> = Vec::new();
        for stmt in &program.body {
            match stmt {
                Statement::VariableDeclaration(decl) => self.register_variable_loaders(decl, false),
                Statement::FunctionDeclaration(func) => self.register_function_loader(func, false),
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(decl) => {
                        self.register_variable_loaders(decl, true);
                    }
                    Declaration::FunctionDeclaration(func) => {
                        self.register_function_loader(func, true);
                    }
                    _ => {}
                },
                Statement::ExportNamedDeclaration(export) => {
                    exported_names.extend(
                        export
                            .specifiers
                            .iter()
                            .map(|spec| spec.local.name().to_string()),
                    );
                }
                _ => {}
            }
        }
        for name in exported_names {
            if let Some(loader) = self.local_import_loaders.get_mut(&name) {
                loader.is_exported = true;
            }
        }
    }

    fn register_variable_loaders(&mut self, decl: &VariableDeclaration<'_>, is_exported: bool) {
        if decl.kind != VariableDeclarationKind::Const {
            return;
        }
        for declarator in &decl.declarations {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && let Some(init) = &declarator.init
            {
                let imports = collect_loader_imports(init.without_parentheses());
                self.register_local_import_loader(id.name.as_str(), &imports, is_exported);
            }
        }
    }

    fn register_function_loader(&mut self, func: &Function<'_>, is_exported: bool) {
        if let Some(id) = &func.id
            && let Some(body) = &func.body
        {
            let mut imports = Vec::new();
            collect_returned_imports(&body.statements, &mut imports);
            self.register_local_import_loader(id.name.as_str(), &imports, is_exported);
        }
    }

    /// Register `name` as a loader when it returns at least one `import()` and
    /// every returned `import()` has a static specifier. A computed specifier
    /// keeps the old path, so the loader abstains as a whole.
    fn register_local_import_loader(
        &mut self,
        name: &str,
        import_exprs: &[&ImportExpression<'_>],
        is_exported: bool,
    ) {
        if import_exprs.is_empty() || self.local_import_loaders.contains_key(name) {
            return;
        }
        let mut imports = Vec::with_capacity(import_exprs.len());
        for import_expr in import_exprs {
            if !all_static_import_branches(&import_expr.source) {
                return;
            }
            let mut sources = Vec::new();
            collect_static_import_specifiers(&import_expr.source, &mut sources);
            if sources.is_empty() {
                return;
            }
            imports.push(LoaderImport {
                span: import_expr.span,
                sources,
            });
        }
        for import in &imports {
            self.handled_import_spans.insert(import.span);
        }
        self.local_import_loaders.insert(
            name.to_string(),
            LocalImportLoader {
                imports,
                references: 0,
                credited_references: 0,
                is_exported,
            },
        );
    }

    /// Give each local loader that has a reference in an unknown shape, no
    /// credited reference, or an export the whole-module credit. The loader
    /// result can reach code that the walk cannot follow, so this credit can
    /// only remove false positives. A loader without a reference and without
    /// an export gets a bare edge: the target stays reachable, but the dead
    /// loader credits no export.
    pub(super) fn finish_local_import_loaders(&mut self) {
        let mut loaders: Vec<(String, LocalImportLoader)> =
            std::mem::take(&mut self.local_import_loaders)
                .into_iter()
                .collect();
        loaders.sort_unstable_by_key(|(_, loader)| loader.imports[0].span.start);
        for (name, loader) in loaders {
            if loader.references == 0 && !loader.is_exported {
                for import in &loader.imports {
                    self.push_dynamic_import_branches(&import.sources, import.span, &[], None);
                }
                continue;
            }
            if loader.is_exported
                || loader.credited_references == 0
                || loader.references > loader.credited_references
            {
                for import in &loader.imports {
                    self.push_dynamic_import_branches(
                        &import.sources,
                        import.span,
                        &[],
                        Some(&name),
                    );
                }
                self.push_whole_object_use(name);
            }
        }
    }

    /// Give each `import()` promise binding with a member read the
    /// whole-module credit. A promise binding without any use credits
    /// nothing, and a binding handed on or awaited is already a whole use.
    pub(super) fn finish_promise_import_bindings(&mut self) {
        let mut names: Vec<String> = std::mem::take(&mut self.promise_import_bindings)
            .into_iter()
            .collect();
        names.sort_unstable();
        for name in names {
            if self
                .member_accesses
                .iter()
                .any(|access| access.object == name)
            {
                self.push_whole_object_use(name);
            }
        }
    }

    /// Whether `expr` is a `next/dynamic(callback, { ssr: false })` call: the
    /// callee is the local binding of the `next/dynamic` default import, and the
    /// second argument is an object literal with a literal `ssr: false` property.
    fn is_next_dynamic_ssr_false_call(&self, expr: &CallExpression<'_>) -> bool {
        let Expression::Identifier(callee) = &expr.callee else {
            return false;
        };
        if self.component_loader_imports.get(callee.name.as_str())
            != Some(&ComponentLoaderImport::NextDynamic)
            || self.component_loader_binding_is_shadowed(&callee.name)
        {
            return false;
        }
        let Some(Argument::ObjectExpression(options)) = expr.arguments.get(1) else {
            return false;
        };
        options.properties.iter().any(|prop| {
            let ObjectPropertyKind::ObjectProperty(prop) = prop else {
                return false;
            };
            prop.key.static_name().is_some_and(|name| name == "ssr")
                && matches!(&prop.value, Expression::BooleanLiteral(lit) if !lit.value)
        })
    }

    /// Record the pattern of each branch of a conditional or logical
    /// `import()` source that has no static specifier, such as `name` in
    /// `import(flag ? './a' : name)`. The static branches give the edges, and a
    /// module URL branch gives its edge to the `import()`.
    pub(super) fn record_dynamic_import_branch_patterns(
        &mut self,
        source: &Expression<'a>,
        span: Span,
    ) {
        match source.get_inner_expression() {
            Expression::ConditionalExpression(cond) => {
                self.record_dynamic_import_branch_patterns(&cond.consequent, span);
                self.record_dynamic_import_branch_patterns(&cond.alternate, span);
            }
            Expression::LogicalExpression(logical) => {
                if logical.operator != LogicalOperator::And {
                    self.record_dynamic_import_branch_patterns(&logical.left, span);
                }
                self.record_dynamic_import_branch_patterns(&logical.right, span);
            }
            Expression::StringLiteral(_) => {}
            Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {}
            Expression::Identifier(ident)
                if self.const_import_specifier(ident.name.as_str()).is_some() => {}
            branch if cache_busted_path(branch).is_some() => {}
            branch => match self.module_url(branch) {
                Some((path, url_span)) => self.claim_module_url(path, url_span, span),
                None => self.record_dynamic_import_pattern(branch, span),
            },
        }
    }

    /// Record the pattern of an `import()` source that has no static
    /// specifier: a substitution template or a `'./x/' + y` concatenation.
    /// Any other source can name any module, so it marks the module. A data
    /// file cannot hold a function.
    pub(super) fn record_dynamic_import_pattern(&mut self, source: &Expression<'a>, span: Span) {
        self.record_import_of_module_path(source);
        match source.get_inner_expression() {
            Expression::TemplateLiteral(tpl)
                if !tpl.quasis.is_empty() && !tpl.expressions.is_empty() =>
            {
                if !self.record_dynamic_import_template_pattern(tpl, span)
                    && !loads_data_file(source)
                {
                    self.mark_opaque_module_load(span);
                }
            }
            Expression::BinaryExpression(bin) if bin.operator == BinaryOperator::Addition => {
                if let Some((prefix, suffix)) = extract_concat_parts(bin)
                    && (prefix.starts_with("./")
                        || prefix.starts_with("../")
                        || prefix.starts_with('#'))
                {
                    let is_package_import = prefix.starts_with('#');
                    self.dynamic_import_patterns.push(DynamicImportPattern {
                        prefix,
                        suffix,
                        span,
                        mechanism: ModuleLoadMechanism::EsModule,
                        excludes: Vec::new(),
                        imported_name: ImportedName::Namespace,
                        any_name: false,
                    });
                    if is_package_import {
                        self.mark_opaque_module_load(span);
                    }
                } else if !loads_data_file(source) {
                    self.mark_opaque_module_load(span);
                }
            }
            _ => {
                self.record_joined_import_pattern(source, span);
                self.mark_opaque_module_load(span);
            }
        }
    }

    /// Record a dynamic-import glob pattern from an interpolated template
    /// literal (`import(\`./views/${name}.js\`)` or `import(\`#locales/${lang}.js\`)`):
    /// a relative-prefixed or `#`-prefixed quasi becomes a `DynamicImportPattern`;
    /// multiple interpolations widen the prefix with a recursive `**/` segment.
    /// `#`-prefixed templates also mark an opaque module load so analyses that
    /// rely on complete static call graphs abstain. Returns `false` when the
    /// first quasi is neither relative nor `#`-prefixed.
    fn record_dynamic_import_template_pattern(
        &mut self,
        tpl: &TemplateLiteral<'a>,
        span: Span,
    ) -> bool {
        let first_quasi = escape_glob_literal(&tpl.quasis[0].value.raw);
        let is_package_import = first_quasi.starts_with('#');
        if !(first_quasi.starts_with("./") || first_quasi.starts_with("../") || is_package_import) {
            return false;
        }
        let prefix = if tpl.expressions.len() > 1 {
            format!("{first_quasi}**/")
        } else {
            first_quasi
        };
        let suffix = if tpl.quasis.len() > 1 {
            let last = &tpl.quasis[tpl.quasis.len() - 1];
            let s = escape_glob_literal(&last.value.raw);
            if s.is_empty() { None } else { Some(s) }
        } else {
            None
        };
        self.dynamic_import_patterns.push(DynamicImportPattern {
            prefix,
            suffix,
            span,
            mechanism: ModuleLoadMechanism::EsModule,
            excludes: Vec::new(),
            imported_name: ImportedName::Namespace,
            any_name: false,
        });
        if is_package_import {
            self.mark_opaque_module_load(span);
        }
        true
    }
}

/// The file extensions of data that a load returns as a value with no
/// function, such as a JSON document or a style sheet.
const DATA_EXTENSIONS: &[&str] = &[
    ".json", ".css", ".scss", ".sass", ".less", ".svg", ".png", ".jpg", ".jpeg", ".gif", ".webp",
    ".txt", ".md", ".yaml", ".yml", ".html",
];

/// Whether a template or concatenation source ends in a data extension, as
/// in `` `@/locales/${lang}.json` ``. A `#` prefix names a package `imports`
/// map, which can map the specifier to a module of another extension.
pub(super) fn loads_data_file(source: &Expression<'_>) -> bool {
    let (prefix, suffix) = match source.get_inner_expression() {
        Expression::TemplateLiteral(tpl) if !tpl.expressions.is_empty() => {
            let (Some(first), Some(last)) = (tpl.quasis.first(), tpl.quasis.last()) else {
                return false;
            };
            (first.value.raw.to_string(), last.value.raw.to_string())
        }
        Expression::BinaryExpression(bin) if bin.operator == BinaryOperator::Addition => {
            let Expression::StringLiteral(last) = bin.right.get_inner_expression() else {
                return false;
            };
            let mut left = &bin.left;
            while let Expression::BinaryExpression(inner) = left.get_inner_expression()
                && inner.operator == BinaryOperator::Addition
            {
                left = &inner.left;
            }
            let prefix = match left.get_inner_expression() {
                Expression::StringLiteral(first) => first.value.text().into_owned(),
                _ => String::new(),
            };
            (prefix, last.value.text().into_owned())
        }
        _ => return false,
    };
    // A bundler query such as `?raw` or `?url` keeps the file a data file.
    let path = suffix
        .split_once('?')
        .map_or(suffix.as_str(), |(path, _)| path);
    let path = path.to_ascii_lowercase();
    !prefix.starts_with('#') && DATA_EXTENSIONS.iter().any(|ext| path.ends_with(ext))
}

/// Where Vite starts an `import.meta.glob` entry.
#[derive(PartialEq, Eq)]
enum GlobStart<'a> {
    /// `./` and `../`: this number of directories above the importing file.
    Importer(usize),
    /// `/`: the root of the Vite project.
    ProjectRoot,
    /// The first segment of a path alias, such as `@` or `~`.
    Alias(&'a str),
}

/// The start of an entry without its `!`. Returns `None` for a `**` entry and
/// for an entry that names no directory before its first glob character.
fn glob_start(glob: &str) -> Option<GlobStart<'_>> {
    if glob.starts_with("./") || glob.starts_with("../") {
        return Some(GlobStart::Importer(0));
    }
    let (first, _) = glob.split_once('/')?;
    if first.is_empty() {
        return Some(GlobStart::ProjectRoot);
    }
    (!has_glob_character(first)).then_some(GlobStart::Alias(first))
}

fn has_glob_character(segment: &str) -> bool {
    segment.contains(['*', '?', '[', '{', '('])
}

/// The exclude globs of an `import.meta.glob` array: each negative entry
/// without its `!`. An entry starts at the same places as a positive entry.
///
/// Vite matches a `**` entry relative to the common base directory of the
/// positive entries, not relative to the importing file. Each `**` exclude
/// therefore starts at that base. When the base is not known, the `**`
/// entries give no exclude.
fn import_meta_glob_excludes(entries: &[&str]) -> Vec<String> {
    let double_star_base = common_glob_base(entries);
    entries
        .iter()
        .filter_map(|entry| entry.strip_prefix('!'))
        .filter_map(|glob| {
            if glob_start(glob).is_some() {
                return Some(glob.to_string());
            }
            if !glob.starts_with("**") {
                return None;
            }
            double_star_base
                .as_deref()
                .map(|base| format!("{base}{glob}"))
        })
        .collect()
}

/// The common base directory of the positive `import.meta.glob` entries: `""`
/// for the importing directory, or a path with a final `/`, such as
/// `./pages/`, `../lib/`, `/` or `@/pages/`. This follows `getCommonBase` of
/// Vite.
///
/// Returns `None` when the base is not known from the entries alone: an entry
/// with a backslash escape, or entries that do not have the same start.
fn common_glob_base(entries: &[&str]) -> Option<String> {
    let mut bases = entries
        .iter()
        .filter(|entry| !entry.starts_with('!'))
        .map(|entry| literal_glob_base(entry));
    let (start, mut common) = bases.next()??;
    for base in bases {
        let (base_start, segments) = base?;
        if base_start != start {
            return None;
        }
        let shared = common
            .iter()
            .zip(&segments)
            .take_while(|(left, right)| left == right)
            .count();
        common.truncate(shared);
    }
    let mut parts = match start {
        GlobStart::Importer(0) if common.is_empty() => return Some(String::new()),
        GlobStart::Importer(0) => vec!["."],
        GlobStart::Importer(ups) => vec![".."; ups],
        GlobStart::ProjectRoot => vec![""],
        GlobStart::Alias(name) => vec![name],
    };
    parts.extend(common);
    parts.push("");
    Some(parts.join("/"))
}

/// The literal base directory of one glob, as its start and the directory
/// names after it. The base ends before the first segment with a glob
/// character. Like Vite, the base drops a last segment that has a `.`,
/// because such a segment usually names a file.
fn literal_glob_base(glob: &str) -> Option<(GlobStart<'_>, Vec<&str>)> {
    let mut start = glob_start(glob).filter(|_| !glob.contains('\\'))?;
    let mut segments: Vec<&str> = Vec::new();
    let literal = glob
        .split('/')
        .skip(usize::from(matches!(start, GlobStart::Alias(_))))
        .take_while(|segment| !has_glob_character(segment));
    for segment in literal {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    let GlobStart::Importer(ups) = &mut start else {
                        return None;
                    };
                    *ups += 1;
                }
            }
            name => segments.push(name),
        }
    }
    if segments.last().is_some_and(|name| name.contains('.')) {
        segments.pop();
    }
    Some((start, segments))
}

/// Whether an `import.meta.glob` options argument sets `eager: true`, which
/// makes Vite import every match before the importing module runs.
fn is_eager_glob_options(argument: &Argument<'_>) -> bool {
    let Argument::ObjectExpression(options) = argument else {
        return false;
    };
    options.properties.iter().any(|property| {
        matches!(
            property,
            ObjectPropertyKind::ObjectProperty(property)
                if property.key.static_name().is_some_and(|name| name == "eager")
                    && matches!(&property.value, Expression::BooleanLiteral(value) if value.value)
        )
    })
}

/// The Vite query parameters that make `import.meta.glob` load each match as
/// a string (`raw`) or a URL (`url`) instead of as a module. Vite applies
/// `inline` only to CSS, asset files and workers, so a script match with
/// `?inline` still loads as a module.
const ASSET_GLOB_QUERY_PARAMS: [&str; 2] = ["raw", "url"];

/// The values of the legacy `as` option that load each match as a string or
/// a URL.
const ASSET_GLOB_AS_VALUES: [&str; 2] = ["raw", "url"];

/// The value of the `import` option that selects the whole module.
const GLOB_IMPORT_NAMESPACE: &str = "*";

/// What each match of an `import.meta.glob` call gives the importer, read from
/// the options argument.
///
/// A raw or url query (or the legacy `as: 'raw'` or `as: 'url'`)
/// reads each match as text or a URL, so no export of a match is used. The
/// `import` option selects one export. Every other shape keeps the whole
/// module: no options, an options value that is not an object literal, a
/// spread, an option value that is not a string literal, and a query that
/// fallow does not know (a plugin can turn it into a module).
fn glob_options_imported_name(options: Option<&Argument<'_>>) -> ImportedName {
    let Some(Argument::ObjectExpression(options)) = options else {
        return ImportedName::Namespace;
    };
    let mut query = None;
    let mut as_value = None;
    let mut import = None;
    for property in &options.properties {
        let ObjectPropertyKind::ObjectProperty(property) = property else {
            return ImportedName::Namespace;
        };
        let Some(key) = property.key.static_name() else {
            continue;
        };
        let slot = match &*key.text() {
            "query" => &mut query,
            "as" => &mut as_value,
            "import" => &mut import,
            _ => continue,
        };
        let Expression::StringLiteral(value) = &property.value else {
            return ImportedName::Namespace;
        };
        *slot = Some(value.value.text().into_owned());
    }
    if let Some(query) = query {
        return if is_asset_glob_query(&query) {
            ImportedName::SideEffect
        } else {
            ImportedName::Namespace
        };
    }
    if as_value.is_some_and(|value| ASSET_GLOB_AS_VALUES.contains(&value.as_str())) {
        return ImportedName::SideEffect;
    }
    match import.as_deref() {
        None | Some(GLOB_IMPORT_NAMESPACE) => ImportedName::Namespace,
        Some("default") => ImportedName::Default,
        Some(name) => ImportedName::Named(name.to_owned()),
    }
}

/// Whether an `import.meta.glob` query, such as `?raw` or `?url&inline`, has
/// a parameter that loads each match as a string or a URL.
fn is_asset_glob_query(query: &str) -> bool {
    query
        .trim_start_matches('?')
        .split('&')
        .any(|param| ASSET_GLOB_QUERY_PARAMS.contains(&param))
}

/// The receiver of `receiver.then(() => ...)` when the first callback is an
/// arrow function without parameters. An arrow has no own `arguments`, so it
/// cannot read the resolved value.
fn parameterless_then_object<'a, 'b>(call: &'b CallExpression<'a>) -> Option<&'b Expression<'a>> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    if member.property.name != "then" {
        return None;
    }
    let Some(Argument::ArrowFunctionExpression(arrow)) = call.arguments.first() else {
        return None;
    };
    (arrow.params.items.is_empty() && arrow.params.rest.is_none()).then_some(&member.object)
}
