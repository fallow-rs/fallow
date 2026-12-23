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

use std::path::Path;

use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};

use fallow_types::extract::ImportLoadKind;

use crate::DynamicImportInfo;
use crate::astro::{COMPONENT_PAGE_EXPORTS, ENDPOINT_EXPORTS, PAGE_EXPORTS};

use super::super::super::ModuleInfoExtractor;
use super::visit_esbuild_entries::object_option_expr;
use super::visit_vite_config::static_string_expr;

/// Maximum nesting depth of conditional and logical entrypoint expressions.
const MAX_ENTRYPOINT_DEPTH: usize = 8;

/// The exports that Astro reads from a registered module.
#[derive(Clone, Copy)]
enum EntrypointExports {
    /// The exports of a page or an endpoint. The file extension selects them.
    Route,
    /// These names only.
    Named(&'static [&'static str]),
    /// Every export. An adapter names the exports of its server entrypoint.
    All,
}

/// Each integration function with the option that holds a module path.
const ENTRYPOINT_OPTIONS: &[(&str, &str, EntrypointExports)] = &[
    ("injectRoute", "entrypoint", EntrypointExports::Route),
    // The deprecated spelling of `entrypoint`.
    ("injectRoute", "entryPoint", EntrypointExports::Route),
    (
        "addMiddleware",
        "entrypoint",
        EntrypointExports::Named(&["onRequest"]),
    ),
    (
        "addClientDirective",
        "entrypoint",
        EntrypointExports::Named(&["default"]),
    ),
    (
        "addDevToolbarApp",
        "entrypoint",
        EntrypointExports::Named(&["default"]),
    ),
    (
        "addRenderer",
        "clientEntrypoint",
        EntrypointExports::Named(&["default"]),
    ),
    (
        "addRenderer",
        "serverEntrypoint",
        EntrypointExports::Named(&["default"]),
    ),
    ("setAdapter", "serverEntrypoint", EntrypointExports::All),
    (
        "setAdapter",
        "previewEntrypoint",
        EntrypointExports::Named(&["default"]),
    ),
];

impl EntrypointExports {
    /// The export names that Astro reads from `source`, or `None` for every
    /// export.
    fn names(self, source: &str) -> Option<Vec<String>> {
        let groups: &[&[&str]] = match self {
            Self::All => return None,
            Self::Named(names) => &[names],
            Self::Route => match Path::new(source)
                .extension()
                .and_then(|extension| extension.to_str())
            {
                Some("astro" | "md" | "mdx") => &[PAGE_EXPORTS],
                Some("tsx" | "jsx") => &[COMPONENT_PAGE_EXPORTS],
                Some("ts" | "js" | "mts" | "mjs" | "cts" | "cjs") => &[ENDPOINT_EXPORTS],
                // A package path without an extension can name any of them.
                _ => &[COMPONENT_PAGE_EXPORTS, ENDPOINT_EXPORTS],
            },
        };
        Some(groups.concat().into_iter().map(String::from).collect())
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

/// The import specifiers of an entrypoint string. An absolute path and a URL
/// name no project file in a portable way.
fn string_specifiers(raw: &str) -> Vec<String> {
    if raw.is_empty() || raw.starts_with('/') || raw.contains(':') {
        return Vec::new();
    }
    let from_root = raw.trim_start_matches("./");
    if raw.starts_with('.') {
        if from_root.starts_with("..") {
            return Vec::new();
        }
        return vec![format!("/{from_root}")];
    }
    let mut specifiers = vec![raw.to_owned()];
    if raw.contains('/') && !raw.starts_with('@') {
        specifiers.push(format!("/{raw}"));
    }
    specifiers
}

impl ModuleInfoExtractor {
    /// Record the modules that an Astro integration function registers.
    pub(super) fn try_record_astro_entrypoints(&mut self, call: &CallExpression<'_>) {
        let Some(name) = called_name(&call.callee) else {
            return;
        };
        let mut options = ENTRYPOINT_OPTIONS
            .iter()
            .filter(|(function, ..)| *function == name)
            .peekable();
        if options.peek().is_none() {
            return;
        }
        let Some(Expression::ObjectExpression(object)) = call
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .map(Expression::get_inner_expression)
        else {
            return;
        };
        for (_, option, exports) in options {
            let Some(value) = object_option_expr(object, option, 0) else {
                continue;
            };
            let mut sources = Vec::new();
            self.collect_astro_entrypoints(value, 0, &mut sources);
            for (source, span) in sources {
                self.push_astro_entrypoint(source, span, *exports);
            }
        }
    }

    /// Collect the specifiers that `value` can hold, with their spans.
    fn collect_astro_entrypoints(
        &self,
        value: &Expression<'_>,
        depth: usize,
        out: &mut Vec<(String, Span)>,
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
        // The child visit records a `new URL(...)` or a join with its own load
        // kind at the start of the value. The empty span keeps the kinds apart.
        let span = Span::empty(value.span().end);
        if let Some(path) = self
            .module_relative_path(value)
            .or_else(|| self.module_relative_url(value))
        {
            out.extend(path.relative_file_specifier().map(|source| (source, span)));
            return;
        }
        let bound = match value {
            Expression::Identifier(name) => self.const_specifier(name.name.as_str()),
            _ => None,
        };
        let literal = static_string_expr(value);
        if let Some(raw) = bound.or(literal.as_deref()) {
            out.extend(
                string_specifiers(raw)
                    .into_iter()
                    .map(|source| (source, span)),
            );
        }
    }

    fn push_astro_entrypoint(&mut self, source: String, span: Span, exports: EntrypointExports) {
        let names = exports.names(&source);
        self.dynamic_imports.push(DynamicImportInfo {
            source,
            span,
            value_escapes: names.is_none(),
            destructured_names: names.unwrap_or_default(),
            destructured_locals: Vec::new(),
            local_name: None,
            is_speculative: true,
        });
        self.mark_import_load_kind(span, ImportLoadKind::PathReference);
    }
}
