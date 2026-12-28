//! The `unique-constraint-removed` weakening signal.
//!
//! The scan compares the unique constraints of the changed Prisma and Drizzle
//! schema files between the merge base and the head. It reports a constraint
//! that is gone while the model still has all of its fields. It gives no
//! signal when the head still enforces the rule in another way:
//!
//! - a unique constraint on fewer of the same fields, which is more strict;
//! - a partial unique constraint on the same fields;
//! - a unique index in a new SQL migration.
//!
//! A schema cannot express each index, so the scan also reports a unique index
//! that a new SQL migration drops and that no schema file declares. It reads
//! the earlier migrations of the folder only for a migration that drops an
//! index or a constraint.

use std::path::{Path, PathBuf};

use fallow_extract::orm_schema::{
    MigrationOp, OrmSchema, OrmTable, SqlUnique, SqlUniques, migration_folder,
    parse_drizzle_schema, parse_migration_sql, parse_prisma_schema,
};
use fallow_output::{WeakeningKind, WeakeningSignal};

use super::dropped_columns::{BaseSchemas, BaseTable, is_migration_path, is_new_migration};
use super::{BaseSource, DiffRiskInput, FileTexts, extension, read_head, relative_key_path};

/// Whether `rel` is a Prisma schema file.
pub(super) fn is_prisma_schema(rel: &str) -> bool {
    extension(rel) == "prisma"
}

/// The tables of one side of the change, with the changed file of each.
struct Tables<'a>(Vec<(&'a FileTexts, OrmTable)>);

