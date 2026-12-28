//! Drizzle table definitions in JavaScript and TypeScript files.

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::path::{Component, Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrowFunctionBody, BindingPattern, CallExpression, Expression, FunctionBody,
    ImportDeclaration, ImportDeclarationSpecifier, ObjectExpression, ObjectProperty,
    ObjectPropertyKind, Program, PropertyKey, Statement, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{OrmColumn, OrmEnum, OrmSchema, OrmTable, OrmUnique, line_at};
use crate::js_text::JsText;

/// The functions of the `drizzle-orm/*-core` modules that define a table.
const TABLE_FUNCTIONS: &[&str] = &[
    "pgTable",
    "mysqlTable",
    "sqliteTable",
    "singlestoreTable",
    "mssqlTable",
    "cockroachTable",
    "gelTable",
];

/// The functions that make a table function with a name rule, for example
/// `pgTableCreator((name) => `app_${name}`)`.
const TABLE_CREATORS: &[&str] = &[
    "pgTableCreator",
    "mysqlTableCreator",
    "sqliteTableCreator",
    "singlestoreTableCreator",
    "mssqlTableCreator",
    "cockroachTableCreator",
    "gelTableCreator",
];

/// The functions that define a database schema.
const SCHEMA_FUNCTIONS: &[&str] = &[
    "pgSchema",
    "mysqlSchema",
    "singlestoreSchema",
    "mssqlSchema",
    "cockroachSchema",
    "gelSchema",
];

/// The deepest call chain that the reader follows.
const MAX_DEPTH: usize = 32;

/// Read the Drizzle files of one schema. The result has one item for each
/// source, in order.
///
/// A table can use a table function or a set of shared columns
/// (`...timestamps`) of another file, so the files are read together.
/// `snake_case` applies the `casing: 'snake_case'` option of Drizzle to each
/// column without an explicit name.
#[must_use]
pub fn parse_drizzle_schema(sources: &[(&Path, &str)], snake_case: bool) -> Vec<OrmSchema> {
    let files: Vec<DrizzleFile> = sources
        .iter()
        .map(|(path, source)| read_file(path, source).unwrap_or_default())
        .collect();
    let paths: Vec<&Path> = sources.iter().map(|(path, _)| *path).collect();
    let project = Project {
        creators: Bindings::of(&files, |file| &file.creators),
        objects: Bindings::of(&files, |file| &file.objects),
        schemas: Bindings::of(&files, |file| &file.schemas),
        files: &files,
        paths: &paths,
        snake_case,
    };
    files
        .iter()
        .enumerate()
        .map(|(index, file)| OrmSchema {
            tables: file
                .tables
                .iter()
                .filter_map(|table| project.resolve_table(index, table))
                .collect(),
            enums: file.enums.clone(),
        })
        .collect()
}

/// The column casing that a file sets for Drizzle.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DrizzleCasing {
    /// Whether a `casing` option has the value `'snake_case'`.
    pub snake_case: bool,
    /// The names that a `casing` option takes its value from.
    pub constants: Vec<String>,
    /// The variables and properties with the value `'snake_case'`.
    pub snake_case_names: Vec<String>,
}

/// Read the `casing` options of a file, such as `casing: 'snake_case'` and
/// `casing: DB_CASING`, and the constants that can hold the value.
#[must_use]
pub fn read_drizzle_casing(path: &Path, source: &str) -> DrizzleCasing {
    if !source.contains("casing") && !source.contains("snake_case") {
        return DrizzleCasing::default();
    }
    with_program(path, source, |program| {
        let mut reader = CasingReader::default();
        reader.visit_program(program);
        reader.casing
    })
    .unwrap_or_default()
}

#[derive(Default)]
struct CasingReader {
    casing: DrizzleCasing,
}

fn is_snake_case(value: &Expression<'_>) -> bool {
    static_string(value).is_some_and(|value| value == "snake_case")
}

impl<'a> Visit<'a> for CasingReader {
    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(binding) = &declarator.id
            && declarator.init.as_ref().is_some_and(is_snake_case)
        {
            self.casing.snake_case_names.push(binding.name.to_string());
        }
        walk::walk_variable_declarator(self, declarator);
    }

    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        let Some(name) = property_name(&property.key) else {
            walk::walk_object_property(self, property);
            return;
        };
        let is_casing = name == "casing";
        match property.value.get_inner_expression() {
            value if is_snake_case(value) => {
                self.casing.snake_case |= is_casing;
                self.casing.snake_case_names.push(name);
            }
            Expression::Identifier(identifier) if is_casing => {
                self.casing.constants.push(identifier.name.to_string());
            }
            Expression::StaticMemberExpression(member) if is_casing => {
                self.casing.constants.push(member.property.name.to_string());
            }
            _ => {}
        }
        walk::walk_object_property(self, property);
    }
}

