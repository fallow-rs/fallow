//! The import declarations of a file, and how often the code refers to each
//! imported name.
//!
//! `fallow fix` removes a name from an `export { ... }` list. When that name
//! came from an import that nothing else in the file uses, the fix must also
//! remove the import. A kept import still counts as a consumer for the type
//! checker, but not for the analysis, so the next fix run would remove the
//! `export` that the import needs.

use std::path::Path;

use oxc_ast::ast::{IdentifierReference, ImportDeclarationSpecifier, Program, Statement};
use oxc_ast_visit::Visit;
use oxc_span::SourceType;
use rustc_hash::FxHashMap;

/// The form of one binding of an import declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportBindingKind {
    /// `import a from 'x'`
    Default,
    /// `import * as a from 'x'`
    Namespace,
    /// `import { a } from 'x'`, `import { b as a } from 'x'`
    Named,
}

/// One local binding of an import declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportBinding {
    /// The local name.
    pub local: String,
    /// The byte offset of the first token of the specifier.
    pub start: u32,
    /// The byte offset after the last token of the specifier.
    pub end: u32,
    /// The form of the binding.
    pub kind: ImportBindingKind,
    /// True when the declaration or this specifier carries the `type` modifier.
    pub is_type_only: bool,
}

/// One top-level import declaration with at least one binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportDeclarationBindings {
    /// The byte offset of the `import` keyword.
    pub start: u32,
    /// The byte offset after the end of the declaration.
    pub end: u32,
    /// True for `import type ... from '...'`.
    pub is_type_only: bool,
    /// The byte offset of the opening quote of the module specifier.
    pub source_start: u32,
    /// The byte offset after the closing quote of the module specifier.
    pub source_end: u32,
    /// The byte offset after the `with` or `assert` clause, if present.
    pub with_clause_end: Option<u32>,
    /// The bindings, in source order.
    pub bindings: Vec<ImportBinding>,
}

/// The import declarations of a file and the references to their names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileImportBindings {
    /// True when the file uses TypeScript syntax.
    pub(crate) is_typescript: bool,
    /// The import declarations with bindings, in source order.
    pub(crate) declarations: Vec<ImportDeclarationBindings>,
    /// For each imported local name, the number of identifier references
    /// with that name in the file. A specifier of an `export { ... }` list
    /// without a `from` clause is a reference. The count matches by name, so
    /// a shadowing declaration can only make the count higher.
    pub(crate) reference_counts: FxHashMap<String, usize>,
}

/// Parse `source` inside the nesting bound and run `f` on the program.
/// Returns `None` when the source is too deep to parse safely or does not
/// parse.
pub(crate) fn parse_program<T: Send>(
    source: &str,
    source_type: SourceType,
    f: impl FnOnce(&Program<'_>) -> T + Send,
) -> Option<T> {
    fallow_extract::parse_bounded(source, || {
        let allocator = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&allocator, source, source_type).parse();
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return None;
        }
        Some(f(&parsed.program))
    })
    .flatten()
}

/// The import bindings of the JavaScript or TypeScript file at `path`.
///
/// Returns `None` for a Vue, Svelte, Astro or other file type, and when the
/// file does not parse cleanly.
#[must_use]
pub(crate) fn import_bindings(path: &Path, source: &str) -> Option<FileImportBindings> {
    if fallow_extract::is_sfc_file(path)
        || path
            .extension()
            .is_some_and(|extension| extension == "astro")
    {
        return None;
    }
    let source_type = SourceType::from_path(path).ok()?;
    let is_typescript = source_type.is_typescript();
    parse_program(source, source_type, move |program| {
        collect(program, is_typescript)
    })
}

/// One top-level static module request of a file: an `import` or an
/// `export ... from` statement that is not `import type` or `export type`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModuleRequest {
    /// The 0-based line of the start of the statement.
    pub line: usize,
    /// The module specifier, such as `./setup`.
    pub specifier: String,
    /// True when every build keeps the statement, so the module loads at run
    /// time. False for a statement with import attributes, and for a
    /// TypeScript statement that import elision can remove: an import with
    /// bindings, `import {} from` and `export {} from`.
    pub loads_module: bool,
}

/// The top-level static module requests of `source`, in source order.
///
/// A module request that `loads_module` marks as false can still load its
/// module, so a caller must treat it as a possible load of that module. The
/// list is empty when a script block of `source` does not parse.
#[must_use]
pub(crate) fn module_requests(path: &Path, source: &str) -> Vec<ModuleRequest> {
    let Some(blocks) = crate::source_edits::script_blocks(path, source) else {
        return Vec::new();
    };
    let line_starts: Vec<u32> = std::iter::once(0)
        .chain(
            source
                .match_indices('\n')
                .filter_map(|(idx, _)| u32::try_from(idx + 1).ok()),
        )
        .collect();
    let line_of = |offset: u32| {
        line_starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1)
    };
    let mut requests = Vec::new();
    for block in blocks {
        let Some(block_requests) = parse_program(&block.text, block.source_type, |program| {
            collect_module_requests(program, block.source_type.is_typescript())
        }) else {
            return Vec::new();
        };
        requests.extend(block_requests.into_iter().map(|(start, specifier, loads)| {
            ModuleRequest {
                line: line_of(start + block.offset),
                specifier,
                loads_module: loads,
            }
        }));
    }
    requests
}