impl<'a> Tables<'a> {
    fn read(files: &'a [FileTexts], text: impl Fn(&FileTexts) -> Option<&str>) -> Self {
        let texts = || files.iter().filter_map(|file| Some((file, text(file)?)));
        let prisma: Vec<(&FileTexts, &str)> = texts()
            .filter(|(file, _)| is_prisma_schema(&file.rel))
            .collect();
        let drizzle: Vec<(&FileTexts, &str)> = texts()
            .filter(|(file, text)| super::is_source_file(&file.rel) && text.contains("drizzle-orm"))
            .collect();
        let prisma_texts: Vec<&str> = prisma.iter().map(|(_, text)| *text).collect();
        let drizzle_texts: Vec<(&Path, &str)> = drizzle
            .iter()
            .map(|(file, text)| (file.abs.as_path(), *text))
            .collect();
        let mut tables = Vec::new();
        let mut add = |sources: &[(&'a FileTexts, &str)], schemas: Vec<OrmSchema>| {
            for ((file, _), schema) in sources.iter().zip(schemas) {
                tables.extend(schema.tables.into_iter().map(|table| (*file, table)));
            }
        };
        if !prisma.is_empty() {
            add(&prisma, parse_prisma_schema(&prisma_texts));
        }
        if !drizzle.is_empty() {
            add(&drizzle, parse_drizzle_schema(&drizzle_texts, false));
        }
        Self(tables)
    }

    /// The declaration of a model, first in the file `near`. A project can
    /// declare a model one time for each database dialect.
    fn model(&self, near: &FileTexts, model: &str) -> Option<&(&'a FileTexts, OrmTable)> {
        let named = || {
            self.0.iter().filter(|(file, table)| {
                table.model == model && extension(&file.rel) == extension(&near.rel)
            })
        };
        named()
            .find(|(file, _)| file.rel == near.rel)
            .or_else(|| named().next())
    }
}

/// The removed unique constraints of the change: first those of the schema
/// files, then those that only a migration defines.
pub(super) fn removed_uniques(
    input: &DiffRiskInput<'_>,
    source: &mut BaseSource,
    files: &[FileTexts],
) -> Vec<WeakeningSignal> {
    let folders = MigrationFolder::read(input.root, files, |file| is_new_migration(input, file));
    let base = Tables::read(files, |file| file.base.as_deref());
    let head = Tables::read(files, |file| file.head.as_deref());
    let mut signals = removed_from_schema(&base, &head, &folders);
    if folders.iter().any(|folder| !folder.lost.is_empty()) {
        let mut schemas = BaseSchemas::list(source);
        for folder in folders.iter().filter(|folder| !folder.lost.is_empty()) {
            let wanted = folder
                .lost
                .iter()
                .map(|lost| lost.unique.table.name.text.to_ascii_lowercase())
                .collect();
            let tables = schemas.tables_for(source, &folder.dir, wanted);
            removed_from_migrations(folder, &tables, files, &head, &mut signals);
        }
    }
    signals.into_iter().map(|removed| removed.signal).collect()
}

/// A removed constraint with its signal.
struct Removed {
    model: String,
    fields: Vec<String>,
    signal: WeakeningSignal,
}

fn push(signals: &mut Vec<Removed>, removed: Removed) {
    let is_same = |other: &Removed| {
        other.model == removed.model
            && other.fields.len() == removed.fields.len()
            && other
                .fields
                .iter()
                .all(|field| removed.fields.contains(field))
    };
    if !signals.iter().any(is_same) {
        signals.push(removed);
    }
}

fn removed_from_schema(
    base: &Tables<'_>,
    head: &Tables<'_>,
    folders: &[MigrationFolder<'_>],
) -> Vec<Removed> {
    let mut signals = Vec::new();
    for (file, table) in &base.0 {
        let Some((head_file, head_table)) = head.model(file, &table.model) else {
            continue;
        };
        for unique in &table.uniques {
            if !is_removed(&unique.fields, head_table)
                || folders
                    .iter()
                    .any(|folder| folder.replaces(head_table, &unique.fields))
            {
                continue;
            }
            push(
                &mut signals,
                Removed {
                    model: table.model.clone(),
                    fields: unique.fields.clone(),
                    signal: WeakeningSignal {
                        kind: WeakeningKind::UniqueConstraintRemoved,
                        file: head_file.rel.clone(),
                        evidence: evidence(&unique.fields, table, head_table),
                    },
                },
            );
        }
    }
    signals
}

/// The constraints that a migration of `folder` drops, while the base schema
/// or the head schema does not have them. `tables` has the base declarations.
fn removed_from_migrations(
    folder: &MigrationFolder<'_>,
    tables: &[BaseTable],
    files: &[FileTexts],
    head: &Tables<'_>,
    signals: &mut Vec<Removed>,
) {
    for lost in &folder.lost {
        for declared in tables {
            let changed = files.iter().find(|file| file.abs == declared.path);
            let table = match changed {
                Some(file) => match head.model(file, &declared.table.model) {
                    Some((_, table)) => table,
                    None => continue,
                },
                None => &declared.table,
            };
            let Some(unique) = lost.unique.on(table) else {
                continue;
            };
            if !is_removed(&unique.fields, table) || covers(&folder.after, table, &unique.fields) {
                continue;
            }
            push(
                signals,
                Removed {
                    model: table.model.clone(),
                    signal: WeakeningSignal {
                        kind: WeakeningKind::UniqueConstraintRemoved,
                        file: lost.file.rel.clone(),
                        evidence: evidence(&unique.fields, table, table),
                    },
                    fields: unique.fields,
                },
            );
        }
    }
}

/// Whether the head model has every field of the constraint, and no unique
/// constraint that is at least as strict.
fn is_removed(fields: &[String], head: &OrmTable) -> bool {
    fields
        .iter()
        .all(|field| head.columns.iter().any(|column| column.field == *field))
        && !head
            .uniques
            .iter()
            .any(|unique| unique.fields.iter().all(|field| fields.contains(field)))
}

fn evidence(fields: &[String], base: &OrmTable, head: &OrmTable) -> String {
    let constraint = format!("unique constraint on {}({})", base.model, fields.join(", "));
    let wider = head.uniques.iter().find(|unique| {
        fields.iter().all(|field| unique.fields.contains(field))
            && !base.uniques.iter().any(|old| old.fields == unique.fields)
    });
    match wider {
        Some(wider) => format!("{constraint} replaced by ({})", wider.fields.join(", ")),
        None => format!("{constraint} removed"),
    }
}

/// A constraint that a new migration drops.
struct Lost<'a> {
    file: &'a FileTexts,
    unique: SqlUnique,
}

/// The new migrations of one folder, and the unique indexes around them.
struct MigrationFolder<'a> {
    dir: PathBuf,
    files: Vec<&'a FileTexts>,
    /// The constraints that the new migrations add and keep.
    added: SqlUniques,
    /// The constraints that the new migrations drop.
    lost: Vec<Lost<'a>>,
    /// The constraints after all migrations. Empty when no new migration
    /// drops a constraint.
    after: SqlUniques,
}