/// How a table creator builds the database name.
struct NameRule {
    prefix: String,
    suffix: String,
    case_sensitive: bool,
}

/// A database schema, such as `pgSchema("auth")`.
struct DatabaseSchema {
    name: String,
    case_sensitive: bool,
}

/// The function that defines a table.
enum TableFunction {
    /// A function of Drizzle.
    Direct { case_sensitive: bool },
    /// `snakeCase.table(...)`.
    SnakeCase,
    /// The `table` method of a value, for example of a database schema.
    Method(String),
    /// Another function. It defines a table only when it is a table creator.
    Named(String),
}

struct RawTable {
    function: TableFunction,
    name: String,
    model: String,
    line: u32,
    entries: Vec<ColumnEntry>,
    uniques: Vec<OrmUnique>,
}

#[derive(Clone)]
enum ColumnEntry {
    Column {
        field: String,
        name: Option<String>,
        unique: bool,
        fixed_default: bool,
    },
    Spread(String),
}

#[derive(Default)]
struct DrizzleFile {
    /// Whether the file imports a Drizzle module of a database that keeps the
    /// case of a quoted name.
    case_sensitive: bool,
    /// The imported name and the module of each local name that the file
    /// imports from a module of the project.
    imports: FxHashMap<String, (String, String)>,
    tables: Vec<RawTable>,
    enums: Vec<OrmEnum>,
    creators: Vec<(String, NameRule)>,
    objects: Vec<(String, Vec<ColumnEntry>)>,
    schemas: Vec<(String, DatabaseSchema)>,
}

fn read_file(path: &Path, source: &str) -> Option<DrizzleFile> {
    with_program(path, source, |program| {
        let mut reader = Reader {
            source,
            aliases: FxHashMap::default(),
            namespaces: FxHashSet::default(),
            file: DrizzleFile::default(),
        };
        reader.visit_program(program);
        reader.file
    })
}

/// Parse a file and read its program. `None` for a file that is not a script
/// or that is too deep to parse.
fn with_program<T: Send>(
    path: &Path,
    source: &str,
    read: impl FnOnce(&Program<'_>) -> T + Send,
) -> Option<T> {
    let source_type = SourceType::from_path(path).ok()?;
    crate::parse_bounded(source, || {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, source, source_type)
            .with_options(crate::parse_options::parse_options_for(source_type))
            .parse();
        read(&parsed.program)
    })
}

/// The top-level values of one kind in every file, by variable name.
struct Bindings<'f, T> {
    by_name: FxHashMap<&'f str, Vec<(usize, &'f T)>>,
}

impl<'f, T> Bindings<'f, T> {
    fn of(
        files: &'f [DrizzleFile],
        pick: impl Fn(&'f DrizzleFile) -> &'f Vec<(String, T)>,
    ) -> Self {
        let mut by_name: FxHashMap<&str, Vec<(usize, &T)>> = FxHashMap::default();
        for (index, file) in files.iter().enumerate() {
            for (name, value) in pick(file) {
                by_name.entry(name).or_default().push((index, value));
            }
        }
        Self { by_name }
    }
}

/// The Drizzle files of one schema.
struct Project<'f> {
    files: &'f [DrizzleFile],
    paths: &'f [&'f Path],
    creators: Bindings<'f, NameRule>,
    objects: Bindings<'f, Vec<ColumnEntry>>,
    schemas: Bindings<'f, DatabaseSchema>,
    snake_case: bool,
}

impl<'f> Project<'f> {
    /// The value that `name` holds in the file `file`, with the file that
    /// declares it. The file itself comes first, then the module of the
    /// import. The last file with the name wins when the import goes through
    /// a file that only exports it again.
    fn find<T>(
        &self,
        bindings: &Bindings<'f, T>,
        file: usize,
        name: &str,
    ) -> Option<(usize, &'f T)> {
        if let Some(local) = bindings
            .by_name
            .get(name)
            .and_then(|found| found.iter().rfind(|(index, _)| *index == file))
        {
            return Some(*local);
        }
        let import = self.files[file].imports.get(name);
        let exported = import.map_or(name, |(exported, _)| exported.as_str());
        let found = bindings.by_name.get(exported)?;
        import
            .and_then(|(_, module)| {
                let target = module_path(self.paths[file], module)?;
                found
                    .iter()
                    .rfind(|(index, _)| is_module_file(self.paths[*index], &target))
            })
            .or_else(|| found.last())
            .copied()
    }

