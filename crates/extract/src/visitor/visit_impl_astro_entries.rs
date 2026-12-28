//! Module entrypoints that an Astro integration registers (issue #7218).
//!
//! An integration hook passes a module path to a function such as
//! `injectRoute({ pattern, entrypoint })`. Astro loads that module and reads
//! a fixed set of its exports, but no module imports it. The extractor
//! records each entrypoint as a speculative import of those exports. So the
//! exports are in use while the integration is reachable, any other export of
//! the module stays reportable, and a missing target gives no finding.
//!
//! Astro resolves a string first as a package path from the project root, and
//! then as a path relative to the project root. The second form becomes a
//! root-relative `/<path>` specifier, so
//! `crates/graph/src/resolve/root_relative.rs` probes the nearest package
//! directory, the analysis root and the directory of the source file.

use std::borrow::Cow;
use std::path::Path;

use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};

use fallow_types::extract::ImportLoadKind;

use crate::DynamicImportInfo;
use crate::astro::{ENDPOINT_EXPORTS, PAGE_EXPORTS};
use crate::js_text::JsText;

use super::super::super::{ModuleInfoExtractor, VisitorFlags};
use super::super::visit_helpers::new_url_import_source;
use super::super::visit_package_resolution::package_from_resolution_specifier;
use super::visit_esbuild_entries::object_option_expr;
use super::visit_vite_config::static_string_expr;

/// Maximum nesting depth of conditional and logical entrypoint expressions.
const MAX_ENTRYPOINT_DEPTH: usize = 8;

/// The hooks that receive the integration functions.
const INTEGRATION_HOOKS: &[&str] = &["astro:config:setup", "astro:config:done"];

