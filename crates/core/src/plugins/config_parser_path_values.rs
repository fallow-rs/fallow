//! Path values of a config expression, and the stable top-level constant that
//! holds the directory of the config file, as in
//! `const dirname = path.dirname(fileURLToPath(import.meta.url))`.

use std::cell::RefCell;
use std::path::PathBuf;

use oxc_ast::ast::{
    BindingPattern, Expression, ImportDeclarationSpecifier, Program, Statement,
    VariableDeclarationKind,
};
use rustc_hash::FxHashSet;

use super::const_inline::{ProgramKey, program_key, stable_values};
use super::{
    PathScope, is_import_meta_url_expression, path_from_config_string, path_string_in,
    top_level_variable_declarations,
};

/// Convert a path-like expression to zero or more statically recoverable paths.
pub fn expression_to_path_values(expr: &Expression<'_>) -> Vec<PathBuf> {
    path_values_in(expr, PathScope::Bare)
}

/// Like [`expression_to_path_values`], and also resolves a stable top-level
/// directory constant of `program`, as in
/// `const dirname = path.dirname(fileURLToPath(import.meta.url))`.
pub fn expression_to_path_values_in_program(
    expr: &Expression<'_>,
    program: &Program<'_>,
) -> Vec<PathBuf> {
    path_values_in(expr, PathScope::Program(program))
}

fn path_values_in(expr: &Expression<'_>, scope: PathScope<'_>) -> Vec<PathBuf> {
    let to_path = |expr: &Expression<'_>| {
        path_string_in(expr, scope).map(|path| path_from_config_string(&path))
    };
    match expr {
        Expression::ArrayExpression(arr) => arr
            .elements
            .iter()
            .filter_map(|element| element.as_expression().and_then(to_path))
            .collect(),
        _ => to_path(expr).into_iter().collect(),
    }
}

/// True when `expr` names a stable top-level constant that holds the directory
/// of the config file, as in
/// `const dirname = path.dirname(fileURLToPath(import.meta.url))`.
///
/// Only a scope that holds the program can resolve a name.
pub(super) fn is_dirname_constant(expr: &Expression, scope: PathScope<'_>) -> bool {
    let (Expression::Identifier(id), PathScope::Program(program)) = (expr, scope) else {
        return false;
    };
    let key = program_key(program);
    let cached = DIRNAME_CONSTANTS.with_borrow(|cached| {
        cached
            .as_ref()
            .filter(|(cached_key, _)| *cached_key == key)
            .map(|(_, names)| names.contains(id.name.as_str()))
    });
    cached.unwrap_or_else(|| {
        let names = dirname_constants(program);
        let found = names.contains(id.name.as_str());
        DIRNAME_CONSTANTS.set(Some((key, names)));
        found
    })
}

thread_local! {
    /// The directory constants of the last program that [`is_dirname_constant`]
    /// read. A config can join many paths to one constant, so the program is
    /// read once for all of them.
    static DIRNAME_CONSTANTS: RefCell<Option<(ProgramKey, FxHashSet<String>)>> =
        const { RefCell::new(None) };
}

/// The cache key includes arena addresses. Clear it before the arena is freed.
pub(super) fn clear_dirname_constants() {
    DIRNAME_CONSTANTS.set(None);
}

/// The names of the top-level constants that hold the directory of the config
/// file. Each name is the only binding of that name, with no write to it.
fn dirname_constants(program: &Program<'_>) -> FxHashSet<String> {
    let dirname = NodeImports::collect(program, &DIRNAME);
    if dirname.is_empty() {
        return FxHashSet::default();
    }
    let file_url_to_path = NodeImports::collect(program, &FILE_URL_TO_PATH);
    let candidates: Vec<_> = top_level_variable_declarations(program)
        .filter(|declaration| {
            matches!(
                declaration.kind,
                VariableDeclarationKind::Const | VariableDeclarationKind::Let
            )
        })
        .flat_map(|declaration| &declaration.declarations)
        .filter_map(|declarator| {
            let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                return None;
            };
            let init = declarator.init.as_ref()?;
            let url = file_url_to_path.call_argument(dirname.call_argument(init)?)?;
            is_import_meta_url_expression(url).then_some((id.name.as_str(), init))
        })
        .collect();
    if candidates.is_empty() {
        return FxHashSet::default();
    }
    stable_values(program, candidates, false)
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// A function that Node modules export.
struct NodeFunction {
    name: &'static str,
    modules: &'static [&'static str],
    /// The named exports of the modules that have the function as a member.
    holders: &'static [&'static str],
}