    fn resolve_table(&self, file: usize, table: &RawTable) -> Option<OrmTable> {
        let mut resolved = OrmTable {
            schema: None,
            name: table.name.clone(),
            case_sensitive: false,
            model: table.model.clone(),
            line: table.line,
            columns: Vec::new(),
            uniques: Vec::new(),
        };
        let mut snake_case = self.snake_case;
        match &table.function {
            TableFunction::Direct { case_sensitive } => resolved.case_sensitive = *case_sensitive,
            TableFunction::SnakeCase => {
                snake_case = true;
                resolved.case_sensitive = self.files[file].case_sensitive;
            }
            TableFunction::Method(object) => {
                if let Some((_, schema)) = self.find(&self.schemas, file, object) {
                    resolved.schema = Some(schema.name.clone());
                    resolved.case_sensitive = schema.case_sensitive;
                }
            }
            TableFunction::Named(function) => {
                let (_, rule) = self.find(&self.creators, file, function)?;
                resolved.name = format!("{}{}{}", rule.prefix, table.name, rule.suffix);
                resolved.case_sensitive = rule.case_sensitive;
            }
        }
        self.add_columns(&mut resolved, file, &table.entries, snake_case);
        resolved.uniques.extend(table.uniques.iter().cloned());
        Some(resolved)
    }

    /// Add the columns of `entries` to `table`. A later property replaces an
    /// earlier property with the same name. A table takes each shared object
    /// once, so objects that spread themselves or each other stay cheap.
    fn add_columns(
        &self,
        table: &mut OrmTable,
        file: usize,
        entries: &[ColumnEntry],
        snake_case: bool,
    ) {
        let mut columns: Vec<(&str, Option<&str>, bool, bool)> = Vec::new();
        let mut positions: FxHashMap<&str, usize> = FxHashMap::default();
        let mut expanded: FxHashSet<(usize, &str)> = FxHashSet::default();
        let mut open = vec![(file, entries.iter())];
        while let Some((file, entries)) = open.last_mut() {
            match entries.next() {
                None => {
                    open.pop();
                }
                Some(ColumnEntry::Spread(object)) => {
                    if let Some((owner, entries)) = self.find(&self.objects, *file, object)
                        && expanded.insert((owner, object))
                    {
                        open.push((owner, entries.iter()));
                    }
                }
                Some(ColumnEntry::Column {
                    field,
                    name,
                    unique,
                    fixed_default,
                }) => {
                    let column = (field.as_str(), name.as_deref(), *unique, *fixed_default);
                    match positions.entry(field) {
                        Entry::Occupied(position) => columns[*position.get()] = column,
                        Entry::Vacant(position) => {
                            position.insert(columns.len());
                            columns.push(column);
                        }
                    }
                }
            }
        }
        for (field, name, unique, fixed_default) in columns {
            if unique {
                table.uniques.push(OrmUnique {
                    fields: vec![field.to_owned()],
                    partial: false,
                    nulls_equal: false,
                });
            }
            table.columns.push(OrmColumn {
                name: match name {
                    Some(name) => name.to_owned(),
                    None if snake_case => to_snake_case(field),
                    None => field.to_owned(),
                },
                field: field.to_owned(),
                fixed_default,
            });
        }
    }
}

/// The path that a relative import names, without its extension.
fn module_path(importer: &Path, module: &str) -> Option<PathBuf> {
    if !module.starts_with('.') {
        return None;
    }
    let mut path = importer.parent()?.to_path_buf();
    for component in Path::new(module).components() {
        match component {
            Component::ParentDir => {
                path.pop();
            }
            Component::Normal(part) => path.push(part),
            _ => {}
        }
    }
    let is_script = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension,
                "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx"
            )
        });
    if is_script {
        path.set_extension("");
    }
    Some(path)
}

/// Whether `file` is the module at `target`: `target.ts` or
/// `target/index.ts`.
fn is_module_file(file: &Path, target: &Path) -> bool {
    let module = file.with_extension("");
    module == target
        || (module.file_name().is_some_and(|name| name == "index")
            && module.parent() == Some(target))
}

/// The `snake_case` name that Drizzle gives a property: a word starts at an
/// upper-case letter after a lower-case letter or a digit, and at the last
/// upper-case letter of a run when a lower-case letter follows.
fn to_snake_case(field: &str) -> String {
    let chars: Vec<char> = field.chars().collect();
    let mut name = String::with_capacity(field.len() + 4);
    for (index, &current) in chars.iter().enumerate() {
        if !current.is_ascii_alphanumeric() {
            if !name.is_empty() && !name.ends_with('_') {
                name.push('_');
            }
            continue;
        }
        let previous = index.checked_sub(1).map(|at| chars[at]);
        let next = chars.get(index + 1);
        let starts_word = current.is_ascii_uppercase()
            && previous.is_some_and(|previous| {
                previous.is_ascii_lowercase()
                    || previous.is_ascii_digit()
                    || (previous.is_ascii_uppercase() && next.is_some_and(char::is_ascii_lowercase))
            });
        if starts_word && !name.ends_with('_') {
            name.push('_');
        }
        name.push(current.to_ascii_lowercase());
    }
    name.truncate(name.trim_end_matches('_').len());
    name
}

