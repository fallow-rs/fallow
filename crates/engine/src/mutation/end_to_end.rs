//! The test entry points that only an end-to-end runner runs, for example a
//! Playwright spec. No unit test runner lists such a file, so it is not a
//! test file of the plan (#7197).
//!
//! The patterns of the plugins select the candidates, but they do not decide:
//! Playwright also selects the unit tests of other runners by name. A file
//! leaves the plan only on proof from its code:
//!
//! - its test function comes from an end-to-end framework, directly or
//!   through local modules that re-export or extend it;
//! - it uses a global or a package that exists only in an end-to-end runner,
//!   and no unit test pattern selects it;
//! - it declares no test, has no test-file name, and no unit test pattern
//!   selects it, for example a page object.
//!
//! Each other file stays in the plan. When the runner does not list it, the
//! run is `partial` and names it. A wrong removal gives no message, so a doubt
//! always keeps the file.

use std::path::Path;
use std::sync::OnceLock;

use fallow_extract::JsText;
use fallow_types::discover::{EndToEndMatch, FileId};
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, BindingPattern, CallExpression, Declaration, ExportDefaultDeclarationKind,
    ExportFromDeclaration, ExportSpecifier, Expression, IdentifierReference,
    ImportDeclarationSpecifier, Program, Statement, VariableDeclaration,
};
use oxc_semantic::{Semantic, SemanticBuilder};
use rustc_hash::{FxHashMap, FxHashSet};

use super::layout::Layout;
use crate::core_backend::BackendTestIncludes;
use crate::graph::ModuleGraph;
use crate::module_graph::relative_key_path;
use crate::source_edits::declaration_names;

/// The functions that declare a test or a hook in the unit test runners.
/// Vitest, Jest and `bun test` can also give them as globals. Playwright
/// gives no global.
const TEST_FUNCTIONS: &[&str] = &[
    "after",
    "afterAll",
    "afterEach",
    "before",
    "beforeAll",
    "beforeEach",
    "bench",
    "context",
    "describe",
    "fdescribe",
    "fit",
    "it",
    "specify",
    "suite",
    "test",
    "xdescribe",
    "xit",
    "xtest",
];

/// The modules of the unit test runners.
const UNIT_TEST_MODULES: &[&str] = &[
    "@jest/globals",
    "@rstest/core",
    "ava",
    "bun:test",
    "jasmine",
    "mocha",
    "node:test",
    "tap",
    "tape",
    "uvu",
    "vite-plus/test",
    "vitest",
];

const PLAYWRIGHT_TEST_MODULES: &[&str] = &["@playwright/test", "playwright/test"];

/// The exports of [`PLAYWRIGHT_TEST_MODULES`] that give a test function. The
/// other exports, for example `chromium` and `expect`, also work in a unit
/// test.
const PLAYWRIGHT_TEST_EXPORTS: &[&str] = &["default", "mergeTests", "test"];

/// The exports of `@cucumber/cucumber` that register a step or a hook.
const CUCUMBER_EXPORTS: &[&str] = &[
    "After",
    "AfterAll",
    "AfterStep",
    "Before",
    "BeforeAll",
    "BeforeStep",
    "Given",
    "Then",
    "When",
    "defineStep",
];

/// The globals that Cypress gives to a spec.
const CYPRESS_GLOBALS: &[&str] = &["Cypress", "cy"];

/// The longest chain of local modules that the trace of a test function
/// follows.
const MAX_TRACE_DEPTH: usize = 16;

/// The runner that gives a test function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    EndToEnd,
    /// A unit test runner, or a source that the trace does not follow.
    Other,
}

/// A use of a name of a module, with the member that the use reads first:
/// `test` with `describe` for `test.describe(...)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Reference {
    name: String,
    member: Option<String>,
}

/// What a name in the top scope of a module holds.
#[derive(Debug)]
enum Binding {
    /// An export of another module. `*` is the module object.
    Import { source: String, name: String },
    /// A value that starts at another name, for example
    /// `const test = base.extend({})`.
    Derived(Reference),
}

