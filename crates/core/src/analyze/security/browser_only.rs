//! Code that only the browser runs (issue #5397).
//!
//! A request that the browser sends is not a server-side request, so an
//! `ssrf` candidate there is noise. Two levels decide that code runs only in
//! the browser.
//!
//! A whole file runs only in the browser when:
//!
//! - it has a top-level `"use client"` directive, and it exports no server
//!   function such as `getServerSideProps` or a React Router `loader`;
//! - it imports the `client-only` package;
//! - it is a React Router `.client` module;
//! - it is not an entry point, and each module that imports it is a
//!   browser-only file.
//!
//! In other files, a call site runs only in the browser when it sits in:
//!
//! - the callback of `useEffect`, `useLayoutEffect` or `useInsertionEffect`,
//!   imported from React or Preact. React never runs an effect on the server.
//!   A named callback (`useEffect(load)`) counts through its references;
//! - the value of a JSX `on*` event handler attribute;
//! - a local function that the module does not export, when each reference
//!   to it sits in one of these places. A `useCallback` callback counts as the
//!   function of its binding.
//!
//! Only a `.jsx` or `.tsx` file, or a module that imports React or Preact, is
//! parsed again for its call sites.
//!
//! Known limits, both accepted for precision:
//!
//! - A `"use client"` component also renders on the server, so a request in
//!   its render body is treated as browser code too. Most such requests sit in
//!   effects and event handlers.
//! - An `on*` attribute of a component counts as an event handler, also when
//!   the component calls the prop during render.

use std::cell::RefCell;
use std::path::Path;

use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, CallExpression, Expression, IdentifierReference, JSXAttributeName, JSXAttributeValue,
    Program,
};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::ModuleInfo;

use crate::discover::FileId;
use crate::graph::ModuleGraph;

/// The UTF-8 byte order mark. Extraction measures offsets after it.
const BOM: char = '\u{FEFF}';

/// The React Server Components client-boundary directive.
const USE_CLIENT: &str = "use client";

/// The package that fails the server build when a server module imports it.
const CLIENT_ONLY_PACKAGE: &str = "client-only";

/// The React hooks whose callback runs only in the browser.
const EFFECT_HOOKS: &[&str] = &["useEffect", "useLayoutEffect", "useInsertionEffect"];

/// The React hook whose callback runs when the caller calls its result.
const CALLBACK_HOOK: &str = "useCallback";

/// The packages that export the React hooks.
const REACT_PACKAGES: &[&str] = &["react", "preact", "preact/compat", "preact/hooks"];

/// The exports that make a file server code, also with a `"use client"`
/// directive: the Next.js Pages Router data functions and the server-only
/// exports of a React Router route module.
const SERVER_EXPORTS: &[&str] = &[
    "getServerSideProps",
    "getStaticProps",
    "getStaticPaths",
    "loader",
    "action",
    "middleware",
    "headers",
];

/// The files and call sites that only the browser runs.
pub(super) struct BrowserOnly<'a> {
    graph: &'a ModuleGraph,
    files: FxHashSet<FileId>,
    /// The other files that can have a browser-only call site: JSX files and
    /// the modules that import React or Preact.
    react_files: FxHashSet<FileId>,
    /// For each file that was parsed, the browser-only ranges. `None` when
    /// the file does not parse cleanly.
    ranges: RefCell<FxHashMap<FileId, Option<Vec<Span>>>>,
}

impl<'a> BrowserOnly<'a> {
    /// Find the browser-only files. `client_modules` are the React Router
    /// `.client` modules.
    pub(super) fn new(
        graph: &'a ModuleGraph,
        modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
        client_modules: &FxHashSet<FileId>,
    ) -> Self {
        let files = browser_only_files(graph, modules_by_id, client_modules);
        let react_files = modules_by_id
            .iter()
            .filter(|(file_id, module)| {
                !files.contains(file_id) && (is_jsx_file(graph, **file_id) || imports_react(module))
            })
            .map(|(&file_id, _)| file_id)
            .collect();
        Self {
            graph,
            files,
            react_files,
            ranges: RefCell::default(),
        }
    }