struct Reader<'s> {
    source: &'s str,
    /// Local names of the Drizzle functions that an import renames.
    aliases: FxHashMap<String, String>,
    /// Local names of `import * as pg from "drizzle-orm/pg-core"`.
    namespaces: FxHashSet<String>,
    file: DrizzleFile,
}

impl<'a> Visit<'a> for Reader<'_> {
    fn visit_import_declaration(&mut self, import: &ImportDeclaration<'a>) {
        let module = import.source.value.text();
        let is_drizzle = module.starts_with("drizzle-orm");
        self.file.case_sensitive |= is_drizzle
            && ["/pg-core", "/cockroach-core", "/gel-core"]
                .iter()
                .any(|name| module.ends_with(name));
        for specifier in import.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    let local = specifier.local.name.to_string();
                    let imported = specifier.imported.name().to_string();
                    if !is_drizzle {
                        self.file
                            .imports
                            .insert(local, (imported, module.clone().into_owned()));
                    } else if imported != local {
                        self.aliases.insert(local, imported);
                    }
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) if is_drizzle => {
                    self.namespaces.insert(specifier.local.name.to_string());
                }
                _ => {}
            }
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(binding) = &declarator.id
            && let Some(init) = &declarator.init
        {
            self.read_binding(binding.name.as_str(), declarator.span.start, init);
        }
        walk::walk_variable_declarator(self, declarator);
    }
}

impl Reader<'_> {
    fn read_binding(&mut self, binding: &str, start: u32, init: &Expression<'_>) {
        if let Expression::ObjectExpression(object) = init.get_inner_expression() {
            self.file
                .objects
                .push((binding.to_owned(), column_entries(object)));
            return;
        }
        let Some(chain) = CallChain::of(init) else {
            return;
        };
        // `pgTable(...).enableRLS()` still defines the table.
        let call = chain.root;
        let Some(first) = call.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        let function = self.function_name(&call.callee);
        if let Some(function) = &function
            && TABLE_CREATORS.contains(&function.as_str())
        {
            if let Some(rule) = name_rule(first, is_case_sensitive(function)) {
                self.file.creators.push((binding.to_owned(), rule));
            }
            return;
        }
        let Some(name) = static_string(first) else {
            return;
        };
        if let Some(function) = &function
            && SCHEMA_FUNCTIONS.contains(&function.as_str())
        {
            let schema = DatabaseSchema {
                name: name.into_owned(),
                case_sensitive: is_case_sensitive(function),
            };
            self.file.schemas.push((binding.to_owned(), schema));
            return;
        }
        let second = call.arguments.get(1).and_then(Argument::as_expression);
        if function.as_deref().is_some_and(is_enum_function)
            || matches!(&call.callee, Expression::StaticMemberExpression(member) if member.property.name == "enum")
        {
            self.file.enums.extend(second.and_then(|values| {
                Some(OrmEnum {
                    name: name.clone().into_owned(),
                    values: string_values(values)?,
                })
            }));
            return;
        }
        let Some(columns) = second.and_then(returned_object) else {
            return;
        };
        let Some(function) = table_function(&call.callee, function) else {
            return;
        };
        let uniques = call
            .arguments
            .get(2)
            .and_then(Argument::as_expression)
            .map_or_default(table_uniques);
        self.file.tables.push(RawTable {
            function,
            name: name.into_owned(),
            model: binding.to_owned(),
            line: line_at(self.source, start as usize),
            entries: column_entries(columns),
            uniques,
        });
    }

    /// The imported name of a called identifier, or of a member of a Drizzle
    /// namespace import.
    fn function_name(&self, callee: &Expression<'_>) -> Option<String> {
        let identifier = match callee.get_inner_expression() {
            Expression::Identifier(identifier) => identifier,
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(object) = &member.object else {
                    return None;
                };
                return self
                    .namespaces
                    .contains(object.name.as_str())
                    .then(|| member.property.name.to_string());
            }
            _ => return None,
        };
        let local = identifier.name.as_str();
        Some(
            self.aliases
                .get(local)
                .cloned()
                .unwrap_or_else(|| local.to_owned()),
        )
    }
}

