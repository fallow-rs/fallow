//! Path values of a config expression, and the stable top-level constant that
//! holds the directory of the config file, as in
//! `const dirname = path.dirname(fileURLToPath(import.meta.url))`.

#[path = "config_parser_path_list.rs"]
mod path_list;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use oxc_ast::ast::{
    BindingPattern, Expression, ImportDeclarationSpecifier, Program, Statement,
    VariableDeclarationKind,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::const_inline::{NameCount, ProgramKey, binding_counts, program_key};
use super::{
    is_import_meta_url_expression, path_from_config_string, path_string_in, path_to_config_string,
    top_level_variable_declarations,
};

/// The identifiers that a path expression can resolve.
#[derive(Clone, Copy)]
pub(super) enum PathScope<'p> {
    /// No identifier resolves.
    Bare,
    /// A call to a module-level path helper of this program resolves, and a
    /// stable directory constant is an anchor.
    Program(&'p Program<'p>),
    /// Like [`PathScope::Program`], and a path below a directory anchor gives
    /// the absolute path below `dir`, the directory of the config file.
    ProgramIn {
        program: &'p Program<'p>,
        dir: &'p Path,
    },
    /// Only a stable directory constant of this program is an anchor.
    DirnameConstants(&'p Program<'p>),
    /// Inside a helper body, the parameter `name` holds the literal `value`.
    /// `dir` is the directory of the caller's [`PathScope::ProgramIn`].
    Param {
        name: &'p str,
        value: &'p str,
        dir: Option<&'p Path>,
    },
}

impl<'p> PathScope<'p> {
    /// The program whose helpers and constants resolve.
    pub(super) fn program(self) -> Option<&'p Program<'p>> {
        match self {
            Self::Program(program) | Self::ProgramIn { program, .. } => Some(program),
            Self::Bare | Self::DirnameConstants(_) | Self::Param { .. } => None,
        }
    }

    /// The directory of the config file, when the scope knows it.
    pub(super) fn dir(self) -> Option<&'p Path> {
        match self {
            Self::ProgramIn { dir, .. } => Some(dir),
            Self::Param { dir, .. } => dir,
            Self::Bare | Self::Program(_) | Self::DirnameConstants(_) => None,
        }
    }

    /// The path that `path` stands for. With `below_dir`, a directory anchor
    /// such as `__dirname` comes before it.
    pub(super) fn anchored(self, below_dir: bool, path: String) -> String {
        match self.dir() {
            Some(dir) if below_dir && dir.is_absolute() => path_to_config_string(&dir.join(path)),
            _ => path,
        }
    }
}

/// Convert a path-like expression to zero or more statically recoverable paths.
pub fn expression_to_path_values(expr: &Expression<'_>) -> Vec<PathBuf> {
    path_values_in(expr, PathScope::Bare)
}

/// Like [`expression_to_path_values`], and also resolves a stable top-level
/// directory constant of `program`, as in
/// `const dirname = path.dirname(fileURLToPath(import.meta.url))`. A call to a
/// local path helper does not resolve.
pub fn expression_to_path_values_in_program(
    expr: &Expression<'_>,
    program: &Program<'_>,
) -> Vec<PathBuf> {
    path_values_in(expr, PathScope::DirnameConstants(program))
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
    let Expression::Identifier(id) = expr else {
        return false;
    };
    let program = match scope {
        PathScope::DirnameConstants(program) => program,
        _ => match scope.program() {
            Some(program) => program,
            None => return false,
        },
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
/// file. Each name is the only binding of that name, with no write to it, and
/// no write changes the module object that the constant reads a function from.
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
            let outer = dirname.call(init)?;
            let inner = file_url_to_path.call(outer.argument)?;
            is_import_meta_url_expression(inner.argument).then_some((
                id.name.as_str(),
                outer.reads_object,
                inner.reads_object,
            ))
        })
        .collect();
    if candidates.is_empty() {
        return FxHashSet::default();
    }
    let names = candidates
        .iter()
        .map(|(name, ..)| *name)
        .chain(dirname.holders())
        .chain(file_url_to_path.holders());
    let counts = binding_counts(program, names, false);
    let path_changed = dirname.is_changed(&counts);
    let url_changed = file_url_to_path.is_changed(&counts);
    candidates
        .into_iter()
        .filter(|(name, reads_path, reads_url)| {
            counts.get(name).is_some_and(|count| count.is_stable(false))
                && !(*reads_path && path_changed)
                && !(*reads_url && url_changed)
        })
        .map(|(name, ..)| name.to_string())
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
    /// Names of a module object with the function as a member, as in
    /// `import path`. A program can write to the members of this object.
    objects: FxHashSet<&'p str>,
    /// Names of a module namespace, as in `import * as path`. A program can
    /// not write to the members of a namespace, but it can change the module
    /// object through `path.default`.
    namespaces: FxHashSet<&'p str>,
}

