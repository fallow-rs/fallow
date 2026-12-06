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
}

/// One top-level import declaration with at least one binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportDeclarationBindings {
    /// The byte offset of the `import` keyword.
    pub start: u32,
    /// The byte offset after the end of the declaration.
    pub end: u32,
    /// The module specifier without quotes.
    pub source: String,
    /// The byte span `(start, end)` of the quoted module specifier literal.
    pub source_span: (u32, u32),
    /// True when the declaration loads the module at run time without import
    /// attributes (`import { a } from './m'`, not `import type` or `import { type a }`).
    pub has_unattributed_value_specifier: bool,
    /// The bindings, in source order.
    pub bindings: Vec<ImportBinding>,
}

/// The import declarations of a file and the references to their names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileImportBindings {
    /// The import declarations with bindings, in source order.
    pub declarations: Vec<ImportDeclarationBindings>,
    /// For each imported local name, the number of identifier references
    /// with that name in the file. A specifier of an `export { ... }` list
    /// without a `from` clause is a reference. The count matches by name, so
    /// a shadowing declaration can only make the count higher.
    pub reference_counts: FxHashMap<String, usize>,
}

/// The import bindings of the JavaScript or TypeScript file at `path`.
///
/// Returns `None` for a Vue, Svelte, Astro or other file type, and when the
/// file does not parse cleanly.
#[must_use]
pub fn import_bindings(path: &Path, source: &str) -> Option<FileImportBindings> {
    if fallow_extract::is_sfc_file(path)
        || path
            .extension()
            .is_some_and(|extension| extension == "astro")
    {
        return None;
    }
    let source_type = SourceType::from_path(path).ok()?;
    fallow_extract::parse_bounded(source, || {
        let allocator = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&allocator, source, source_type).parse();
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return None;
        }
        Some(collect(&parsed.program))
    })
    .flatten()
}

