//! Prisma schema files.
//!
//! The Prisma schema language holds one field or attribute per line, so the
//! reader splits a block into lines and joins the lines of an open bracket.

use rustc_hash::FxHashSet;

use super::{OrmColumn, OrmEnum, OrmSchema, OrmTable, OrmUnique};

/// A `keyword Name { ... }` block.
struct Block {
    keyword: String,
    name: String,
    line: u32,
    /// The entries without comments, one field or attribute each.
    entries: Vec<String>,
}

/// Read the `.prisma` files of one Prisma schema. The result has one item for
/// each source, in order.
///
/// A schema can span files, so a field in one file can have a model of
/// another file as its type. A relation field has no column. A field with
/// `@ignore` and a model with `@@ignore` are not in the Prisma client, so they
/// are not in the result.
#[must_use]
pub fn parse_prisma_schema(sources: &[&str]) -> Vec<OrmSchema> {
    let files: Vec<Vec<Block>> = sources.iter().map(|source| blocks(source)).collect();
    let models: FxHashSet<&str> = files
        .iter()
        .flatten()
        .filter(|block| !matches!(block.keyword.as_str(), "enum" | "datasource"))
        .map(|block| block.name.as_str())
        .collect();
    let case_sensitive = files.iter().flatten().any(is_postgres);
    files
        .iter()
        .map(|blocks| OrmSchema {
            tables: blocks
                .iter()
                .filter(|block| block.keyword == "model")
                .filter_map(|block| read_model(block, &models, case_sensitive))
                .collect(),
            enums: blocks
                .iter()
                .filter(|block| block.keyword == "enum")
                .map(read_enum)
                .collect(),
        })
        .collect()
}

/// Whether a `datasource` block selects a database that keeps the case of a
/// quoted name.
fn is_postgres(block: &Block) -> bool {
    block.keyword == "datasource"
        && block.entries.iter().any(|entry| {
            entry.starts_with("provider")
                && (entry.contains("\"postgres") || entry.contains("\"cockroachdb\""))
        })
}

/// Split a schema into its `datasource`, `model`, `view`, `type` and `enum`
/// blocks.
fn blocks(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut open: Option<Block> = None;
    let mut entry = String::new();
    let mut open_brackets = 0;
    for (raw, line) in source.lines().zip(1_u32..) {
        let text = strip_comment(raw).trim();
        if text.is_empty() {
            continue;
        }
        match open.take() {
            None => {
                open = block_start(text, line);
                // `datasource db { provider = "sqlite" }`
                if let Some((_, rest)) = text.split_once('{')
                    && let Some(inner) = rest.trim_end().strip_suffix('}')
                    && let Some(mut block) = open.take()
                {
                    block.entries.push(inner.trim().to_owned());
                    blocks.push(block);
                }
            }
            Some(block) if text == "}" => {
                blocks.push(block);
                entry.clear();
                open_brackets = 0;
            }
            Some(mut block) => {
                entry.push_str(text);
                entry.push(' ');
                open_brackets += bracket_balance(text);
                if open_brackets <= 0 {
                    block.entries.push(std::mem::take(&mut entry));
                    open_brackets = 0;
                }
                open = Some(block);
            }
        }
    }
    blocks
}

/// The block that a line such as `model User {` opens.
fn block_start(text: &str, line: u32) -> Option<Block> {
    let mut words = text.split_whitespace();
    let keyword = words
        .next()
        .filter(|word| matches!(*word, "datasource" | "model" | "view" | "type" | "enum"))?;
    let name = words.next().filter(|_| text.contains('{'))?;
    Some(Block {
        keyword: keyword.to_owned(),
        name: name.trim_end_matches('{').to_owned(),
        line,
        entries: Vec::new(),
    })
}

/// The line without its `//` comment. A `//` in a string is text.
fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in line.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            b'/' if !in_string && line.as_bytes().get(index + 1) == Some(&b'/') => {
                return &line[..index];
            }
            _ => {}
        }
    }
    line
}

/// Open minus closed `(` and `[` outside strings.
fn bracket_balance(text: &str) -> i32 {
    let mut in_string = false;
    let mut escaped = false;
    let mut balance = 0;
    for byte in text.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            b'(' | b'[' if !in_string => balance += 1,
            b')' | b']' if !in_string => balance -= 1,
            _ => {}
        }
    }
    balance
}

