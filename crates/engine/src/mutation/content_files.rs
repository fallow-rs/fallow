//! The files of the test reach whose comments and layout a test can read.
//!
//! With `mutation.cacheKey` set to `code`, the cache keys leave out the
//! comments and the layout of a reached source file. That is correct only when
//! each importer runs the file as code. An importer can also get the text, the
//! bytes or the path of the file, for example through `./a.ts?raw`. The file
//! then needs its content in the key, also when another module imports it as
//! code. A test file always keeps its content in the key.
//!
//! An import counts as code only when its syntax proves it. A file that is in
//! the list without need gives more cache misses, never a stale hit.

use std::collections::BTreeSet;

use fallow_extract::JsText;
use fallow_types::discover::FileId;
use fallow_types::extract::ImportLoadKind;
use oxc_ast::ast::{
    Argument, CallExpression, ExportAllDeclaration, ExportFromDeclaration, Expression,
    ImportDeclaration, ImportExpression, StringLiteral, WithClause,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::Span;
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use super::layout::Layout;
use super::{MutationPlan, MutationPlanInputs, MutationPlanRequest, MutationPlanRequestFlags};
use crate::module_graph::relative_key_path;
use crate::source::ModuleInfo;

/// The value of [`MutationPlan::content_files`] for `plan`: each file of
/// `runner_entries` that the cache keys hash, and each project file that a
/// hashed module imports, but not only as code. Empty when `request` does not
/// ask for it.
pub(super) fn content_files(
    inputs: &MutationPlanInputs<'_>,
    request: &MutationPlanRequest,
    runner_entries: &FxHashSet<FileId>,
    plan: &MutationPlan,
) -> Vec<String> {
    if !request
        .flags
        .contains(MutationPlanRequestFlags::CONTENT_FILES)
    {
        return Vec::new();
    }
    let keyed: FxHashSet<&str> = plan
        .reach_files
        .iter()
        .chain(plan.test_file_reach.keys())
        .chain(&plan.support_files)
        .map(String::as_str)
        .collect();
    let nodes = inputs.graph.as_graph().modules();
    let path_of = |file: FileId| {
        nodes
            .get(file.0 as usize)
            .map(|node| relative_key_path(&node.path, inputs.root))
    };
    let mut files: BTreeSet<String> = inputs
        .modules
        .par_iter()
        .filter_map(|module| {
            let path = path_of(module.file_id)?;
            keyed
                .contains(path.as_str())
                .then(|| content_targets(inputs, module, &path))
        })
        .flatten_iter()
        .filter_map(path_of)
        .collect();
    files.extend(
        runner_entries
            .iter()
            .filter_map(|&entry| path_of(entry))
            .filter(|path| keyed.contains(path.as_str())),
    );
    files.into_iter().collect()
}

/// The files that `module` at the root-relative `path` imports, but not only
/// as code. An import that [`code_import_spans`] does not know counts.
fn content_targets(
    inputs: &MutationPlanInputs<'_>,
    module: &ModuleInfo,
    path: &str,
) -> Vec<FileId> {
    let spans = code_import_spans(inputs, module, path).unwrap_or_default();
    inputs
        .graph
        .as_graph()
        .outgoing_symbol_edges(module.file_id)
        .filter(|(_, symbols)| {
            symbols.iter().any(|symbol| {
                !spans.contains(&symbol.import_span)
                    || !matches!(
                        symbol.load_kind(),
                        ImportLoadKind::Static | ImportLoadKind::Dynamic
                    )
            })
        })
        .map(|(target, _)| target)
        .collect()
}

/// The graph spans of the imports of `module` that only run their target.
/// `None` when the source does not parse.
fn code_import_spans(
    inputs: &MutationPlanInputs<'_>,
    module: &ModuleInfo,
    path: &str,
) -> Option<FxHashSet<Span>> {
    let layout = Layout::from_path(path)?;
    let source = std::fs::read_to_string(inputs.root.join(path)).ok()?;
    let (text, kind) = layout.parse_view(&source);
    let CodeImports { calls, sources } =
        fallow_extract::parse_bounded_or_default(&text, kind.source_type(), |parsed| {
            let mut imports = CodeImports::default();
            imports.visit_program(&parsed.program);
            (!parsed.fatal_error && parsed.diagnostics.is_empty()).then_some(imports)
        })?;
    let mut spans = calls;
    spans.extend(
        module
            .imports
            .iter()
            .filter(|import| sources.contains(&import.source_span))
            .map(|import| import.span),
    );
    // The graph gives a re-export and a pattern match no span of their own.
    // Each pattern can give content, because the `query` option of an
    // `import.meta.glob` is not a module fact.
    if module.dynamic_import_patterns.is_empty()
        && module
            .re_exports
            .iter()
            .all(|re_export| sources.contains(&re_export.source_span))
    {
        spans.insert(Span::default());
    }
    Some(spans)
}

/// True when `source` has a query (`./a.ts?raw`) or an inline loader
/// (`raw-loader!./a.ts`). A bundler plugin can define its own queries, so each
/// query counts.
fn has_request(source: &str) -> bool {
    source.contains(['?', '!'])
}

/// True when an attribute of `clause` is not `type: "json"`, for example the
/// Bun form `with { type: "text" }`.
fn has_content_attribute(clause: Option<&WithClause<'_>>) -> bool {
    clause.is_some_and(|clause| {
        clause
            .with_entries
            .iter()
            .any(|attribute| attribute.key.as_js_str() != "type" || attribute.value.value != "json")
    })
}

/// The imports of one source that only run their target. The module facts of a
/// plan do not hold the calls or the import attributes.
#[derive(Default)]
struct CodeImports {
    /// The spans of the calls with a plain specifier.
    calls: FxHashSet<Span>,
    /// The spans of the plain specifiers of the import and export
    /// declarations.
    sources: FxHashSet<Span>,
}

impl CodeImports {
    fn declaration(&mut self, source: &StringLiteral<'_>, clause: Option<&WithClause<'_>>) {
        if !has_request(&source.value.text()) && !has_content_attribute(clause) {
            self.sources.insert(source.span);
        }
    }
}

impl<'a> Visit<'a> for CodeImports {
    fn visit_import_declaration(&mut self, import: &ImportDeclaration<'a>) {
        self.declaration(&import.source, import.with_clause.as_deref());
    }

    fn visit_export_from_declaration(&mut self, export: &ExportFromDeclaration<'a>) {
        self.declaration(&export.source, export.with_clause.as_deref());
    }

    fn visit_export_all_declaration(&mut self, export: &ExportAllDeclaration<'a>) {
        self.declaration(&export.source, export.with_clause.as_deref());
    }

    fn visit_import_expression(&mut self, import: &ImportExpression<'a>) {
        if import.options.is_none()
            && let Expression::StringLiteral(source) = &import.source
            && !has_request(&source.value.text())
        {
            self.calls.insert(import.span);
        }
        walk::walk_import_expression(self, import);
    }

    /// The call can be `require()` or a mock call such as `vi.mock()`. The
    /// graph gives `require.resolve()` its own load kind.
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(Argument::StringLiteral(source)) = call.arguments.first()
            && !has_request(&source.value.text())
        {
            self.calls.insert(call.span);
        }
        walk::walk_call_expression(self, call);
    }
}