/// The `(start_line, module_specifier)` of each top-level statement in `source`
/// that loads its module at run time without import attributes.
///
/// Returns an empty list when any script block of `source` fails to parse, so
/// callers conservatively retain bare-import fallbacks rather than dropping a
/// module load from unparsed text.
#[must_use]
pub fn runtime_module_loads(path: &Path, source: &str) -> Vec<(usize, String)> {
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
    let mut loads = Vec::new();
    for block in blocks {
        let block_loads = fallow_extract::parse_bounded(&block.text, || {
            let allocator = oxc_allocator::Allocator::default();
            let parsed =
                oxc_parser::Parser::new(&allocator, &block.text, block.source_type).parse();
            if parsed.fatal_error || parsed.diagnostics.has_errors() {
                return None;
            }
            Some(collect_runtime_loads(
                &parsed.program,
                block.source_type,
                block.offset,
                &line_of,
            ))
        })
        .flatten();
        let Some(block_loads) = block_loads else {
            return Vec::new();
        };
        loads.extend(block_loads);
    }
    loads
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

fn collect_runtime_loads(
    program: &Program<'_>,
    source_type: SourceType,
    offset: u32,
    line_of: &impl Fn(u32) -> usize,
) -> Vec<(usize, String)> {
    let is_ts = source_type.is_typescript();
    let value_counts = if is_ts {
        collect_value_reference_counts(program)
    } else {
        FxHashMap::default()
    };
    let mut loads = Vec::new();
    for statement in &program.body {
        match statement {
            Statement::ImportDeclaration(import)
                if import.import_kind.is_value() && import.with_clause.is_none() =>
            {
                let guaranteed_runtime = match &import.specifiers {
                    None => true,
                    Some(specs) if specs.is_empty() => true,
                    Some(specs) if !is_ts => has_value_specifier(specs),
                    Some(specs) => specs.iter().any(|spec| {
                        let local = match spec {
                            ImportDeclarationSpecifier::ImportSpecifier(named)
                                if named.import_kind.is_value() =>
                            {
                                Some(named.local.name.as_str())
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(def) => {
                                Some(def.local.name.as_str())
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                                Some(ns.local.name.as_str())
                            }
                            ImportDeclarationSpecifier::ImportSpecifier(_) => None,
                        };
                        local.is_some_and(|name| value_counts.get(name).copied().unwrap_or(0) > 0)
                    }),
                };
                if guaranteed_runtime {
                    loads.push((
                        line_of(import.span.start + offset),
                        string_literal_value(&import.source),
                    ));
                }
            }
            Statement::ExportFromDeclaration(export)
                if export.export_kind.is_value() && export.with_clause.is_none() =>
            {
                let guaranteed_runtime = export.specifiers.is_empty()
                    || (!is_ts
                        && export
                            .specifiers
                            .iter()
                            .any(|spec| spec.export_kind.is_value()));
                if guaranteed_runtime {
                    loads.push((
                        line_of(export.span.start + offset),
                        string_literal_value(&export.source),
                    ));
                }
            }
            Statement::ExportAllDeclaration(export_all)
                if export_all.export_kind.is_value() && export_all.with_clause.is_none() =>
            {
                loads.push((
                    line_of(export_all.span.start + offset),
                    string_literal_value(&export_all.source),
                ));
            }
            _ => {}
        }
    }
    loads
}

fn collect_value_reference_counts(program: &Program<'_>) -> FxHashMap<String, usize> {
    let mut counts = FxHashMap::default();
    for statement in &program.body {
        let Statement::ImportDeclaration(import) = statement else {
            continue;
        };
        if !import.import_kind.is_value() {
            continue;
        }
        let Some(specs) = &import.specifiers else {
            continue;
        };
        for spec in specs {
            let local = match spec {
                ImportDeclarationSpecifier::ImportSpecifier(named)
                    if named.import_kind.is_value() =>
                {
                    named.local.name.as_str()
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(def) => def.local.name.as_str(),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => ns.local.name.as_str(),
                ImportDeclarationSpecifier::ImportSpecifier(_) => continue,
            };
            counts.entry(local.to_owned()).or_insert(0);
        }
    }
    if !counts.is_empty() {
        let mut visitor = ValueReferenceCounter {
            counts: &mut counts,
        };
        visitor.visit_program(program);
    }
    counts
}

fn collect(program: &Program<'_>) -> FileImportBindings {
    let declarations: Vec<ImportDeclarationBindings> = program
        .body
        .iter()
        .filter_map(|statement| {
            let Statement::ImportDeclaration(import) = statement else {
                return None;
            };
            let specs = import.specifiers.as_ref()?;
            let bindings: Vec<ImportBinding> = specs
                .iter()
                .map(|specifier| {
                    let (local, span, kind) = match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(it) => {
                            (&it.local, it.span, ImportBindingKind::Named)
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(it) => {
                            (&it.local, it.span, ImportBindingKind::Default)
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(it) => {
                            (&it.local, it.span, ImportBindingKind::Namespace)
                        }
                    };
                    ImportBinding {
                        local: local.name.to_string(),
                        start: span.start,
                        end: span.end,
                        kind,
                    }
                })
                .collect();
            (!bindings.is_empty()).then_some(ImportDeclarationBindings {
                start: import.span.start,
                end: import.span.end,
                source: string_literal_value(&import.source),
                source_span: (import.source.span.start, import.source.span.end),
                has_unattributed_value_specifier: import.import_kind.is_value()
                    && import.with_clause.is_none()
                    && has_value_specifier(specs),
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

struct ValueReferenceCounter<'c> {
    counts: &'c mut FxHashMap<String, usize>,
}

impl<'a> Visit<'a> for ValueReferenceCounter<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(count) = self.counts.get_mut(it.name.as_str()) {
            *count += 1;
        }
    }

    fn visit_ts_type(&mut self, _it: &oxc_ast::ast::TSType<'a>) {}

    fn visit_ts_interface_declaration(&mut self, _it: &oxc_ast::ast::TSInterfaceDeclaration<'a>) {}

    fn visit_ts_type_alias_declaration(&mut self, _it: &oxc_ast::ast::TSTypeAliasDeclaration<'a>) {}

    fn visit_ts_class_implements(&mut self, _it: &oxc_ast::ast::TSClassImplements<'a>) {}

    fn visit_export_named_declaration(&mut self, _it: &oxc_ast::ast::ExportNamedDeclaration<'a>) {}

    fn visit_ts_global_declaration(&mut self, _it: &oxc_ast::ast::TSGlobalDeclaration<'a>) {}

    fn visit_ts_import_equals_declaration(
        &mut self,
        it: &oxc_ast::ast::TSImportEqualsDeclaration<'a>,
    ) {
        if !it.import_kind.is_type() {
            oxc_ast_visit::walk::walk_ts_import_equals_declaration(self, it);
        }
    }

    fn visit_variable_declaration(&mut self, it: &oxc_ast::ast::VariableDeclaration<'a>) {
        if !it.declare {
            oxc_ast_visit::walk::walk_variable_declaration(self, it);
        }
    }

    fn visit_function(&mut self, it: &oxc_ast::ast::Function<'a>, flags: oxc_semantic::ScopeFlags) {
        if !it.declare {
            oxc_ast_visit::walk::walk_function(self, it, flags);
        }
    }

    fn visit_class(&mut self, it: &oxc_ast::ast::Class<'a>) {
        if !it.declare {
            oxc_ast_visit::walk::walk_class(self, it);
        }
    }

    fn visit_ts_enum_declaration(&mut self, it: &oxc_ast::ast::TSEnumDeclaration<'a>) {
        if !it.declare {
            oxc_ast_visit::walk::walk_ts_enum_declaration(self, it);
        }
    }

    fn visit_ts_namespace_declaration(&mut self, it: &oxc_ast::ast::TSNamespaceDeclaration<'a>) {
        if !it.declare {
            oxc_ast_visit::walk::walk_ts_namespace_declaration(self, it);
        }
    }

    fn visit_ts_external_module_declaration(
        &mut self,
        it: &oxc_ast::ast::TSExternalModuleDeclaration<'a>,
    ) {
        if !it.declare {
            oxc_ast_visit::walk::walk_ts_external_module_declaration(self, it);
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
}