/// The exports that Astro reads from a registered module.
#[derive(Clone, Copy)]
enum EntrypointExports {
    /// The exports of a page for an `.astro` file, else of an endpoint.
    Route,
    /// This name only.
    Named(&'static str),
    /// The exports that the adapter options select.
    Adapter,
}

/// Each integration function with the option that holds a module path.
const ENTRYPOINT_OPTIONS: &[(&str, &str, EntrypointExports)] = &[
    ("injectRoute", "entrypoint", EntrypointExports::Route),
    (
        "addMiddleware",
        "entrypoint",
        EntrypointExports::Named("onRequest"),
    ),
    (
        "addClientDirective",
        "entrypoint",
        EntrypointExports::Named("default"),
    ),
    (
        "addDevToolbarApp",
        "entrypoint",
        EntrypointExports::Named("default"),
    ),
    (
        "addRenderer",
        "clientEntrypoint",
        EntrypointExports::Named("default"),
    ),
    (
        "addRenderer",
        "serverEntrypoint",
        EntrypointExports::Named("default"),
    ),
    ("setAdapter", "serverEntrypoint", EntrypointExports::Adapter),
    (
        "setAdapter",
        "previewEntrypoint",
        EntrypointExports::Named("default"),
    ),
];

/// The deprecated spelling of `entrypoint`, which only `injectRoute` reads.
const DEPRECATED_ENTRYPOINT: &str = "entryPoint";

/// The exports of a server entrypoint that Astro calls itself. Without a
/// `createExports` function, the names in the `exports` option select exports
/// of the module.
const ADAPTER_HOOKS: &[&str] = &["createExports", "start", "default"];

/// A module path that an entrypoint option can hold.
struct Entrypoint {
    source: String,
    span: Span,
    /// Whether a missing target gives no finding.
    is_speculative: bool,
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// The exports that Astro reads from the route module `source`.
fn route_exports(source: &str) -> Vec<String> {
    match Path::new(source)
        .extension()
        .and_then(|extension| extension.to_str())
    {
        Some("astro") => owned(PAGE_EXPORTS),
        // A package path without an extension can name either kind.
        None => owned(&[PAGE_EXPORTS, ENDPOINT_EXPORTS].concat()),
        Some(_) => owned(ENDPOINT_EXPORTS),
    }
}

/// The exports that the host reads from a server entrypoint, or `None` for
/// every export. With `entrypointResolution: "auto"`, the module is the
/// server bundle entry, so the host can read each export.
fn adapter_exports(options: &ObjectExpression<'_>) -> Option<Vec<String>> {
    if let Some(resolution) = object_option_expr(options, "entrypointResolution", 0)
        && static_string_expr(resolution).is_none_or(|value| value != "explicit")
    {
        return None;
    }
    let mut names = owned(ADAPTER_HOOKS);
    if let Some(exports) = object_option_expr(options, "exports", 0) {
        let Expression::ArrayExpression(exports) = exports.get_inner_expression() else {
            return None;
        };
        for element in &exports.elements {
            names.push(static_string_expr(element.as_expression()?)?.into_owned());
        }
    }
    Some(names)
}

/// The `new URL(...)` in `new URL(...)`, `.href`, `.pathname` or
/// `fileURLToPath(...)` of it, and whether the value is a filesystem path.
fn url_expression<'a, 'b>(value: &'b Expression<'a>) -> Option<(&'b NewExpression<'a>, bool)> {
    match value.get_inner_expression() {
        Expression::NewExpression(url) => Some((url, false)),
        Expression::StaticMemberExpression(member) => url_expression(&member.object),
        Expression::CallExpression(call) => {
            let argument = call.arguments.first()?.as_expression()?;
            url_expression(argument).map(|(url, _)| (url, true))
        }
        _ => None,
    }
}

/// The name of the called function: `injectRoute(...)` for a destructured
/// hook parameter, or `params.injectRoute(...)`.
fn called_name<'b>(callee: &'b Expression<'_>) -> Option<&'b str> {
    match callee.get_inner_expression() {
        Expression::Identifier(callee) => Some(callee.name.as_str()),
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        _ => None,
    }
}

/// The specifier in `import.meta.resolve("<specifier>")`.
fn import_meta_resolve_target<'a>(value: &'a Expression<'a>) -> Option<Cow<'a, str>> {
    let Expression::CallExpression(call) = value else {
        return None;
    };
    let Expression::StaticMemberExpression(callee) = &call.callee else {
        return None;
    };
    if callee.property.name != "resolve" || !matches!(callee.object, Expression::ImportMeta(_)) {
        return None;
    }
    static_string_expr(call.arguments.first()?.as_expression()?)
}

/// The import specifiers of an entrypoint string. An absolute path and a URL
/// name no project file in a portable way.
fn string_specifiers(raw: &str) -> Vec<String> {
    if raw.is_empty() || raw.starts_with('/') || raw.contains(':') {
        return Vec::new();
    }
    if raw.starts_with('.') {
        let from_root = raw.trim_start_matches("./");
        if from_root.starts_with("..") {
            return Vec::new();
        }
        return vec![format!("/{from_root}")];
    }
    let mut specifiers = vec![raw.to_owned()];
    if !raw.starts_with('@') && (raw.contains('/') || Path::new(raw).extension().is_some()) {
        specifiers.push(format!("/{raw}"));
    }
    specifiers
}

impl ModuleInfoExtractor {
    /// Note that this file has an Astro integration hook.
    pub(in crate::visitor) fn record_astro_hook_key(&mut self, key: &PropertyKey<'_>) {
        if let PropertyKey::StaticStringLiteral(key) | PropertyKey::StringLiteral(key) = key
            && INTEGRATION_HOOKS.contains(&&*key.value.text())
        {
            self.flags = self.flags.with(VisitorFlags::HAS_ASTRO_HOOK);
        }
    }

    /// Whether the call is on an Astro integration function. The name
    /// `injectRoute` is specific to Astro. Other frameworks also use the
    /// other names, so those need a hook or an Astro import in the file.
    fn is_astro_integration_call(&self, name: &str) -> bool {
        name == "injectRoute"
            || self.flags.contains(VisitorFlags::HAS_ASTRO_HOOK)
            || self
                .imports
                .iter()
                .any(|import| import.source == "astro" || import.source.starts_with("astro/"))
    }