    /// Whether only the browser runs the code at `offset` of a file.
    pub(super) fn runs_code_at(&self, file_id: FileId, offset: u32) -> bool {
        if self.files.contains(&file_id) {
            return true;
        }
        if !self.react_files.contains(&file_id) {
            return false;
        }
        if let Some(ranges) = self.ranges.borrow().get(&file_id) {
            return ranges_contain(ranges.as_deref(), offset);
        }
        let ranges = self
            .graph
            .modules()
            .get(file_id.0 as usize)
            .and_then(|node| browser_only_ranges(&node.path));
        let runs = ranges_contain(ranges.as_deref(), offset);
        self.ranges.borrow_mut().insert(file_id, ranges);
        runs
    }
}

fn is_jsx_file(graph: &ModuleGraph, file_id: FileId) -> bool {
    graph.modules().get(file_id.0 as usize).is_some_and(|node| {
        node.path
            .extension()
            .is_some_and(|extension| extension == "jsx" || extension == "tsx")
    })
}

fn imports_react(module: &ModuleInfo) -> bool {
    module
        .imports
        .iter()
        .any(|import| REACT_PACKAGES.contains(&import.source.as_str()))
}

fn ranges_contain(ranges: Option<&[Span]>, offset: u32) -> bool {
    ranges.is_some_and(|ranges| ranges.iter().any(|span| contains(*span, offset)))
}

const fn contains(span: Span, offset: u32) -> bool {
    span.start <= offset && offset < span.end
}

/// The files that only the browser runs: the marked files, and each module
/// that is not an entry point and that only such files import.
fn browser_only_files(
    graph: &ModuleGraph,
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
    client_modules: &FxHashSet<FileId>,
) -> FxHashSet<FileId> {
    let mut files: FxHashSet<FileId> = client_modules.clone();
    files.extend(
        modules_by_id
            .iter()
            .filter(|(_, module)| is_marked_browser_only(module))
            .map(|(&file_id, _)| file_id),
    );
    if files.is_empty() {
        return files;
    }
    loop {
        let added: Vec<FileId> = graph
            .modules()
            .iter()
            .filter(|node| !files.contains(&node.file_id) && !node.is_entry_point())
            .filter(|node| {
                let importers = graph
                    .reverse_deps
                    .get(node.file_id.0 as usize)
                    .map_or(&[][..], Vec::as_slice);
                !importers.is_empty() && importers.iter().all(|importer| files.contains(importer))
            })
            .map(|node| node.file_id)
            .collect();
        if added.is_empty() {
            return files;
        }
        files.extend(added);
    }
}

fn is_marked_browser_only(module: &ModuleInfo) -> bool {
    let use_client = module
        .directives
        .iter()
        .any(|directive| directive == USE_CLIENT)
        && !module.exports.iter().any(|export| {
            SERVER_EXPORTS
                .iter()
                .any(|name| export.name.matches_str(name))
        });
    use_client
        || module
            .imports
            .iter()
            .any(|import| import.source == CLIENT_ONLY_PACKAGE)
}

/// Read and parse the file at `path`, and give its browser-only ranges.
/// `None` when the file cannot be read or parsed cleanly.
fn browser_only_ranges(path: &Path) -> Option<Vec<Span>> {
    let source_type = SourceType::from_path(path).ok()?;
    let text = std::fs::read_to_string(path).ok()?;
    let source = text.strip_prefix(BOM).unwrap_or(&text);
    fallow_extract::parse_bounded_or_default(source, source_type, |parsed| {
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return None;
        }
        Some(ranges_in_program(&parsed.program))
    })
}

fn ranges_in_program(program: &Program<'_>) -> Vec<Span> {
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    let mut ranges = direct_ranges(&semantic);
    if ranges.is_empty() {
        return ranges;
    }
    let mut functions = local_functions(&semantic);
    loop {
        let before = functions.len();
        functions.retain(|function| {
            let browser_only = references_are_inside(&semantic, function, &ranges);
            if browser_only {
                ranges.push(function.body);
            }
            !browser_only
        });
        if functions.len() == before {
            return ranges;
        }
    }
}

/// The effect callbacks and the values of JSX event handler attributes.
fn direct_ranges(semantic: &Semantic<'_>) -> Vec<Span> {
    let mut ranges = Vec::new();
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::CallExpression(call) if is_hook_call(semantic, call, EFFECT_HOOKS) => {
                ranges.extend(call.arguments.first().and_then(effect_callback));
            }
            AstKind::JSXAttribute(attribute) if is_event_handler(&attribute.name) => {
                if let Some(JSXAttributeValue::ExpressionContainer(container)) = &attribute.value {
                    ranges.push(container.span);
                }
            }
            _ => {}
        }
    }
    ranges
}

