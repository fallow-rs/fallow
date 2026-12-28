//! Report creates that check for an existing row that no unique constraint
//! enforces (issue #7817).
//!
//! The parse collects each create that depends on a read of the same table.
//! This detector compares those creates with the schema. It looks for schema
//! files only when a file has such a create, and it reads the SQL migrations
//! only when the schema leaves a candidate.

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, Severity, source_walk_builder};
use fallow_extract::orm_schema::{
    OrmSchema, OrmTable, OrmUnique, SqlUniques, is_revert_script, migration_folder,
    parse_drizzle_schema, parse_migration_sql, parse_prisma_schema,
};
use fallow_types::extract::{CheckedCreate, OrmClient};
use fallow_types::output_dead_code::MissingUniqueConstraintFinding;
use fallow_types::results::MissingUniqueConstraint;
use rustc_hash::FxHashMap;

use crate::discover::FileId;
use crate::discover::project_read::read_project_file;
use crate::suppress::Rule;
use crate::test_side::TestSideMatcher;

use super::DeadCodeDetectorInput;

/// Run the `missing-unique-constraint` detector.
pub(super) fn run_missing_unique_constraint_detector(
    input: DeadCodeDetectorInput<'_>,
) -> Vec<MissingUniqueConstraintFinding> {
    if !input.config.reads_checked_creates() {
        return Vec::new();
    }
    let creates = checked_creates(input);
    if creates.is_empty() {
        return Vec::new();
    }
    let files = SchemaFiles::find(&input.config.root);
    let tables = Tables::read(input, &creates, &files);
    let mut open: Vec<Candidate<'_>> = creates
        .into_iter()
        .filter_map(|(file, path, create)| {
            let tables = tables.nearest(path, create);
            let is_open = !tables.is_empty()
                && !tables.iter().any(|(_, table)| {
                    table
                        .uniques
                        .iter()
                        .any(|unique| prevents_repeat(unique, table, create))
                });
            is_open.then_some(Candidate {
                file,
                path,
                create,
                tables,
            })
        })
        .collect();
    if open.is_empty() {
        return Vec::new();
    }
    let indexes = MigrationIndexes::read(&input.config.root, &files.migrations);
    open.retain(|candidate| {
        !input.suppressions.is_suppressed(
            candidate.file,
            candidate.create.line,
            Rule::MissingUniqueConstraint,
        ) && !indexes.cover(candidate, &tables)
    });

    let mut findings: Vec<MissingUniqueConstraintFinding> = open
        .into_iter()
        .filter_map(
            |Candidate {
                 path,
                 create,
                 tables,
                 ..
             }| {
                let (schema_path, table) = tables.first()?;
                Some(MissingUniqueConstraintFinding::with_actions(
                    MissingUniqueConstraint {
                        path: path.to_path_buf(),
                        line: create.line,
                        col: create.col,
                        check_line: create.check_line,
                        model: table.model.clone(),
                        table: table.name.clone(),
                        fields: create.fields.clone(),
                        null_fields: create.null_fields.clone(),
                        schema_path: schema_path.clone(),
                        schema_line: table.line,
                    },
                ))
            },
        )
        .collect();
    fallow_types::sort_rows(&mut findings, |a, b| {
        let key =
            |finding: &'_ MissingUniqueConstraintFinding| (finding.create.line, finding.create.col);
        a.create
            .path
            .cmp(&b.create.path)
            .then_with(|| key(a).cmp(&key(b)))
            .then_with(|| a.create.fields.cmp(&b.create.fields))
    });
    findings
}

/// A declaration of a table with its file.
type Declaration = (PathBuf, OrmTable);

/// A checked create that no constraint of its schema covers.
struct Candidate<'a> {
    file: FileId,
    path: &'a Path,
    create: &'a CheckedCreate,
    /// The declarations of the table that the create writes to.
    tables: Vec<&'a Declaration>,
}

