//! The `dropped-mapped-column` rule.
//!
//! The rule reads the SQL migrations that the change adds, and applies them in
//! path order to the Prisma or Drizzle schema of the merge base. A table or a
//! column that the base schema maps, and that is gone after the last
//! migration, is a finding: an app version that still runs the base schema
//! selects it.
//!
//! The comparison uses the end state. A column that a migration drops and adds
//! again, a SQLite table that a migration copies to a new table, and a column
//! that the change itself added give no finding.
//!
//! The rule starts a git process only when an added migration drops or renames
//! something.

use std::path::{Path, PathBuf};

use fallow_extract::orm_schema::{
    DrizzleCasing, MigrationOp, MigrationStatement, OrmColumn, OrmTable, SqlName, SqlTable,
    is_revert_script, migration_folder, parse_drizzle_schema, parse_migration_sql,
    parse_prisma_schema, read_drizzle_casing,
};
use fallow_output::{DiffRiskLocation, DiffRiskRule};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    BaseRead, BaseSource, DiffRiskInput, FileTexts, RawFinding, Severity, extension, rel_path,
};

/// Directory name parts of a migration folder: `migrations`, `migration`, and
/// the default `out` folder of Drizzle.
const MIGRATION_DIRS: &[&str] = &["migration", "drizzle"];

/// Whether `rel` is a SQL migration that Prisma or Drizzle can own.
///
/// A revert script (`down.sql`, `0001_name.down.sql`) does not run in a
/// deploy. Prisma and Drizzle have no ClickHouse driver, so a `clickhouse`
/// folder belongs to another database.
pub(super) fn is_migration_path(rel: &str) -> bool {
    let Some((dirs, name)) = rel.rsplit_once('/') else {
        return false;
    };
    let dirs = dirs.to_ascii_lowercase();
    extension(rel).eq_ignore_ascii_case("sql")
        && !is_revert_script(name)
        && !dirs.split('/').any(|dir| dir.contains("clickhouse"))
        && dirs
            .split('/')
            .any(|dir| MIGRATION_DIRS.iter().any(|part| dir.contains(part)))
}

/// Whether `rel` has the file name of a Prisma migration. Prisma keeps a
/// checksum of each migration that it applied.
pub(super) fn is_prisma_migration(rel: &str) -> bool {
    rel.ends_with("/migration.sql")
}

/// One added migration.
struct Migration<'a> {
    file: &'a FileTexts,
    statements: Vec<MigrationStatement>,
    /// Whether the rule reports on this file. A migration that the rule does
    /// not report on still changes the database for the next migration.
    reports: bool,
}

/// The migrations of one folder that the change adds, in path order.
struct Migrations<'a> {
    /// The folder that holds every migration of one database.
    dir: PathBuf,
    files: Vec<Migration<'a>>,
}

impl Migrations<'_> {
    /// The lower-case names of the tables that a migration removes, or
    /// removes a column from.
    fn removed_tables(&self) -> FxHashSet<String> {
        self.files
            .iter()
            .flat_map(|migration| &migration.statements)
            .filter_map(|statement| removed_table(&statement.op))
            .map(|table| table.name.text.to_ascii_lowercase())
            .collect()
    }
}

pub(super) fn detect_dropped_columns(
    input: &DiffRiskInput<'_>,
    source: &mut BaseSource,
    files: &[FileTexts],
    raw: &mut Vec<RawFinding>,
) {
    let groups = added_migrations(input, files);
    if groups.is_empty() {
        return;
    }
    let mut schemas = BaseSchemas::list(source);
    if schemas.paths.is_empty() {
        return;
    }
    for group in &groups {
        let tables =
            BaseTables::new(schemas.tables_for(source, &group.dir, group.removed_tables()));
        if !tables.is_empty() {
            report(input.root, source, group, &tables, raw);
        }
    }
}

/// The added migrations, by folder. A folder without a removal in a file that
/// the rule reports on is not in the result.
fn added_migrations<'a>(input: &DiffRiskInput<'_>, files: &'a [FileTexts]) -> Vec<Migrations<'a>> {
    let mut groups: Vec<Migrations<'a>> = Vec::new();
    for file in files {
        if !is_migration_path(&file.rel) || !is_new_migration(input, file) {
            continue;
        }
        let (Some(_), Some(dir)) = (&file.head, migration_folder(&file.abs)) else {
            continue;
        };
        let migration = Migration {
            file,
            statements: Vec::new(),
            reports: input.rules.for_path(&file.abs).dropped_mapped_column != Severity::Off
                && is_in_supplied_diff(input, file),
        };
        match groups.iter_mut().find(|group| group.dir == dir) {
            Some(group) => group.files.push(migration),
            None => groups.push(Migrations {
                dir: dir.to_path_buf(),
                files: vec![migration],
            }),
        }
    }
    groups.retain(|group| group.files.iter().any(|migration| migration.reports));
    for migration in groups.iter_mut().flat_map(|group| &mut group.files) {
        migration.statements = parse_migration_sql(migration.file.head.as_deref().unwrap_or(""));
    }
    groups.retain(|group| {
        group.files.iter().any(|migration| {
            migration.reports
                && migration
                    .statements
                    .iter()
                    .any(|statement| removed_table(&statement.op).is_some())
        })
    });
    groups
}