fn read_model(block: &Block, models: &FxHashSet<&str>, case_sensitive: bool) -> Option<OrmTable> {
    let mut table = OrmTable {
        schema: None,
        name: block.name.clone(),
        case_sensitive,
        model: block.name.clone(),
        line: block.line,
        columns: Vec::new(),
        uniques: Vec::new(),
    };
    for entry in &block.entries {
        if entry.starts_with("@@") {
            for attribute in attributes(entry) {
                match attribute.name {
                    "ignore" => return None,
                    "map" => {
                        if let Some(name) = attribute.string_argument() {
                            table.name = name;
                        }
                    }
                    "schema" => table.schema = attribute.string_argument(),
                    "id" | "unique" => table.uniques.extend(attribute.unique()),
                    _ => {}
                }
            }
            continue;
        }
        let mut words = entry.split_whitespace();
        let (Some(field), Some(kind)) = (words.next(), words.next()) else {
            continue;
        };
        let kind = kind.trim_end_matches(['?', '!']).trim_end_matches("[]");
        if models.contains(kind) {
            continue;
        }
        let attributes = attributes(entry);
        if attributes.iter().any(|found| found.name == "ignore") {
            continue;
        }
        let mapped = attributes
            .iter()
            .find(|found| found.name == "map")
            .and_then(Attribute::string_argument);
        if attributes
            .iter()
            .any(|found| matches!(found.name, "id" | "unique"))
        {
            table.uniques.push(OrmUnique {
                fields: vec![field.to_owned()],
                partial: false,
                nulls_equal: false,
            });
        }
        table.columns.push(OrmColumn {
            name: mapped.unwrap_or_else(|| field.to_owned()),
            field: field.to_owned(),
            // A function, such as `cuid()`, has an inner parenthesis.
            fixed_default: attributes
                .iter()
                .any(|found| found.name == "default" && found.arguments.matches('(').count() == 1),
        });
    }
    Some(table)
}

fn read_enum(block: &Block) -> OrmEnum {
    let mut found = OrmEnum {
        name: block.name.clone(),
        values: Vec::new(),
    };
    for entry in &block.entries {
        let mapped = attributes(entry)
            .iter()
            .find(|attribute| attribute.name == "map")
            .and_then(Attribute::string_argument);
        if entry.starts_with("@@") {
            found.name = mapped.unwrap_or(found.name);
        } else if let Some(value) = entry.split_whitespace().next() {
            found
                .values
                .push(mapped.unwrap_or_else(|| value.to_owned()));
        }
    }
    found
}

/// One `@name(arguments)` attribute.
struct Attribute<'a> {
    name: &'a str,
    arguments: &'a str,
}

impl Attribute<'_> {
    /// The first string argument.
    fn string_argument(&self) -> Option<String> {
        let start = self.arguments.find('"')? + 1;
        let end = start + self.arguments[start..].find('"')?;
        Some(self.arguments[start..end].to_owned())
    }

    /// The constraint of an `@@id([a, b])` or `@@unique([a, b])` attribute.
    fn unique(&self) -> Option<OrmUnique> {
        let start = self.arguments.find('[')? + 1;
        let end = start + self.arguments[start..].find(']')?;
        let fields: Vec<String> = self.arguments[start..end]
            .split(',')
            .map(|field| {
                let field = field.trim();
                field
                    .find('(')
                    .map_or(field, |options| &field[..options])
                    .to_owned()
            })
            .filter(|field| !field.is_empty())
            .collect();
        (!fields.is_empty()).then(|| OrmUnique {
            fields,
            partial: self.arguments[end..].contains("where:"),
            nulls_equal: false,
        })
    }
}

/// The attributes of one entry, in order. A native type such as `@db.Text`
/// keeps its dot in the name.
fn attributes(entry: &str) -> Vec<Attribute<'_>> {
    let bytes = entry.as_bytes();
    let mut found = Vec::new();
    let mut offset = 0;
    let mut in_string = false;
    while offset < bytes.len() {
        match bytes[offset] {
            b'\\' if in_string => offset += 1,
            b'"' => in_string = !in_string,
            b'@' if !in_string => {
                while bytes.get(offset) == Some(&b'@') {
                    offset += 1;
                }
                let length = bytes[offset..]
                    .iter()
                    .position(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.')))
                    .unwrap_or(bytes.len() - offset);
                let name = &entry[offset..offset + length];
                offset += length;
                let arguments = if bytes.get(offset) == Some(&b'(') {
                    let end = arguments_end(bytes, offset);
                    let text = &entry[offset..end];
                    offset = end;
                    text
                } else {
                    ""
                };
                found.push(Attribute { name, arguments });
                continue;
            }
            _ => {}
        }
        offset += 1;
    }
    found
}