fn string_literal_value(lit: &oxc_ast::ast::StringLiteral<'_>) -> String {
    lit.value
        .as_str()
        .map_or_else(|| lit.value.display().to_string(), str::to_owned)
}

fn has_value_specifier(specs: &[ImportDeclarationSpecifier<'_>]) -> bool {
    specs.iter().any(|spec| match spec {
        ImportDeclarationSpecifier::ImportSpecifier(named) => named.import_kind.is_value(),
        ImportDeclarationSpecifier::ImportDefaultSpecifier(_)
        | ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => true,
    })
}

/// The `(span start, specifier, loads_module)` of each module request.
///
/// TypeScript import elision removes an import whose bindings the code reads
/// only as types or as `const enum` members, and an empty `{}` list. A named
/// re-export with a value specifier counts as a load: a build removes it only
/// when each name is a type without the `type` modifier.
fn collect_module_requests(program: &Program<'_>, is_ts: bool) -> Vec<(u32, String, bool)> {
    let mut requests = Vec::new();
    for statement in &program.body {
        match statement {
            Statement::ImportDeclaration(import) if import.import_kind.is_value() => {
                let loads = import.with_clause.is_none()
                    && match &import.specifiers {
                        None => true,
                        Some(specs) => !is_ts && (specs.is_empty() || has_value_specifier(specs)),
                    };
                requests.push((
                    import.span.start,
                    string_literal_value(&import.source),
                    loads,
                ));
            }
            Statement::ExportFromDeclaration(export) if export.export_kind.is_value() => {
                let has_value = export
                    .specifiers
                    .iter()
                    .any(|spec| spec.export_kind.is_value());
                let loads = export.with_clause.is_none()
                    && (has_value || (!is_ts && export.specifiers.is_empty()));
                requests.push((
                    export.span.start,
                    string_literal_value(&export.source),
                    loads,
                ));
            }
            Statement::ExportAllDeclaration(export_all) if export_all.export_kind.is_value() => {
                requests.push((
                    export_all.span.start,
                    string_literal_value(&export_all.source),
                    export_all.with_clause.is_none(),
                ));
            }
            _ => {}
        }
    }
    requests
}

fn collect(program: &Program<'_>, is_typescript: bool) -> FileImportBindings {
    let declarations: Vec<ImportDeclarationBindings> = program
        .body
        .iter()
        .filter_map(|statement| {
            let Statement::ImportDeclaration(import) = statement else {
                return None;
            };
            let declaration_is_type = import.import_kind.is_type();
            let bindings: Vec<ImportBinding> = import
                .specifiers
                .as_ref()?
                .iter()
                .map(|specifier| {
                    let (local, span, kind, is_type_only) = match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(it) => (
                            &it.local,
                            it.span,
                            ImportBindingKind::Named,
                            declaration_is_type || it.import_kind.is_type(),
                        ),
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(it) => (
                            &it.local,
                            it.span,
                            ImportBindingKind::Default,
                            declaration_is_type,
                        ),
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(it) => (
                            &it.local,
                            it.span,
                            ImportBindingKind::Namespace,
                            declaration_is_type,
                        ),
                    };
                    ImportBinding {
                        local: local.name.to_string(),
                        start: span.start,
                        end: span.end,
                        kind,
                        is_type_only,
                    }
                })
                .collect();
            (!bindings.is_empty()).then_some(ImportDeclarationBindings {
                start: import.span.start,
                end: import.span.end,
                is_type_only: declaration_is_type,
                source_start: import.source.span.start,
                source_end: import.source.span.end,
                with_clause_end: import.with_clause.as_ref().map(|clause| clause.span.end),
                bindings,
            })
        })
        .collect();
    let mut reference_counts: FxHashMap<String, usize> = declarations
        .iter()
        .flat_map(|declaration| &declaration.bindings)
        .map(|binding| (binding.local.clone(), 0))
        .collect();
    if !reference_counts.is_empty() {
        let mut counter = ReferenceCounter {
            counts: &mut reference_counts,
        };
        counter.visit_program(program);
    }
    FileImportBindings {
        is_typescript,
        declarations,
        reference_counts,
    }
}

struct ReferenceCounter<'c> {
    counts: &'c mut FxHashMap<String, usize>,
}

impl<'a> Visit<'a> for ReferenceCounter<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(count) = self.counts.get_mut(it.name.as_str()) {
            *count += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bindings(source: &str) -> FileImportBindings {
        import_bindings(Path::new("barrel.ts"), source).unwrap()
    }