/// The function that a call with a name and columns uses to define a table.
/// `function` is the imported name of a called identifier.
fn table_function(callee: &Expression<'_>, function: Option<String>) -> Option<TableFunction> {
    Some(match (callee, function) {
        (_, Some(function)) if TABLE_FUNCTIONS.contains(&function.as_str()) => {
            TableFunction::Direct {
                case_sensitive: is_case_sensitive(&function),
            }
        }
        (_, Some(function)) => TableFunction::Named(function),
        (Expression::StaticMemberExpression(member), None) => {
            match (&member.object, member.property.name.as_str()) {
                (Expression::Identifier(object), "table") if object.name == "snakeCase" => {
                    TableFunction::SnakeCase
                }
                (Expression::Identifier(object), "table") => {
                    TableFunction::Method(object.name.to_string())
                }
                (Expression::Identifier(object), "withRLS")
                    if TABLE_FUNCTIONS.contains(&object.name.as_str()) =>
                {
                    TableFunction::Direct {
                        case_sensitive: is_case_sensitive(&object.name),
                    }
                }
                _ => return None,
            }
        }
        _ => return None,
    })
}

/// Whether a Drizzle function is for a database that keeps the case of a
/// quoted name.
fn is_case_sensitive(function: &str) -> bool {
    ["pg", "cockroach", "gel"]
        .iter()
        .any(|database| function.starts_with(database))
}

fn is_enum_function(function: &str) -> bool {
    matches!(function, "pgEnum" | "cockroachEnum")
}

/// A chain of method calls on one root call, such as
/// `text('email').notNull().unique()`.
pub struct CallChain<'e, 'a> {
    pub root: &'e CallExpression<'a>,
    /// The calls on the root, from the last to the first.
    pub methods: Vec<(&'e str, &'e CallExpression<'a>)>,
}

impl<'e, 'a> CallChain<'e, 'a> {
    pub fn of(expression: &'e Expression<'a>) -> Option<Self> {
        let Expression::CallExpression(call) = expression.get_inner_expression() else {
            return None;
        };
        let mut chain = Self {
            root: call,
            methods: Vec::new(),
        };
        for _ in 0..MAX_DEPTH {
            let Expression::StaticMemberExpression(member) = &chain.root.callee else {
                return Some(chain);
            };
            let Expression::CallExpression(object) = member.object.get_inner_expression() else {
                return Some(chain);
            };
            chain
                .methods
                .push((member.property.name.as_str(), chain.root));
            chain.root = object;
        }
        None
    }

    /// The call of a method on the root.
    pub fn method(&self, method: &str) -> Option<&'e CallExpression<'a>> {
        self.methods
            .iter()
            .find_map(|(name, call)| (*name == method).then_some(*call))
    }

    fn calls(&self, method: &str) -> bool {
        self.method(method).is_some()
    }

    /// The last name of the root callee: `text` for both `text()` and
    /// `t.text()`.
    pub fn root_name(&self) -> Option<&'e str> {
        match &self.root.callee {
            Expression::Identifier(identifier) => Some(identifier.name.as_str()),
            Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
            _ => None,
        }
    }
}

fn column_entries(object: &ObjectExpression<'_>) -> Vec<ColumnEntry> {
    object
        .properties
        .iter()
        .filter_map(|property| match property {
            ObjectPropertyKind::SpreadProperty(spread) => {
                match spread.argument.get_inner_expression() {
                    Expression::Identifier(identifier) => {
                        Some(ColumnEntry::Spread(identifier.name.to_string()))
                    }
                    _ => None,
                }
            }
            ObjectPropertyKind::MethodProperty(_) => None,
            ObjectPropertyKind::ObjectProperty(property) => {
                let field = property_name(&property.key)?;
                let chain = CallChain::of(&property.value);
                let name = chain
                    .as_ref()
                    .and_then(|chain| chain.root.arguments.first())
                    .and_then(Argument::as_expression)
                    .and_then(static_string)
                    .map(Cow::into_owned);
                let fixed_default = chain
                    .as_ref()
                    .and_then(|chain| first_argument(chain.method("default")?))
                    .is_some_and(|value| value.get_inner_expression().is_literal());
                let unique =
                    chain.is_some_and(|chain| chain.calls("unique") || chain.calls("primaryKey"));
                Some(ColumnEntry::Column {
                    field,
                    name,
                    unique,
                    fixed_default,
                })
            }
        })
        .collect()
}

pub fn property_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(identifier) => Some(identifier.name.to_string()),
        PropertyKey::StaticStringLiteral(literal) | PropertyKey::StringLiteral(literal) => {
            Some(literal.value.text().into_owned())
        }
        _ => None,
    }
}

pub fn first_argument<'e, 'a>(call: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
    call.arguments.first()?.as_expression()
}

