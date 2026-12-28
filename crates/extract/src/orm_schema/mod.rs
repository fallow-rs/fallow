//! Database schemas that an ORM maps, and the SQL migrations that change them.
//!
//! [`parse_prisma_schema`] reads a `.prisma` file, [`parse_drizzle_schema`]
//! reads Drizzle table definitions, and [`parse_migration_sql`] reads the
//! statements of a migration that add, drop or rename a table or a column.
//! The parsers are syntactic and best-effort: text that they do not know
//! gives no table, no column and no statement.

mod drizzle;
mod prisma;
mod sql;
mod sql_uniques;

pub(crate) use drizzle::{CallChain, first_argument, property_name, returned_expression};
pub use drizzle::{DrizzleCasing, parse_drizzle_schema, read_drizzle_casing};
pub use prisma::parse_prisma_schema;
pub(crate) use sql::sql_comment_lines;
pub use sql::{MigrationOp, MigrationStatement, SqlName, SqlTable, parse_migration_sql};
pub use sql_uniques::{SqlUnique, SqlUniques, is_revert_script, migration_folder};

/// The tables and enums of one schema file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrmSchema {
    /// The tables that the ORM client selects from.
    pub tables: Vec<OrmTable>,
    /// The database enums.
    pub enums: Vec<OrmEnum>,
}

/// One table that an ORM model maps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrmTable {
    /// The database schema that the model names, such as `app` for
    /// `@@schema("app")` and `pgSchema("app")`.
    pub schema: Option<String>,
    /// The table name in the database.
    pub name: String,
    /// Whether the database keeps the case of a quoted name, as PostgreSQL
    /// does. `false` when the declaration does not name the database.
    pub case_sensitive: bool,
    /// The name of the model in the code: the Prisma model, or the variable
    /// that holds the Drizzle table.
    pub model: String,
    /// 1-based line of the declaration.
    pub line: u32,
    /// The columns that the client selects.
    pub columns: Vec<OrmColumn>,
    /// The primary key and the unique constraints.
    pub uniques: Vec<OrmUnique>,
}

/// One column that an ORM model maps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrmColumn {
    /// The column name in the database.
    pub name: String,
    /// The name of the property in the code.
    pub field: String,
    /// Whether the database writes one fixed value when a create leaves the
    /// column out, as for `@default("open")`. `false` for a function such as
    /// `cuid()`.
    pub fixed_default: bool,
}

/// A primary key or a unique constraint of a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrmUnique {
    /// The covered properties, by their name in the code.
    pub fields: Vec<String>,
    /// Whether the constraint covers only the rows of a `where` condition.
    pub partial: bool,
    /// Whether two rows with `NULL` in the same column break the constraint,
    /// as with `NULLS NOT DISTINCT`. A database allows such rows by default.
    pub nulls_equal: bool,
}

/// A database enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrmEnum {
    /// The enum name in the database.
    pub name: String,
    /// The values in the database.
    pub values: Vec<String>,
}

/// A table or column name without its case and its `_`, to compare the names
/// of a schema with the names in SQL. Drizzle can change `userId` to
/// `user_id`, and the schema file does not show that option.
#[must_use]
fn fold_name(name: &str) -> String {
    name.chars()
        .filter(|character| *character != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

/// The 1-based line of a byte offset.
fn line_at(source: &str, offset: usize) -> u32 {
    line_breaks(&source[..offset.min(source.len())]).saturating_add(1)
}

fn line_breaks(text: &str) -> u32 {
    let breaks = memchr::memchr_iter(b'\n', text.as_bytes()).count();
    u32::try_from(breaks).unwrap_or(u32::MAX)
}
