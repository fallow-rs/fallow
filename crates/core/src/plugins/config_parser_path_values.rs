//! Path values of a config expression, and the stable top-level constant that
//! holds the directory of the config file, as in
//! `const dirname = path.dirname(fileURLToPath(import.meta.url))`.

use std::path::PathBuf;

use oxc_ast::ast::{Expression, Program};

use super::{
    PathScope, find_stable_binding_init, is_import_meta_url_expression, path_from_config_string,
    path_string_in,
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
/// The name must be the only binding of that name, with no write to it. Only
/// a scope that holds the program can resolve a name.
pub(super) fn is_dirname_constant(expr: &Expression, scope: PathScope<'_>) -> bool {
    let (Expression::Identifier(id), PathScope::Program(program)) = (expr, scope) else {
        return false;
    };
    let Some(init) = find_stable_binding_init(program, &id.name, false) else {
        return false;
    };
    let Expression::CallExpression(dirname) = init.get_inner_expression() else {
        return false;
    };
    is_named_callee(&dirname.callee, "dirname")
        && matches!(
            dirname.arguments.as_slice(),
            [argument] if argument.as_expression().is_some_and(is_file_url_to_path_of_import_meta_url)
        )
}

/// `fileURLToPath(import.meta.url)`, called bare or as a member such as
/// `url.fileURLToPath(...)`.
fn is_file_url_to_path_of_import_meta_url(expr: &Expression) -> bool {
    let Expression::CallExpression(call) = expr.get_inner_expression() else {
        return false;
    };
    is_named_callee(&call.callee, "fileURLToPath")
        && matches!(
            call.arguments.as_slice(),
            [argument] if argument.as_expression().is_some_and(|arg| is_import_meta_url_expression(arg.get_inner_expression()))
        )
}

/// A callee that is the identifier `name` or a static member with that property.
fn is_named_callee(callee: &Expression, name: &str) -> bool {
    match callee {
        Expression::Identifier(id) => id.name == name,
        Expression::StaticMemberExpression(member) => member.property.name == name,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::ParsedConfigAst;

    fn js_path() -> PathBuf {
        PathBuf::from("config.js")
    }

    #[test]
    fn string_or_array_dirname_constant_anchor() {
        for init in [
            "path.dirname(fileURLToPath(import.meta.url))",
            "dirname(fileURLToPath(import.meta.url))",
            "path.dirname(url.fileURLToPath(import.meta.url))",
        ] {
            let source = format!(
                "import path, {{ dirname }} from \"node:path\";\nimport {{ fileURLToPath }} from \"node:url\";\nconst here = {init};\nexport default {{ entry: [path.join(here, \"db/migrations\"), resolve(here, \"src/a.ts\")] }};"
            );
            let result =
                ParsedConfigAst::with(&source, &js_path(), |ast| ast.string_or_array(&["entry"]));
            assert_eq!(result, vec!["db/migrations", "src/a.ts"], "init {init}");
        }
    }

    #[test]
    fn string_or_array_dirname_constant_rejected_when_unstable() {
        let unstable = [
            // Reassigned.
            "let here = path.dirname(fileURLToPath(import.meta.url));\nhere = \"/other\";",
            // Bound twice.
            "const here = path.dirname(fileURLToPath(import.meta.url));\nfunction f() { const here = \"x\"; }",
            // Not the directory of the config file.
            "const here = path.dirname(fileURLToPath(import.meta.url) + \"/..\");",
            "const here = path.dirname(somethingElse);",
            "const here = path.basename(fileURLToPath(import.meta.url));",
            // Not at the top level.
            "function f() { const here = path.dirname(fileURLToPath(import.meta.url)); }",
        ];
        for declaration in unstable {
            let source = format!(
                "import path from \"node:path\";\n{declaration}\nexport default {{ entry: path.join(here, \"db/migrations\") }};"
            );
            let result =
                ParsedConfigAst::with(&source, &js_path(), |ast| ast.string_or_array(&["entry"]));
            assert!(result.is_empty(), "{declaration}: {result:?}");
        }
    }
}