/// The object of `{ ... }`, `() => ({ ... })` and `() => { return { ... } }`.
fn returned_object<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e ObjectExpression<'a>> {
    match returned_expression(expression)? {
        Expression::ObjectExpression(object) => Some(object),
        _ => None,
    }
}

/// The value of an expression, or the value that a function returns.
pub fn returned_expression<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e Expression<'a>> {
    match expression.get_inner_expression() {
        Expression::ArrowFunctionExpression(function) => match &function.body {
            ArrowFunctionBody::FunctionBody(body) => returned_by(body),
            body => Some(body.as_expression()?.get_inner_expression()),
        },
        Expression::FunctionExpression(function) => returned_by(function.body.as_deref()?),
        value => Some(value),
    }
}

fn returned_by<'e, 'a>(body: &'e FunctionBody<'a>) -> Option<&'e Expression<'a>> {
    match body.statements.last()? {
        Statement::ReturnStatement(statement) => {
            Some(statement.argument.as_ref()?.get_inner_expression())
        }
        _ => None,
    }
}

/// The constraints of the third argument of a table function: an object or an
/// array of `unique()`, `uniqueIndex()` and `primaryKey()` calls.
fn table_uniques(expression: &Expression<'_>) -> Vec<OrmUnique> {
    let values: Vec<&Expression<'_>> = match returned_expression(expression) {
        Some(Expression::ObjectExpression(object)) => object
            .properties
            .iter()
            .filter_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => Some(&property.value),
                ObjectPropertyKind::MethodProperty(_) | ObjectPropertyKind::SpreadProperty(_) => {
                    None
                }
            })
            .collect(),
        Some(Expression::ArrayExpression(array)) => array
            .elements
            .iter()
            .filter_map(|element| element.as_expression())
            .collect(),
        _ => return Vec::new(),
    };
    values.into_iter().filter_map(table_unique).collect()
}

fn table_unique(expression: &Expression<'_>) -> Option<OrmUnique> {
    let chain = CallChain::of(expression)?;
    let arguments = match chain.root_name()? {
        "unique" | "uniqueIndex" => match chain.method("on").or_else(|| chain.method("onOnly")) {
            Some(call) => call.arguments.as_slice(),
            // The first argument is the index method: `.using("btree", t.id)`.
            None => chain.method("using")?.arguments.get(1..)?,
        },
        "primaryKey" => chain.root.arguments.as_slice(),
        _ => return None,
    };
    let columns: Vec<&Expression<'_>> = match arguments.first().and_then(Argument::as_expression) {
        Some(Expression::ObjectExpression(options)) => {
            options
                .properties
                .iter()
                .find_map(|property| match property {
                    ObjectPropertyKind::ObjectProperty(property)
                        if property_name(&property.key).as_deref() == Some("columns") =>
                    {
                        match &property.value {
                            Expression::ArrayExpression(columns) => Some(
                                columns
                                    .elements
                                    .iter()
                                    .filter_map(|column| column.as_expression())
                                    .collect(),
                            ),
                            _ => None,
                        }
                    }
                    _ => None,
                })?
        }
        _ => arguments
            .iter()
            .filter_map(Argument::as_expression)
            .collect(),
    };
    let fields: Vec<String> = columns
        .iter()
        .filter_map(|column| column_reference(column))
        .collect();
    (!fields.is_empty()).then(|| OrmUnique {
        // An index on an expression, such as `lower(email)`, does not cover
        // the plain column.
        partial: chain.calls("where") || fields.len() != columns.len(),
        nulls_equal: chain.calls("nullsNotDistinct"),
        fields,
    })
}

/// The property of `table.email` and `table.email.asc()`.
fn column_reference(expression: &Expression<'_>) -> Option<String> {
    let mut expression = expression.get_inner_expression();
    for _ in 0..MAX_DEPTH {
        match expression {
            Expression::CallExpression(call) => match &call.callee {
                Expression::StaticMemberExpression(member) => {
                    expression = member.object.get_inner_expression();
                }
                _ => return None,
            },
            Expression::StaticMemberExpression(member) => {
                return matches!(member.object, Expression::Identifier(_))
                    .then(|| member.property.name.to_string());
            }
            _ => return None,
        }
    }
    None
}

