use oxc_ast::ast::*;

use crate::js_text::JsText;
use crate::{DynamicImportInfo, ImportedName};
use fallow_types::extract::ImportLoadKind;

use super::super::ModuleInfoExtractor;
use super::super::declarations::ModulePathBinding;
use super::{
    NEW_URL_LOADER_EXPORT, collect_pino_config_targets, extract_object_pattern_bindings,
    is_child_process_source, is_meta_url_arg, is_node_path_source, is_node_url_source,
    loader_hook_exports_for_source, local_fork_source, new_url_import_source,
    node_module_register_specifier, normalize_module_file_relative_path, pino_factory_callee_name,
};

#[path = "visit_impl_astro_entries.rs"]
mod visit_astro_entries;
#[path = "visit_impl_babel_core.rs"]
mod visit_babel_core;
#[path = "visit_impl_commands.rs"]
mod visit_commands;
#[path = "visit_impl_esbuild_entries.rs"]
mod visit_esbuild_entries;
#[path = "visit_impl_express.rs"]
mod visit_express;
pub(in crate::visitor) use visit_express::ExpressBinding;
#[path = "visit_impl_kit_resolver.rs"]
mod visit_kit_resolver;
#[path = "visit_impl_log_transports.rs"]
mod visit_log_transports;
pub(in crate::visitor) use visit_log_transports::LogTransportTargets;
#[path = "visit_impl_orpc.rs"]
mod visit_orpc;
#[path = "visit_impl_path_references.rs"]
mod visit_path_references;
#[path = "visit_impl_vite_config.rs"]
mod visit_vite_config;

pub(in crate::visitor) use visit_babel_core::BabelCoreBindingKind;
pub(in crate::visitor) use visit_esbuild_entries::EsbuildBindingKind;
pub(in crate::visitor) use visit_kit_resolver::{KitResolverArgumentUse, KitResolverBindingKind};
pub(in crate::visitor) use visit_orpc::{OrpcBindingKind, top_level_orpc_expression_kind};
pub(in crate::visitor) use visit_vite_config::{ScopedApiBinding, ViteBindingKind};

/// Incremental cache of whether the current module imports or requires
/// Node runtime APIs (pino, `node:module`, `child_process`, or command runners).
#[derive(Default)]
pub(in crate::visitor) struct NodeRuntimeBindingCache {
    imports_scanned: usize,
    requires_scanned: usize,
    has_command_api: bool,
    program_forwarders: Vec<String>,
    has_pino_factory: bool,
    has_node_module_register: bool,
}

/// The CommonJS globals that name a path of the current module.
const MODULE_PATH_GLOBALS: &[&str] = &["__filename", "__dirname"];

impl ModuleInfoExtractor {
    /// Update cached Node runtime import flags for any newly appended
    /// `imports` or `require_calls` entries.
    fn sync_node_runtime_binding_cache(&mut self) {
        if self.node_runtime_cache.imports_scanned == self.imports.len()
            && self.node_runtime_cache.requires_scanned == self.require_calls.len()
        {
            return;
        }
        if self.node_runtime_cache.imports_scanned > self.imports.len()
            || self.node_runtime_cache.requires_scanned > self.require_calls.len()
        {
            self.node_runtime_cache = NodeRuntimeBindingCache::default();
        }
        for import in &self.imports[self.node_runtime_cache.imports_scanned..] {
            let source = import.source.as_str();
            if source == super::PINO_PACKAGE && !import.is_type_only {
                self.node_runtime_cache.has_pino_factory = true;
            }
            if matches!(source, "node:module" | "module") {
                self.node_runtime_cache.has_node_module_register = true;
            }
            if !import.is_type_only
                && (is_child_process_source(source) || matches!(source, "execa" | "zx" | "bun"))
            {
                self.node_runtime_cache.has_command_api = true;
            }
        }
        for require in &self.require_calls[self.node_runtime_cache.requires_scanned..] {
            let source = require.source.as_str();
            if source == super::PINO_PACKAGE {
                self.node_runtime_cache.has_pino_factory = true;
            }
            if is_child_process_source(source) || matches!(source, "execa" | "zx" | "bun") {
                self.node_runtime_cache.has_command_api = true;
            }
        }
        self.node_runtime_cache.imports_scanned = self.imports.len();
        self.node_runtime_cache.requires_scanned = self.require_calls.len();
    }