impl<'a> MigrationFolder<'a> {
    /// The folders with a new migration, after all migrations.
    fn read(root: &Path, files: &'a [FileTexts], is_new: impl Fn(&FileTexts) -> bool) -> Vec<Self> {
        let mut folders: Vec<Self> = Vec::new();
        for file in files {
            if is_migration_path(&file.rel) && is_new(file) {
                Self::add(&mut folders, file);
            }
        }
        for folder in &mut folders {
            folder.apply(root, files);
        }
        folders
    }

    fn add(folders: &mut Vec<Self>, file: &'a FileTexts) {
        let (Some(_), Some(dir)) = (&file.head, migration_folder(&file.abs)) else {
            return;
        };
        match folders.iter_mut().find(|folder| folder.dir == dir) {
            Some(folder) => folder.files.push(file),
            None => folders.push(Self {
                dir: dir.to_path_buf(),
                files: vec![file],
                added: SqlUniques::default(),
                lost: Vec::new(),
                after: SqlUniques::default(),
            }),
        }
    }

    /// Apply the new migrations. The migrations before them are read only
    /// when a new one drops an index or a constraint.
    fn apply(&mut self, root: &Path, changed: &[FileTexts]) {
        let statements: Vec<(&FileTexts, MigrationOp)> = self
            .files
            .iter()
            .flat_map(|&file| {
                parse_migration_sql(file.head.as_deref().unwrap_or_default())
                    .into_iter()
                    .map(move |statement| (file, statement.op))
            })
            .collect();
        if statements
            .iter()
            .any(|(_, op)| matches!(op, MigrationOp::DropConstraint { .. }))
        {
            self.after = self.before(root, changed);
        }
        for (file, op) in statements {
            self.added.apply(op.clone());
            let lost = self.after.apply(op);
            self.lost
                .extend(lost.into_iter().map(|unique| Lost { file, unique }));
        }
    }

    /// The constraints of the merge base.
    fn before(&self, root: &Path, changed: &[FileTexts]) -> SqlUniques {
        let mut paths = migration_files(&self.dir);
        // A migration that the change deletes is not on the disk.
        paths.extend(
            changed
                .iter()
                .filter(|file| {
                    file.head.is_none() && migration_folder(&file.abs) == Some(self.dir.as_path())
                })
                .map(|file| file.abs.clone()),
        );
        paths.retain(|path| {
            is_migration_path(&relative_key_path(path, root))
                && !self.files.iter().any(|new| new.abs == *path)
        });
        paths.sort_unstable();
        let mut uniques = SqlUniques::default();
        for path in paths {
            let text = match changed.iter().find(|file| file.abs == path) {
                Some(file) => file.base.clone(),
                None => read_head(root, &path).ok().flatten(),
            };
            for statement in parse_migration_sql(&text.unwrap_or_default()) {
                uniques.apply(statement.op);
            }
        }
        uniques
    }

    /// Whether the new migrations keep the rule that `fields` of `table` are
    /// unique: with a new constraint, or with an earlier one that stays when
    /// they drop the constraint on these fields.
    fn replaces(&self, table: &OrmTable, fields: &[String]) -> bool {
        covers(&self.added, table, fields)
            || (covers(&self.after, table, fields)
                && self.lost.iter().any(|lost| {
                    lost.unique.on(table).is_some_and(|unique| {
                        unique.fields.iter().all(|field| fields.contains(field))
                    })
                }))
    }
}

/// Whether a constraint covers only `fields` of the table.
fn covers(uniques: &SqlUniques, table: &OrmTable, fields: &[String]) -> bool {
    uniques
        .of(table)
        .any(|unique| unique.fields.iter().all(|field| fields.contains(field)))
}