const DIRNAME: NodeFunction = NodeFunction {
    name: "dirname",
    modules: &[
        "path",
        "node:path",
        "path/posix",
        "node:path/posix",
        "path/win32",
        "node:path/win32",
    ],
    holders: &["default", "posix", "win32"],
};

const FILE_URL_TO_PATH: NodeFunction = NodeFunction {
    name: "fileURLToPath",
    modules: &["url", "node:url"],
    holders: &["default"],
};

/// The local names that the imports of a program give to a [`NodeFunction`].
struct NodeImports<'p> {
    function: &'static NodeFunction,
    /// Names of the function itself, as in `import { dirname as dir }`.
    callables: FxHashSet<&'p str>,
    /// Names of an object with the function as a member, as in
    /// `import path` or `import * as path`.
    objects: FxHashSet<&'p str>,
}

impl<'p> NodeImports<'p> {
    fn collect(program: &'p Program<'_>, function: &'static NodeFunction) -> Self {
        let mut imports = Self {
            function,
            callables: FxHashSet::default(),
            objects: FxHashSet::default(),
        };
        for statement in &program.body {
            let Statement::ImportDeclaration(declaration) = statement else {
                continue;
            };
            let from_module = declaration
                .source
                .value
                .as_str()
                .is_some_and(|source| function.modules.contains(&source));
            if declaration.import_kind.is_type() || !from_module {
                continue;
            }
            for specifier in declaration.specifiers.iter().flatten() {
                imports.add(specifier);
            }
        }
        imports
    }

    fn add(&mut self, specifier: &'p ImportDeclarationSpecifier<'_>) {
        match specifier {
            ImportDeclarationSpecifier::ImportSpecifier(named) => {
                if named.import_kind.is_type() {
                    return;
                }
                let imported = named.imported.name();
                let imported: &str = imported.as_ref();
                if imported == self.function.name {
                    self.callables.insert(named.local.name.as_str());
                } else if self.function.holders.contains(&imported) {
                    self.objects.insert(named.local.name.as_str());
                }
            }
            ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                self.objects.insert(default.local.name.as_str());
            }
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) => {
                self.objects.insert(namespace.local.name.as_str());
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.callables.is_empty() && self.objects.is_empty()
    }