/// Whether the change adds the migration. A script that moves into a
/// migration folder is new there. A migration that moves is not new.
pub(super) fn is_new_migration(input: &DiffRiskInput<'_>, file: &FileTexts) -> bool {
    file.base.is_none()
        || input
            .renames
            .iter()
            .find(|rename| rename.to == file.abs)
            .is_some_and(|rename| !is_migration_path(&rel_path(&rename.from, input.root)))
}

/// Whether the diff that the user supplies, if any, has the file.
fn is_in_supplied_diff(input: &DiffRiskInput<'_>, file: &FileTexts) -> bool {
    input.supplied_diff.is_none_or(|diff| {
        diff.key_for(&file.abs, input.root)
            .is_some_and(|key| diff.changes_path(&key))
    })
}

/// The table that an operation removes, or removes a column from.
fn removed_table(op: &MigrationOp) -> Option<&SqlTable> {
    match op {
        MigrationOp::DropTable { table }
        | MigrationOp::DropColumn { table, .. }
        | MigrationOp::RenameColumn { table, .. }
        | MigrationOp::RenameTable { from: table, .. } => Some(table),
        MigrationOp::CreateTable { .. }
        | MigrationOp::CreateView { .. }
        | MigrationOp::AddColumn { .. }
        | MigrationOp::AddUnique { .. }
        | MigrationOp::DropConstraint { .. }
        | MigrationOp::RenameConstraint { .. } => None,
    }
}

/// A database schema and a table name, in the form that [`Names`] gives. The
/// default database schema is `None`.
type TableKey = (Option<String>, String);

/// How the database compares names.
#[derive(Clone, Copy)]
struct Names {
    /// PostgreSQL keeps the case of a quoted name and folds another name to
    /// lower case. The other databases ignore the case.
    case_sensitive: bool,
}

/// The database schemas that a name without one resolves to, in PostgreSQL,
/// SQL Server and SQLite.
const DEFAULT_SCHEMAS: &[&str] = &["public", "dbo", "main"];

impl Names {
    fn declared(self, name: &str) -> String {
        if self.case_sensitive {
            name.to_owned()
        } else {
            name.to_ascii_lowercase()
        }
    }

    fn written(self, name: &SqlName) -> String {
        if self.case_sensitive && name.quoted {
            name.text.clone()
        } else {
            name.text.to_ascii_lowercase()
        }
    }

    fn declared_table(self, table: &OrmTable) -> TableKey {
        let schema = table.schema.as_deref().map(|schema| self.declared(schema));
        (other_schema(schema), self.declared(&table.name))
    }

    fn written_table(self, table: &SqlTable) -> TableKey {
        let schema = table.schema.as_ref().map(|schema| self.written(schema));
        (other_schema(schema), self.written(&table.name))
    }
}

/// The database schema, or `None` for a default one.
fn other_schema(schema: Option<String>) -> Option<String> {
    schema.filter(|schema| !DEFAULT_SCHEMAS.contains(&schema.as_str()))
}

/// The name of a table for the reader, with a database schema that is not the
/// default one.
fn table_label(table: &OrmTable) -> String {
    match other_schema(table.schema.clone()) {
        Some(schema) => format!("{schema}.{}", table.name),
        None => table.name.clone(),
    }
}

/// A mapped table of the base schema.
pub(super) struct BaseTable {
    pub(super) table: OrmTable,
    /// Absolute path of the schema file.
    pub(super) path: PathBuf,
}

/// The mapped tables that the migrations can remove.
struct BaseTables {
    names: Names,
    /// The declarations of each table. A project with one schema file for
    /// each database dialect declares a table more than once.
    declared: FxHashMap<TableKey, Vec<BaseTable>>,
}

impl BaseTables {
    fn new(tables: Vec<BaseTable>) -> Self {
        let names = Names {
            case_sensitive: tables.iter().all(|table| table.table.case_sensitive),
        };
        let mut declared: FxHashMap<TableKey, Vec<BaseTable>> = FxHashMap::default();
        for table in tables {
            declared
                .entry(names.declared_table(&table.table))
                .or_default()
                .push(table);
        }
        Self { names, declared }
    }

    fn is_empty(&self) -> bool {
        self.declared.is_empty()
    }
}

/// The Prisma and Drizzle schema files of the merge base.
pub(super) struct BaseSchemas {
    paths: Vec<PathBuf>,
    texts: FxHashMap<PathBuf, String>,
}

/// Lines of a schema file, and lines that set the column casing of Drizzle
/// (`casing: 'snake_case'`, `casing: DB_CASING`, `DB_CASING = 'snake_case'`).
/// A file can define its tables only with a function of another project file,
/// such as `createTable(` or `authSchema.table(`.
const SCHEMA_PATTERNS: &[&str] = &[
    "^[[:space:]]*(model|datasource)[[:space:]]+[A-Za-z]",
    "drizzle-orm/[a-z]+-core",
    "[A-Za-z.][tT]able[(][[:space:]]*([\"'`]|$)",
    "[cC][aA][sS][iI][nN][gG].*snake_case",
    "casing:[[:space:]]*[A-Za-z_][A-Za-z0-9_.]*[[:space:]]*[,}]",
];

const SCHEMA_PATHSPECS: &[&str] = &[
    "*.prisma", "*.ts", "*.tsx", "*.mts", "*.cts", "*.js", "*.mjs", "*.cjs",
];

