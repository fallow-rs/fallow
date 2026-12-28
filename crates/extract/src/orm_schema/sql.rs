//! The schema statements of a SQL migration.
//!
//! The reader splits the text into tokens and statements for the PostgreSQL,
//! MySQL, SQLite and SQL Server forms that Prisma and Drizzle write. It skips
//! comments, string literals and dollar-quoted bodies, so SQL text inside a
//! `DO` block or a function gives no statement.

use super::line_breaks;

/// A name as the SQL text writes it, without its quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlName {
    /// The text of the name.
    pub text: String,
    /// Whether the text has quotes. PostgreSQL folds an unquoted name to lower
    /// case and keeps the case of a quoted name.
    pub quoted: bool,
}

/// A table name with its optional database schema, such as `"app"."users"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlTable {
    /// The part before the table name.
    pub schema: Option<SqlName>,
    /// The table name.
    pub name: SqlName,
}

impl std::fmt::Display for SqlTable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(schema) = &self.schema {
            write!(formatter, "{}.", schema.text)?;
        }
        formatter.write_str(&self.name.text)
    }
}

/// One change of a table or a column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationOp {
    /// `CREATE TABLE`. `columns` is `None` when the statement does not list
    /// them, for example `CREATE TABLE a AS SELECT ...`.
    CreateTable {
        /// Table name.
        table: SqlTable,
        /// Column names.
        columns: Option<Vec<SqlName>>,
    },
    /// `CREATE VIEW`. An expand step can keep the old name of a renamed table
    /// as a view.
    CreateView {
        /// View name.
        view: SqlTable,
    },
    /// `DROP TABLE`.
    DropTable {
        /// Table name.
        table: SqlTable,
    },
    /// `ALTER TABLE ... RENAME TO`, `RENAME TABLE`, and `SET SCHEMA`, which
    /// moves a table to another database schema.
    RenameTable {
        /// Old table name.
        from: SqlTable,
        /// New table name.
        to: SqlTable,
    },
    /// `ALTER TABLE ... ADD COLUMN`.
    AddColumn {
        /// Table name.
        table: SqlTable,
        /// Column name.
        column: SqlName,
    },
    /// `ALTER TABLE ... DROP COLUMN`.
    DropColumn {
        /// Table name.
        table: SqlTable,
        /// Column name.
        column: SqlName,
    },
    /// `ALTER TABLE ... RENAME COLUMN` and the MySQL `CHANGE COLUMN`.
    RenameColumn {
        /// Table name.
        table: SqlTable,
        /// Old column name.
        from: SqlName,
        /// New column name.
        to: SqlName,
    },
}

/// One change with its place in the migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationStatement {
    /// 1-based line where the SQL statement starts. A statement can hold more
    /// than one change.
    pub line: u32,
    /// The change.
    pub op: MigrationOp,
}

/// Comment texts that start the revert part of a migration that holds both
/// directions in one file.
const DOWN_MARKERS: &[&str] = &["migrate:down", "+goose down", "+migrate down", "@undo"];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token<'a> {
    /// An unquoted word.
    Word(&'a str),
    /// A quoted identifier, without its quotes.
    Quoted(String),
    /// A string literal, or another value that names nothing.
    Literal,
    Symbol(u8),
    /// A `--` comment, with its marker.
    LineComment(&'a str),
}

impl Token<'_> {
    fn is_word(&self, expected: &str) -> bool {
        matches!(self, Token::Word(word) if word.eq_ignore_ascii_case(expected))
    }

    fn name(&self) -> Option<SqlName> {
        let (text, quoted) = match self {
            Token::Word(word) => ((*word).to_owned(), false),
            Token::Quoted(name) => (name.clone(), true),
            Token::Literal | Token::Symbol(_) | Token::LineComment(_) => return None,
        };
        Some(SqlName { text, quoted })
    }
}