    /// The argument of `expr` when it is a call of the imported function with
    /// one argument. The caller passes an expression of the module scope, where
    /// no other binding can shadow an import.
    fn call_argument<'e, 'a>(&self, expr: &'e Expression<'a>) -> Option<&'e Expression<'a>> {
        let Expression::CallExpression(call) = expr.get_inner_expression() else {
            return None;
        };
        let is_function = match call.callee.get_inner_expression() {
            Expression::Identifier(id) => self.callables.contains(id.name.as_str()),
            Expression::StaticMemberExpression(member) => {
                member.property.name == self.function.name
                    && matches!(
                        member.object.get_inner_expression(),
                        Expression::Identifier(object) if self.objects.contains(object.name.as_str())
                    )
            }
            _ => false,
        };
        let [argument] = call.arguments.as_slice() else {
            return None;
        };
        is_function
            .then(|| argument.as_expression())
            .flatten()
            .map(Expression::get_inner_expression)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::ParsedConfigAst;
    use super::super::const_inline::take_name_visits;

    const NODE_IMPORTS: &str = "import path, { dirname, resolve } from \"node:path\";\n\
        import { fileURLToPath } from \"node:url\";\n";

    fn entries(source: &str) -> Vec<String> {
        ParsedConfigAst::with(source, Path::new("config.js"), |ast| {
            ast.string_or_array(&["entry"])
        })
    }

    #[test]
    fn dirname_constant_anchors_a_path_for_each_import_form() {
        for (imports, init) in [
            (
                "import path from \"node:path\";\nimport { fileURLToPath } from \"node:url\";",
                "path.dirname(fileURLToPath(import.meta.url))",
            ),
            (
                "import path, { dirname } from \"path\";\nimport { fileURLToPath } from \"url\";",
                "dirname(fileURLToPath(import.meta.url))",
            ),
            (
                "import * as path from \"node:path\";\nimport * as url from \"node:url\";",
                "path.dirname(url.fileURLToPath(import.meta.url))",
            ),
            (
                "import path, { dirname as dir } from \"node:path\";\nimport { fileURLToPath as toPath } from \"node:url\";",
                "dir(toPath(import.meta.url))",
            ),
            (
                "import { default as path } from \"path/posix\";\nimport url from \"node:url\";",
                "path.dirname(url.fileURLToPath(import.meta.url))",
            ),
            (
                "import { win32 as path } from \"node:path\";\nimport { fileURLToPath } from \"node:url\";",
                "path.dirname(fileURLToPath(import.meta.url))",
            ),
        ] {
            let source = format!(
                "{imports}\nimport {{ resolve }} from \"node:path\";\nconst here = {init};\n\
                 export default {{ entry: [path.join(here, \"db/migrations\"), resolve(here, \"src/a.ts\")] }};"
            );
            assert_eq!(
                entries(&source),
                ["db/migrations", "src/a.ts"],
                "{imports}\n{init}"
            );
        }
    }

    #[test]
    fn unstable_dirname_constant_is_not_an_anchor() {
        for declaration in [
            // Reassigned.
            "let here = path.dirname(fileURLToPath(import.meta.url));\nhere = \"/other\";",
            // Hoisted, so a later statement can hold its value.
            "var here = path.dirname(fileURLToPath(import.meta.url));",
            // Bound twice.
            "const here = path.dirname(fileURLToPath(import.meta.url));\nfunction f() { const here = \"x\"; }",
            // Not the directory of the config file.
            "const here = path.dirname(fileURLToPath(import.meta.url) + \"/..\");",
            "const here = path.dirname(somethingElse);",
            "const here = path.basename(fileURLToPath(import.meta.url));",
            // Not at the top level.
            "function f() { const here = path.dirname(fileURLToPath(import.meta.url)); }",
        ] {
            let source = format!(
                "{NODE_IMPORTS}{declaration}\nexport default {{ entry: path.join(here, \"db/migrations\") }};"
            );
            assert!(entries(&source).is_empty(), "{declaration}");
        }
    }

    #[test]
    fn dirname_that_node_does_not_export_is_not_an_anchor() {
        for (declarations, init) in [
            // A local function.
            (
                "import { fileURLToPath } from \"node:url\";\nfunction dirname(file) { return path.join(import.meta.dirname, \"real\"); }",
                "dirname(fileURLToPath(import.meta.url))",
            ),
            (
                "import { dirname } from \"node:path\";\nconst fileURLToPath = (url) => \"/real/config.js\";",
                "dirname(fileURLToPath(import.meta.url))",
            ),
            // A method of an unrelated object, next to the Node imports.
            (
                "import { dirname } from \"node:path\";\nimport { fileURLToPath } from \"node:url\";\nimport helper from \"./helper.js\";",
                "helper.dirname(fileURLToPath(import.meta.url))",
            ),
            (
                "import { fileURLToPath } from \"node:url\";\nimport helper from \"./helper.js\";",
                "path.dirname(helper.fileURLToPath(import.meta.url))",
            ),
            // An import from another module.
            (
                "import { dirname } from \"./path.js\";\nimport { fileURLToPath } from \"node:url\";",
                "dirname(fileURLToPath(import.meta.url))",
            ),
            // Another export of the same module under the expected name.
            (
                "import { basename as dirname } from \"node:path\";\nimport { fileURLToPath } from \"node:url\";",
                "dirname(fileURLToPath(import.meta.url))",
            ),
        ] {
            let source = format!(
                "import path from \"node:path\";\n{declarations}\nconst here = {init};\n\
                 export default {{ entry: path.join(here, \"db/migrations\") }};"
            );
            assert!(entries(&source).is_empty(), "{declarations}\n{init}");
        }
    }

    /// The number of identifiers that the stable filter reads for a config
    /// that joins `count` paths to one directory constant.
    fn name_visits_for_joins(count: usize) -> usize {
        let joins = "path.join(here, \"db\"), ".repeat(count);
        let source = format!(
            "{NODE_IMPORTS}const here = path.dirname(fileURLToPath(import.meta.url));\n\
             export default {{ entry: [{joins}] }};"
        );
        // A large source can parse on another thread, and the count is
        // thread-local, so the closure reads it.
        ParsedConfigAst::with(&source, Path::new("config.js"), |ast| {
            take_name_visits();
            assert_eq!(ast.string_or_array(&["entry"]).len(), count);
            take_name_visits()
        })
    }

    #[test]
    fn many_joins_to_one_dirname_constant_stay_linear() {
        let small = name_visits_for_joins(100);
        let large = name_visits_for_joins(400);
        assert!(small > 0, "the stable filter reads the program");
        assert!(
            large <= 5 * small,
            "{small} visits for 100 joins, {large} for 400"
        );
    }
}