/// The checked creates in files where the rule is on. A test or a seed does
/// not run twice at the same time.
fn checked_creates(input: DeadCodeDetectorInput<'_>) -> Vec<(FileId, &Path, &CheckedCreate)> {
    let mut matcher = None;
    let mut found = Vec::new();
    for module in input.modules {
        let Some(creates) = module.checked_creates.as_deref() else {
            continue;
        };
        let Some(node) = input.graph.module(module.file_id) else {
            continue;
        };
        let matcher = matcher
            .get_or_insert_with(|| TestSideMatcher::with_support_reach(input.config, input.graph));
        if matcher.is_test_side(node)
            || matcher.is_test_side_path(node)
            || is_seed(&input.config.root, &node.path)
            || !is_enabled_for_path(input.config, &node.path)
        {
            continue;
        }
        found.extend(
            creates
                .iter()
                .map(|create| (module.file_id, node.path.as_path(), create)),
        );
    }
    found
}

fn is_enabled_for_path(config: &ResolvedConfig, path: &Path) -> bool {
    config
        .resolve_rules_for_path(path)
        .missing_unique_constraints
        != Severity::Off
}

/// Whether a file fills a database with start data: `prisma/seed.ts` or
/// `scripts/seeder/users.ts`.
fn is_seed(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .any(|component| {
            let name = component.as_os_str().to_string_lossy();
            name.split(['.', '-', '_'])
                .any(|word| matches!(word, "seed" | "seeds" | "seeder" | "seeders"))
        })
}

/// The Prisma schemas and the SQL files of the project, in path order.
#[derive(Default)]
struct SchemaFiles {
    prisma: Vec<PathBuf>,
    migrations: Vec<PathBuf>,
}

impl SchemaFiles {
    fn find(root: &Path) -> Self {
        let mut files = Self::default();
        let walk = source_walk_builder(root, |entry| {
            let name = entry.file_name().to_string_lossy();
            entry.depth() == 0 || !(name.starts_with('.') || name == "node_modules")
        });
        for entry in walk.build().flatten() {
            if entry.file_type().is_none_or(|kind| kind.is_dir()) {
                continue;
            }
            let path = entry.into_path();
            match path.extension().and_then(|extension| extension.to_str()) {
                Some("prisma") => files.prisma.push(path),
                Some("sql") => files.migrations.push(path),
                _ => {}
            }
        }
        files.prisma.sort_unstable();
        files.migrations.sort_unstable();
        files
    }
}

/// The tables of the project, by the name that a database call uses.
#[derive(Default)]
struct Tables {
    prisma: FxHashMap<String, Vec<Declaration>>,
    drizzle: FxHashMap<String, Vec<Declaration>>,
}

impl Tables {
    fn read(
        input: DeadCodeDetectorInput<'_>,
        creates: &[(FileId, &Path, &CheckedCreate)],
        files: &SchemaFiles,
    ) -> Self {
        let uses = |client: OrmClient| creates.iter().any(|(_, _, create)| create.client == client);
        let root = &input.config.root;
        let mut tables = Self::default();
        if uses(OrmClient::Prisma) {
            let sources = read_files(root, files.prisma.iter().map(PathBuf::as_path));
            let texts: Vec<&str> = sources.iter().map(|(_, text)| text.as_str()).collect();
            let schemas = parse_prisma_schema(&texts);
            tables.prisma = by_name(&sources, schemas, client_property);
        }
        if uses(OrmClient::Drizzle) {
            let mut paths: Vec<&Path> = input
                .modules
                .iter()
                .filter(|module| {
                    module
                        .imports
                        .iter()
                        .any(|import| import.source.starts_with("drizzle-orm"))
                })
                .filter_map(|module| Some(input.graph.module(module.file_id)?.path.as_path()))
                .collect();
            paths.sort_unstable();
            let sources = read_files(root, paths.into_iter());
            let texts: Vec<(&Path, &str)> = sources
                .iter()
                .map(|(path, text)| (path.as_path(), text.as_str()))
                .collect();
            let schemas = parse_drizzle_schema(&texts, false);
            tables.drizzle = by_name(&sources, schemas, str::to_owned);
        }
        tables
    }

    /// The declarations nearest to `path` that have every compared field. Two
    /// packages can have a table with the same name.
    fn nearest(&self, path: &Path, create: &CheckedCreate) -> Vec<&Declaration> {
        let tables = match create.client {
            OrmClient::Prisma => &self.prisma,
            OrmClient::Drizzle => &self.drizzle,
        };
        let mut nearest = Vec::new();
        let mut shared = 0;
        for declaration in tables.get(&create.model).map_or(&[][..], Vec::as_slice) {
            let (file, table) = declaration;
            let has_field =
                |field: &String| table.columns.iter().any(|column| column.field == *field);
            if !create.fields.iter().all(has_field) {
                continue;
            }
            let folders = shared_folders(path, file);
            if folders > shared {
                nearest.clear();
                shared = folders;
            }
            if folders == shared {
                nearest.push(declaration);
            }
        }
        nearest
    }
}

