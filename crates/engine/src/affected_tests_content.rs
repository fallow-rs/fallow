//! Registrations in files that a runner selects without a test marker.

use std::path::Path;

use fallow_extract::JsText;
use fallow_graph::graph::ModuleGraph;
use fallow_types::discover::FileId;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, AssignmentTarget, BindingPattern, Expression, ImportDeclarationSpecifier,
    ObjectPropertyKind,
};
use oxc_semantic::{NodeId, Semantic, SemanticBuilder, SymbolId};
use rustc_hash::FxHashMap;

#[derive(Default, PartialEq)]
enum Registration {
    #[default]
    None,
    /// Only a function in this file declares tests. Its caller runs them.
    Deferred,
    Direct,
}

#[derive(Default)]
pub(super) struct Registrations {
    tests: Registration,
    pub(super) root_hook: bool,
    calls: Vec<String>,
}

/// A shared suite belongs to the test that calls it.
pub(super) fn test_files<'a>(
    graph: &'a ModuleGraph,
    files: &'a FxHashMap<FileId, Registrations>,
) -> impl Iterator<Item = FileId> + 'a {
    files.iter().filter_map(move |(&id, facts)| {
        let calls_suite = || {
            graph.outgoing_symbol_edges(id).any(|(target, symbols)| {
                files
                    .get(&target)
                    .is_some_and(|file| file.tests == Registration::Deferred)
                    && symbols.iter().any(|binding| {
                        !binding.is_type_only
                            && facts.calls.iter().any(|name| name == binding.local_name)
                    })
            })
        };
        (facts.tests == Registration::Direct || calls_suite()).then_some(id)
    })
}

/// Inspect only ambiguous entries. A helper can import test functions or
/// assertions without a call that declares a test.
pub(super) fn read(
    input: &super::AffectedTestsInput<'_>,
    path: &Path,
    exports: bool,
) -> Registrations {
    let Ok(kind) = oxc_span::SourceType::from_path(path) else {
        return Registrations::default();
    };
    let Ok(text) =
        crate::project_text::read_project_text(input.root, path, input.max_file_size_bytes)
    else {
        return Registrations::default();
    };
    fallow_extract::parse_bounded_or_default(&text, kind, |parsed| {
        let semantic = SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&parsed.program)
            .semantic;
        registrations(&semantic, exports)
    })
}

fn registrations(semantic: &Semantic<'_>, exports: bool) -> Registrations {
    let mut facts = Registrations::default();
    let mut bindings = Bindings {
        semantic,
        names: FxHashMap::default(),
    };
    for node in semantic.nodes().iter() {
        if exports && let AstKind::AssignmentExpression(assign) = node.kind() {
            facts.read_assignment(assign);
        }
        let AstKind::CallExpression(call) = node.kind() else {
            bindings.declare(node.kind());
            continue;
        };
        match bindings.api(&call.callee) {
            Api::Test => {
                if !deferred(semantic, node.id()) {
                    facts.tests = Registration::Direct;
                } else if facts.tests == Registration::None {
                    facts.tests = Registration::Deferred;
                }
            }
            Api::Hook if !inside_function(semantic, node.id()) => facts.root_hook = true,
            Api::Local
                if let Expression::Identifier(id) = &call.callee
                    && !deferred(semantic, node.id()) =>
            {
                facts.calls.push(id.name.to_string());
            }
            _ => {}
        }
    }
    facts
}

impl Registrations {
    fn read_assignment(&mut self, assign: &oxc_ast::ast::AssignmentExpression<'_>) {
        let AssignmentTarget::StaticMemberExpression(target) = &assign.left else {
            return;
        };
        if target.object.is_specific_id("module") && target.property.name == "exports" {
            self.read_exports(&assign.right, None, true);
        } else if target.object.is_specific_id("exports")
            || target.object.is_specific_member_access("module", "exports")
        {
            self.read_exports(&assign.right, Some(&target.property.name), true);
        }
    }

    /// The Mocha exports interface treats each nested object as a suite.
    fn read_exports(&mut self, value: &Expression<'_>, name: Option<&str>, root: bool) {
        match value.get_inner_expression() {
            Expression::ObjectExpression(object) => {
                for property in &object.properties {
                    match property {
                        ObjectPropertyKind::ObjectProperty(property) => {
                            if let Some(key) = property.key.name() {
                                self.read_exports(
                                    &property.value,
                                    Some(&key.text()),
                                    name.is_none(),
                                );
                            }
                        }
                        ObjectPropertyKind::MethodProperty(method)
                            if method.kind == oxc_ast::ast::ObjectMethodKind::Method =>
                        {
                            if let Some(key) = method.key.name() {
                                self.exported_function(&key.text(), name.is_none());
                            }
                        }
                        _ => {}
                    }
                }
            }
            Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) => {
                if let Some(name) = name {
                    self.exported_function(name, root);
                }
            }
            _ => {}
        }
    }

    fn exported_function(&mut self, name: &str, root: bool) {
        match name {
            "before" | "after" | "beforeEach" | "afterEach" => self.root_hook |= root,
            _ => self.tests = Registration::Direct,
        }
    }
}