/// Read the table and column changes of a migration, in source order. The
/// revert part of a file with both directions is not read.
#[must_use]
pub fn parse_migration_sql(source: &str) -> Vec<MigrationStatement> {
    let mut statements = Vec::new();
    let mut tokens = Vec::new();
    // The line of the open statement, and the byte where it starts. A seed
    // migration can hold many statements, so each byte is counted once.
    let mut line = 1_u32;
    let mut start = 0;
    let mut offset = 0;
    while let Some((token, begin, end)) = next_token(source, offset) {
        offset = end;
        if let Token::LineComment(comment) = token {
            let comment = comment.to_ascii_lowercase();
            if DOWN_MARKERS.iter().any(|marker| comment.contains(marker)) {
                break;
            }
            continue;
        }
        if token == Token::Symbol(b';') {
            read_statement(&tokens, line, &mut statements);
            tokens.clear();
            continue;
        }
        if tokens.is_empty() {
            line = line.saturating_add(line_breaks(&source[start..begin]));
            start = begin;
        }
        tokens.push(token);
    }
    read_statement(&tokens, line, &mut statements);
    statements
}

/// The `--` comments that have a line for themselves, each with its 1-based
/// line. The same text in a string, a dollar-quoted body or a block comment is
/// not a comment line.
pub fn sql_comment_lines(source: &str) -> Vec<(u32, &str)> {
    let mut found = Vec::new();
    let mut line = 1_u32;
    let mut counted = 0;
    let mut offset = 0;
    while let Some((token, begin, end)) = next_token(source, offset) {
        offset = end;
        let Token::LineComment(comment) = token else {
            continue;
        };
        line = line.saturating_add(line_breaks(&source[counted..begin]));
        counted = begin;
        let line_start = source[..begin].rfind('\n').map_or(0, |at| at + 1);
        if source[line_start..begin].trim().is_empty() {
            found.push((line, comment));
        }
    }
    found
}

/// The next token at or after `offset`, with its byte range.
fn next_token(source: &str, mut offset: usize) -> Option<(Token<'_>, usize, usize)> {
    let bytes = source.as_bytes();
    loop {
        let byte = *bytes.get(offset)?;
        let next = bytes.get(offset + 1).copied();
        match byte {
            _ if byte.is_ascii_whitespace() => offset += 1,
            b'-' if next == Some(b'-') => {
                let end = memchr::memchr(b'\n', &bytes[offset..])
                    .map_or(bytes.len(), |length| offset + length);
                return Some((Token::LineComment(&source[offset..end]), offset, end));
            }
            b'/' if next == Some(b'*') => offset = block_comment_end(bytes, offset),
            b'\'' => {
                let end = quoted_end(bytes, offset, b'\'');
                return Some((Token::Literal, offset, end));
            }
            b'"' | b'`' | b'[' => {
                let quote = if byte == b'[' { b']' } else { byte };
                let end = quoted_end(bytes, offset, quote);
                let quote = char::from(quote);
                let inner = &source[offset + 1..end];
                let inner = inner.strip_suffix(quote).unwrap_or(inner);
                let name = inner.replace(&format!("{quote}{quote}"), &quote.to_string());
                return Some((Token::Quoted(name), offset, end));
            }
            b'$' => {
                let end = dollar_quote_end(source, offset).unwrap_or(offset + 1);
                return Some((Token::Literal, offset, end));
            }
            _ if is_word_byte(byte) => {
                let end = bytes[offset..]
                    .iter()
                    .position(|&other| !is_word_byte(other) && other != b'$')
                    .map_or(bytes.len(), |length| offset + length);
                return Some((Token::Word(&source[offset..end]), offset, end));
            }
            _ => return Some((Token::Symbol(byte), offset, offset + 1)),
        }
    }
}

const fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// The end of a `/* */` comment. PostgreSQL nests them.
fn block_comment_end(bytes: &[u8], start: usize) -> usize {
    let mut depth = 0_usize;
    let mut offset = start;
    while offset < bytes.len() {
        if bytes[offset..].starts_with(b"/*") {
            depth += 1;
            offset += 2;
        } else if bytes[offset..].starts_with(b"*/") {
            depth -= 1;
            offset += 2;
            if depth == 0 {
                return offset;
            }
        } else {
            offset += 1;
        }
    }
    bytes.len()
}