/// A call of a [`NodeFunction`] with one argument.
struct NodeCall<'e, 'a> {
    argument: &'e Expression<'a>,
    /// The callee is a member of the module object, which a write can change.
    reads_object: bool,
}

impl<'p> NodeImports<'p> {
    fn collect(program: &'p Program<'_>, function: &'static NodeFunction) -> Self {
        let mut imports = Self {
            function,
            callables: FxHashSet::default(),
            objects: FxHashSet::default(),
            namespaces: FxHashSet::default(),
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
                self.namespaces.insert(namespace.local.name.as_str());
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.callables.is_empty() && self.objects.is_empty() && self.namespaces.is_empty()
    }

    /// The names that give access to the module object.
    fn holders(&self) -> impl Iterator<Item = &'p str> {
        self.objects.iter().chain(&self.namespaces).copied()
    }

    /// Whether a write changes the module object. Each import of the module
    /// gives the same object, so a write through one name changes all of them.
    fn is_changed(&self, counts: &FxHashMap<&str, NameCount>) -> bool {
        self.holders()
            .any(|name| counts.get(name).is_some_and(|count| !count.is_unchanged()))
    }

    /// `expr` as a call of the imported function with one argument. The caller
    /// passes an expression of the module scope, where
    /// no other binding can shadow an import.
    fn call<'e, 'a>(&self, expr: &'e Expression<'a>) -> Option<NodeCall<'e, 'a>> {
        let Expression::CallExpression(call) = expr.get_inner_expression() else {
            return None;
        };
        let reads_object = match call.callee.get_inner_expression() {
            Expression::Identifier(id) if self.callables.contains(id.name.as_str()) => false,
            Expression::StaticMemberExpression(member)
                if member.property.name == self.function.name =>
            {
                let Expression::Identifier(holder) = member.object.get_inner_expression() else {
                    return None;
                };
                let holder = holder.name.as_str();
                let reads_object = self.objects.contains(holder);
                if !reads_object && !self.namespaces.contains(holder) {
                    return None;
                }
                reads_object
            }
            _ => return None,
        };
        let [argument] = call.arguments.as_slice() else {
            return None;
        };
        Some(NodeCall {
            argument: argument.as_expression()?.get_inner_expression(),
            reads_object,
        })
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

    #[test]
    fn changed_node_module_object_gives_no_anchor() {
        for change in [
            "path.dirname = () => \"/real\";",
            "path[\"dirname\"] = () => \"/real\";",
            "Object.assign(path, { dirname: () => \"/real\" });",
            "const alias = path;\nalias.dirname = () => \"/real\";",
            // The default export is one object, also under another name.
            "import other from \"node:path\";\nother.dirname = () => \"/real\";",
            "import * as all from \"node:path\";\nall.default.dirname = () => \"/real\";",
            "url.fileURLToPath = () => \"/real/config.js\";",
        ] {
            let source = format!(
                "import path from \"node:path\";\nimport url from \"node:url\";\n{change}\n\
                 const here = path.dirname(url.fileURLToPath(import.meta.url));\n\
                 export default {{ entry: path.join(here, \"db/migrations\") }};"
            );
            assert!(entries(&source).is_empty(), "{change}");
        }
    }

    /// A write to the default export does not change a named export or a
    /// namespace member. A parameter with the name of the import is no write.
    #[test]
    fn dirname_that_no_write_reaches_stays_an_anchor() {
        for (rest, init) in [
            (
                "path.dirname = () => \"/real\";",
                "dirname(fileURLToPath(import.meta.url))",
            ),
            (
                "import * as all from \"node:path\";\npath.dirname = () => \"/real\";",
                "all.dirname(fileURLToPath(import.meta.url))",
            ),
            (
                "const isTest = (path) => path.endsWith(\".test.js\");",
                "path.dirname(fileURLToPath(import.meta.url))",
            ),
        ] {
            let source = format!(
                "{NODE_IMPORTS}{rest}\nconst here = {init};\n\
                 export default {{ entry: resolve(here, \"db/migrations\") }};"
            );
            assert_eq!(entries(&source), ["db/migrations"], "{rest}\n{init}");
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