    /// Record the facts of a Node runtime call: pino transports, `register`
    /// loaders, `child_process.fork` targets, process commands and paths
    /// below the module directory.
    pub(super) fn record_node_runtime_call(&mut self, expr: &CallExpression<'_>) {
        self.sync_node_runtime_binding_cache();
        self.try_record_pino_transport_targets(expr);
        self.try_record_node_module_register(expr);
        self.try_record_child_process_fork(expr);
        self.try_record_vite_config_file(expr);
        self.try_record_babel_core_plugins(expr);
        self.try_record_esbuild_entry_points(expr);
        self.try_record_astro_entrypoints(expr);
        self.try_record_command_call(expr);
        self.try_record_express_packages(expr);
        self.try_record_require_of_module_path(expr);
        self.try_record_kit_resolver_reference(expr);
        self.try_record_file_read_of_module_path(expr);
        self.try_record_module_path_reference(expr);
        self.try_record_process_script_arguments(expr);
    }

    fn is_pino_factory_binding(&self, local_name: &str) -> bool {
        let imported = self.imports_for_local(local_name).any(|import| {
            import.source == super::PINO_PACKAGE
                && !import.is_type_only
                && match import.imported_name() {
                    ImportedName::Default => true,
                    ImportedName::Named(name) => name == super::PINO_FACTORY_EXPORT,
                    ImportedName::Namespace | ImportedName::SideEffect => false,
                }
        });
        let required = self.require_calls.iter().any(|require| {
            require.source == super::PINO_PACKAGE
                && require.local_name.as_deref() == Some(local_name)
                && require.destructured_names.is_empty()
        });
        (imported || required) && !self.nested_scope_shadows(local_name)
    }

    fn try_record_pino_transport_targets(&mut self, expr: &CallExpression<'_>) {
        if !self.node_runtime_cache.has_pino_factory || expr.arguments.is_empty() {
            return;
        }
        let Some(local_name) = pino_factory_callee_name(&expr.callee) else {
            return;
        };
        if !self.is_pino_factory_binding(&local_name) {
            return;
        }

        let Some(config) = expr.arguments.first().and_then(Argument::as_expression) else {
            return;
        };

        let mut targets = Vec::new();
        collect_pino_config_targets(config, &mut targets);
        for source in targets.into_iter().filter(|source| !source.is_empty()) {
            self.dynamic_imports.push(DynamicImportInfo {
                source,
                span: expr.span,
                destructured_names: Vec::new(),
                destructured_locals: Vec::new(),
                local_name: None,
                is_speculative: false,
                value_escapes: false,
            });
            self.mark_import_load_kind(expr.span, ImportLoadKind::OutOfThread);
        }
    }

    /// Narrow each `new URL()` edge to a registered loader hook module, so
    /// the `register()` edge credits only the hook exports. The URL is often
    /// bound to a local before the `register()` call, so this runs after the
    /// walk of the program.
    pub(super) fn finish_register_loader_new_urls(&mut self) {
        if self.new_url_context.register_loader_sources.is_empty() {
            return;
        }
        for import in &mut self.dynamic_imports {
            if import.destructured_names == [NEW_URL_LOADER_EXPORT]
                && self
                    .new_url_context
                    .register_loader_sources
                    .contains(&import.source)
            {
                import.destructured_names.clear();
            }
        }
    }

    /// Record `register('loader', ...)` from `node:module` as a dynamic import.
    fn try_record_node_module_register(&mut self, expr: &CallExpression<'_>) {
        if !self.node_runtime_cache.has_node_module_register || expr.arguments.is_empty() {
            return;
        }
        let register_match = match &expr.callee {
            Expression::Identifier(ident) => {
                self.is_node_module_register(ident.name.as_str(), false)
            }
            Expression::StaticMemberExpression(member) => {
                member.property.name == "register"
                    && matches!(&member.object, Expression::Identifier(obj)
                        if self.is_node_module_register(obj.name.as_str(), true))
            }
            _ => false,
        };
        if !register_match {
            return;
        }

        let sources = self.node_module_register_sources(expr);
        for source in sources.into_iter().filter(|source| !source.is_empty()) {
            let destructured_names = loader_hook_exports_for_source(&source);
            if !destructured_names.is_empty() {
                self.new_url_context
                    .register_loader_sources
                    .insert(source.clone());
            }
            self.dynamic_imports.push(DynamicImportInfo {
                source,
                span: expr.span,
                destructured_names,
                destructured_locals: Vec::new(),
                local_name: None,
                is_speculative: false,
                value_escapes: false,
            });
            self.mark_import_load_kind(expr.span, ImportLoadKind::OutOfThread);
        }
    }

    fn node_module_register_sources(&self, call: &CallExpression<'_>) -> Vec<String> {
        if let Some(source) = node_module_register_specifier(call) {
            return vec![source];
        }

        let Some(first_arg) = call.arguments.first() else {
            return Vec::new();
        };
        first_arg
            .as_expression()
            .map_or_default(|expr| self.node_module_register_sources_from_expression(expr))
    }