/// The name rule of a table creator: `(name) => name` or
/// `(name) => `prefix_${name}_suffix``.
fn name_rule(function: &Expression<'_>, case_sensitive: bool) -> Option<NameRule> {
    match returned_expression(function)? {
        Expression::Identifier(_) => Some(NameRule {
            prefix: String::new(),
            suffix: String::new(),
            case_sensitive,
        }),
        Expression::TemplateLiteral(template)
            if template.expressions.len() == 1
                && matches!(template.expressions[0], Expression::Identifier(_)) =>
        {
            let text = |index: usize| {
                template.quasis.get(index).map(|quasi| {
                    quasi.value.cooked.as_ref().map_or_else(
                        || quasi.value.raw.to_string(),
                        |cooked| cooked.text().into_owned(),
                    )
                })
            };
            Some(NameRule {
                prefix: text(0)?,
                suffix: text(1)?,
                case_sensitive,
            })
        }
        _ => None,
    }
}

fn string_values(expression: &Expression<'_>) -> Option<Vec<String>> {
    let Expression::ArrayExpression(array) = expression.get_inner_expression() else {
        return None;
    };
    Some(
        array
            .elements
            .iter()
            .filter_map(|element| static_string(element.as_expression()?))
            .map(Cow::into_owned)
            .collect(),
    )
}