    /// Record the modules that an Astro integration function registers.
    pub(super) fn try_record_astro_entrypoints(&mut self, call: &CallExpression<'_>) {
        let Some(name) = called_name(&call.callee) else {
            return;
        };
        let mut options = ENTRYPOINT_OPTIONS
            .iter()
            .filter(|(function, ..)| *function == name)
            .peekable();
        if options.peek().is_none() || !self.is_astro_integration_call(name) {
            return;
        }
        let Some(argument) = call.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        let Expression::ObjectExpression(object) = argument.get_inner_expression() else {
            if name == "addDevToolbarApp" {
                self.record_astro_entrypoint(argument, |_| Some(owned(&["default"])));
            }
            return;
        };
        for (_, option, exports) in options {
            let value = object_option_expr(object, option, 0).or_else(|| {
                (name == "injectRoute")
                    .then(|| object_option_expr(object, DEPRECATED_ENTRYPOINT, 0))
                    .flatten()
            });
            if let Some(value) = value {
                self.record_astro_entrypoint(value, |source| match exports {
                    EntrypointExports::Route => Some(route_exports(source)),
                    EntrypointExports::Named(name) => Some(owned(&[name])),
                    EntrypointExports::Adapter => adapter_exports(object),
                });
            }
        }
    }

    /// Record each module that `value` can name. `exports` gives the names
    /// that Astro reads from a source, or `None` for every export.
    fn record_astro_entrypoint<'e>(
        &mut self,
        value: &'e Expression<'e>,
        exports: impl Fn(&str) -> Option<Vec<String>>,
    ) {
        let mut entrypoints = Vec::new();
        self.collect_astro_entrypoints(value, 0, &mut entrypoints);
        for Entrypoint {
            source,
            span,
            is_speculative,
        } in entrypoints
        {
            let names = exports(&source);
            self.dynamic_imports.push(DynamicImportInfo {
                source,
                span,
                value_escapes: names.is_none(),
                destructured_names: names.unwrap_or_default(),
                destructured_locals: Vec::new(),
                local_name: None,
                is_speculative,
            });
            self.mark_import_load_kind(span, ImportLoadKind::PathReference);
        }
    }

    fn collect_astro_entrypoints<'e>(
        &mut self,
        value: &'e Expression<'e>,
        depth: usize,
        out: &mut Vec<Entrypoint>,
    ) {
        if depth >= MAX_ENTRYPOINT_DEPTH {
            return;
        }
        let value = value.get_inner_expression();
        match value {
            Expression::ConditionalExpression(conditional) => {
                self.collect_astro_entrypoints(&conditional.consequent, depth + 1, out);
                self.collect_astro_entrypoints(&conditional.alternate, depth + 1, out);
                return;
            }
            Expression::LogicalExpression(logical) => {
                self.collect_astro_entrypoints(&logical.left, depth + 1, out);
                self.collect_astro_entrypoints(&logical.right, depth + 1, out);
                return;
            }
            _ => {}
        }
        // The child visit records a join with its own load kind at the start of
        // the value. The empty span keeps the two kinds apart.
        let span = Span::empty(value.span().end);
        if let Some(path) = self
            .module_relative_path(value)
            .or_else(|| self.module_relative_url(value))
        {
            let Some(source) = path.relative_file_specifier() else {
                return;
            };
            let url = url_expression(value).filter(|(url, _)| new_url_import_source(url).is_some());
            let is_speculative = if let Some((url, is_file_path)) = url {
                self.new_url_context.registered_spans.insert(url.span);
                is_file_path || Path::new(&source).extension().is_none()
            } else {
                true
            };
            out.push(Entrypoint {
                source,
                span,
                is_speculative,
            });
            return;
        }
        if let Some(target) = import_meta_resolve_target(value)
            && target.starts_with('.')
        {
            out.push(Entrypoint {
                source: target.into_owned(),
                span,
                is_speculative: true,
            });
            return;
        }
        let bound = match value {
            Expression::Identifier(name) => self
                .const_specifier(name.name.as_str())
                .map(std::borrow::ToOwned::to_owned),
            _ => static_string_expr(value)
                .or_else(|| import_meta_resolve_target(value))
                .map(Cow::into_owned),
        };
        let Some(raw) = bound else {
            return;
        };
        // The resolver drops a speculative import of an installed package, so
        // the package itself needs a credit.
        self.push_package_path_references(
            package_from_resolution_specifier(&raw)
                .into_iter()
                .collect(),
        );
        out.extend(
            string_specifiers(&raw)
                .into_iter()
                .map(|source| Entrypoint {
                    source,
                    span,
                    is_speculative: true,
                }),
        );
    }
}