impl BaseSchemas {
    /// Find the schema files with one `git grep` on the base commit.
    pub(super) fn list(source: &BaseSource) -> Self {
        let paths = base_files_with(source, SCHEMA_PATTERNS, FilesWith::Any, SCHEMA_PATHSPECS);
        Self {
            paths,
            texts: FxHashMap::default(),
        }
    }

    /// The base tables that the migrations name.
    ///
    /// The search goes from the migration folder to the repository root, and
    /// the nearest declaration of a table wins. It stops at the first package
    /// that declares a table, so a table of one package is not a table of
    /// another package with its own schema. A Prisma project has one schema,
    /// so only the nearest folder with a Prisma model gives Prisma models.
    ///
    /// `wanted` has the lower-case names of the tables.
    pub(super) fn tables_for(
        &mut self,
        source: &mut BaseSource,
        dir: &Path,
        mut wanted: FxHashSet<String>,
    ) -> Vec<BaseTable> {
        // `drizzle-kit pull` writes a copy of the schema into the migration
        // folder, so another declaration of a table wins from this one.
        let inside: Vec<PathBuf> = self
            .paths
            .iter()
            .filter(|path| !is_prisma(path) && path.starts_with(dir))
            .cloned()
            .collect();
        let copies = self.parse(source, &inside);
        let mut has_tables = !copies.is_empty();
        let mut in_package = true;
        let mut has_prisma = false;
        let mut found: Vec<BaseTable> = Vec::new();
        let mut read: Vec<PathBuf> = Vec::new();
        for folder in dir.ancestors() {
            if wanted.is_empty()
                || !folder.starts_with(&source.git_root)
                || (has_tables && !in_package)
            {
                break;
            }
            let paths: Vec<PathBuf> = self
                .paths
                .iter()
                .filter(|path| path.starts_with(folder) && !inside.contains(path))
                .filter(|path| !(has_prisma && is_prisma(path)))
                .cloned()
                .collect();
            if paths != read {
                let declared = self.parse(source, &paths);
                read = paths;
                has_tables |= !declared.is_empty();
                has_prisma |= declared.iter().any(|table| is_prisma(&table.path));
                take_wanted(&mut wanted, declared, &mut found);
            }
            in_package &= !folder.join("package.json").is_file();
        }
        take_wanted(&mut wanted, copies, &mut found);
        keep_dialect(&mut found, dir);
        found
    }

    fn load(&mut self, source: &mut BaseSource, paths: &[PathBuf]) {
        for path in paths {
            if !self.texts.contains_key(path)
                && let BaseRead::Content(text) = source.read(path)
            {
                self.texts.insert(path.clone(), text);
            }
        }
    }

    /// The `casing` settings of the files at `paths`.
    fn casing(&self, paths: &[PathBuf]) -> DrizzleCasing {
        let mut all = DrizzleCasing::default();
        for (path, text) in paths
            .iter()
            .filter(|path| !is_prisma(path))
            .filter_map(|path| Some((path, self.texts.get(path)?)))
        {
            let casing = read_drizzle_casing(path, text);
            all.snake_case |= casing.snake_case;
            all.constants.extend(casing.constants);
            all.snake_case_names.extend(casing.snake_case_names);
        }
        all
    }

    /// Whether the files at `paths` set `casing: 'snake_case'` for Drizzle.
    /// A constant that holds the value can be in another package.
    fn uses_snake_case(&mut self, source: &mut BaseSource, paths: &[PathBuf]) -> bool {
        let casing = self.casing(paths);
        if casing.snake_case || casing.constants.is_empty() {
            return casing.snake_case;
        }
        let all = self.paths.clone();
        self.load(source, &all);
        let names = self.casing(&all).snake_case_names;
        casing.constants.iter().any(|name| names.contains(name))
    }

    fn parse(&mut self, source: &mut BaseSource, paths: &[PathBuf]) -> Vec<BaseTable> {
        self.load(source, paths);
        let snake_case = self.uses_snake_case(source, paths);
        let (prisma, drizzle): (Vec<&PathBuf>, Vec<&PathBuf>) = paths
            .iter()
            .filter(|path| self.texts.contains_key(*path))
            .partition(|path| is_prisma(path));
        let prisma_texts: Vec<&str> = prisma
            .iter()
            .map(|path| self.texts[*path].as_str())
            .collect();
        let drizzle_texts: Vec<(&Path, &str)> = drizzle
            .iter()
            .map(|path| (path.as_path(), self.texts[*path].as_str()))
            .collect();
        prisma
            .iter()
            .zip(parse_prisma_schema(&prisma_texts))
            .chain(
                drizzle
                    .iter()
                    .zip(parse_drizzle_schema(&drizzle_texts, snake_case)),
            )
            .flat_map(|(path, schema)| {
                schema.tables.into_iter().map(|table| BaseTable {
                    table,
                    path: (*path).clone(),
                })
            })
            .collect()
    }
}

fn is_prisma(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "prisma")
}

/// Move the tables with a wanted name from `declared` to `found`, and remove
/// their names from `wanted`.
fn take_wanted(
    wanted: &mut FxHashSet<String>,
    declared: Vec<BaseTable>,
    found: &mut Vec<BaseTable>,
) {
    let mut taken = FxHashSet::default();
    for table in declared {
        let name = table.table.name.to_ascii_lowercase();
        if wanted.contains(&name) {
            taken.insert(name);
            found.push(table);
        }
    }
    wanted.retain(|name| !taken.contains(name));
}

/// Words that name a database in the path of a schema or a migration folder.
const DIALECTS: &[&str] = &["sqlite", "mysql", "postgres"];