fn static_string<'e>(expression: &'e Expression<'_>) -> Option<Cow<'e, str>> {
    match expression.get_inner_expression() {
        Expression::StringLiteral(literal) => Some(literal.value.text()),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => template
            .quasis
            .first()?
            .value
            .cooked
            .as_ref()
            .map(|cooked| cooked.text()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str, snake_case: bool) -> OrmSchema {
        parse_drizzle_schema(&[(Path::new("schema.ts"), source)], snake_case).remove(0)
    }

    fn columns(table: &OrmTable) -> Vec<(&str, &str)> {
        table
            .columns
            .iter()
            .map(|column| (column.field.as_str(), column.name.as_str()))
            .collect()
    }

    fn uniques(table: &OrmTable) -> Vec<(Vec<&str>, bool)> {
        table
            .uniques
            .iter()
            .map(|unique| {
                (
                    unique.fields.iter().map(String::as_str).collect(),
                    unique.partial,
                )
            })
            .collect()
    }

    #[test]
    fn reads_mapped_columns_and_constraints() {
        let schema = parse(
            r#"
import { pgTable, text, uniqueIndex, pgEnum } from "drizzle-orm/pg-core";
export const role = pgEnum("user_role", ["admin", "user"]);
export const users = pgTable("app_users", {
  id: text("id").primaryKey(),
  email: varchar("email_address", { length: 255 }).notNull().unique(),
  teamId: text("team_id").references(() => teams.id),
  nickname: text(),
  role: role("role"),
}, (t) => [
  uniqueIndex("a").on(t.teamId, t.nickname.asc()),
  uniqueIndex("b").on(t.nickname).where(sql`deleted_at is null`),
  uniqueIndex("c").on(t.teamId, sql`lower(${t.nickname})`),
  index("d").on(t.role),
]).enableRLS();
"#,
            false,
        );
        let users = &schema.tables[0];
        assert_eq!(
            (users.name.as_str(), users.model.as_str(), users.line),
            ("app_users", "users", 4)
        );
        assert_eq!(
            columns(users),
            [
                ("id", "id"),
                ("email", "email_address"),
                ("teamId", "team_id"),
                ("nickname", "nickname"),
                ("role", "role"),
            ]
        );
        assert_eq!(
            uniques(users),
            [
                (vec!["id"], false),
                (vec!["email"], false),
                (vec!["teamId", "nickname"], false),
                (vec!["nickname"], true),
                (vec!["teamId"], true),
            ]
        );
        assert_eq!(
            schema.enums,
            [OrmEnum {
                name: "user_role".to_owned(),
                values: vec!["admin".to_owned(), "user".to_owned()],
            }]
        );
    }

    #[test]
    fn reads_each_form_of_a_table_function() {
        let schema = parse(
            r#"
import { mysqlTable as table, sqliteTable, pgSchema, snakeCase } from "drizzle-orm/mysql-core";
const a = table("a", { id: int("id") });
const b = sqliteTable("b", (t) => ({ id: t.integer("b_id").primaryKey() }));
const auth = pgSchema("auth");
const c = auth.table("c", { id: int("id") }, (t) => ({ pk: primaryKey({ columns: [t.id] }) }));
const d = snakeCase.table("d", { createdAt: int() });
const e = other("e", { id: int("id") });
"#,
            false,
        );
        let found: Vec<(&str, Vec<(&str, &str)>)> = schema
            .tables
            .iter()
            .map(|table| (table.name.as_str(), columns(table)))
            .collect();
        assert_eq!(
            found,
            [
                ("a", vec![("id", "id")]),
                ("b", vec![("id", "b_id")]),
                ("c", vec![("id", "id")]),
                ("d", vec![("createdAt", "created_at")]),
            ]
        );
        assert_eq!(uniques(&schema.tables[2]), [(vec!["id"], false)]);
        assert_eq!(schema.tables[2].schema.as_deref(), Some("auth"));
        assert!(schema.tables[2].case_sensitive && !schema.tables[0].case_sensitive);
    }

    #[test]
    fn a_namespace_import_defines_tables() {
        let schema = parse(
            "import * as p from 'drizzle-orm/pg-core';\nexport const users = p.pgTable('users', { id: p.integer('id') });\n",
            false,
        );
        assert_eq!(schema.tables[0].name, "users");
        assert!(schema.tables[0].case_sensitive);
    }

    #[test]
    fn a_spread_uses_the_object_of_its_own_module() {
        let schemas = parse_drizzle_schema(
            &[
                (
                    Path::new("a/shared.ts"),
                    "export const shared = { a: text('from_a') };",
                ),
                (
                    Path::new("b/shared.ts"),
                    "export const shared = { b: text('from_b') };",
                ),
                (
                    Path::new("a/local.ts"),
                    "const shared = { c: text('from_c') };\nexport const t = pgTable('t', { ...shared });",
                ),
                (
                    Path::new("a/schema.ts"),
                    "import { shared as columns } from './shared.js';\nexport const t = pgTable('t', { ...columns, b: text('own') });",
                ),
            ],
            false,
        );
        assert_eq!(columns(&schemas[2].tables[0]), [("c", "from_c")]);
        assert_eq!(
            columns(&schemas[3].tables[0]),
            [("a", "from_a"), ("b", "own")]
        );
    }

    #[test]
    fn a_later_property_replaces_the_column_of_a_spread() {
        let schema = parse(
            "const fields = { a: text('old').unique(), b: text('b') };\nexport const t = pgTable('t', { ...fields, a: text('new') });",
            false,
        );
        assert_eq!(columns(&schema.tables[0]), [("a", "new"), ("b", "b")]);
        assert!(uniques(&schema.tables[0]).is_empty());
    }

    #[test]
    fn a_casing_option_holds_a_literal_or_a_constant() {
        let read = |source: &str| read_drizzle_casing(Path::new("drizzle.config.ts"), source);
        for source in [
            "export default { casing: 'snake_case' };",
            "drizzle(db, { casing: \"snake_case\" as const });",
        ] {
            assert!(read(source).snake_case, "{source}");
        }
        for source in [
            "// Example: casing: \"snake_case\"\nexport default {};",
            "export default { casing: 'camelCase' };",
            "const help = \"casing: 'snake_case'\";",
        ] {
            assert_eq!(read(source), DrizzleCasing::default(), "{source}");
        }
        assert_eq!(
            read("export default { casing: DB_CASING };").constants,
            ["DB_CASING"]
        );
        assert_eq!(
            read("drizzle(db, { casing: config.dbCasing });").constants,
            ["dbCasing"]
        );
        assert_eq!(
            read("export const DB_CASING: Casing = 'snake_case';").snake_case_names,
            ["DB_CASING"]
        );
    }

    #[test]
    fn a_table_uses_the_creator_and_the_columns_of_another_file() {
        let schemas = parse_drizzle_schema(
            &[
                (
                    Path::new("shared.ts"),
                    "export const createTable = pgTableCreator((name) => `app_${name}`);\nexport const timestamps = { createdAt: timestamp(), updatedAt: timestamp('changed_at') };\n",
                ),
                (
                    Path::new("schema.ts"),
                    "export const posts = createTable('post', { id: integer('id'), ...timestamps });\n",
                ),
            ],
            true,
        );
        assert_eq!(schemas[1].tables[0].name, "app_post");
        assert_eq!(
            columns(&schemas[1].tables[0]),
            [
                ("id", "id"),
                ("createdAt", "created_at"),
                ("updatedAt", "changed_at"),
            ]
        );
    }

    #[test]
    fn objects_that_spread_each_other_give_each_column_once() {
        let schemas = parse_drizzle_schema(
            &[(
                Path::new("schema.ts"),
                "const a = { x: text('x'), ...b, ...b };\nconst b = { y: text('y'), ...a, ...a };\nexport const posts = pgTable('post', { ...a, ...b, z: text('z') });\n",
            )],
            false,
        );
        assert_eq!(
            columns(&schemas[0].tables[0]),
            [("x", "x"), ("y", "y"), ("z", "z")]
        );
    }

    #[test]
    fn snake_case_matches_the_words_of_drizzle() {
        for (field, expected) in [
            ("createdAt", "created_at"),
            ("userID", "user_id"),
            ("HTMLBody", "html_body"),
            ("line2Text", "line2_text"),
            ("already_snake", "already_snake"),
        ] {
            assert_eq!(to_snake_case(field), expected);
        }
    }
}