/// The facts of one module that the trace of a test function reads.
#[derive(Debug, Default)]
struct ModuleFacts {
    bindings: FxHashMap<String, Binding>,
    /// The local name of each export, or the binding of a re-export.
    exports: FxHashMap<String, Binding>,
    /// The packages and modules of `export * from`.
    stars: Vec<String>,
    /// The callees that start at a name of the top scope.
    calls: FxHashSet<Reference>,
    /// The callees that start at a name that no scope of the module declares.
    global_calls: FxHashSet<String>,
    /// The sources that the module loads for their values.
    sources: FxHashSet<String>,
    /// True when the module reads `import.meta.vitest`.
    has_in_source_tests: bool,
}

/// Decides which test entry points only an end-to-end runner runs. The facts
/// of each module are read once.
pub(super) struct EndToEndSpecs<'a> {
    graph: &'a ModuleGraph,
    root: &'a Path,
    includes: &'a BackendTestIncludes,
    /// The facts by file id. `None` when the parser cannot read the module.
    facts: Vec<OnceLock<Option<ModuleFacts>>>,
}

impl<'a> EndToEndSpecs<'a> {
    pub(super) fn new(
        graph: &'a ModuleGraph,
        root: &'a Path,
        includes: &'a BackendTestIncludes,
    ) -> Self {
        Self {
            graph,
            root,
            includes,
            facts: std::iter::repeat_with(OnceLock::new)
                .take(graph.module_count())
                .collect(),
        }
    }

    /// True when the module `entry` is proven to be no test of a unit runner.
    pub(super) fn contains(&self, entry: FileId) -> bool {
        let Some(node) = self.graph.module(entry) else {
            return false;
        };
        let path = relative_key_path(&node.path, self.root);
        let selected = self.includes.end_to_end_match(&path);
        if selected == EndToEndMatch::None {
            return false;
        }
        let Some(facts) = self.facts(entry) else {
            return false;
        };
        if facts.loads_a_unit_runner() {
            return false;
        }
        let only_end_to_end = selected == EndToEndMatch::Exclusive;
        if only_end_to_end && facts.needs_end_to_end_runner() {
            return true;
        }
        let mut has_end_to_end_test = false;
        for call in &facts.calls {
            if self.trace(entry, call, 0) == Origin::EndToEnd {
                has_end_to_end_test = true;
            } else if facts.is_test_function(call) {
                return false;
            }
        }
        let has_global_test = facts
            .global_calls
            .iter()
            .any(|function| TEST_FUNCTIONS.contains(&function.as_str()));
        !has_global_test && (has_end_to_end_test || (only_end_to_end && !has_test_name(&path)))
    }

    fn facts(&self, file: FileId) -> Option<&ModuleFacts> {
        self.facts
            .get(file.0 as usize)?
            .get_or_init(|| {
                let path = &self.graph.module(file)?.path;
                let source = fallow_io::read_guard::read_regular_text(path).ok()?;
                ModuleFacts::read(&path.to_string_lossy(), &source)
            })
            .as_ref()
    }

    /// The origin of the value that `reference` starts at in `file`.
    fn trace(&self, file: FileId, reference: &Reference, depth: usize) -> Origin {
        let binding = self
            .facts(file)
            .and_then(|facts| facts.bindings.get(&reference.name));
        match binding {
            Some(binding) if depth < MAX_TRACE_DEPTH => self.trace_binding(
                file,
                &reference.name,
                binding,
                reference.member.as_deref(),
                depth,
            ),
            _ => Origin::Other,
        }
    }

    /// The origin of `binding`. `local` is its name in `file`, and `member`
    /// is the member that the use reads from a module object.
    fn trace_binding(
        &self,
        file: FileId,
        local: &str,
        binding: &Binding,
        member: Option<&str>,
        depth: usize,
    ) -> Origin {
        let (source, name) = match binding {
            Binding::Derived(reference) => return self.trace(file, reference, depth + 1),
            Binding::Import { source, name } if name == "*" => match member {
                Some(member) => (source, member),
                None => return Origin::Other,
            },
            Binding::Import { source, name } => (source, name.as_str()),
        };
        if is_end_to_end_export(source, name) {
            return Origin::EndToEnd;
        }
        self.import_target(file, local)
            .map_or(Origin::Other, |target| {
                self.trace_export(target, name, depth + 1)
            })
    }