fn dialect(path: &Path) -> Option<&'static str> {
    let path = path.to_string_lossy().to_ascii_lowercase();
    DIALECTS.iter().copied().find(|word| path.contains(word))
}

/// Keep the declarations of the database that the migrations are for. A
/// project can have one schema file and one migration folder for each
/// database, and the column names can differ.
fn keep_dialect(tables: &mut Vec<BaseTable>, folder: &Path) {
    let Some(wanted) = dialect(folder) else {
        return;
    };
    let exact: FxHashSet<String> = tables
        .iter()
        .filter(|table| dialect(&table.path) == Some(wanted))
        .map(|table| table.table.name.to_ascii_lowercase())
        .collect();
    tables.retain(|table| {
        dialect(&table.path) == Some(wanted)
            || !exact.contains(&table.table.name.to_ascii_lowercase())
    });
}

/// How the patterns select a file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FilesWith {
    /// A line matches one of the patterns.
    Any,
    /// Each pattern matches a line.
    All,
}

/// The files of the base commit that `patterns` select, as absolute paths in
/// path order.
fn base_files_with(
    source: &BaseSource,
    patterns: &[&str],
    select: FilesWith,
    pathspecs: &[&str],
) -> Vec<PathBuf> {
    let mut command = crate::changed_files::git_command_in(&source.git_root);
    command.args(["grep", "-l", "-z", "-I", "-E"]);
    if select == FilesWith::All {
        command.arg("--all-match");
    }
    for pattern in patterns {
        command.args(["-e", pattern]);
    }
    command
        .arg(&source.commit)
        .arg("--")
        .args(pathspecs)
        .stderr(std::process::Stdio::null());
    let Ok(output) = command.output() else {
        return Vec::new();
    };
    let prefix = format!("{}:", source.commit);
    let mut paths: Vec<PathBuf> = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter_map(|entry| entry.strip_prefix(prefix.as_str()))
        .map(|rel| source.git_root.join(rel))
        .collect();
    paths.sort();
    paths
}

/// Where the migrations remove a table or a column.
#[derive(Clone)]
struct Removal {
    /// Index in [`Migrations::files`].
    file: usize,
    line: u32,
    /// The new name. `None` for a drop.
    renamed_to: Option<String>,
}

/// A table that exists at one point of the migrations.
#[derive(Default)]
struct TableState {
    /// The column names. `None` when they are unknown.
    columns: Option<FxHashSet<String>>,
    /// The columns that this table lost and did not get back. They stay with
    /// the table when it gets another name.
    removed: FxHashMap<String, Removal>,
}

impl TableState {
    fn with_columns(columns: Option<FxHashSet<String>>) -> Self {
        Self {
            columns,
            removed: FxHashMap::default(),
        }
    }

    fn add(&mut self, column: String) {
        if let Some(columns) = &mut self.columns {
            self.removed.remove(&column);
            columns.insert(column);
        }
    }

    /// Remove a column. A statement for a column that is not there, such as
    /// `DROP COLUMN IF EXISTS` after a rename, removes nothing.
    fn remove(&mut self, column: String, removal: Removal) {
        if let Some(columns) = &mut self.columns
            && columns.remove(&column)
        {
            self.removed.insert(column, removal);
        }
    }
}

/// The database after the last migration.
struct EndState {
    names: Names,
    tables: FxHashMap<TableKey, TableState>,
    /// The last statement that removed each table.
    removed_tables: FxHashMap<TableKey, Removal>,
}

impl EndState {
    /// Apply the migrations to the base tables.
    fn after(base: &BaseTables, group: &Migrations<'_>) -> Self {
        let mut state = Self {
            names: base.names,
            tables: FxHashMap::default(),
            removed_tables: FxHashMap::default(),
        };
        for (key, declared) in &base.declared {
            let columns = declared
                .iter()
                .flat_map(|table| &table.table.columns)
                .map(|column| base.names.declared(&column.name))
                .collect();
            state
                .tables
                .insert(key.clone(), TableState::with_columns(Some(columns)));
        }
        for (file, migration) in group.files.iter().enumerate() {
            for statement in &migration.statements {
                state.apply(file, statement);
            }
        }
        state
    }

    fn apply(&mut self, file: usize, statement: &MigrationStatement) {
        let names = self.names;
        let removal = |renamed_to: Option<String>| Removal {
            file,
            line: statement.line,
            renamed_to,
        };
        match &statement.op {
            MigrationOp::CreateTable { table, columns } => {
                // `IF NOT EXISTS` keeps a table that is there.
                self.tables
                    .entry(names.written_table(table))
                    .or_insert_with(|| {
                        TableState::with_columns(columns.as_ref().map(|columns| {
                            columns.iter().map(|column| names.written(column)).collect()
                        }))
                    });
            }
            MigrationOp::CreateView { view } => {
                self.tables
                    .insert(names.written_table(view), TableState::default());
            }
            MigrationOp::DropTable { table } => {
                let table = names.written_table(table);
                if self.tables.remove(&table).is_some() {
                    self.removed_tables.insert(table, removal(None));
                }
            }
            MigrationOp::RenameTable { from, to } => {
                let from = names.written_table(from);
                let state = self.tables.remove(&from);
                if state.is_some() {
                    self.removed_tables
                        .insert(from, removal(Some(to.to_string())));
                }
                self.tables
                    .insert(names.written_table(to), state.unwrap_or_default());
            }
            MigrationOp::AddColumn { table, column } => {
                if let Some(table) = self.table_mut(table) {
                    table.add(names.written(column));
                }
            }
            MigrationOp::DropColumn { table, column } => {
                if let Some(table) = self.table_mut(table) {
                    table.remove(names.written(column), removal(None));
                }
            }
            MigrationOp::RenameColumn { table, from, to } => {
                if let Some(table) = self.table_mut(table) {
                    table.remove(names.written(from), removal(Some(to.text.clone())));
                    table.add(names.written(to));
                }
            }
            MigrationOp::AddUnique { .. }
            | MigrationOp::DropConstraint { .. }
            | MigrationOp::RenameConstraint { .. } => {}
        }
    }

