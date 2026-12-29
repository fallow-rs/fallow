//! Read each config of a config file that exports more than one.
//!
//! Webpack and rspack build every config of an exported array, as in
//! `module.exports = [configA, configB]` or a function that returns such an
//! array. `find_config_object` keeps its contract and returns `None` for an
//! array export, because other tools read an array export in their own way.
//! The readers here are for the tools that build each element.

use std::path::{Path, PathBuf};

use oxc_ast::ast::*;
use rustc_hash::FxHashSet;

use super::alias_entry::names_config_directory;
use super::merge_config::{MAX_MULTI_CONFIGS, find_merged_config_objects};
use super::path_helper::is_working_directory;
use super::{
    AliasResolveState, ParsedConfigAst, PathScope, array_expression, collect_require_sources,
    collect_shallow_string_values, find_module_export_expression, find_property,
    find_variable_init, get_nested_expression, get_nested_string_or_array, object_expression,
    path_from_config_string, path_string_in, resolve_alias_pairs_kinded,
};

/// The config objects of a program: the objects that `find_merged_config_objects`
/// finds, or else each object element of an exported config array. Elements
/// that are not object literals, such as `merge(a, b)` or a spread, are skipped.
pub fn find_config_objects<'a>(program: &'a Program<'a>) -> Vec<&'a ObjectExpression<'a>> {
    let merged = find_merged_config_objects(program);
    if !merged.is_empty() {
        return merged;
    }
    let Some(array) = find_default_export_array(program) else {
        return Vec::new();
    };
    let mut objects: Vec<_> = array
        .elements
        .iter()
        .filter_map(|element| element.as_expression().and_then(object_expression))
        .collect();
    if objects.len() > MAX_MULTI_CONFIGS {
        tracing::debug!(
            configs = objects.len(),
            read = MAX_MULTI_CONFIGS,
            "config array is longer than the limit, later configs are not read"
        );
        objects.truncate(MAX_MULTI_CONFIGS);
    }
    objects
}

/// The base directory option of one config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclaredBase {
    /// The config does not set the option.
    Missing,
    /// The value is not static.
    Unread,
    /// The path as written, or the absolute path below a directory anchor.
    Path(PathBuf),
}

impl ParsedConfigAst<'_, '_> {
    /// Run `read` on each config object of the source and collect the results in
    /// source order.
    fn each_config<T>(
        &self,
        read: impl Fn(&Program<'_>, &ObjectExpression<'_>) -> Vec<T>,
    ) -> Vec<T> {
        self.read(|program| {
            Some(
                find_config_objects(program)
                    .into_iter()
                    .flat_map(|object| read(program, object))
                    .collect(),
            )
        })
        .unwrap_or_default()
    }

    /// The entries of each config, with the base directory that the same config
    /// declares under `base_key`. A path below a directory anchor such as
    /// `__dirname` is absolute.
    pub(crate) fn each_config_entries(
        &self,
        entry_key: &[&str],
        base_key: &str,
    ) -> Vec<(Vec<String>, DeclaredBase)> {
        let dir = self.path.parent().unwrap_or_else(|| Path::new(""));
        self.each_config(|program, object| {
            let scope = PathScope::ProgramIn { program, dir };
            let entries = get_nested_string_or_array(object, entry_key, scope).unwrap_or_default();
            let base = match get_nested_expression(object, &[base_key]) {
                None => DeclaredBase::Missing,
                // The working directory is the default of the option.
                Some(value) if is_working_directory(value) => DeclaredBase::Missing,
                Some(value) if names_config_directory(value, scope) => {
                    DeclaredBase::Path(dir.to_path_buf())
                }
                Some(value) => path_string_in(value, scope).map_or(DeclaredBase::Unread, |path| {
                    DeclaredBase::Path(path_from_config_string(&path))
                }),
            };
            vec![(entries, base)]
        })
    }

    /// The path aliases of all configs, without duplicate pairs. The flag is
    /// true for a replacement that is a string without a leading `.` or `/`.
    pub(crate) fn each_config_path_aliases(
        &self,
        prop_path: &[&str],
    ) -> Vec<(String, PathBuf, bool)> {
        let pairs = self.each_config(|program, object| {
            let Some(expr) = get_nested_expression(object, prop_path) else {
                return Vec::new();
            };
            let mut state = AliasResolveState::default();
            resolve_alias_pairs_kinded(program, self.path, expr, &mut state, 0)
        });
        let mut seen = FxHashSet::default();
        pairs
            .into_iter()
            .filter(|(find, replacement, _)| seen.insert((find.clone(), replacement.clone())))
            .map(|(find, replacement, is_bare)| {
                (find, path_from_config_string(&replacement), is_bare)
            })
            .collect()
    }

    /// The `require('...')` sources in the `key` property of all configs.
    pub(crate) fn each_config_require_strings(&self, key: &str) -> Vec<String> {
        dedup(self.each_config(|_, object| {
            find_property(object, key).map_or_default(|prop| collect_require_sources(&prop.value))
        }))
    }