    /// The origin of the export `name` of `file`.
    fn trace_export(&self, file: FileId, name: &str, depth: usize) -> Origin {
        if depth >= MAX_TRACE_DEPTH {
            return Origin::Other;
        }
        let Some(facts) = self.facts(file) else {
            return Origin::Other;
        };
        match facts.exports.get(name) {
            Some(Binding::Derived(reference)) => return self.trace(file, reference, depth + 1),
            Some(Binding::Import { source, name }) if is_end_to_end_export(source, name) => {
                return Origin::EndToEnd;
            }
            _ => {}
        }
        let is_local = facts.exports.contains_key(name);
        let Some(node) = self.graph.module(file) else {
            return Origin::Other;
        };
        let named = node
            .re_exports
            .iter()
            .find(|edge| !edge.is_type_only && edge.exported_name(self.graph) == name);
        if let Some(edge) = named {
            let imported = edge.imported_name(self.graph);
            return self.trace_export(edge.source_file, imported, depth + 1);
        }
        if is_local || name == "default" {
            return Origin::Other;
        }
        // With more than one star the module that gives the name is not
        // certain, so each one must agree.
        let mut origins = facts
            .stars
            .iter()
            .filter(|source| !is_local_specifier(source))
            .map(|source| is_end_to_end_export(source, name))
            .chain(
                node.re_exports
                    .iter()
                    .filter(|edge| !edge.is_type_only && edge.imports_star())
                    .map(|edge| {
                        self.trace_export(edge.source_file, name, depth + 1) == Origin::EndToEnd
                    }),
            )
            .peekable();
        if origins.peek().is_some() && origins.all(|end_to_end| end_to_end) {
            Origin::EndToEnd
        } else {
            Origin::Other
        }
    }

    /// The module that the import with the local name `local` loads.
    fn import_target(&self, file: FileId, local: &str) -> Option<FileId> {
        self.graph
            .outgoing_symbol_edges(file)
            .find(|(_, symbols)| {
                symbols
                    .iter()
                    .any(|symbol| !symbol.is_type_only && symbol.local_name == local)
            })
            .map(|(target, _)| target)
    }
}

fn is_end_to_end_export(source: &str, name: &str) -> bool {
    (PLAYWRIGHT_TEST_MODULES.contains(&source) && PLAYWRIGHT_TEST_EXPORTS.contains(&name))
        || (source == "@cucumber/cucumber" && CUCUMBER_EXPORTS.contains(&name))
}

fn is_local_specifier(source: &str) -> bool {
    source.starts_with('.') || source.starts_with('/')
}

/// True when a default file pattern of a unit test runner can select the
/// path. `node --test` also runs each file below a `test` directory.
fn has_test_name(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let mut segments = lower.split('/').rev();
    let name = segments.next().unwrap_or_default();
    crate::runner_entry::has_test_file_marker(name) || segments.any(|segment| segment == "test")
}

impl ModuleFacts {
    /// Reads the script code of a file. `None` when the parser stops at a
    /// fatal error or does not support the file type.
    fn read(path: &str, source: &str) -> Option<Self> {
        let (text, kind) = Layout::from_path(path)?.parse_view(source);
        fallow_extract::parse_bounded_or_default(&text, kind.source_type(), |parsed| {
            if parsed.fatal_error {
                return None;
            }
            let semantic = SemanticBuilder::new()
                .with_build_nodes(true)
                .build(&parsed.program)
                .semantic;
            let mut facts = Self::default();
            facts.read_statements(&parsed.program);
            facts.read_uses(&semantic);
            Some(facts)
        })
    }

    /// True when the module loads a unit test runner, or holds in-source tests
    /// of Vitest.
    fn loads_a_unit_runner(&self) -> bool {
        self.has_in_source_tests
            || UNIT_TEST_MODULES
                .iter()
                .any(|module| self.sources.contains(*module))
    }

    /// True when the module uses a global or a package that works only in an
    /// end-to-end runner.
    fn needs_end_to_end_runner(&self) -> bool {
        CYPRESS_GLOBALS
            .iter()
            .any(|global| self.global_calls.contains(*global))
            || self
                .sources
                .iter()
                .any(|source| source == "@wdio/globals" || is_k6_module(source))
    }