    fn table_mut(&mut self, table: &SqlTable) -> Option<&mut TableState> {
        self.tables.get_mut(&self.names.written_table(table))
    }

    /// The removal of a base column that the end state does not have. A
    /// column that is missing from a table that the migration created again
    /// is a drop at the statement that removed the old table.
    fn column_removal(&self, table: &TableKey, column: &str) -> Option<Removal> {
        let state = self.tables.get(table)?;
        if state.columns.as_ref()?.contains(column) {
            return None;
        }
        state.removed.get(column).cloned().or_else(|| {
            self.removed_tables.get(table).map(|removal| Removal {
                renamed_to: None,
                ..*removal
            })
        })
    }
}

/// One removed column with the table declaration that maps it.
struct RemovedColumn<'a> {
    table: &'a BaseTable,
    column: &'a OrmColumn,
    removal: Removal,
}

/// Push one finding for each removed table, and one for each table and
/// migration file that loses mapped columns.
fn report(
    root: &Path,
    source: &mut BaseSource,
    group: &Migrations<'_>,
    tables: &BaseTables,
    raw: &mut Vec<RawFinding>,
) {
    let end = EndState::after(tables, group);
    for (key, declared) in &tables.declared {
        if end.tables.contains_key(key) {
            for (file, columns) in removed_columns(key, declared, &end) {
                let migration = &group.files[file];
                if migration.reports {
                    raw.push(column_finding(root, migration.file, &columns));
                }
            }
        } else if let Some(removal) = end.removed_tables.get(key)
            && let migration = &group.files[removal.file]
            && migration.reports
            && let Some(used) = declared.iter().find(|table| base_queries(source, table))
        {
            raw.push(table_finding(root, migration.file, used, removal));
        }
    }
}

/// The mapped columns that the end state does not have, by migration file. A
/// column that two dialect schemas map is in the result once.
fn removed_columns<'a>(
    key: &TableKey,
    declared: &'a [BaseTable],
    end: &EndState,
) -> Vec<(usize, Vec<RemovedColumn<'a>>)> {
    let mut seen = FxHashSet::default();
    let mut by_file: Vec<(usize, Vec<RemovedColumn<'a>>)> = Vec::new();
    for table in declared {
        for column in &table.table.columns {
            let name = end.names.declared(&column.name);
            let Some(removal) = end.column_removal(key, &name) else {
                continue;
            };
            if !seen.insert(name) {
                continue;
            }
            let file = removal.file;
            let removed = RemovedColumn {
                table,
                column,
                removal,
            };
            match by_file.iter_mut().find(|(other, _)| *other == file) {
                Some((_, columns)) => columns.push(removed),
                None => by_file.push((file, vec![removed])),
            }
        }
    }
    by_file
}

/// Extensions of the base code that can query a table.
const CODE_PATHSPECS: &[&str] = &[
    "*.ts", "*.tsx", "*.mts", "*.cts", "*.js", "*.jsx", "*.mjs", "*.cjs", "*.vue", "*.svelte",
    "*.astro",
];

/// Whether the base code queries the table. An ORM selects a removed column
/// with each query of its table, but it does not touch a table that no code
/// queries, and projects often drop a table long after its last use.
///
/// A table name such as `events` is a common word, so the name alone is not a
/// use. A table that the code reaches only through a relation of another model
/// is not found.
fn base_queries(source: &mut BaseSource, table: &BaseTable) -> bool {
    let calls: Vec<String> = query_patterns(table);
    let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
    !base_files_with(source, &calls, FilesWith::Any, CODE_PATHSPECS).is_empty()
        || !base_files_with(
            source,
            &[RAW_SQL_CALL, &raw_sql_pattern(&table.table)],
            FilesWith::All,
            CODE_PATHSPECS,
        )
        .is_empty()
        || (is_prisma(&table.path) && has_broken_prisma_call(source, &table.table.model))
}

/// Code that sends raw SQL through Prisma or Drizzle.
const RAW_SQL_CALL: &str = "(queryRaw|executeRaw|Prisma[.]sql|sql(<[^`]*>)?`)";

/// Raw SQL that names the table. SQL keywords in upper case tell it from
/// prose.
fn raw_sql_pattern(table: &OrmTable) -> String {
    let schema = other_schema(table.schema.clone());
    let schema = schema.as_deref().unwrap_or("public");
    format!(
        "(FROM|JOIN|INTO|UPDATE)[[:space:]]+([\"`]?{}[\"`]?[.])?[\"`]?{}([^A-Za-z0-9_]|$)",
        literal_pattern(schema),
        literal_pattern(&table.name)
    )
}

/// The extended regular expression that matches `text` itself.
fn literal_pattern(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' | '^' => pattern.extend(['\\', character]),
            '.' | '[' | ']' | '$' | '(' | ')' | '*' | '+' | '?' | '{' | '}' | '|' => {
                pattern.extend(['[', character, ']']);
            }
            _ => pattern.push(character),
        }
    }
    pattern
}

