//! The exports of a module that run each of its env reads (issue #5396).
//!
//! A client file that imports a module does not run every function of that
//! module. A read in a function body runs only when a caller reaches that
//! function. The bundler also drops a function that no imported export
//! reaches. This module tells, for each env read of a module, which code can
//! run it:
//!
//! - [`ReadReach::OnLoad`]: top-level code reads the var when the module
//!   loads, so every import runs the read.
//! - [`ReadReach::Exports`]: the read sits in a function, and only the listed
//!   exports reach that function.
//!
//! Each top-level statement has a role. A function declaration, and a
//! variable declaration whose initializers are all functions, run only when
//! called. An export declaration of such a function is live when an importer
//! names the export. Every other statement runs on load. Liveness spreads
//! through the value references between top-level bindings, so an exported
//! function that calls a local helper makes the helper live.

use std::path::Path;

use oxc_ast::AstKind;
use oxc_ast::ast::{
    Declaration, ExportDefaultDeclarationKind, Expression, Program, Statement, VariableDeclaration,
};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::graph::ImportedNameRef;
use fallow_types::extract::EnvRead;

/// The UTF-8 byte order mark. Extraction measures offsets after it.
const BOM: char = '\u{FEFF}';

/// The export name of a default export.
const DEFAULT_EXPORT: &str = "default";

/// The code that can run one env read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ReadReach {
    /// Top-level code runs the read when the module loads.
    OnLoad,
    /// Only the named exports reach the read. An empty set means that no
    /// export reaches it.
    Exports(FxHashSet<String>),
}

/// The names that the client cone imports from one module.
#[derive(Debug, Default)]
pub(super) struct ConeImports {
    /// The cone uses the module as a whole: a namespace import, a re-export,
    /// or an edge whose names are not known.
    whole_module: bool,
    names: FxHashSet<String>,
}

impl ConeImports {
    /// Add the names of one cone edge into the module.
    pub(super) fn add<'a>(&mut self, names: impl Iterator<Item = Option<ImportedNameRef<'a>>>) {
        for name in names {
            match name {
                Some(ImportedNameRef::Named(name)) => {
                    self.names.insert(name.to_owned());
                }
                Some(ImportedNameRef::Default) => {
                    self.names.insert(DEFAULT_EXPORT.to_owned());
                }
                // A side-effect import runs only the top-level code.
                Some(ImportedNameRef::SideEffect) => {}
                Some(ImportedNameRef::Namespace) | None => self.whole_module = true,
            }
        }
    }

    /// Whether the cone can run a read with this reach.
    pub(super) fn runs(&self, reach: &ReadReach) -> bool {
        match reach {
            ReadReach::OnLoad => true,
            ReadReach::Exports(exports) => {
                (self.whole_module && !exports.is_empty())
                    || exports.iter().any(|name| self.names.contains(name))
            }
        }
    }
}

/// Read and parse the module at `path`, and give the reach of each read in
/// `reads`, in the same order. `None` when the file cannot be read or parsed
/// cleanly: the caller then counts every read.
pub(super) fn read_reaches(path: &Path, reads: &[EnvRead]) -> Option<Vec<ReadReach>> {
    let source_type = SourceType::from_path(path).ok()?;
    let text = std::fs::read_to_string(path).ok()?;
    let source = text.strip_prefix(BOM).unwrap_or(&text);
    fallow_extract::parse_bounded_or_default(source, source_type, |parsed| {
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return None;
        }
        Some(reaches_in_program(&parsed.program, reads))
    })
}

/// The role of one top-level statement.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Role {
    /// Code that runs when the module loads.
    OnLoad,
    /// A function that runs only when live code calls it.
    Local,
    /// An exported function, live when an importer names one of the exports.
    Export(Vec<String>),
    /// Code with no run-time effect: an import, a re-export, a type, or an
    /// `export { x as y }` list. The specifiers of a list are handled by name.
    Inert,
}

fn reaches_in_program(program: &Program<'_>, reads: &[EnvRead]) -> Vec<ReadReach> {
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(program)
        .semantic;
    let statements: Vec<Span> = program.body.iter().map(GetSpan::span).collect();
    let roles: Vec<Role> = program.body.iter().map(statement_role).collect();
    let graph = StatementGraph::collect(&semantic, &statements);

    let on_load = graph.live(&roles, &FxHashSet::default());
    let mut export_names: Vec<&str> = roles
        .iter()
        .filter_map(|role| match role {
            Role::Export(names) => Some(names.iter().map(String::as_str)),
            _ => None,
        })
        .flatten()
        .chain(graph.specifier_targets.keys().map(String::as_str))
        .collect();
    export_names.sort_unstable();
    export_names.dedup();
    let live_by_export: Vec<(&str, Vec<bool>)> = export_names
        .into_iter()
        .map(|name| {
            let seed: FxHashSet<&str> = std::iter::once(name).collect();
            (name, graph.live(&roles, &seed))
        })
        .collect();

    reads
        .iter()
        .map(|read| {
            let Some(index) = statement_index(&statements, read.span_start) else {
                return ReadReach::OnLoad;
            };
            if on_load[index] {
                return ReadReach::OnLoad;
            }
            ReadReach::Exports(
                live_by_export
                    .iter()
                    .filter(|(_, live)| live[index])
                    .map(|(name, _)| (*name).to_owned())
                    .collect(),
            )
        })
        .collect()
}