/// The end of a quoted run that starts at `start`. A doubled quote is part of
/// the text.
fn quoted_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut offset = start + 1;
    while let Some(length) = bytes
        .get(offset..)
        .and_then(|rest| memchr::memchr(quote, rest))
    {
        offset += length + 1;
        if bytes.get(offset) != Some(&quote) {
            return offset;
        }
        offset += 1;
    }
    bytes.len()
}

/// The end of a `$tag$ ... $tag$` body that starts at `start`.
fn dollar_quote_end(source: &str, start: usize) -> Option<usize> {
    let rest = &source[start + 1..];
    let tag_length = rest.find('$')?;
    if !rest[..tag_length].bytes().all(is_word_byte) {
        return None;
    }
    let tag = &source[start..=start + 1 + tag_length];
    let body = start + tag.len();
    Some(
        source[body..]
            .find(tag)
            .map_or(source.len(), |length| body + length + tag.len()),
    )
}

/// A reader over the tokens of one statement.
struct Cursor<'t, 's> {
    tokens: &'t [Token<'s>],
    position: usize,
}

impl Cursor<'_, '_> {
    fn eat(&mut self, word: &str) -> bool {
        let found = self
            .tokens
            .get(self.position)
            .is_some_and(|token| token.is_word(word));
        if found {
            self.position += 1;
        }
        found
    }

    fn eat_all(&mut self, words: &[&str]) -> bool {
        let start = self.position;
        if words.iter().all(|word| self.eat(word)) {
            return true;
        }
        self.position = start;
        false
    }

    fn eat_symbol(&mut self, symbol: u8) -> bool {
        let found = self.tokens.get(self.position) == Some(&Token::Symbol(symbol));
        if found {
            self.position += 1;
        }
        found
    }

    fn name(&mut self) -> Option<SqlName> {
        let name = self.tokens.get(self.position)?.name()?;
        self.position += 1;
        Some(name)
    }

    /// A name such as `"public"."User"`.
    fn table_name(&mut self) -> Option<SqlTable> {
        let mut table = SqlTable {
            schema: None,
            name: self.name()?,
        };
        while self.eat_symbol(b'.') {
            table.schema = Some(std::mem::replace(&mut table.name, self.name()?));
        }
        Some(table)
    }

    /// Skip to the token after the next `,` outside parentheses. Returns
    /// `false` at the end of the statement, or at the `)` that closes the
    /// list.
    fn skip_item(&mut self) -> bool {
        let mut depth = 0_usize;
        while let Some(token) = self.tokens.get(self.position) {
            self.position += 1;
            match token {
                Token::Symbol(b'(') => depth += 1,
                Token::Symbol(b')') if depth == 0 => return false,
                Token::Symbol(b')') => depth -= 1,
                Token::Symbol(b',') if depth == 0 => return true,
                _ => {}
            }
        }
        false
    }
}