/// The start of each Prisma client method that queries a table.
const PRISMA_METHODS: &[&str] = &[
    "find",
    "create",
    "update",
    "delete",
    "upsert",
    "count",
    "aggregate",
    "groupBy",
];

/// The client property of a Prisma model: `userRole` for `UserRole`.
fn prisma_property(model: &str) -> String {
    let mut chars = model.chars();
    chars.next().map_or_else(String::new, |first| {
        format!("{}{}", first.to_ascii_lowercase(), chars.as_str())
    })
}

/// The calls of the ORM client that query a table.
fn query_patterns(table: &BaseTable) -> Vec<String> {
    let model = &table.table.model;
    if is_prisma(&table.path) {
        return vec![format!(
            "[.]{}[.]({})",
            prisma_property(model),
            PRISMA_METHODS.join("|")
        )];
    }
    let model = literal_pattern(model);
    vec![
        format!(
            "([Ff]rom|insert|update|delete|Join|count|alias)[(]([A-Za-z0-9_]+[.])?{model}([^A-Za-z0-9_]|$)"
        ),
        format!("query[.]{model}([^A-Za-z0-9_]|$)"),
    ]
}

/// Whether base code has a Prisma call with a line break before the method.
/// `git grep` matches one line, so a line that ends with the property is only
/// a candidate: `const name = settings.user` is not a query.
fn has_broken_prisma_call(source: &mut BaseSource, model: &str) -> bool {
    let property = format!(".{}", prisma_property(model));
    let pattern = format!("{}[[:space:]]*$", literal_pattern(&property));
    base_files_with(source, &[&pattern], FilesWith::Any, CODE_PATHSPECS)
        .iter()
        .any(|path| match source.read(path) {
            BaseRead::Content(text) => calls_method_on_next_line(&text, &property),
            BaseRead::Missing | BaseRead::Error => false,
        })
}

fn calls_method_on_next_line(text: &str, property: &str) -> bool {
    text.match_indices(property).any(|(at, _)| {
        text[at + property.len()..]
            .trim_start()
            .strip_prefix('.')
            .is_some_and(|call| PRISMA_METHODS.iter().any(|method| call.starts_with(method)))
    })
}

/// The columns that the evidence of one finding lists.
const MAX_LISTED_COLUMNS: usize = 10;