/// The index of the top-level statement that holds `offset`.
fn statement_index(statements: &[Span], offset: u32) -> Option<usize> {
    let index = statements.partition_point(|span| span.start <= offset);
    let index = index.checked_sub(1)?;
    (offset < statements[index].end).then_some(index)
}

fn statement_role(statement: &Statement<'_>) -> Role {
    match statement {
        Statement::ImportDeclaration(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_)
        | Statement::ExportAllDeclaration(_)
        | Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_) => Role::Inert,
        // A TS namespace or enum is type syntax for oxc, but it runs code on
        // load, so only a type alias and an interface are inert.
        Statement::ExportDeclaration(export)
            if matches!(
                export.declaration,
                Declaration::TSTypeAliasDeclaration(_) | Declaration::TSInterfaceDeclaration(_)
            ) =>
        {
            Role::Inert
        }
        Statement::ExportDeclaration(export) => {
            declared_functions(&export.declaration).map_or(Role::OnLoad, Role::Export)
        }
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(_)
            | ExportDefaultDeclarationKind::ArrowFunctionExpression(_)
            | ExportDefaultDeclarationKind::FunctionExpression(_)
            | ExportDefaultDeclarationKind::Identifier(_) => {
                Role::Export(vec![DEFAULT_EXPORT.to_owned()])
            }
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => Role::Inert,
            _ => Role::OnLoad,
        },
        Statement::FunctionDeclaration(_) => Role::Local,
        Statement::VariableDeclaration(variable) if only_function_initializers(variable) => {
            Role::Local
        }
        _ => Role::OnLoad,
    }
}

/// The names that a declaration binds, when it declares only functions.
fn declared_functions(declaration: &Declaration<'_>) -> Option<Vec<String>> {
    match declaration {
        Declaration::FunctionDeclaration(function) => {
            Some(vec![function.id.as_ref()?.name.to_string()])
        }
        Declaration::VariableDeclaration(variable) if only_function_initializers(variable) => Some(
            variable
                .declarations
                .iter()
                .flat_map(|declarator| declarator.id.get_binding_identifiers())
                .map(|id| id.name.to_string())
                .collect(),
        ),
        _ => None,
    }
}

