//! Static signals for the runtime coverage request.
//!
//! The index records which functions are unused and which exports a test
//! references. In production mode the analysis graph has no test files, so the
//! test references come from the full-project graph of the health run.

use std::path::{Path, PathBuf};

use fallow_types::extract::{byte_offset_to_line_col, compute_line_offsets};
use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Declaration, ExportDefaultDeclarationKind, Expression, IdentifierReference,
        ModuleExportName, Program, Statement,
    },
};
use oxc_semantic::{Semantic, SemanticBuilder, SymbolId};
use oxc_span::{GetSpan, SourceType, Span};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::health::scoring::IstanbulCoverage;

/// Functions that the static analysis proves unused: each function of an
/// unused file, and each function that only unused exports expose and that its
/// own module does not reference.
///
/// An `unused-export` finding alone says only that no other module imports the
/// name. A caller in the same file still needs the function.
#[derive(Default)]
pub struct UnusedFunctionIndex {
    files: FxHashSet<PathBuf>,
    /// Start lines of the unused functions of each file in use.
    lines: FxHashMap<PathBuf, FxHashSet<u32>>,
}

impl UnusedFunctionIndex {
    /// Read each file with an unused export and look for same-file references.
    ///
    /// A file that is not plain JavaScript or TypeScript, or that does not
    /// parse without errors, has no unused function: a template or the part
    /// after the error can hold a reference.
    #[must_use]
    pub fn from_results(results: &fallow_types::results::AnalysisResults) -> Self {
        let files: FxHashSet<PathBuf> = results
            .unused_files
            .iter()
            .map(|file| file.file.path.clone())
            .collect();
        let mut exports: FxHashMap<&Path, FxHashSet<&str>> = FxHashMap::default();
        for finding in &results.unused_exports {
            let export = &finding.export;
            if !export.is_type_only && !export.is_re_export && !files.contains(&export.path) {
                exports
                    .entry(&export.path)
                    .or_default()
                    .insert(&export.export_name);
            }
        }
        let lines = exports
            .into_par_iter()
            .map(|(path, names)| (path.to_path_buf(), unused_function_lines(path, &names)))
            .collect();
        Self { files, lines }
    }

    /// Whether the function that starts on `line` of `path` is unused.
    #[must_use]
    pub fn is_unused(&self, path: &Path, line: u32) -> bool {
        self.files.contains(path)
            || self
                .lines
                .get(path)
                .is_some_and(|lines| lines.contains(&line))
    }
}

/// Start lines of the functions of `path` that only the `unused` exports expose
/// and that the module does not reference.
fn unused_function_lines(path: &Path, unused: &FxHashSet<&str>) -> FxHashSet<u32> {
    if !super::extension_supported(path) || super::is_component(path) {
        return FxHashSet::default();
    }
    let Ok(source) = std::fs::read_to_string(path) else {
        return FxHashSet::default();
    };
    let source_type = SourceType::from_path(path).unwrap_or_default();
    fallow_extract::parse_bounded_or_default(&source, source_type, |parsed| {
        if parsed.fatal_error || !parsed.diagnostics.is_empty() {
            return FxHashSet::default();
        }
        let semantic = SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&parsed.program)
            .semantic;
        let functions = FunctionSpans::collect(&semantic);
        let line_offsets = compute_line_offsets(&source);
        let line_of = |span: Span| byte_offset_to_line_col(&line_offsets, span.start).0;
        unused_function_spans(&parsed.program, &semantic, &functions, unused)
            .into_iter()
            // The callers look a function up by its line, so a line with
            // another function on it stays in use.
            .filter(|span| {
                functions.starts.iter().all(|other| {
                    span.contains_inclusive(*other) || line_of(*other) != line_of(*span)
                })
            })
            .map(line_of)
            .collect()
    })
}

/// The function spans of one module.
#[derive(Default)]
struct FunctionSpans {
    /// Each function, and each class or object member that holds one.
    starts: Vec<Span>,
    /// The functions that a binding declares or initializes.
    by_symbol: FxHashMap<SymbolId, Vec<Span>>,
}