/// Whether a call calls one of `hooks`, imported from React or Preact. The
/// callee is an imported binding (`useEffect`) or a member of an imported
/// namespace (`React.useEffect`).
fn is_hook_call(semantic: &Semantic<'_>, call: &CallExpression<'_>, hooks: &[&str]) -> bool {
    let (name, binding) = match call.callee.without_parentheses() {
        Expression::Identifier(id) => (id.name.as_str(), id),
        Expression::StaticMemberExpression(member) => match &member.object {
            Expression::Identifier(object) => (member.property.name.as_str(), object),
            _ => return false,
        },
        _ => return false,
    };
    hooks.contains(&name) && is_react_import(semantic, binding)
}

/// Whether an identifier resolves to an import from React or Preact.
fn is_react_import(semantic: &Semantic<'_>, id: &IdentifierReference<'_>) -> bool {
    let scoping = semantic.scoping();
    let Some(symbol) = id
        .reference_id
        .get()
        .and_then(|reference| scoping.get_reference(reference).symbol_id())
    else {
        return false;
    };
    semantic
        .nodes()
        .ancestor_kinds(scoping.symbol_declaration(symbol))
        .find_map(|kind| match kind {
            AstKind::ImportDeclaration(import) => Some(
                REACT_PACKAGES
                    .iter()
                    .any(|package| import.source.value == *package),
            ),
            _ => None,
        })
        .unwrap_or(false)
}

/// The browser-only range of the first argument of an effect hook: an inline
/// function, or the reference to a named one.
fn effect_callback(argument: &Argument<'_>) -> Option<Span> {
    match argument {
        Argument::ArrowFunctionExpression(function) => Some(function.span),
        Argument::FunctionExpression(function) => Some(function.span),
        Argument::Identifier(id) => Some(id.span),
        _ => None,
    }
}

/// The span of the first argument of a call, when it is a function.
fn function_argument(call: &CallExpression<'_>) -> Option<Span> {
    match call.arguments.first()? {
        Argument::ArrowFunctionExpression(function) => Some(function.span),
        Argument::FunctionExpression(function) => Some(function.span),
        _ => None,
    }
}

/// Whether a JSX attribute name is an event handler: `on` and an uppercase
/// letter, such as `onClick`.
fn is_event_handler(name: &JSXAttributeName<'_>) -> bool {
    let JSXAttributeName::Identifier(id) = name else {
        return false;
    };
    id.name
        .strip_prefix("on")
        .and_then(|rest| rest.chars().next())
        .is_some_and(|first| first.is_ascii_uppercase())
}

/// A function that a binding of the module names.
struct LocalFunction {
    symbol: oxc_semantic::SymbolId,
    /// The span of the function, or of the `useCallback` callback.
    body: Span,
}

/// The functions bound to a name that the module does not export: function
/// declarations, and variables whose initializer is a function or a
/// `useCallback` call with a function callback.
fn local_functions(semantic: &Semantic<'_>) -> Vec<LocalFunction> {
    /// The parent levels between a declaration and its export wrapper: a
    /// function declaration sits in the export, and a variable declarator
    /// sits in a variable declaration in the export.
    const FUNCTION_EXPORT_DEPTH: usize = 1;
    const DECLARATOR_EXPORT_DEPTH: usize = 2;

    let scoping = semantic.scoping();
    let nodes = semantic.nodes();
    scoping
        .symbol_ids()
        .filter_map(|symbol| {
            let declaration = scoping.symbol_declaration(symbol);
            let (body, depth) = match nodes.kind(declaration) {
                AstKind::Function(function) if function.body.is_some() => {
                    (function.span, FUNCTION_EXPORT_DEPTH)
                }
                AstKind::VariableDeclarator(declarator) => {
                    let body = match declarator.init.as_ref()?.without_parentheses() {
                        Expression::ArrowFunctionExpression(function) => function.span,
                        Expression::FunctionExpression(function) => function.span,
                        Expression::CallExpression(call)
                            if is_hook_call(semantic, call, &[CALLBACK_HOOK]) =>
                        {
                            function_argument(call)?
                        }
                        _ => return None,
                    };
                    (body, DECLARATOR_EXPORT_DEPTH)
                }
                _ => return None,
            };
            let exported = nodes.ancestor_kinds(declaration).take(depth).any(|kind| {
                matches!(
                    kind,
                    AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_)
                )
            });
            (!exported).then_some(LocalFunction { symbol, body })
        })
        .collect()
}