fn inside_function(semantic: &Semantic<'_>, call: NodeId) -> bool {
    semantic.nodes().ancestor_kinds(call).any(|kind| {
        matches!(
            kind,
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
        )
    })
}

/// A callback that a loop or a suite calls can register tests on load.
/// A function that a module exports needs a caller.
fn deferred(semantic: &Semantic<'_>, call: NodeId) -> bool {
    let nodes = semantic.nodes();
    nodes.ancestors(call).any(|node| {
        matches!(
            node.kind(),
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
        ) && !matches!(
            nodes.parent_kind(node.id()),
            AstKind::CallExpression(_) | AstKind::ParenthesizedExpression(_)
        )
    })
}

#[derive(Clone, Copy)]
enum Api {
    Runner,
    Test,
    Hook,
    Local,
    Eslint,
    RuleTester,
    Other,
}

impl Api {
    fn module(source: &str) -> Self {
        match source {
            "vitest" | "vite-plus/test" | "@jest/globals" | "mocha" | "node:test" | "bun:test" => {
                Self::Runner
            }
            "ava" => Self::Test,
            "eslint" | "@typescript-eslint/rule-tester" => Self::Eslint,
            _ if source.starts_with('.') => Self::Local,
            _ => Self::Other,
        }
    }

    fn member(self, name: &str) -> Self {
        match (self, name) {
            (
                Self::Runner,
                "before" | "after" | "beforeEach" | "afterEach" | "setup" | "teardown"
                | "suiteSetup" | "suiteTeardown",
            ) => Self::Hook,
            (
                Self::Runner | Self::Local,
                "it" | "test" | "describe" | "context" | "suite" | "specify" | "fit" | "fdescribe"
                | "xit" | "xtest" | "xdescribe" | "xcontext" | "xspecify" | "xsuite",
            )
            | (
                Self::Test,
                "each" | "for" | "only" | "skip" | "skipIf" | "runIf" | "todo" | "concurrent"
                | "sequential" | "shuffle" | "fails" | "failing" | "serial" | "cb" | "default",
            )
            | (Self::RuleTester, "run") => Self::Test,
            (Self::Eslint, "RuleTester") => Self::RuleTester,
            (Self::Local, _) => Self::Local,
            _ => Self::Other,
        }
    }
}

struct Bindings<'s, 'a> {
    semantic: &'s Semantic<'a>,
    names: FxHashMap<SymbolId, Api>,
}

impl Bindings<'_, '_> {
    fn declare(&mut self, kind: AstKind<'_>) {
        match kind {
            AstKind::ImportDeclaration(import) => {
                let api = Api::module(&import.source.value.text());
                for binding in import.specifiers.iter().flatten() {
                    let value = match binding {
                        ImportDeclarationSpecifier::ImportSpecifier(named) => {
                            api.member(&named.imported.name())
                        }
                        _ => api,
                    };
                    self.names.insert(binding.local().symbol_id(), value);
                }
            }
            AstKind::VariableDeclarator(decl) => {
                let Some(init) = &decl.init else { return };
                let api = self.api(init);
                match &decl.id {
                    BindingPattern::BindingIdentifier(id) => {
                        self.names.insert(id.symbol_id(), api);
                    }
                    BindingPattern::ObjectPattern(object) => {
                        for property in &object.properties {
                            if let (Some(key), Some(id)) =
                                (property.key.name(), property.value.get_binding_identifier())
                            {
                                self.names.insert(id.symbol_id(), api.member(&key.text()));
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn api(&self, expr: &Expression<'_>) -> Api {
        match expr.get_inner_expression() {
            Expression::Identifier(id) => match self
                .semantic
                .scoping()
                .get_reference(id.reference_id())
                .symbol_id()
            {
                Some(symbol) => self.names.get(&symbol).copied().unwrap_or(Api::Other),
                None => Api::Runner.member(&id.name),
            },
            Expression::CallExpression(call) if call.callee.is_specific_id("require") => {
                match call.arguments.first() {
                    Some(Argument::StringLiteral(source)) => Api::module(&source.value.text()),
                    _ => Api::Other,
                }
            }
            Expression::StaticMemberExpression(member) => {
                self.api(&member.object).member(&member.property.name)
            }
            Expression::TaggedTemplateExpression(tag) => self.api(&tag.tag),
            Expression::NewExpression(new) => self.api(&new.callee),
            _ => Api::Other,
        }
    }
}