impl FunctionSpans {
    fn collect(semantic: &Semantic<'_>) -> Self {
        let mut spans = Self::default();
        for node in semantic.nodes().iter() {
            match node.kind() {
                AstKind::Function(function) => {
                    spans.starts.push(function.span);
                    if function.is_declaration()
                        && function.body.is_some()
                        && let Some(id) = &function.id
                    {
                        spans
                            .by_symbol
                            .entry(id.symbol_id())
                            .or_default()
                            .push(function.span);
                    }
                }
                AstKind::ArrowFunctionExpression(arrow) => spans.starts.push(arrow.span),
                AstKind::MethodDefinition(method) => spans.starts.push(method.span),
                AstKind::ObjectMethodProperty(method) => spans.starts.push(method.span),
                AstKind::ObjectProperty(property)
                    if function_expression_span(&property.value).is_some() =>
                {
                    spans.starts.push(property.span);
                }
                AstKind::PropertyDefinition(property)
                    if property
                        .value
                        .as_ref()
                        .is_some_and(|value| function_expression_span(value).is_some()) =>
                {
                    spans.starts.push(property.span);
                }
                AstKind::VariableDeclarator(declarator) => {
                    if let BindingPattern::BindingIdentifier(id) = &declarator.id
                        && let Some(span) =
                            declarator.init.as_ref().and_then(function_expression_span)
                    {
                        spans
                            .by_symbol
                            .entry(id.symbol_id())
                            .or_default()
                            .push(span);
                    }
                }
                _ => {}
            }
        }
        spans
    }
}

fn function_expression_span(expression: &Expression<'_>) -> Option<Span> {
    match expression.get_inner_expression() {
        Expression::ArrowFunctionExpression(arrow) => Some(arrow.span),
        Expression::FunctionExpression(function) => Some(function.span),
        _ => None,
    }
}

fn unused_function_spans(
    program: &Program<'_>,
    semantic: &Semantic<'_>,
    functions: &FunctionSpans,
    unused: &FxHashSet<&str>,
) -> Vec<Span> {
    let exports = LocalExports::collect(program, semantic);
    let nodes = semantic.nodes();
    let mut spans: Vec<Span> = exports
        .by_symbol
        .iter()
        .filter(|(_, names)| names.iter().all(|name| unused.contains(name)))
        .filter_map(|(symbol, _)| {
            let [span] = functions.by_symbol.get(symbol)?[..] else {
                return None;
            };
            semantic
                .scoping()
                .get_resolved_references(*symbol)
                .all(|reference| {
                    let node = reference.node_id();
                    span.contains_inclusive(nodes.get_node(node).kind().span())
                        || nodes
                            .ancestor_kinds(node)
                            .any(|kind| matches!(kind, AstKind::ExportSpecifier(_)))
                        || matches!(
                            nodes.parent_kind(node),
                            AstKind::ExportDefaultDeclaration(_)
                        )
                })
                .then_some(span)
        })
        .collect();
    if unused.contains("default") {
        spans.extend(exports.anonymous_default);
    }
    spans
}

/// The exports of one module that expose a local value.
#[derive(Default)]
struct LocalExports<'a> {
    /// Every exported name of each binding.
    by_symbol: FxHashMap<SymbolId, Vec<&'a str>>,
    /// The function of `export default () => {}` or `export default function () {}`.
    anonymous_default: Option<Span>,
}