/// Whether the function has a value reference, and each reference sits in
/// a browser-only range or in the function itself.
fn references_are_inside(
    semantic: &Semantic<'_>,
    function: &LocalFunction,
    ranges: &[Span],
) -> bool {
    let scoping = semantic.scoping();
    let nodes = semantic.nodes();
    let mut references = scoping
        .get_resolved_references(function.symbol)
        .filter(|reference| reference.is_value())
        .peekable();
    references.peek().is_some()
        && references.all(|reference| {
            let offset = nodes.get_node(reference.node_id()).span().start;
            contains(function.body, offset) || ranges.iter().any(|span| contains(*span, offset))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 1-based lines of the `fetch(` calls in `source` that only the
    /// browser runs.
    fn browser_lines(source: &str) -> Vec<usize> {
        let ranges =
            fallow_extract::parse_bounded_or_default(source, SourceType::tsx(), |parsed| {
                ranges_in_program(&parsed.program)
            });
        source
            .match_indices("fetch(")
            .filter(|(offset, _)| {
                ranges_contain(Some(&ranges), u32::try_from(*offset).expect("small source"))
            })
            .map(|(offset, _)| source[..offset].lines().count())
            .collect()
    }

    #[test]
    fn an_effect_callback_runs_only_in_the_browser() {
        let source = "import { useEffect } from 'react'\nimport * as React from 'react'\n\
                      export function A({ u }) {\n\
                      useEffect(() => { fetch(u) }, [u])\n\
                      React.useLayoutEffect(function () { fetch(u) })\n\
                      const r = fetch(u)\n\
                      return null\n}\n";
        assert_eq!(browser_lines(source), [4, 5]);
    }

    #[test]
    fn a_hook_that_is_not_imported_from_react_is_not_an_effect() {
        let source = "import { useEffect } from './queue'\n\
                      export function A({ u }) {\n\
                      useEffect(() => { fetch(u) })\n\
                      queue.useLayoutEffect(() => { fetch(u) })\n\
                      return null\n}\n";
        assert!(browser_lines(source).is_empty());
    }

    #[test]
    fn a_named_effect_callback_runs_only_in_the_browser() {
        let source = "import { useEffect } from 'react'\n\
                      export function A({ u }) {\n\
                      const load = () => { fetch(u) }\n\
                      useEffect(load, [u])\n\
                      return null\n}\n";
        assert_eq!(browser_lines(source), [3]);
    }

    #[test]
    fn a_function_declaration_handler_inside_an_exported_component_is_local() {
        let source = "export function A({ u }) {\n\
                      function handle() { return fetch(u) }\n\
                      return <a onClick={handle} />\n}\n";
        assert_eq!(browser_lines(source), [2]);
    }

    #[test]
    fn an_event_handler_and_its_local_helpers_run_only_in_the_browser() {
        let source = "const send = (u) => fetch(u)\n\
                      function share(u) { return send(u) }\n\
                      export function A({ u }) {\n\
                      const onClick = () => share(u)\n\
                      return <a onClick={onClick} onFocus={() => fetch(u)} href={fetch(u)} />\n}\n";
        assert_eq!(browser_lines(source), [1, 5]);
    }

    #[test]
    fn a_helper_that_render_code_also_calls_stays_server_code() {
        let source = "const send = (u) => fetch(u)\n\
                      export function A({ u }) {\n\
                      const r = send(u)\n\
                      return <a onClick={() => send(u)}>{r}</a>\n}\n";
        assert!(browser_lines(source).is_empty());
    }

    #[test]
    fn an_exported_or_unused_function_stays_server_code() {
        let source = "export const send = (u) => fetch(u)\n\
                      const unused = (u) => fetch(u)\n\
                      export function A({ u }) {\n\
                      return <a onClick={() => send(u)} />\n}\n";
        assert!(browser_lines(source).is_empty());
    }

    #[test]
    fn a_use_callback_handler_runs_only_in_the_browser() {
        let source = "import { useCallback } from 'react'\nexport function A({ u }) {\n\
                      const onHover = useCallback(() => fetch(u), [u])\n\
                      return <a onMouseEnter={onHover} />\n}\n";
        assert_eq!(browser_lines(source), [3]);
    }

    #[test]
    fn a_lowercase_on_attribute_is_not_an_event_handler() {
        let source = "export function A({ u }) {\n\
                      return <a once={() => fetch(u)} on={() => fetch(u)} />\n}\n";
        assert!(browser_lines(source).is_empty());
    }
}