/// The migrations of a folder: `0001_name.sql`, and `migration.sql` in the
/// folder of one migration.
fn migration_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if entry.file_type().ok()?.is_dir() {
                return Some(path.join("migration.sql"));
            }
            (path.extension()? == "sql").then_some(path)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(rel: &str, base: Option<&str>, head: Option<&str>) -> FileTexts {
        FileTexts {
            rel: rel.to_owned(),
            abs: Path::new("/app").join(rel),
            base: base.map(str::to_owned),
            head: head.map(str::to_owned),
        }
    }

    fn model(attributes: &str) -> String {
        format!(
            "model Subscription {{\n  id Int @id\n  userId String\n  planId String\n  region String\n{attributes}\n}}\n"
        )
    }

    /// The evidence for a schema whose attributes change from `base` to
    /// `head`.
    fn prisma(base: &str, head: &str) -> Vec<String> {
        let file = changed(
            "prisma/schema.prisma",
            Some(&model(base)),
            Some(&model(head)),
        );
        evidence_of(&[file])
    }

    fn evidence_of(files: &[FileTexts]) -> Vec<String> {
        signals_of(files)
            .into_iter()
            .map(|signal| signal.evidence)
            .collect()
    }

    fn signals_of(files: &[FileTexts]) -> Vec<WeakeningSignal> {
        let folders = MigrationFolder::read(Path::new("/app"), files, |file| file.base.is_none());
        let base = Tables::read(files, |file| file.base.as_deref());
        let head = Tables::read(files, |file| file.head.as_deref());
        removed_from_schema(&base, &head, &folders)
            .into_iter()
            .map(|removed| removed.signal)
            .collect()
    }

    const PAIR: &str = "  @@unique([userId, planId])";

    #[test]
    fn a_removed_or_wider_constraint_is_a_signal() {
        assert_eq!(
            prisma(PAIR, ""),
            ["unique constraint on Subscription(userId, planId) removed"]
        );
        assert_eq!(
            prisma(PAIR, "  @@unique([userId, planId, region])"),
            [
                "unique constraint on Subscription(userId, planId) replaced by (userId, planId, region)"
            ]
        );
    }

    #[test]
    fn a_constraint_that_is_as_strict_is_not_a_signal() {
        for head in [
            PAIR,
            "  @@unique([planId, userId])",
            "  @@unique([userId])",
            "  @@id([userId, planId])",
        ] {
            assert!(prisma(PAIR, head).is_empty(), "{head}");
        }
    }

    #[test]
    fn a_removed_model_or_field_is_not_a_signal() {
        let base = model(PAIR);
        for head in [
            "model Other {\n  id Int @id\n}\n",
            "model Subscription {\n  id Int @id\n  userId String\n}\n",
        ] {
            let file = changed("schema.prisma", Some(&base), Some(head));
            assert!(evidence_of(&[file]).is_empty(), "{head}");
        }
        assert!(evidence_of(&[changed("schema.prisma", Some(&base), None)]).is_empty());
    }

    #[test]
    fn a_model_can_move_to_another_schema_file() {
        let files = [
            changed("prisma/a.prisma", Some(&model(PAIR)), Some("")),
            changed("prisma/b.prisma", None, Some(&model(""))),
        ];
        let signals = signals_of(&files);
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0].file, "prisma/b.prisma");
    }

    #[test]
    fn a_unique_index_in_an_added_migration_keeps_the_rule() {
        let schema = || changed("prisma/schema.prisma", Some(&model(PAIR)), Some(&model("")));
        let migration = |sql: &str| changed("prisma/migrations/1_a/migration.sql", None, Some(sql));
        let partial = "CREATE UNIQUE INDEX active ON \"Subscription\" (\"userId\", \"planId\") WHERE \"deletedAt\" IS NULL;";
        assert!(evidence_of(&[schema(), migration(partial)]).is_empty());
        let wider =
            "CREATE UNIQUE INDEX a ON \"Subscription\" (\"userId\", \"planId\", \"region\");";
        assert_eq!(evidence_of(&[schema(), migration(wider)]).len(), 1);
        let dropped = format!("{partial} DROP INDEX active;");
        assert_eq!(evidence_of(&[schema(), migration(&dropped)]).len(), 1);
    }

    #[test]
    fn a_drizzle_constraint_is_compared() {
        let table = |constraint: &str| {
            format!(
                "import {{ pgTable, text, unique }} from \"drizzle-orm/pg-core\";\nexport const members = pgTable(\"members\", {{ teamId: text(\"team_id\"), userId: text(\"user_id\") }}, (t) => [{constraint}]);\n"
            )
        };
        let base = table("unique().on(t.teamId, t.userId)");
        let evidence =
            |head: &str| evidence_of(&[changed("src/schema.ts", Some(&base), Some(&table(head)))]);
        assert_eq!(
            evidence(""),
            ["unique constraint on members(teamId, userId) removed"]
        );
        for kept in [
            "uniqueIndex().on(t.teamId, t.userId).where(sql`true`)",
            "uniqueIndex().using(\"btree\", t.teamId, t.userId)",
        ] {
            assert!(evidence(kept).is_empty(), "{kept}");
        }
    }
}