fn read_statement(tokens: &[Token<'_>], line: u32, out: &mut Vec<MigrationStatement>) {
    let mut cursor = Cursor {
        tokens,
        position: 0,
    };
    let mut ops = Vec::new();
    if cursor.eat_all(&["alter", "table"]) {
        read_alter_table(&mut cursor, &mut ops);
    } else if cursor.eat_all(&["drop", "table"]) {
        cursor.eat_all(&["if", "exists"]);
        while let Some(table) = cursor.table_name() {
            ops.push(MigrationOp::DropTable { table });
            if !cursor.eat_symbol(b',') {
                break;
            }
        }
    } else if cursor.eat_all(&["rename", "table"]) {
        while let Some(from) = cursor.table_name() {
            if !cursor.eat("to") {
                break;
            }
            let Some(to) = cursor.table_name() else {
                break;
            };
            ops.push(MigrationOp::RenameTable { from, to });
            if !cursor.eat_symbol(b',') {
                break;
            }
        }
    } else if cursor.eat("create") {
        read_create(&mut cursor, &mut ops);
    }
    out.extend(ops.into_iter().map(|op| MigrationStatement { line, op }));
}

/// The words between `CREATE` and `TABLE` or `VIEW`.
const CREATE_MODIFIERS: &[&str] = &[
    "or",
    "replace",
    "global",
    "local",
    "temporary",
    "temp",
    "unlogged",
    "materialized",
];

fn read_create(cursor: &mut Cursor<'_, '_>, ops: &mut Vec<MigrationOp>) {
    while CREATE_MODIFIERS.iter().any(|word| cursor.eat(word)) {}
    let is_view = cursor.eat("view");
    if !is_view && !cursor.eat("table") {
        return;
    }
    cursor.eat_all(&["if", "not", "exists"]);
    let Some(name) = cursor.table_name() else {
        return;
    };
    if is_view {
        ops.push(MigrationOp::CreateView { view: name });
        return;
    }
    let columns = cursor.eat_symbol(b'(').then(|| read_column_list(cursor));
    ops.push(MigrationOp::CreateTable {
        table: name,
        columns: columns.flatten(),
    });
}

/// The unquoted words that start a table constraint or another item that is
/// not a column.
const NOT_A_COLUMN: &[&str] = &[
    "constraint",
    "primary",
    "unique",
    "foreign",
    "check",
    "exclude",
    "index",
    "key",
    "fulltext",
    "spatial",
    "partition",
    "period",
];

fn starts_constraint(token: Option<&Token<'_>>) -> bool {
    token.is_some_and(|token| NOT_A_COLUMN.iter().any(|word| token.is_word(word)))
}

/// The columns of a `CREATE TABLE` list. `None` for a list that copies the
/// columns of another table (`LIKE`) or that starts a query.
fn read_column_list(cursor: &mut Cursor<'_, '_>) -> Option<Vec<SqlName>> {
    let mut columns = Vec::new();
    loop {
        let token = cursor.tokens.get(cursor.position);
        if token.is_some_and(|token| token.is_word("like") || token.is_word("select")) {
            return None;
        }
        if !starts_constraint(token)
            && let Some(name) = cursor.name()
        {
            columns.push(name);
        }
        if !cursor.skip_item() {
            return Some(columns);
        }
    }
}

fn read_alter_table(cursor: &mut Cursor<'_, '_>, ops: &mut Vec<MigrationOp>) {
    cursor.eat_all(&["if", "exists"]);
    cursor.eat("only");
    let Some(table) = cursor.table_name() else {
        return;
    };
    loop {
        if let Some(op) = read_alter_action(cursor, &table) {
            ops.push(op);
        }
        if !cursor.skip_item() {
            return;
        }
    }
}

fn read_alter_action(cursor: &mut Cursor<'_, '_>, table: &SqlTable) -> Option<MigrationOp> {
    let table = table.clone();
    if cursor.eat("drop") {
        let explicit = cursor.eat("column");
        cursor.eat_all(&["if", "exists"]);
        let next = cursor.tokens.get(cursor.position);
        if !explicit
            && (starts_constraint(next) || next.is_some_and(|word| word.is_word("default")))
        {
            return None;
        }
        return Some(MigrationOp::DropColumn {
            table,
            column: cursor.name()?,
        });
    }
    if cursor.eat("rename") {
        return read_rename(cursor, table);
    }
    if cursor.eat_all(&["set", "schema"]) {
        return Some(MigrationOp::RenameTable {
            to: SqlTable {
                schema: Some(cursor.name()?),
                name: table.name.clone(),
            },
            from: table,
        });
    }
    if cursor.eat("change") {
        cursor.eat("column");
        let from = cursor.name()?;
        let to = cursor.name()?;
        return (!from.text.eq_ignore_ascii_case(&to.text)).then_some(MigrationOp::RenameColumn {
            table,
            from,
            to,
        });
    }
    if cursor.eat("add") {
        let explicit = cursor.eat("column");
        cursor.eat_all(&["if", "not", "exists"]);
        if !explicit && starts_constraint(cursor.tokens.get(cursor.position)) {
            return None;
        }
        return Some(MigrationOp::AddColumn {
            table,
            column: cursor.name()?,
        });
    }
    None
}

fn read_rename(cursor: &mut Cursor<'_, '_>, table: SqlTable) -> Option<MigrationOp> {
    if cursor.eat("to") || cursor.eat("as") {
        let mut to = cursor.table_name()?;
        // The table stays in its database schema.
        if to.schema.is_none() {
            to.schema.clone_from(&table.schema);
        }
        return Some(MigrationOp::RenameTable { from: table, to });
    }
    let explicit = cursor.eat("column");
    if !explicit && starts_constraint(cursor.tokens.get(cursor.position)) {
        return None;
    }
    let from = cursor.name()?;
    if !cursor.eat("to") {
        return None;
    }
    Some(MigrationOp::RenameColumn {
        table,
        from,
        to: cursor.name()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The changes of a migration in short form, each with its line.
    fn read(source: &str) -> Vec<String> {
        parse_migration_sql(source)
            .into_iter()
            .map(|statement| {
                let text = match statement.op {
                    MigrationOp::CreateTable { table, columns } => {
                        let columns: Option<Vec<String>> = columns
                            .map(|columns| columns.into_iter().map(|name| name.text).collect());
                        format!("create {table} {columns:?}")
                    }
                    MigrationOp::CreateView { view } => format!("view {view}"),
                    MigrationOp::DropTable { table } => format!("drop {table}"),
                    MigrationOp::RenameTable { from, to } => format!("rename {from} -> {to}"),
                    MigrationOp::AddColumn { table, column } => {
                        format!("add {table}.{}", column.text)
                    }
                    MigrationOp::DropColumn { table, column } => {
                        format!("drop {table}.{}", column.text)
                    }
                    MigrationOp::RenameColumn { table, from, to } => {
                        format!("rename {table}.{} -> {}", from.text, to.text)
                    }
                };
                format!("{}: {text}", statement.line)
            })
            .collect()
    }

    #[test]
    fn reads_the_column_changes_of_each_dialect() {
        let cases: &[(&str, &[&str])] = &[
            (
                "-- AlterTable\nALTER TABLE \"User\" DROP COLUMN \"a\",\nDROP COLUMN \"b\",\nADD COLUMN     \"c\" TEXT NOT NULL DEFAULT 'x, y; z';",
                &["2: drop User.a", "2: drop User.b", "2: add User.c"],
            ),
            (
                "ALTER TABLE \"public\".\"User\" RENAME COLUMN \"a\" TO \"b\";",
                &["1: rename public.User.a -> b"],
            ),
            (
                "ALTER TABLE `user` DROP COLUMN `a`;--> statement-breakpoint\nALTER TABLE `user` RENAME TO `account`;",
                &["1: drop user.a", "2: rename user -> account"],
            ),
            (
                "ALTER TABLE users CHANGE COLUMN `a` `b` varchar(10), CHANGE `c` `c` text;",
                &["1: rename users.a -> b"],
            ),
            (
                "ALTER TABLE [dbo].[User] DROP COLUMN [a];",
                &["1: drop dbo.User.a"],
            ),
            (
                "ALTER TABLE IF EXISTS ONLY users DROP a, DROP IF EXISTS b CASCADE;",
                &["1: drop users.a", "1: drop users.b"],
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(read(source), *expected, "{source}");
        }
    }

    #[test]
    fn a_name_keeps_its_quotes_and_its_schema() {
        let cases: &[(&str, &[&str])] = &[
            (
                "ALTER TABLE \"a\" DROP COLUMN \"notes\"\"\";",
                &["1: drop a.notes\""],
            ),
            ("ALTER TABLE [a]]b] DROP COLUMN c;", &["1: drop a]b.c"]),
            (
                "ALTER TABLE app.users RENAME TO accounts;",
                &["1: rename app.users -> app.accounts"],
            ),
            (
                "ALTER TABLE users SET SCHEMA archive;",
                &["1: rename users -> archive.users"],
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(read(source), *expected, "{source}");
        }
        let MigrationOp::DropColumn { table, column } =
            parse_migration_sql("ALTER TABLE \"User\" DROP COLUMN name;")
                .remove(0)
                .op
        else {
            panic!("the statement drops a column");
        };
        assert!(table.name.quoted && !column.quoted);
    }

    #[test]
    fn a_comment_line_is_not_text_in_a_string_or_a_block() {
        let source = "-- one\nSELECT 1; -- shared\n  -- two\nSELECT $d$\n-- body\n$d$;\n/*\n-- block\n*/\nSELECT '\n-- string\n';\n-- three";
        assert_eq!(
            sql_comment_lines(source),
            [(1, "-- one"), (3, "-- two"), (13, "-- three")]
        );
    }

    #[test]
    fn reads_the_table_changes() {
        assert_eq!(
            read(
                "CREATE TABLE IF NOT EXISTS \"new_User\" (\n  \"id\" TEXT NOT NULL PRIMARY KEY,\n  \"size\" DECIMAL(10, 2),\n  CONSTRAINT \"fk\" FOREIGN KEY (\"id\") REFERENCES \"X\" (\"id\")\n);\nDROP TABLE \"User\", \"Old\" CASCADE;\nRENAME TABLE a TO b, c TO d;\nCREATE TABLE copy (LIKE users);\nCREATE TABLE t AS SELECT 1;\nCREATE OR REPLACE VIEW \"User\" AS SELECT * FROM \"Account\";"
            ),
            [
                "1: create new_User Some([\"id\", \"size\"])",
                "6: drop User",
                "6: drop Old",
                "7: rename a -> b",
                "7: rename c -> d",
                "8: create copy None",
                "9: create t None",
                "10: view User",
            ]
        );
    }

    #[test]
    fn other_statements_and_text_give_no_change() {
        for source in [
            "ALTER TABLE \"User\" DROP CONSTRAINT \"User_pkey\", DROP PRIMARY KEY, DROP INDEX i;",
            "ALTER TABLE \"User\" ALTER COLUMN \"a\" DROP DEFAULT, ALTER COLUMN \"a\" DROP NOT NULL;",
            "ALTER TABLE \"User\" RENAME CONSTRAINT \"a\" TO \"b\";",
            "ALTER TABLE \"User\" ADD CONSTRAINT \"a\" UNIQUE (\"b\");",
            "-- ALTER TABLE \"User\" DROP COLUMN \"a\";\n/* DROP TABLE a; /* DROP TABLE b; */ DROP TABLE c; */",
            "INSERT INTO t VALUES ('x''; DROP TABLE a; --');",
            "DO $$ BEGIN ALTER TABLE a DROP COLUMN b; END $$;\nDO $x$ DROP TABLE a; $x$;",
            "DROP INDEX \"User_email_key\";\nDROP TYPE \"Role\";",
            "SELECT $1; -- migrate:down\nDROP TABLE a;",
        ] {
            assert!(read(source).is_empty(), "{source}: {:?}", read(source));
        }
    }

    #[test]
    fn unfinished_text_does_not_panic() {
        for source in [
            "ALTER TABLE",
            "ALTER TABLE \"User",
            "ALTER TABLE a DROP COLUMN",
            "CREATE TABLE a (",
            "CREATE TABLE a (b text",
            "DO $",
            "DO $$ abc",
            "/* /*",
            "'",
            "[",
            "\"",
            "ALTER TABLE é DROP COLUMN ü",
            "$é$",
        ] {
            let _ = parse_migration_sql(source);
        }
    }
}