/// The count of the folders that hold both files.
fn shared_folders(left: &Path, right: &Path) -> usize {
    left.components()
        .zip(right.components())
        .take_while(|(left, right)| left == right)
        .count()
}

fn read_files<'p>(root: &Path, paths: impl Iterator<Item = &'p Path>) -> Vec<(PathBuf, String)> {
    paths
        .filter_map(|path| Some((path.to_path_buf(), read_project_file(root, path)?)))
        .collect()
}

fn by_name(
    sources: &[(PathBuf, String)],
    schemas: Vec<OrmSchema>,
    name: impl Fn(&str) -> String,
) -> FxHashMap<String, Vec<Declaration>> {
    let mut tables: FxHashMap<String, Vec<Declaration>> = FxHashMap::default();
    for ((path, _), schema) in sources.iter().zip(schemas) {
        for table in schema.tables {
            tables
                .entry(name(&table.model))
                .or_default()
                .push((path.clone(), table));
        }
    }
    tables
}

/// The property of the Prisma client for a model: `userRole` for `UserRole`.
fn client_property(model: &str) -> String {
    let mut characters = model.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(characters).collect()
    })
}

/// Whether a constraint stops the second of two equal creates. Every field of
/// the constraint then has the same value in both: the read compares it, a
/// repeat of the request writes the same value, or the database writes the
/// default. A constraint does not compare `NULL`, unless it says so.
fn prevents_repeat(unique: &OrmUnique, table: &OrmTable, create: &CheckedCreate) -> bool {
    unique.fields.iter().all(|field| {
        if create.fields.contains(field) {
            return true;
        }
        if create.null_fields.contains(field) {
            return unique.nulls_equal;
        }
        let written = create
            .other_fields
            .iter()
            .find(|written| written.name == *field);
        written.map_or_else(
            || {
                table
                    .columns
                    .iter()
                    .any(|column| column.field == *field && column.fixed_default)
            },
            |written| written.is_repeated,
        )
    })
}

/// The unique indexes and constraints that the SQL migrations leave, by the
/// folder of the migrations. Each folder is for one database.
struct MigrationIndexes(Vec<(PathBuf, SqlUniques)>);

impl MigrationIndexes {
    fn read(root: &Path, migrations: &[PathBuf]) -> Self {
        let mut folders: Vec<(PathBuf, SqlUniques)> = Vec::new();
        for path in migrations {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let Some(folder) = migration_folder(path).filter(|_| !is_revert_script(&name)) else {
                continue;
            };
            let Some(source) = read_project_file(root, path) else {
                continue;
            };
            let index = folders
                .iter()
                .position(|(known, _)| known == folder)
                .unwrap_or_else(|| {
                    folders.push((folder.to_path_buf(), SqlUniques::default()));
                    folders.len() - 1
                });
            for statement in parse_migration_sql(&source) {
                folders[index].1.apply(statement.op);
            }
        }
        Self(folders)
    }

    /// Whether an index stops the second of two equal creates. The folder of
    /// the index must belong to a schema that the create uses.
    fn cover(&self, candidate: &Candidate<'_>, tables: &Tables) -> bool {
        let create = candidate.create;
        self.0.iter().any(|(folder, indexes)| {
            candidate.tables.iter().any(|(path, table)| {
                indexes
                    .of(table)
                    .any(|unique| prevents_repeat(&unique, table, create))
                    && tables
                        .nearest(folder, create)
                        .iter()
                        .any(|(near, _)| near == path)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_file_is_known_by_its_name() {
        let is_seed = |path: &str| is_seed(Path::new("/app"), &Path::new("/app").join(path));
        for path in [
            "prisma/seed.ts",
            "scripts/seeder/users.ts",
            "seed-data.ts",
            "src/users.seed.ts",
        ] {
            assert!(is_seed(path), "{path}");
        }
        for path in ["src/seedling.ts", "src/users.ts"] {
            assert!(!is_seed(path), "{path}");
        }
    }
}
