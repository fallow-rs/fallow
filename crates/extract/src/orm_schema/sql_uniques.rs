//! The unique indexes and constraints that SQL migrations leave.
//!
//! An ORM schema cannot express each partial index or index on an expression,
//! so a project adds these in SQL.

use std::path::Path;

use super::{MigrationOp, OrmTable, OrmUnique, SqlName, SqlTable, fold_name};

/// A unique index or constraint of a migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlUnique {
    /// The indexed table.
    pub table: SqlTable,
    name: Option<SqlName>,
    columns: Vec<SqlName>,
    nulls_equal: bool,
}

/// The unique indexes and constraints of one migration folder.
#[derive(Debug, Clone, Default)]
pub struct SqlUniques(Vec<SqlUnique>);

/// The database schemas that a name without one resolves to, in PostgreSQL,
/// SQL Server and SQLite.
const DEFAULT_SCHEMAS: &[&str] = &["public", "dbo", "main"];

impl SqlUniques {
    /// Apply one statement. The result is the constraints that a
    /// `DROP INDEX` or a `DROP CONSTRAINT` removed.
    pub fn apply(&mut self, op: MigrationOp) -> Vec<SqlUnique> {
        match op {
            MigrationOp::AddUnique {
                table,
                name,
                columns,
                nulls_equal,
            } => self.0.push(SqlUnique {
                table,
                name,
                columns,
                nulls_equal,
            }),
            MigrationOp::DropConstraint { table, name } => {
                let dropped = self.named(table.as_ref(), &name);
                let mut index = 0;
                return self
                    .0
                    .extract_if(.., |_| {
                        index += 1;
                        dropped.contains(&(index - 1))
                    })
                    .collect();
            }
            MigrationOp::RenameConstraint { table, from, to } => {
                for index in self.named(table.as_ref(), &from) {
                    self.0[index].name = Some(to.clone());
                }
            }
            MigrationOp::DropTable { table } => {
                self.0
                    .retain(|unique| !is_same_table(&unique.table, &table));
            }
            MigrationOp::RenameTable { from, to } => {
                for unique in &mut self.0 {
                    if is_same_table(&unique.table, &from) {
                        unique.table = to.clone();
                    }
                }
            }
            MigrationOp::DropColumn { table, column } => self.0.retain(|unique| {
                !is_same_table(&unique.table, &table)
                    || !unique.columns.iter().any(|name| is_same(name, &column))
            }),
            MigrationOp::RenameColumn { table, from, to } => {
                for unique in &mut self.0 {
                    if is_same_table(&unique.table, &table) {
                        for name in &mut unique.columns {
                            if is_same(name, &from) {
                                *name = to.clone();
                            }
                        }
                    }
                }
            }
            MigrationOp::CreateTable { .. }
            | MigrationOp::CreateView { .. }
            | MigrationOp::AddColumn { .. } => {}
        }
        Vec::new()
    }

    /// The positions of the constraints with a name. Two tables or two
    /// database schemas can use one name: a statement without a table and a
    /// schema then means the default schema.
    fn named(&self, table: Option<&SqlTable>, name: &SqlTable) -> Vec<usize> {
        let schema_of = |unique: &SqlUnique| schema(&unique.table);
        let mut found: Vec<usize> = (0..self.0.len())
            .filter(|&index| {
                let unique = &self.0[index];
                unique.has_name(&name.name)
                    && table.is_none_or(|table| is_same_table(&unique.table, table))
                    && (name.schema.is_none() || schema(name) == schema_of(unique))
            })
            .collect();
        if table.is_none() && found.len() > 1 {
            found.retain(|&index| schema_of(&self.0[index]) == schema(name));
        }
        found
    }

    /// The constraints of `table` in terms of its fields.
    pub fn of<'t>(&'t self, table: &'t OrmTable) -> impl Iterator<Item = OrmUnique> + 't {
        self.0.iter().filter_map(|unique| unique.on(table))
    }
}

impl SqlUnique {
    /// Whether the constraint has this name. PostgreSQL gives a unique
    /// constraint without a name the name `users_email_key`.
    fn has_name(&self, name: &SqlName) -> bool {
        if let Some(own) = &self.name {
            return is_same(own, name);
        }
        let columns: String = self
            .columns
            .iter()
            .map(|column| column.text.as_str())
            .collect();
        let table = &self.table.name.text;
        fold_name(&name.text) == fold_name(&format!("{table}{columns}key"))
    }

    /// The constraint in terms of the fields of `table`, or `None` when it is
    /// on another table. A name that is not a column, such as the function in
    /// `lower(email)`, is left out.
    #[must_use]
    pub fn on(&self, table: &OrmTable) -> Option<OrmUnique> {
        // The migration or the model can leave the database schema out.
        let is_other_schema = self
            .table
            .schema
            .as_ref()
            .zip(table.schema.as_ref())
            .is_some_and(|(own, other)| fold_name(&own.text) != fold_name(other));
        if is_other_schema || fold_name(&self.table.name.text) != fold_name(&table.name) {
            return None;
        }
        let columns: Vec<String> = self
            .columns
            .iter()
            .map(|column| fold_name(&column.text))
            .collect();
        let fields: Vec<String> = table
            .columns
            .iter()
            .filter(|column| columns.contains(&fold_name(&column.name)))
            .map(|column| column.field.clone())
            .collect();
        (!fields.is_empty()).then_some(OrmUnique {
            fields,
            partial: false,
            nulls_equal: self.nulls_equal,
        })
    }
}