    /// True when the callee has the name of a test function, here or in the
    /// module that exports it.
    fn is_test_function(&self, call: &Reference) -> bool {
        let is_test = |name: &str| TEST_FUNCTIONS.contains(&name);
        is_test(&call.name)
            || call.member.as_deref().is_some_and(is_test)
            || matches!(
                self.bindings.get(&call.name),
                Some(Binding::Import { name, .. }) if is_test(name)
            )
    }

    fn read_statements(&mut self, program: &Program<'_>) {
        for statement in &program.body {
            match statement {
                Statement::ImportDeclaration(import) if import.import_kind.is_value() => {
                    self.read_import(import);
                }
                Statement::VariableDeclaration(variables) => self.read_variables(variables),
                Statement::ExportDeclaration(export) => {
                    self.read_exported_declaration(&export.declaration);
                }
                Statement::ExportNamedDeclaration(export) if export.export_kind.is_value() => {
                    for specifier in value_specifiers(&export.specifiers) {
                        self.export_local(
                            specifier.exported.name().to_string(),
                            specifier.local.name().to_string(),
                        );
                    }
                }
                Statement::ExportFromDeclaration(export) if export.export_kind.is_value() => {
                    self.read_re_export(export);
                }
                Statement::ExportDefaultDeclaration(export) => {
                    if let Some(reference) = default_value(&export.declaration) {
                        self.exports
                            .insert("default".to_owned(), Binding::Derived(reference));
                    }
                }
                Statement::ExportAllDeclaration(export)
                    if export.export_kind.is_value() && export.exported.is_none() =>
                {
                    let source = export.source.value.text().into_owned();
                    self.sources.insert(source.clone());
                    self.stars.push(source);
                }
                _ => {}
            }
        }
    }

    fn read_exported_declaration(&mut self, declaration: &Declaration<'_>) {
        if let Declaration::VariableDeclaration(variables) = declaration {
            self.read_variables(variables);
        }
        let names = declaration_names(declaration);
        for name in names.into_iter().flat_map(|(_, names)| names) {
            self.export_local(name.clone(), name);
        }
    }

    fn read_re_export(&mut self, export: &ExportFromDeclaration<'_>) {
        let source = export.source.value.text().into_owned();
        for specifier in value_specifiers(&export.specifiers) {
            self.sources.insert(source.clone());
            self.exports.insert(
                specifier.exported.name().to_string(),
                Binding::Import {
                    source: source.clone(),
                    name: specifier.local.name().to_string(),
                },
            );
        }
    }