/// The offset after the `)` that closes the `(` at `start`.
fn arguments_end(bytes: &[u8], start: usize) -> usize {
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut offset = start;
    while offset < bytes.len() {
        match bytes[offset] {
            b'\\' if in_string => offset += 1,
            b'"' => in_string = !in_string,
            b'(' if !in_string => depth += 1,
            b')' if !in_string => {
                depth -= 1;
                if depth == 0 {
                    return offset + 1;
                }
            }
            _ => {}
        }
        offset += 1;
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> OrmSchema {
        parse_prisma_schema(&[source]).remove(0)
    }

    #[test]
    fn a_model_names_its_database_schema_and_the_provider_sets_the_case() {
        for (provider, case_sensitive) in [
            ("postgresql", true),
            ("cockroachdb", true),
            ("mysql", false),
            ("sqlite", false),
        ] {
            let datasource = format!("datasource db {{\n  provider = \"{provider}\"\n}}\n");
            let model = "model User {\n  id Int @id\n  @@map(\"users\")\n  @@schema(\"app\")\n}\n";
            let schemas = parse_prisma_schema(&[&datasource, model]);
            let table = &schemas[1].tables[0];
            assert_eq!(table.schema.as_deref(), Some("app"));
            assert_eq!(table.case_sensitive, case_sensitive, "{provider}");
        }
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
    fn reads_mapped_tables_columns_and_constraints() {
        let schema = parse(
            r#"
datasource db { provider = "postgresql" }

/// A person. model Fake {
model User {
  id        Int      @id @default(autoincrement())
  email     String   @unique @map("email_address") // @map("no")
  homepage  String   @default("https://example.com") @db.VarChar(255)
  role      Role     @default(USER)
  tags      String[]
  point     Unsupported("point")?
  posts     Post[]
  profile   Profile?
  teamId    Int      @map(name: "team_id")

  @@unique([teamId, email(sort: Desc)], name: "team_email", map: "User_team_key")
  @@unique(fields: [
    teamId,
    role,
  ], where: raw("deleted = false"))
  @@index([role])
  @@map("users")
}

model Post {
  id       Int  @id
  author   User @relation(fields: [authorId], references: [id])
  authorId Int
}

type Profile {
  bio String
}

enum Role {
  USER
  ADMIN @map("admin")
  @@map("user_role")
}
"#,
        );
        let user = &schema.tables[0];
        assert_eq!(
            (user.name.as_str(), user.model.as_str(), user.line),
            ("users", "User", 5)
        );
        assert_eq!(
            columns(user),
            [
                ("id", "id"),
                ("email", "email_address"),
                ("homepage", "homepage"),
                ("role", "role"),
                ("tags", "tags"),
                ("point", "point"),
                ("teamId", "team_id"),
            ]
        );
        assert_eq!(
            uniques(user),
            [
                (vec!["id"], false),
                (vec!["email"], false),
                (vec!["teamId", "email"], false),
                (vec!["teamId", "role"], true),
            ]
        );
        assert_eq!(
            columns(&schema.tables[1]),
            [("id", "id"), ("authorId", "authorId")]
        );
        assert_eq!(schema.tables.len(), 2);
        assert_eq!(
            schema.enums,
            [OrmEnum {
                name: "user_role".to_owned(),
                values: vec!["USER".to_owned(), "admin".to_owned()],
            }]
        );
    }

    #[test]
    fn ignored_fields_and_models_are_not_mapped() {
        let schema = parse(
            "model A {\n  id Int @id\n  old String? @ignore\n}\nmodel B {\n  id Int\n  @@ignore\n}\n",
        );
        assert_eq!(schema.tables.len(), 1);
        assert_eq!(columns(&schema.tables[0]), [("id", "id")]);
    }

    #[test]
    fn a_relation_to_a_model_in_another_file_is_not_a_column() {
        let schemas = parse_prisma_schema(&[
            "model User {\n  id Int @id\n  posts Post[]\n}\n",
            "model Post {\n  id Int @id\n  userId Int\n  user User @relation(fields: [userId], references: [id])\n}\n",
        ]);
        assert_eq!(columns(&schemas[0].tables[0]), [("id", "id")]);
        assert_eq!(
            columns(&schemas[1].tables[0]),
            [("id", "id"), ("userId", "userId")]
        );
    }

    #[test]
    fn unfinished_text_does_not_panic() {
        for source in [
            "model",
            "model A {",
            "model A {\n @@map(\"",
            "model A {\n a B @map(\"x\\",
            "model A {\n a B @default((((",
            "model A {\n @@unique([",
            "model A {\n é ü @é(\"ï\")\n}",
        ] {
            let _ = parse_prisma_schema(&[source]);
        }
    }
}