/// Whether every declarator of a variable declaration binds a function.
fn only_function_initializers(variable: &VariableDeclaration<'_>) -> bool {
    variable.declarations.iter().all(|declarator| {
        matches!(
            declarator
                .init
                .as_ref()
                .map(Expression::without_parentheses),
            Some(Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
        )
    })
}

/// The value references between the top-level statements of a module.
struct StatementGraph {
    /// For each statement, the statements that declare a binding it reads.
    reads: Vec<FxHashSet<usize>>,
    /// For each `export { local as name }` specifier: the export name and the
    /// statements that declare the local binding.
    specifier_targets: FxHashMap<String, FxHashSet<usize>>,
}

impl StatementGraph {
    fn collect(semantic: &Semantic<'_>, statements: &[Span]) -> Self {
        let scoping = semantic.scoping();
        let nodes = semantic.nodes();
        let mut reads = vec![FxHashSet::default(); statements.len()];
        let mut specifier_targets: FxHashMap<String, FxHashSet<usize>> = FxHashMap::default();
        for symbol in scoping.iter_bindings_in(scoping.root_scope_id()) {
            let declaration = nodes.get_node(scoping.symbol_declaration(symbol)).span();
            let Some(declaring) = statement_index(statements, declaration.start) else {
                continue;
            };
            for reference in scoping.get_resolved_references(symbol) {
                if !reference.is_value() {
                    continue;
                }
                let node_id = reference.node_id();
                if let Some(exported) = export_specifier_name(semantic, node_id) {
                    specifier_targets
                        .entry(exported)
                        .or_default()
                        .insert(declaring);
                    continue;
                }
                let Some(reader) =
                    statement_index(statements, nodes.get_node(node_id).span().start)
                else {
                    continue;
                };
                if reader != declaring {
                    reads[reader].insert(declaring);
                }
            }
        }
        Self {
            reads,
            specifier_targets,
        }
    }

    /// The statements that run when an importer names the exports in
    /// `imported`.
    fn live(&self, roles: &[Role], imported: &FxHashSet<&str>) -> Vec<bool> {
        let mut live: Vec<bool> = roles
            .iter()
            .map(|role| match role {
                Role::OnLoad => true,
                Role::Export(names) => names.iter().any(|name| imported.contains(name.as_str())),
                Role::Local | Role::Inert => false,
            })
            .collect();
        for name in imported {
            if let Some(targets) = self.specifier_targets.get(*name) {
                for &target in targets {
                    live[target] = true;
                }
            }
        }
        let mut stack: Vec<usize> = (0..live.len()).filter(|&index| live[index]).collect();
        while let Some(index) = stack.pop() {
            for &declaring in &self.reads[index] {
                if !live[declaring] {
                    live[declaring] = true;
                    stack.push(declaring);
                }
            }
        }
        live
    }
}

/// The export name when a reference is the local side of an
/// `export { local as name }` specifier.
fn export_specifier_name(
    semantic: &Semantic<'_>,
    node_id: oxc_syntax::node::NodeId,
) -> Option<String> {
    semantic
        .nodes()
        .ancestor_kinds(node_id)
        .find_map(|kind| match kind {
            AstKind::ExportSpecifier(specifier) => Some(specifier.exported.name().to_string()),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::extract::EnvReadForm;

    /// The reach of each `process.env.<NAME>` read in `source`, by name.
    fn reaches(source: &str) -> Vec<(String, ReadReach)> {
        let reads: Vec<EnvRead> = source
            .match_indices("process.env.")
            .map(|(start, _)| {
                let name_start = start + "process.env.".len();
                let name: String = source[name_start..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                EnvRead {
                    name,
                    span_start: u32::try_from(name_start).expect("small source"),
                    form: EnvReadForm::Dotted,
                }
            })
            .collect();
        let result = fallow_extract::parse_bounded_or_default(source, SourceType::ts(), |parsed| {
            reaches_in_program(&parsed.program, &reads)
        });
        reads
            .into_iter()
            .map(|read| read.name)
            .zip(result)
            .collect()
    }

    fn exports(names: &[&str]) -> ReadReach {
        ReadReach::Exports(names.iter().map(|name| (*name).to_owned()).collect())
    }

    #[test]
    fn a_top_level_read_runs_on_load() {
        assert_eq!(
            reaches("const key = process.env.KEY;\nexport const f = () => key;\n"),
            [("KEY".to_owned(), ReadReach::OnLoad)]
        );
    }

    #[test]
    fn a_read_in_an_exported_function_needs_that_export() {
        assert_eq!(
            reaches("export const f = () => process.env.A;\nexport function g() { return 1; }\n"),
            [("A".to_owned(), exports(&["f"]))]
        );
    }

    #[test]
    fn a_local_helper_is_reached_through_its_callers() {
        assert_eq!(
            reaches(
                "function read() { return process.env.A; }\n\
                 export const f = () => read();\nexport const g = () => read();\n"
            ),
            [("A".to_owned(), exports(&["f", "g"]))]
        );
    }

    #[test]
    fn a_helper_that_top_level_code_calls_runs_on_load() {
        assert_eq!(
            reaches("function read() { return process.env.A; }\nconst value = read();\n"),
            [("A".to_owned(), ReadReach::OnLoad)]
        );
    }

    #[test]
    fn an_export_list_names_the_local_function() {
        assert_eq!(
            reaches("function read() { return process.env.A; }\nexport { read as key, read };\n"),
            [("A".to_owned(), exports(&["key", "read"]))]
        );
    }

    #[test]
    fn a_default_export_function_needs_the_default_import() {
        assert_eq!(
            reaches("export default function read() { return process.env.A; }\n"),
            [("A".to_owned(), exports(&["default"]))]
        );
        assert_eq!(
            reaches("const read = () => process.env.A;\nexport default read;\n"),
            [("A".to_owned(), exports(&["default"]))]
        );
    }

    #[test]
    fn a_read_in_an_exported_namespace_runs_on_load() {
        assert_eq!(
            reaches("export namespace Config {\n  export const key = process.env.A;\n}\n"),
            [("A".to_owned(), ReadReach::OnLoad)]
        );
    }

    #[test]
    fn a_read_in_an_exported_enum_or_abstract_class_runs_on_load() {
        assert_eq!(
            reaches("export enum Limit { Max = Number(process.env.A) }\n"),
            [("A".to_owned(), ReadReach::OnLoad)]
        );
        assert_eq!(
            reaches("export abstract class Base { static token = process.env.B; }\n"),
            [("B".to_owned(), ReadReach::OnLoad)]
        );
    }

    #[test]
    fn an_exported_value_with_a_read_runs_on_load() {
        assert_eq!(
            reaches("export const config = { key: process.env.A };\n"),
            [("A".to_owned(), ReadReach::OnLoad)]
        );
    }

    #[test]
    fn cone_imports_match_the_reach() {
        let reach = exports(&["f"]);
        let mut imports = ConeImports::default();
        imports.add(std::iter::once(Some(ImportedNameRef::Named("g"))));
        assert!(!imports.runs(&reach));
        imports.add(std::iter::once(Some(ImportedNameRef::SideEffect)));
        assert!(!imports.runs(&reach));
        assert!(imports.runs(&ReadReach::OnLoad));
        imports.add(std::iter::once(None));
        assert!(imports.runs(&reach));
        assert!(!imports.runs(&exports(&[])));
    }
}