impl<'a> LocalExports<'a> {
    fn collect(program: &'a Program<'a>, semantic: &Semantic<'a>) -> Self {
        let mut exports = Self::default();
        for statement in &program.body {
            match statement {
                Statement::ExportDeclaration(export) => {
                    exports.add_declaration(&export.declaration);
                }
                Statement::ExportNamedDeclaration(export) => {
                    for specifier in &export.specifiers {
                        if let ModuleExportName::IdentifierReference(local) = &specifier.local {
                            exports.add_reference(
                                local,
                                specifier.exported.name().as_str(),
                                semantic,
                            );
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(export) => {
                    exports.add_default(&export.declaration, semantic);
                }
                _ => {}
            }
        }
        exports
    }

    fn add(&mut self, symbol: SymbolId, name: &'a str) {
        self.by_symbol.entry(symbol).or_default().push(name);
    }

    fn add_reference(
        &mut self,
        local: &IdentifierReference<'_>,
        name: &'a str,
        semantic: &Semantic<'_>,
    ) {
        let reference = semantic.scoping().get_reference(local.reference_id());
        if let Some(symbol) = reference.symbol_id() {
            self.add(symbol, name);
        }
    }

    fn add_declaration(&mut self, declaration: &'a Declaration<'a>) {
        match declaration {
            Declaration::FunctionDeclaration(function) => {
                if let Some(id) = &function.id {
                    self.add(id.symbol_id(), id.name.as_str());
                }
            }
            Declaration::VariableDeclaration(variables) => {
                for declarator in &variables.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &declarator.id {
                        self.add(id.symbol_id(), id.name.as_str());
                    }
                }
            }
            _ => {}
        }
    }

    fn add_default(
        &mut self,
        declaration: &ExportDefaultDeclarationKind<'_>,
        semantic: &Semantic<'_>,
    ) {
        match declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => match &function.id {
                Some(id) => self.add(id.symbol_id(), "default"),
                None => self.anonymous_default = Some(function.span),
            },
            ExportDefaultDeclarationKind::Identifier(local) => {
                self.add_reference(local, "default", semantic);
            }
            other => {
                self.anonymous_default = other.as_expression().and_then(function_expression_span);
            }
        }
    }
}

/// Static signals per file for the runtime coverage request.
#[derive(Default)]
pub(super) struct StaticSignalIndex {
    unused: UnusedFunctionIndex,
    pub(super) test_referenced_export_names: FxHashMap<PathBuf, FxHashSet<String>>,
    pub(super) test_referenced_export_lines: FxHashMap<PathBuf, FxHashSet<u32>>,
}

/// Build the static signal index from the analysis output.
///
/// `test_reach` is the full-project graph of a production run. When it is
/// `None`, the test references come from the analysis graph.
pub(super) fn build_static_signal_index(
    modules: &[fallow_types::extract::ModuleInfo],
    analysis_output: &crate::dead_code::DeadCodeAnalysisArtifacts,
    file_paths: &FxHashMap<fallow_types::discover::FileId, &PathBuf>,
    test_reach: Option<&crate::health::TestReachGraph>,
) -> Result<StaticSignalIndex, String> {
    let graph = analysis_output
        .graph
        .as_ref()
        .ok_or_else(|| "analysis graph not available for runtime coverage".to_owned())?;
    let mut index = StaticSignalIndex {
        unused: UnusedFunctionIndex::from_results(&analysis_output.results),
        ..StaticSignalIndex::default()
    };

    let module_by_id: FxHashMap<_, _> = modules
        .iter()
        .map(|module| (module.file_id, module))
        .collect();
    for export in crate::module_graph::module_value_exports_with_test_reach(graph, test_reach) {
        let Some(&path) = file_paths.get(&export.file_id) else {
            continue;
        };
        index_graph_value_export(
            &mut index,
            &export,
            module_by_id.get(&export.file_id).copied(),
            path,
        );
    }

    Ok(index)
}

/// Index one graph value export that a test references.
fn index_graph_value_export(
    index: &mut StaticSignalIndex,
    export: &crate::module_graph::ModuleValueExport,
    module: Option<&fallow_types::extract::ModuleInfo>,
    path: &Path,
) {
    if let Some(module) = module
        && export.test_referenced
    {
        let (line, _) = byte_offset_to_line_col(&module.line_offsets, export.span_start);
        index
            .test_referenced_export_names
            .entry(path.to_path_buf())
            .or_default()
            .insert(export.name.clone());
        index
            .test_referenced_export_lines
            .entry(path.to_path_buf())
            .or_default()
            .insert(line);
    }
}

/// Whether the static analysis cannot prove that the function is unused.
pub(super) fn function_static_used(
    path: &Path,
    function: &fallow_types::extract::FunctionComplexity,
    static_signals: &StaticSignalIndex,
) -> bool {
    !static_signals.unused.is_unused(path, function.line)
}

/// Whether a test covers the function: the Istanbul data when it has the
/// function, else a test reference to its export.
pub(super) fn function_test_covered(
    path: &Path,
    canonical_path: Option<&Path>,
    function: &fallow_types::extract::FunctionComplexity,
    static_signals: &StaticSignalIndex,
    istanbul_coverage: Option<&IstanbulCoverage>,
) -> bool {
    if let Some(coverage) = istanbul_coverage
        && let Some(canonical_path) = canonical_path
        && let Some(coverage_pct) = coverage
            .get(canonical_path)
            .and_then(|file| file.lookup_function(function))
    {
        return coverage_pct > 0.0;
    }

    static_signals
        .test_referenced_export_names
        .get(path)
        .is_some_and(|names| names.contains(function.identity_name()))
        || static_signals
            .test_referenced_export_lines
            .get(path)
            .is_some_and(|lines| lines.contains(&function.line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::{FallowConfig, OutputFormat};

    /// `(name, line)` of each function of `src/lib.ts` that the static
    /// analysis calls unused. `src/index.ts` imports only `used`.
    fn unused_functions(source: &str) -> Vec<(String, u32)> {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        std::fs::create_dir_all(root.join("src")).expect("src dir");
        for (path, text) in [
            ("package.json", r#"{"name":"demo","main":"src/index.ts"}"#),
            ("src/index.ts", "import { used } from './lib';\nused();\n"),
            ("src/lib.ts", source),
        ] {
            std::fs::write(root.join(path), text).expect("fixture file");
        }
        let session = crate::session::AnalysisSession::from_resolved_config(
            FallowConfig::default().resolve(root.clone(), OutputFormat::Json, 1, true, true, None),
        )
        .expect("session");
        let parsed = session.parsed_parts(true);
        let file_paths: FxHashMap<_, _> = parsed
            .files
            .iter()
            .map(|file| (file.id, &file.path))
            .collect();
        let artifacts = session
            .analyze_dead_code_with_parsed_modules(&parsed.modules)
            .expect("analysis");
        let signals = build_static_signal_index(&parsed.modules, &artifacts, &file_paths, None)
            .expect("signals");
        let lib = root.join("src/lib.ts");
        let mut unused: Vec<(String, u32)> = parsed
            .modules
            .iter()
            .filter(|module| *file_paths[&module.file_id] == lib)
            .flat_map(|module| &module.complexity)
            .filter(|function| !function_static_used(&lib, function, &signals))
            .map(|function| (function.identity_name().to_owned(), function.line))
            .collect();
        unused.sort_by_key(|(_, line)| *line);
        unused
    }

    fn unused_names(source: &str) -> Vec<String> {
        unused_functions(source)
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    }

    #[test]
    fn component_file_has_no_unused_function_lines() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let names = FxHashSet::from_iter(["dead"]);
        let lines = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, "export const dead = () => 1;\n").expect("fixture file");
            unused_function_lines(&path, &names)
        };
        assert_eq!(lines("lib.ts").len(), 1);
        for name in ["Card.vue", "Card.svelte", "Card.astro"] {
            assert!(
                lines(name).is_empty(),
                "a template can hold a reference: {name}"
            );
        }
    }

    #[test]
    fn same_file_reference_keeps_an_unused_export_used() {
        let source = "\
export function used(x?: number) { return x === 99 ? cold(1) : typeof typed; }
export function cold(a: number) { return a; }
export const typed = () => 2;
export const dead = () => 3;
export function recursive(n: number): number { return n ? recursive(n - 1) : 0; }
function late() { return 4; }
export { late };
";
        assert_eq!(unused_names(source), ["dead", "recursive", "late"]);
    }

    #[test]
    fn method_does_not_match_an_export_with_its_name() {
        let source = "\
export const used = () => new Store().boot(true);
export const reset = 1;
class Store {
  reset() { return 1; }
  boot(flag: boolean) { if (flag) this.reset(); }
}
";
        assert_eq!(unused_names(source), Vec::<String>::new());
    }

    #[test]
    fn function_is_unused_only_when_each_of_its_exports_is() {
        let source = "\
const live = () => 1;
export { live as used, live as alias };
";
        assert_eq!(unused_names(source), Vec::<String>::new());
    }

    #[test]
    fn other_function_on_the_line_keeps_the_line_used() {
        let source = "\
export const used = () => new Store().run();
class Store { run() { return 1; } } export function dead() { return 2; }
export default () => 5;
";
        assert_eq!(unused_functions(source).len(), 1);
        assert_eq!(unused_functions(source)[0].1, 3);
    }
}