    fn read_import(&mut self, import: &oxc_ast::ast::ImportDeclaration<'_>) {
        let source = import.source.value.text().into_owned();
        let mut loads_value = import
            .specifiers
            .as_ref()
            .is_none_or(|list| list.is_empty());
        for specifier in import.specifiers.iter().flatten() {
            let name = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named) => {
                    if named.import_kind.is_type() {
                        continue;
                    }
                    named.imported.name().to_string()
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => "default".to_owned(),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => "*".to_owned(),
            };
            loads_value = true;
            self.bindings.insert(
                specifier.local().name.to_string(),
                Binding::Import {
                    source: source.clone(),
                    name,
                },
            );
        }
        if loads_value {
            self.sources.insert(source);
        }
    }

    /// Reads the constants of the top scope. A `let` or `var` can get another
    /// value later, so the trace does not follow it.
    fn read_variables(&mut self, variables: &VariableDeclaration<'_>) {
        if !variables.kind.is_const() {
            return;
        }
        for declarator in &variables.declarations {
            let Some(value) = &declarator.init else {
                continue;
            };
            let required = required_source(value);
            // The binding of the value, or of one member of the value.
            let binding = |member: Option<&str>| match &required {
                Some(source) => Some(Binding::Import {
                    source: source.clone(),
                    name: member.unwrap_or("*").to_owned(),
                }),
                None => start_of(value).map(|(id, first)| {
                    Binding::Derived(Reference {
                        name: id.name.to_string(),
                        member: first.or_else(|| member.map(ToOwned::to_owned)),
                    })
                }),
            };
            match &declarator.id {
                BindingPattern::BindingIdentifier(id) => {
                    if let Some(binding) = binding(None) {
                        self.bindings.insert(id.name.to_string(), binding);
                    }
                }
                BindingPattern::ObjectPattern(object) => {
                    for property in &object.properties {
                        if let (Some(name), BindingPattern::BindingIdentifier(id)) =
                            (property.key.name(), &property.value)
                            && let Some(binding) = binding(Some(name.text().as_ref()))
                        {
                            self.bindings.insert(id.name.to_string(), binding);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn export_local(&mut self, exported: String, name: String) {
        let reference = Reference { name, member: None };
        self.exports.insert(exported, Binding::Derived(reference));
    }

    /// Reads the calls and the loads of all scopes.
    fn read_uses(&mut self, semantic: &Semantic<'_>) {
        for node in semantic.nodes().iter() {
            match node.kind() {
                AstKind::CallExpression(call) => {
                    if let Some(source) = required_by(call) {
                        self.sources.insert(source);
                    }
                    self.read_callee(semantic, &call.callee);
                }
                AstKind::TaggedTemplateExpression(tagged) => {
                    self.read_callee(semantic, &tagged.tag);
                }
                AstKind::ImportExpression(import) => {
                    if let Expression::StringLiteral(source) = &import.source {
                        self.sources.insert(source.value.text().into_owned());
                    }
                }
                AstKind::StaticMemberExpression(access)
                    if access.property.name == "vitest"
                        && matches!(access.object, Expression::ImportMeta(_)) =>
                {
                    self.has_in_source_tests = true;
                }
                _ => {}
            }
        }
    }

    fn read_callee(&mut self, semantic: &Semantic<'_>, callee: &Expression<'_>) {
        let Some((id, member)) = start_of(callee) else {
            return;
        };
        let name = id.name.to_string();
        let scoping = semantic.scoping();
        match scoping.get_reference(id.reference_id()).symbol_id() {
            None => {
                self.global_calls.insert(name);
            }
            Some(symbol) if scoping.symbol_scope_id(symbol) == scoping.root_scope_id() => {
                self.calls.insert(Reference { name, member });
            }
            Some(_) => {}
        }
    }
}

fn value_specifiers<'e, 'a>(
    specifiers: &'e [ExportSpecifier<'a>],
) -> impl Iterator<Item = &'e ExportSpecifier<'a>> {
    specifiers
        .iter()
        .filter(|specifier| specifier.export_kind.is_value())
}

/// The start of the value of a default export.
fn default_value(declaration: &ExportDefaultDeclarationKind<'_>) -> Option<Reference> {
    let (id, member) = start_of(declaration.as_expression()?)?;
    let name = id.name.to_string();
    Some(Reference { name, member })
}

fn is_k6_module(source: &str) -> bool {
    source == "k6" || source.starts_with("k6/")
}

/// The source of a value that is a `require("...")` call.
fn required_source(value: &Expression<'_>) -> Option<String> {
    match value.get_inner_expression() {
        Expression::CallExpression(call) => required_by(call),
        _ => None,
    }
}

/// The source of a `require("...")` call.
fn required_by(call: &CallExpression<'_>) -> Option<String> {
    match call.arguments.first() {
        Some(Argument::StringLiteral(source)) if call.callee.is_specific_id("require") => {
            Some(source.value.text().into_owned())
        }
        _ => None,
    }
}

/// The name at the start of a chain of members and calls, with the member
/// that the chain reads first: `base` with `extend` for
/// `base.extend({}).extend({})`.
fn start_of<'e, 'a>(
    expression: &'e Expression<'a>,
) -> Option<(&'e IdentifierReference<'a>, Option<String>)> {
    let mut member = None;
    let mut current = expression.get_inner_expression();
    loop {
        current = match current {
            Expression::Identifier(id) => return Some((id, member)),
            Expression::StaticMemberExpression(access) => {
                member = Some(access.property.name.to_string());
                &access.object
            }
            Expression::CallExpression(call) => {
                member = None;
                &call.callee
            }
            Expression::TaggedTemplateExpression(tagged) => {
                member = None;
                &tagged.tag
            }
            _ => return None,
        }
        .get_inner_expression();
    }
}