fn is_same(left: &SqlName, right: &SqlName) -> bool {
    fold_name(&left.text) == fold_name(&right.text)
}

fn is_same_table(left: &SqlTable, right: &SqlTable) -> bool {
    is_same(&left.name, &right.name) && schema(left) == schema(right)
}

/// The database schema of a table, or `None` for a default one.
fn schema(table: &SqlTable) -> Option<String> {
    let name = fold_name(&table.schema.as_ref()?.text);
    (!DEFAULT_SCHEMAS.contains(&name.as_str())).then_some(name)
}

/// Whether a file name is the revert script of a migration: `down.sql` and
/// `0001_name.down.sql`. A deploy does not run it.
#[must_use]
pub fn is_revert_script(file_name: &str) -> bool {
    let name = file_name.to_ascii_lowercase();
    name.strip_suffix("down.sql")
        .is_some_and(|rest| rest.is_empty() || rest.ends_with(['.', '_', '-']))
}

/// The folder of all migrations: the parent of `0001_name.sql`, and the
/// grandparent of `20240101_name/migration.sql`.
#[must_use]
pub fn migration_folder(file: &Path) -> Option<&Path> {
    let parent = file.parent()?;
    if file.file_stem()?.eq_ignore_ascii_case("migration") {
        return parent.parent();
    }
    Some(parent)
}

#[cfg(test)]
mod tests {
    use super::super::{OrmColumn, parse_migration_sql};
    use super::*;

    /// The fields of the unique constraints on `app.User(email, team)` after
    /// the migrations. The column of `email` is `new_email`.
    fn uniques(source: &str) -> Vec<Vec<String>> {
        let column = |field: &str, name: &str| OrmColumn {
            name: name.to_owned(),
            field: field.to_owned(),
            fixed_default: false,
        };
        let table = OrmTable {
            schema: Some("app".to_owned()),
            name: "User".to_owned(),
            case_sensitive: true,
            model: "User".to_owned(),
            line: 1,
            columns: vec![column("email", "new_email"), column("team", "team")],
            uniques: Vec::new(),
        };
        let mut state = SqlUniques::default();
        for statement in parse_migration_sql(source) {
            state.apply(statement.op);
        }
        state.of(&table).map(|unique| unique.fields).collect()
    }

    #[test]
    fn a_constraint_follows_the_names_of_its_table_and_columns() {
        let cases: &[(&str, &[&str])] = &[
            (
                "CREATE UNIQUE INDEX a ON \"User\" (email); ALTER TABLE \"User\" RENAME COLUMN email TO new_email;",
                &["email"],
            ),
            (
                "CREATE UNIQUE INDEX a ON \"new_User\" (team); DROP TABLE \"User\"; ALTER TABLE \"new_User\" RENAME TO \"User\";",
                &["team"],
            ),
            (
                "CREATE UNIQUE INDEX a ON \"User\" (team); ALTER INDEX a RENAME TO b; DROP INDEX a;",
                &["team"],
            ),
            (
                "CREATE UNIQUE INDEX a ON \"User\" (team); ALTER INDEX a RENAME TO b; DROP INDEX b;",
                &[],
            ),
            (
                "CREATE UNIQUE INDEX a ON \"User\" (team); DROP TABLE \"User\";",
                &[],
            ),
            (
                "CREATE TABLE \"User\" (team text UNIQUE); ALTER TABLE \"User\" DROP CONSTRAINT \"User_team_key\";",
                &[],
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(uniques(source).concat(), *expected, "{source}");
        }
    }

    #[test]
    fn a_name_in_another_schema_or_table_is_another_constraint() {
        let index = "CREATE UNIQUE INDEX a ON app.\"User\" (team);";
        assert!(uniques("CREATE UNIQUE INDEX a ON archive.\"User\" (team);").is_empty());
        for other in [
            "DROP INDEX archive.a;",
            "ALTER TABLE \"Other\" DROP CONSTRAINT a;",
            "CREATE UNIQUE INDEX a ON other (team); DROP INDEX a;",
        ] {
            assert_eq!(uniques(&format!("{index}{other}")), [["team"]], "{other}");
        }
        assert!(uniques(&format!("{index} DROP INDEX a;")).is_empty());
    }

    #[test]
    fn a_revert_script_is_known_by_its_name() {
        for name in ["down.sql", "0001_users.down.sql", "002_DOWN.sql"] {
            assert!(is_revert_script(name), "{name}");
        }
        for name in ["migration.sql", "0001_up.sql", "0002_countdown.sql"] {
            assert!(!is_revert_script(name), "{name}");
        }
    }
}