fn column_finding(root: &Path, migration: &FileTexts, columns: &[RemovedColumn<'_>]) -> RawFinding {
    let table = &columns[0].table;
    let table_name = &table_label(&table.table);
    let listed = &columns[..columns.len().min(MAX_LISTED_COLUMNS)];
    let more = match columns.len() - listed.len() {
        0 => String::new(),
        count => format!(" and {count} more"),
    };
    let dropped: Vec<String> = listed
        .iter()
        .filter(|removed| removed.removal.renamed_to.is_none())
        .map(|removed| format!("{table_name}.{}", removed.column.name))
        .collect();
    let mut changes = Vec::new();
    if !dropped.is_empty() {
        changes.push(format!("DROP COLUMN {}", dropped.join(", ")));
    }
    changes.extend(listed.iter().filter_map(|removed| {
        let to = removed.removal.renamed_to.as_ref()?;
        Some(format!(
            "RENAME COLUMN {table_name}.{} TO {to}",
            removed.column.name
        ))
    }));
    let names: Vec<String> = listed
        .iter()
        .map(|removed| {
            let OrmColumn { name, field, .. } = removed.column;
            if name == field {
                format!("`{name}`")
            } else {
                format!("`{name}` (field `{field}`)")
            }
        })
        .collect();
    let mut lines: Vec<u32> = columns.iter().map(|removed| removed.removal.line).collect();
    lines.sort_unstable();
    lines.dedup();
    let pronoun = if columns.len() == 1 { "it" } else { "them" };
    RawFinding {
        rule: DiffRiskRule::DroppedMappedColumn,
        kind: None,
        path: migration.rel.clone(),
        line: lines.first().copied(),
        message: format!(
            "The migration removes {}{more} from `{table_name}` while the schema at the merge base still maps {pronoun}, so an app version that still runs that schema can fail",
            names.join(", ")
        ),
        evidence: format!(
            "{}{more} (mapped in {})",
            changes.join("; "),
            rel_path(&table.path, root)
        ),
        related: lines
            .iter()
            .skip(1)
            .map(|&line| DiffRiskLocation {
                path: migration.rel.clone(),
                line,
            })
            .collect(),
        min_severity: None,
    }
}

fn table_finding(
    root: &Path,
    migration: &FileTexts,
    table: &BaseTable,
    removal: &Removal,
) -> RawFinding {
    let name = table_label(&table.table);
    let change = match &removal.renamed_to {
        Some(to) => format!("RENAME TABLE {name} TO {to}"),
        None => format!("DROP TABLE {name}"),
    };
    RawFinding {
        rule: DiffRiskRule::DroppedMappedColumn,
        kind: None,
        path: migration.rel.clone(),
        line: Some(removal.line),
        message: format!(
            "The migration removes the table `{name}` while the schema at the merge base still maps it, so an app version that still runs that schema can fail"
        ),
        evidence: format!("{change} (mapped in {})", rel_path(&table.path, root)),
        related: Vec::new(),
        min_severity: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_paths_are_sql_files_in_a_migration_folder() {
        for rel in [
            "prisma/migrations/20240101_init/migration.sql",
            "packages/db/drizzle/0001_name.sql",
            "supabase/migrations/1.SQL",
            "db/migration/0002_shutdown.sql",
        ] {
            assert!(is_migration_path(rel), "{rel}");
        }
        for rel in [
            "migration.sql",
            "scripts/reset.sql",
            "prisma/migrations/migration_lock.toml",
            "prisma/migrations/20240101_init/down.sql",
            "db/migrations/0001_name.down.sql",
            "db/migrations/0001_name_down.sql",
            "clickhouse/migrations/0001_name.sql",
        ] {
            assert!(!is_migration_path(rel), "{rel}");
        }
    }

    fn table(model: &str, columns: &[&str]) -> BaseTable {
        BaseTable {
            table: OrmTable {
                schema: None,
                name: model.to_owned(),
                case_sensitive: true,
                model: model.to_owned(),
                line: 1,
                columns: columns
                    .iter()
                    .map(|name| OrmColumn {
                        name: (*name).to_owned(),
                        field: (*name).to_owned(),
                        fixed_default: false,
                    })
                    .collect(),
                uniques: Vec::new(),
            },
            path: PathBuf::from("/project/prisma/schema.prisma"),
        }
    }

    /// Each removal of the migrations as `file:line` with the evidence of the
    /// column finding, or with the name of the removed table.
    fn removed_from(tables: &BaseTables, migrations: &[&str]) -> Vec<String> {
        let files: Vec<FileTexts> = migrations
            .iter()
            .enumerate()
            .map(|(index, head)| FileTexts {
                rel: format!("prisma/migrations/{index}/migration.sql"),
                abs: PathBuf::from(format!("/project/prisma/migrations/{index}/migration.sql")),
                base: None,
                head: Some((*head).to_owned()),
            })
            .collect();
        let group = Migrations {
            dir: PathBuf::from("/project/prisma/migrations"),
            files: files
                .iter()
                .map(|file| Migration {
                    file,
                    statements: parse_migration_sql(file.head.as_deref().unwrap_or("")),
                    reports: true,
                })
                .collect(),
        };
        let end = EndState::after(tables, &group);
        let mut found = Vec::new();
        for (key, declared) in &tables.declared {
            if !end.tables.contains_key(key) {
                let removal = &end.removed_tables[key];
                found.push(format!(
                    "{}:{} {}",
                    removal.file,
                    removal.line,
                    table_label(&declared[0].table)
                ));
                continue;
            }
            for (file, columns) in removed_columns(key, declared, &end) {
                let finding =
                    column_finding(Path::new("/project"), group.files[file].file, &columns);
                found.push(format!(
                    "{file}:{} {}",
                    finding.line.unwrap_or(0),
                    finding
                        .evidence
                        .replace(" (mapped in prisma/schema.prisma)", "")
                ));
            }
        }
        found
    }

    /// [`removed_from`] a base table `User` with the columns `id` and `name`.
    fn removed(migrations: &[&str]) -> Vec<String> {
        removed_from(
            &BaseTables::new(vec![table("User", &["id", "name"])]),
            migrations,
        )
    }

    #[test]
    fn the_schema_of_the_migration_database_wins() {
        let declared = |path: &str| {
            let mut table = table("board", &["id"]);
            table.path = PathBuf::from(path);
            table
        };
        for (folder, expected) in [
            (
                "/project/migrations/sqlite",
                &["/project/schema/sqlite.ts"][..],
            ),
            (
                "/project/migrations",
                &["/project/schema/postgresql.ts", "/project/schema/sqlite.ts"],
            ),
            (
                "/project/migrations/mysql",
                &["/project/schema/postgresql.ts", "/project/schema/sqlite.ts"],
            ),
        ] {
            let mut tables = vec![
                declared("/project/schema/postgresql.ts"),
                declared("/project/schema/sqlite.ts"),
            ];
            keep_dialect(&mut tables, Path::new(folder));
            let paths: Vec<_> = tables.iter().map(|table| table.path.as_path()).collect();
            let expected: Vec<_> = expected.iter().map(Path::new).collect();
            assert_eq!(paths, expected, "{folder}");
        }
    }

    #[test]
    fn a_mapped_column_that_is_gone_at_the_end_is_removed() {
        let cases: &[(&[&str], &[&str])] = &[
            (
                &["-- AlterTable\nALTER TABLE \"User\" DROP COLUMN \"name\";"],
                &["0:2 DROP COLUMN User.name"],
            ),
            (
                &[
                    "ALTER TABLE users RENAME TO x;\nALTER TABLE \"User\" RENAME COLUMN \"name\" TO \"full_name\", DROP COLUMN id;",
                ],
                &["0:2 DROP COLUMN User.id; RENAME COLUMN User.name TO full_name"],
            ),
            (
                &[
                    "ALTER TABLE \"User\" DROP COLUMN \"name\";",
                    "ALTER TABLE \"User\" DROP COLUMN \"id\";",
                ],
                &["1:1 DROP COLUMN User.id", "0:1 DROP COLUMN User.name"],
            ),
            // SQLite copies the table to drop a column.
            (
                &[
                    "CREATE TABLE \"new_User\" (\"id\" INTEGER);\nDROP TABLE \"User\";\nALTER TABLE \"new_User\" RENAME TO \"User\";",
                ],
                &["0:2 DROP COLUMN User.name"],
            ),
            // The old table keeps its data under another name.
            (
                &[
                    "ALTER TABLE \"User\" RENAME TO \"User_old\";\nCREATE TABLE \"User\" (\"id\" INTEGER);",
                ],
                &["0:1 DROP COLUMN User.name"],
            ),
            (&["DROP TABLE \"User\";"], &["0:1 User"]),
            (
                &["ALTER TABLE \"User\" RENAME TO \"Account\";"],
                &["0:1 User"],
            ),
            (&["ALTER TABLE \"User\" SET SCHEMA archive;"], &["0:1 User"]),
            // The second statement finds no column to drop.
            (
                &[
                    "ALTER TABLE \"User\" RENAME COLUMN \"name\" TO \"label\";\nALTER TABLE \"User\" DROP COLUMN IF EXISTS \"name\";",
                ],
                &["0:1 RENAME COLUMN User.name TO label"],
            ),
            // The column comes back before the table loses it again.
            (
                &[
                    "ALTER TABLE \"User\" DROP COLUMN \"name\";\nALTER TABLE \"User\" ADD COLUMN \"name\" TEXT;\nDROP TABLE \"User\";\nCREATE TABLE \"User\" (\"id\" INTEGER);",
                ],
                &["0:3 DROP COLUMN User.name"],
            ),
            // The table loses the column while it has another name.
            (
                &[
                    "ALTER TABLE \"User\" RENAME TO \"x\";\nALTER TABLE x DROP COLUMN name;\nALTER TABLE x RENAME TO \"User\";",
                ],
                &["0:2 DROP COLUMN User.name"],
            ),
        ];
        for (migrations, expected) in cases {
            assert_eq!(removed(migrations), *expected, "{migrations:?}");
        }
    }

    #[test]
    fn a_column_that_the_end_state_has_is_not_removed() {
        let cases: &[&[&str]] = &[
            &["ALTER TABLE \"User\" DROP COLUMN \"name\", ADD COLUMN \"name\" INTEGER;"],
            &[
                "ALTER TABLE \"User\" ADD COLUMN \"x\" TEXT;",
                "ALTER TABLE \"User\" DROP COLUMN \"x\";",
            ],
            &[
                "CREATE TABLE \"new_User\" (\"id\" INTEGER, \"name\" TEXT, \"x\" TEXT);\nDROP TABLE \"User\";\nALTER TABLE \"new_User\" RENAME TO \"User\";",
            ],
            &[
                "ALTER TABLE \"User\" RENAME TO \"Account\";\nCREATE VIEW \"User\" AS SELECT * FROM \"Account\";",
            ],
            &["ALTER TABLE \"User\" DROP COLUMN \"old\";"],
            // Other names: another case, or another database schema.
            &["ALTER TABLE \"User\" DROP COLUMN IF EXISTS \"NAME\";"],
            &["ALTER TABLE User DROP COLUMN name;"],
            &["ALTER TABLE \"archive\".\"User\" DROP COLUMN \"name\";"],
        ];
        for migrations in cases {
            assert!(removed(migrations).is_empty(), "{migrations:?}");
        }
    }

    #[test]
    fn names_follow_the_database_schema_and_the_case_rule() {
        let base = |schema: Option<&str>, case_sensitive: bool| {
            let mut table = table("users", &["id", "legacyName"]);
            table.table.schema = schema.map(str::to_owned);
            table.table.case_sensitive = case_sensitive;
            BaseTables::new(vec![table])
        };
        let app = "ALTER TABLE \"app\".\"users\" DROP COLUMN \"legacyName\";";
        let public = "ALTER TABLE \"public\".\"users\" DROP COLUMN \"legacyName\";";
        let folded = "ALTER TABLE USERS DROP COLUMN legacyname;";
        let case_change = "ALTER TABLE \"users\" RENAME COLUMN \"legacyName\" TO \"legacyname\";";
        for (schema, case_sensitive, sql, expected) in [
            (
                Some("app"),
                true,
                app,
                Some("0:1 DROP COLUMN app.users.legacyName"),
            ),
            (Some("app"), true, public, None),
            (None, true, app, None),
            (None, true, public, Some("0:1 DROP COLUMN users.legacyName")),
            (None, true, folded, None),
            (
                None,
                false,
                folded,
                Some("0:1 DROP COLUMN users.legacyName"),
            ),
            (
                None,
                true,
                case_change,
                Some("0:1 RENAME COLUMN users.legacyName TO legacyname"),
            ),
            (None, false, case_change, None),
        ] {
            let found = removed_from(&base(schema, case_sensitive), &[sql]);
            assert_eq!(
                found,
                expected.into_iter().collect::<Vec<_>>(),
                "{schema:?} {case_sensitive} {sql}"
            );
        }
    }

    #[test]
    fn a_query_pattern_matches_the_name_itself() {
        assert_eq!(literal_pattern("org.users$"), "org[.]users[$]");
        let calls = |text| calls_method_on_next_line(text, ".user");
        assert!(calls("await prisma.user\n  .findMany()"));
        assert!(!calls("const name = settings.user\nconst other = 1"));
        assert!(!calls("const name = settings.user\n  .trim()"));
    }
}