    #[test]
    fn counts_export_list_specifiers_as_references() {
        let source = "import { a } from './a';\nimport { used } from './used';\nused();\nexport { a, used };\n";
        let found = bindings(source);
        assert_eq!(found.reference_counts["a"], 1);
        assert_eq!(found.reference_counts["used"], 2);
        assert_eq!(found.declarations.len(), 2);
        let first = &found.declarations[0];
        assert_eq!(
            &source[first.start as usize..first.end as usize],
            "import { a } from './a';"
        );
        assert_eq!(first.bindings[0].kind, ImportBindingKind::Named);
    }

    #[test]
    fn counts_type_and_jsx_references() {
        let source = "import Box, * as ns from './box';\nimport { type T } from './t';\nconst x: T = 1;\nconst y = <Box />;\nexport { x, y };\n";
        let found = import_bindings(Path::new("view.tsx"), source).unwrap();
        assert_eq!(found.reference_counts["T"], 1);
        assert_eq!(found.reference_counts["Box"], 1);
        assert_eq!(found.reference_counts["ns"], 0);
        let kinds: Vec<_> = found.declarations[0]
            .bindings
            .iter()
            .map(|binding| binding.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![ImportBindingKind::Default, ImportBindingKind::Namespace]
        );
    }

    #[test]
    fn skips_side_effect_imports() {
        assert!(bindings("import './polyfill';\n").declarations.is_empty());
    }

    #[test]
    fn gives_none_for_a_component_file_or_a_parse_error() {
        assert_eq!(
            import_bindings(
                Path::new("a.vue"),
                "<script>import { a } from './a';</script>"
            ),
            None
        );
        assert_eq!(import_bindings(Path::new("a.ts"), "import { from;"), None);
    }

    fn requests(path: &str, source: &str) -> Vec<(usize, String, bool)> {
        module_requests(Path::new(path), source)
            .into_iter()
            .map(|request| (request.line, request.specifier, request.loads_module))
            .collect()
    }

    #[test]
    fn module_requests_mark_typescript_elision_as_no_load() {
        let source = "import './a';\nimport { b } from './b';\nimport {} from './c';\nimport type { D } from './d';\nexport { e } from './e';\nexport { type F } from './f';\nexport {} from './g';\nexport * from './h';\nimport i from './i.json' with { type: 'json' };\nexport type { J } from './j';\n";
        let expected = |b_loads: bool, c_loads: bool, g_loads: bool| {
            vec![
                (0, "./a".to_owned(), true),
                (1, "./b".to_owned(), b_loads),
                (2, "./c".to_owned(), c_loads),
                (4, "./e".to_owned(), true),
                (5, "./f".to_owned(), false),
                (6, "./g".to_owned(), g_loads),
                (7, "./h".to_owned(), true),
                (8, "./i.json".to_owned(), false),
            ]
        };
        assert_eq!(requests("a.ts", source), expected(false, false, false));
        let js = source.replace("import type { D } from './d';\n", "\n");
        let js = js.replace("export type { J } from './j';\n", "");
        let js = js.replace("export { type F } from './f';", "export {} from './f';");
        let mut js_expected = expected(true, true, true);
        js_expected[4].2 = true;
        assert_eq!(requests("a.js", &js), js_expected);
    }

    #[test]
    fn module_requests_are_empty_for_a_parse_error() {
        assert!(requests("a.ts", "import './a';\nimport { from;").is_empty());
    }

    #[test]
    fn records_source_span_type_flags_and_attributes() {
        let ts_source = "import type { A } from './a';\nimport { type B, c } from './b';\nimport d from \"./data.json\" with { type: 'json' };\n";
        let ts = import_bindings(Path::new("mod.ts"), ts_source).unwrap();
        assert!(ts.is_typescript);
        assert_eq!(ts.declarations.len(), 3);

        let first = &ts.declarations[0];
        assert!(first.is_type_only);
        assert!(first.bindings[0].is_type_only);
        assert_eq!(
            &ts_source[first.source_start as usize..first.source_end as usize],
            "'./a'"
        );
        assert_eq!(first.with_clause_end, None);

        let second = &ts.declarations[1];
        assert!(!second.is_type_only);
        assert!(second.bindings[0].is_type_only);
        assert!(!second.bindings[1].is_type_only);

        let third = &ts.declarations[2];
        assert!(!third.is_type_only);
        assert!(!third.bindings[0].is_type_only);
        let with_end = third.with_clause_end.unwrap() as usize;
        assert_eq!(
            &ts_source[third.source_start as usize..with_end],
            "\"./data.json\" with { type: 'json' }"
        );

        let js = import_bindings(Path::new("mod.js"), "import { x } from './x.js';\n").unwrap();
        assert!(!js.is_typescript);
        assert!(!js.declarations[0].is_type_only);
    }
}