    pub(super) fn node_module_register_sources_from_expression(
        &self,
        expr: &Expression<'_>,
    ) -> Vec<String> {
        match expr {
            Expression::Identifier(ident) => {
                self.node_module_register_url_binding(ident.name.as_str())
            }
            Expression::NewExpression(new_expr) => {
                new_url_import_source(new_expr).into_iter().collect()
            }
            Expression::ConditionalExpression(conditional) => {
                let mut sources =
                    self.node_module_register_sources_from_expression(&conditional.consequent);
                sources.extend(
                    self.node_module_register_sources_from_expression(&conditional.alternate),
                );
                sources.sort();
                sources.dedup();
                sources
            }
            Expression::ParenthesizedExpression(paren) => {
                self.node_module_register_sources_from_expression(&paren.expression)
            }
            Expression::TSAsExpression(ts_as) => {
                self.node_module_register_sources_from_expression(&ts_as.expression)
            }
            Expression::TSSatisfiesExpression(ts_sat) => {
                self.node_module_register_sources_from_expression(&ts_sat.expression)
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn record_child_process_require_binding(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        source: &str,
    ) {
        if !self.is_module_scope() {
            return;
        }

        match &declarator.id {
            BindingPattern::BindingIdentifier(id) if is_child_process_source(source) => {
                self.child_process_namespace_bindings
                    .insert(id.name.to_string());
            }
            BindingPattern::ObjectPattern(obj_pat) if is_child_process_source(source) => {
                for (local_name, source_name) in extract_object_pattern_bindings(obj_pat) {
                    if source_name == "fork" {
                        self.child_process_fork_bindings.insert(local_name);
                    }
                }
            }
            BindingPattern::BindingIdentifier(id) if is_node_path_source(source) => {
                self.node_path_namespace_bindings
                    .insert(id.name.to_string());
            }
            BindingPattern::ObjectPattern(obj_pat) if is_node_url_source(source) => {
                for (local_name, source_name) in extract_object_pattern_bindings(obj_pat) {
                    if source_name == "fileURLToPath" {
                        self.node_url_file_url_to_path_bindings.insert(local_name);
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn record_current_module_file_path_binding(
        &mut self,
        name: &str,
        expr: &Expression<'_>,
    ) {
        self.record_module_relative_path_binding(name, expr);
        if !self.is_module_scope() {
            return;
        }
        let binding = if self.is_current_module_dir_expression(expr) {
            ModulePathBinding::Directory
        } else if self.is_current_module_file_expression(expr) {
            ModulePathBinding::File
        } else if self.is_working_directory(expr) {
            ModulePathBinding::WorkingDirectory
        } else if MODULE_PATH_GLOBALS.contains(&name) {
            ModulePathBinding::Other
        } else {
            return;
        };
        self.current_module_path_bindings
            .insert(name.to_string(), binding);
    }

    /// What `name` holds at the current scope when it names a path of the
    /// current module. The CommonJS globals `__filename` and `__dirname`
    /// count unless an import or a declaration rebinds them.
    fn module_path_binding(&self, name: &str) -> Option<ModulePathBinding> {
        if self.nested_scope_shadows(name) {
            return None;
        }
        if let Some(binding) = self.current_module_path_bindings.get(name) {
            return Some(*binding);
        }
        let binding = match name {
            "__filename" => ModulePathBinding::File,
            "__dirname" => ModulePathBinding::Directory,
            _ => return None,
        };
        let imported = self.has_imported_local(name)
            || self
                .require_calls
                .iter()
                .any(|require| require.local_name.as_deref() == Some(name));
        (!imported).then_some(binding)
    }

    /// Whether `callee` is `fileURLToPath` from `node:url`, called by its
    /// imported name or through the `url` namespace.
    fn is_file_url_to_path_callee(&self, callee: &Expression<'_>) -> bool {
        match callee {
            Expression::Identifier(ident) => {
                self.node_url_file_url_to_path_bindings
                    .contains(ident.name.as_str())
                    && !self.nested_scope_shadows(ident.name.as_str())
            }
            Expression::StaticMemberExpression(member) => {
                member.property.name == "fileURLToPath"
                    && matches!(&member.object, Expression::Identifier(obj)
                        if self.node_url_file_url_to_path_bindings.contains(obj.name.as_str())
                            && !self.nested_scope_shadows(obj.name.as_str()))
            }
            _ => false,
        }
    }

    /// Whether `callee` is one of the `names` functions of the `node:path`
    /// namespace, such as `path.join`.
    fn is_node_path_call(&self, callee: &Expression<'_>, names: &[&str]) -> bool {
        let Expression::StaticMemberExpression(member) = callee else {
            return false;
        };
        names.contains(&member.property.name.as_str())
            && matches!(&member.object, Expression::Identifier(object)
                if self.node_path_namespace_bindings.contains(object.name.as_str())
                    && !self.nested_scope_shadows(object.name.as_str()))
    }

    /// Whether `callee` is a named import from `node:path` of one of the
    /// `names` functions.
    fn is_imported_node_path_function(&self, callee: &Expression<'_>, names: &[&str]) -> bool {
        let Expression::Identifier(ident) = callee else {
            return false;
        };
        let local = ident.name.as_str();
        !self.nested_scope_shadows(local)
            && self.imports_for_local(local).any(|import| {
                is_node_path_source(&import.source)
                    && matches!(import.imported_name(), ImportedName::Named(name) if names.contains(&name))
            })
    }

    /// Whether `expr` is the file path of the current module: `__filename`,
    /// `import.meta.filename`, `import.meta.path`,
    /// `fileURLToPath(import.meta.url)`, or a binding of one of them.
    fn is_current_module_file_expression(&self, expr: &Expression<'_>) -> bool {
        match expr {
            Expression::Identifier(ident) => {
                self.module_path_binding(ident.name.as_str()) == Some(ModulePathBinding::File)
            }
            Expression::StaticMemberExpression(member) => {
                matches!(member.property.name.as_str(), "filename" | "path")
                    && matches!(&member.object, Expression::ImportMeta(_))
            }
            Expression::CallExpression(call) => {
                self.is_file_url_to_path_callee(&call.callee)
                    && call.arguments.first().is_some_and(is_meta_url_arg)
            }
            Expression::ParenthesizedExpression(paren) => {
                self.is_current_module_file_expression(&paren.expression)
            }
            _ => false,
        }
    }

    fn is_working_directory(&self, expr: &Expression<'_>) -> bool {
        match expr.get_inner_expression() {
            Expression::CallExpression(call) => self.is_process_cwd_call(call),
            Expression::Identifier(id) => {
                self.module_path_binding(id.name.as_str())
                    == Some(ModulePathBinding::WorkingDirectory)
            }
            _ => false,
        }
    }

    /// Whether `expr` is the directory of the current module: `__dirname`,
    /// `import.meta.dirname`, `import.meta.dir`, `path.dirname(<current module file>)`,
    /// `path.join(<current module directory>)`, or a binding of one of them.
    fn is_current_module_dir_expression(&self, expr: &Expression<'_>) -> bool {
        match expr {
            Expression::Identifier(ident) => {
                self.module_path_binding(ident.name.as_str()) == Some(ModulePathBinding::Directory)
            }
            Expression::StaticMemberExpression(member) => {
                matches!(member.property.name.as_str(), "dirname" | "dir")
                    && matches!(&member.object, Expression::ImportMeta(_))
            }
            Expression::CallExpression(call) => {
                let [argument] = call.arguments.as_slice() else {
                    return false;
                };
                let Some(argument) = argument.as_expression() else {
                    return false;
                };
                let calls = |names: &[&str]| {
                    self.is_node_path_call(&call.callee, names)
                        || self.is_imported_node_path_function(&call.callee, names)
                };
                (calls(&["dirname"]) && self.is_current_module_file_expression(argument))
                    || (calls(&["join", "resolve"])
                        && self.is_current_module_dir_expression(argument))
            }
            Expression::ParenthesizedExpression(paren) => {
                self.is_current_module_dir_expression(&paren.expression)
            }
            _ => false,
        }
    }

    pub(super) fn record_child_process_fork_target_binding(
        &mut self,
        name: &str,
        expr: &Expression<'_>,
    ) {
        if !self.is_module_scope() {
            return;
        }
        let sources = self.child_process_fork_sources_from_expression(expr);
        if !sources.is_empty() {
            self.child_process_fork_target_bindings
                .insert(name.to_string(), sources);
        }
    }

    fn child_process_fork_sources_from_expression(&self, expr: &Expression<'_>) -> Vec<String> {
        match expr {
            Expression::StringLiteral(lit) => local_fork_source(&lit.value.text())
                .into_iter()
                .collect::<Vec<_>>(),
            Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => tpl
                .quasis
                .first()
                .and_then(|quasi| local_fork_source(&quasi.value.raw))
                .into_iter()
                .collect(),
            Expression::Identifier(ident) => self
                .child_process_fork_target_bindings
                .get(ident.name.as_str())
                .filter(|_| !self.nested_scope_shadows(ident.name.as_str()))
                .cloned()
                .unwrap_or_default(),
            Expression::NewExpression(new_expr) => new_url_import_source(new_expr)
                .and_then(|source| local_fork_source(&source))
                .into_iter()
                .collect(),
            Expression::CallExpression(call) => self.child_process_fork_sources_from_call(call),
            Expression::ParenthesizedExpression(paren) => {
                self.child_process_fork_sources_from_expression(&paren.expression)
            }
            Expression::TSAsExpression(ts_as) => {
                self.child_process_fork_sources_from_expression(&ts_as.expression)
            }
            Expression::TSSatisfiesExpression(ts_sat) => {
                self.child_process_fork_sources_from_expression(&ts_sat.expression)
            }
            _ => Vec::new(),
        }
    }

    fn child_process_fork_sources_from_call(&self, call: &CallExpression<'_>) -> Vec<String> {
        if let Some(source) = self.module_dir_join_source(call) {
            return local_fork_source(&source).into_iter().collect();
        }
        if !self.is_node_path_call(&call.callee, &["resolve"]) {
            return Vec::new();
        }
        let Some((base, segments)) = call.arguments.split_first() else {
            return Vec::new();
        };
        if segments.is_empty()
            || !base
                .as_expression()
                .is_some_and(|base| self.is_current_module_file_expression(base))
        {
            return Vec::new();
        }
        let mut combined = String::new();
        for segment in segments {
            let Argument::StringLiteral(lit) = segment else {
                return Vec::new();
            };
            let text = lit.value.text();
            if text.starts_with('/') || text.starts_with('\\') {
                return Vec::new();
            }
            if !combined.is_empty() && !combined.ends_with(['/', '\\']) && !text.is_empty() {
                combined.push('/');
            }
            combined.push_str(&text);
        }
        normalize_module_file_relative_path(&combined)
            .and_then(|source| local_fork_source(&source))
            .into_iter()
            .collect()
    }

    /// Resolve `path.join(<module dir>, 'a', 'b.js')` and the same call of
    /// `path.resolve` to a specifier relative to the current module. Every
    /// segment after the directory must be a relative string literal.
    fn module_dir_join_source(&self, call: &CallExpression<'_>) -> Option<String> {
        if !self.is_node_path_call(&call.callee, &["join", "resolve"]) {
            return None;
        }
        let (base, segments) = call.arguments.split_first()?;
        if !base
            .as_expression()
            .is_some_and(|base| self.is_current_module_dir_expression(base))
        {
            return None;
        }
        let mut parts: Vec<String> = Vec::new();
        let mut parents = 0_usize;
        for segment in segments {
            let Argument::StringLiteral(lit) = segment else {
                return None;
            };
            let text = lit.value.text();
            if text.starts_with('/') {
                return None;
            }
            for part in text.split(['/', '\\']) {
                match part {
                    "" | "." => {}
                    ".." => {
                        if parts.pop().is_none() {
                            parents += 1;
                        }
                    }
                    _ => parts.push(part.to_string()),
                }
            }
        }
        if parts.is_empty() {
            return None;
        }
        let prefix = if parents == 0 {
            "./".to_string()
        } else {
            "../".repeat(parents)
        };
        Some(format!("{prefix}{}", parts.join("/")))
    }

    fn try_record_child_process_fork(&mut self, expr: &CallExpression<'_>) {
        if !self.is_module_or_function_runtime_scope() {
            return;
        }

        let is_fork_call = match &expr.callee {
            Expression::Identifier(ident) => {
                self.child_process_fork_bindings
                    .contains(ident.name.as_str())
                    && !self.nested_scope_shadows(ident.name.as_str())
            }
            Expression::StaticMemberExpression(member) => {
                member.property.name == "fork"
                    && matches!(&member.object, Expression::Identifier(obj)
                        if self.child_process_namespace_bindings.contains(obj.name.as_str())
                            && !self.nested_scope_shadows(obj.name.as_str()))
            }
            _ => false,
        };
        if !is_fork_call {
            return;
        }

        let Some(first_arg) = expr.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        for source in self.child_process_fork_sources_from_expression(first_arg) {
            self.drop_path_reference(&source);
            self.dynamic_imports.push(DynamicImportInfo {
                source,
                span: expr.span,
                destructured_names: Vec::new(),
                destructured_locals: Vec::new(),
                local_name: None,
                is_speculative: false,
                value_escapes: false,
            });
            self.mark_import_load_kind(expr.span, ImportLoadKind::OutOfThread);
        }
    }
}