    /// The top-level string values of the `key` property of all configs.
    pub(crate) fn each_config_shallow_strings(&self, key: &str) -> Vec<String> {
        dedup(self.each_config(|_, object| {
            find_property(object, key)
                .map_or_default(|prop| collect_shallow_string_values(&prop.value))
        }))
    }
}

fn dedup(values: Vec<String>) -> Vec<String> {
    let mut seen = FxHashSet::default();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

/// Find an exported array config, the `defineWorkspace([...])` /
/// `vitest.workspace.{ts,js}` shape and the webpack multi-config shape. Handles
/// `export default [...]`, `module.exports = [...]` and
/// `export default defineWorkspace([...])` / `defineConfig([...])` (the array as
/// the call's first argument), a top-level variable that holds one of these,
/// function configs with a static array return, and parenthesised / `as`
/// wrappers.
pub(super) fn find_default_export_array<'a>(
    program: &'a Program<'a>,
) -> Option<&'a ArrayExpression<'a>> {
    let function = program.body.iter().find_map(|stmt| match stmt {
        Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => Some(function),
            _ => None,
        },
        _ => None,
    });
    let reader = ArrayReader { program };
    match function {
        Some(function) => reader.returned_by(function),
        None => reader.config(find_module_export_expression(program)?, MAX_NAME_HOPS),
    }
}

/// The maximum number of variables between the export and its array.
const MAX_NAME_HOPS: u8 = 4;

struct ArrayReader<'a> {
    program: &'a Program<'a>,
}

impl<'a> ArrayReader<'a> {
    fn returned_by(&self, function: &'a Function<'a>) -> Option<&'a ArrayExpression<'a>> {
        if function.generator {
            return None;
        }
        self.returned(function.body.as_ref()?)
    }

    /// Read only returns belonging to this callback, never nested helper functions.
    fn returned(&self, body: &'a FunctionBody<'a>) -> Option<&'a ArrayExpression<'a>> {
        let returned = body
            .statements
            .iter()
            .find_map(|statement| match statement {
                Statement::ReturnStatement(returned) => Some(returned),
                _ => None,
            })?;
        self.value(returned.argument.as_ref()?, MAX_NAME_HOPS)
    }

    /// A config provider invokes its callback once; returned callbacks are values.
    fn config(&self, expr: &'a Expression<'a>, hops: u8) -> Option<&'a ArrayExpression<'a>> {
        match expr.get_inner_expression() {
            Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => self.returned(body),
                body => self.value(body.as_expression()?, MAX_NAME_HOPS),
            },
            Expression::FunctionExpression(function) => self.returned_by(function),
            Expression::CallExpression(call) => {
                self.config(call.arguments.first()?.as_expression()?, hops)
            }
            Expression::Identifier(id) => self.config(
                find_variable_init(self.program, id.name.as_str())?,
                hops.checked_sub(1)?,
            ),
            value => array_expression(value),
        }
    }

    fn value(&self, expr: &'a Expression<'a>, hops: u8) -> Option<&'a ArrayExpression<'a>> {
        match expr.get_inner_expression() {
            Expression::CallExpression(call) => {
                self.value(call.arguments.first()?.as_expression()?, hops)
            }
            Expression::Identifier(id) => self.value(
                find_variable_init(self.program, id.name.as_str())?,
                hops.checked_sub(1)?,
            ),
            value => array_expression(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::find_config_object;
    use super::ParsedConfigAst;
    use super::find_config_objects;

    fn count(source: &str) -> usize {
        crate::plugins::config_parser::ParsedConfigAst::with(
            source,
            Path::new("webpack.config.js"),
            |ast| ast.read(|program| Some(find_config_objects(program).len())),
        )
        .unwrap_or_default()
    }

    #[test]
    fn each_object_of_an_exported_array_is_a_config() {
        assert_eq!(
            count("module.exports = [{ entry: 'a' }, { entry: 'b' }];"),
            2
        );
        assert_eq!(
            count("module.exports = () => [{ entry: 'a' }, merge(a, b), { entry: 'b' }];"),
            2
        );
        assert_eq!(
            count(
                "module.exports = (env) => { const a = { entry: 'a' }; const b = { ...a }; return [a, b]; };"
            ),
            2
        );
        assert_eq!(
            count("export default function () { return [{ a: 1 }]; }"),
            1
        );
        assert_eq!(count("module.exports = { entry: 'a' };"), 1);
        assert_eq!(count("module.exports = ['a', 'b'];"), 0);
        assert_eq!(count("module.exports = factory();"), 0);
    }

    #[test]
    fn exported_array_count_is_bounded() {
        // A build that emits one config per locale or per target can export
        // more than 16 configs.
        let elements = vec!["{ entry: 'a' }"; 40].join(", ");
        assert_eq!(count(&format!("module.exports = [{elements}];")), 40);
        let elements = vec!["{ entry: 'a' }"; 100].join(", ");
        assert_eq!(count(&format!("module.exports = [{elements}];")), 64);
    }

    #[test]
    fn single_config_reader_keeps_none_for_an_array_export() {
        let source = "module.exports = [{ entry: 'a' }, { entry: 'b' }];";
        ParsedConfigAst::with(source, Path::new("config.cjs"), |ast| {
            assert!(find_config_object(ast.literal().unwrap()).is_none());
        });
    }
}
