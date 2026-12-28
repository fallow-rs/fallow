//! End-to-end tests of the `missing-unique-constraint` rule and of the
//! `unique-constraint-removed` weakening kind (issue #7817).

use std::fs;
use std::path::Path;

use serde_json::Value;
use tempfile::TempDir;

use crate::common::{commit_all, git, parse_analysis, run_fallow_in_root, run_fallow_raw};

const PRISMA_SCHEMA: &str = "datasource db {\n  provider = \"postgresql\"\n}\n\nmodel Subscription {\n  id        Int       @id @default(autoincrement())\n  userId    String\n  planId    String\n  deletedAt DateTime?\n}\n";

const SUBSCRIBE: &str = r"export async function subscribe(prisma, userId, planId) {
  const existing = await prisma.subscription.findFirst({ where: { userId, planId } });
  if (existing) return existing;
  return prisma.subscription.create({ data: { userId, planId } });
}
";

const DRIZZLE_SCHEMA: &str = r#"import { pgTable, text } from "drizzle-orm/pg-core";

export const members = pgTable("members", {
  teamId: text("team_id"),
  userId: text("user_id"),
});
"#;

const JOIN_TEAM: &str = r#"import { and, eq } from "drizzle-orm";
import { members } from "./schema";

export async function joinTeam(db, teamId, userId) {
  const [member] = await db
    .select()
    .from(members)
    .where(and(eq(members.teamId, teamId), eq(members.userId, userId)));
  if (!member) {
    await db.insert(members).values({ teamId, userId });
  }
}
"#;

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    fs::write(path, content).expect("write file");
}

/// A project with one Prisma and one Drizzle check that no constraint covers.
fn project() -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    write_file(
        root,
        "package.json",
        r#"{"name": "unique-demo", "private": true, "main": "src/index.ts"}"#,
    );
    write_file(
        root,
        "src/index.ts",
        "export { subscribe } from \"./subscribe\";\nexport { joinTeam } from \"./join-team\";\n",
    );
    write_file(root, "prisma/schema.prisma", PRISMA_SCHEMA);
    write_file(root, "src/subscribe.ts", SUBSCRIBE);
    write_file(root, "src/schema.ts", DRIZZLE_SCHEMA);
    write_file(root, "src/join-team.ts", JOIN_TEAM);
    dir
}

fn findings(root: &Path) -> Vec<Value> {
    let output = run_fallow_in_root(
        "dead-code",
        root,
        &[
            "--only-rules",
            "missing-unique-constraint",
            "--format",
            "json",
            "--quiet",
        ],
    );
    parse_analysis(&output)["missing_unique_constraints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn paths(root: &Path) -> Vec<String> {
    findings(root)
        .iter()
        .map(|finding| finding["path"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn reports_a_prisma_and_a_drizzle_check_without_a_constraint() {
    let dir = project();
    let found = findings(dir.path());
    assert_eq!(found.len(), 2, "{found:#?}");

    let drizzle = &found[0];
    assert_eq!(drizzle["path"], "src/join-team.ts");
    assert_eq!(drizzle["line"], 10);
    assert_eq!(drizzle["model"], "members");
    assert_eq!(drizzle["table"], "members");
    assert_eq!(drizzle["fields"], serde_json::json!(["teamId", "userId"]));
    assert_eq!(drizzle["schema_path"], "src/schema.ts");

    let prisma = &found[1];
    assert_eq!(prisma["path"], "src/subscribe.ts");
    assert_eq!(prisma["line"], 4);
    assert_eq!(prisma["check_line"], 2);
    assert_eq!(prisma["model"], "Subscription");
    assert_eq!(prisma["schema_path"], "prisma/schema.prisma");
    assert_eq!(prisma["schema_line"], 5);
    assert_eq!(prisma["actions"][0]["type"], "add-unique-constraint");
    assert_eq!(prisma["actions"][0]["auto_fixable"], false);
}

#[test]
fn a_constraint_in_the_schema_or_in_a_migration_covers_the_check() {
    let dir = project();
    let root = dir.path();
    write_file(
        root,
        "prisma/schema.prisma",
        &PRISMA_SCHEMA.replace("DateTime?\n", "DateTime?\n\n  @@unique([planId, userId])\n"),
    );
    assert_eq!(paths(root), ["src/join-team.ts"]);

    write_file(
        root,
        "drizzle/0001_members.sql",
        "CREATE UNIQUE INDEX \"members_key\" ON \"members\" (\"team_id\", \"user_id\") WHERE \"team_id\" IS NOT NULL;\n",
    );
    assert!(paths(root).is_empty());

    write_file(
        root,
        "drizzle/0002_drop.sql",
        "DROP INDEX \"members_key\";\n",
    );
    assert_eq!(paths(root), ["src/join-team.ts"]);
}

/// Two packages can each have a schema with a model of the same name.
#[test]
fn a_schema_of_another_package_does_not_cover_the_check() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    write_file(
        root,
        "package.json",
        r#"{"name": "root", "private": true, "workspaces": ["packages/*"]}"#,
    );
    let covered =
        PRISMA_SCHEMA.replace("DateTime?\n", "DateTime?\n\n  @@unique([userId, planId])\n");
    for (name, schema) in [("a", covered.as_str()), ("b", PRISMA_SCHEMA)] {
        let file = |rel: &str| format!("packages/{name}/{rel}");
        write_file(
            root,
            &file("package.json"),
            &format!(r#"{{"name": "{name}", "main": "src/subscribe.ts"}}"#),
        );
        write_file(root, &file("prisma/schema.prisma"), schema);
        write_file(root, &file("src/subscribe.ts"), SUBSCRIBE);
    }
    let found = findings(root);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0]["path"], "packages/b/src/subscribe.ts");
    assert_eq!(found[0]["schema_path"], "packages/b/prisma/schema.prisma");

    let index = "CREATE UNIQUE INDEX active ON \"Subscription\" (\"userId\", \"planId\") WHERE \"deletedAt\" IS NULL;\n";
    write_file(root, "packages/a/prisma/migrations/1/migration.sql", index);
    assert_eq!(paths(root), ["packages/b/src/subscribe.ts"]);
    write_file(root, "packages/b/prisma/migrations/1/migration.sql", index);
    write_file(
        root,
        "packages/b/prisma/migrations/1/down.sql",
        "DROP INDEX active;\n",
    );
    assert!(paths(root).is_empty());
}

#[test]
fn a_constraint_with_a_null_field_does_not_cover_the_check() {
    let dir = project();
    let root = dir.path();
    write_file(
        root,
        "src/subscribe.ts",
        &SUBSCRIBE.replace(
            "where: { userId, planId }",
            "where: { userId, planId, deletedAt: null }",
        ),
    );
    write_file(
        root,
        "prisma/schema.prisma",
        &PRISMA_SCHEMA.replace(
            "DateTime?\n",
            "DateTime?\n\n  @@unique([userId, planId, deletedAt])\n",
        ),
    );
    let found = findings(root);
    let prisma = found
        .iter()
        .find(|finding| finding["path"] == "src/subscribe.ts")
        .expect("the full constraint permits two rows with NULL");
    assert_eq!(prisma["fields"], serde_json::json!(["userId", "planId"]));
    assert_eq!(prisma["null_fields"], serde_json::json!(["deletedAt"]));
}

#[test]
fn a_suppression_and_an_override_silence_the_rule() {
    let dir = project();
    let root = dir.path();
    write_file(
        root,
        "src/subscribe.ts",
        &SUBSCRIBE.replace(
            "  return prisma",
            "  // fallow-ignore-next-line missing-unique-constraint\n  return prisma",
        ),
    );
    write_file(
        root,
        ".fallowrc.json",
        r#"{"overrides": [{"files": ["src/join-team.ts"], "rules": {"missing-unique-constraint": "off"}}]}"#,
    );
    assert!(paths(root).is_empty());
}

fn audit_json(dir: &Path, extra: &[&str]) -> (i32, Value) {
    let root = dir.to_str().expect("UTF-8 path");
    let mut args = vec![
        "audit", "--root", root, "--base", "main", "--quiet", "--format", "json",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    let json = parse_analysis(&output);
    (output.code, json)
}

#[test]
fn the_audit_gate_fails_on_a_removed_constraint() {
    let dir = project();
    let root = dir.path();
    write_file(
        root,
        "prisma/schema.prisma",
        &PRISMA_SCHEMA.replace("DateTime?\n", "DateTime?\n\n  @@unique([userId, planId])\n"),
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    write_file(root, "prisma/schema.prisma", PRISMA_SCHEMA);

    let (code, json) = audit_json(root, &["--fail-on-weakening=unique-constraint-removed"]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["status"], "fail",
        "{json}"
    );

    let (_, brief) = audit_json(root, &["--brief"]);
    let signals: Vec<&Value> = brief["weakening"]
        .as_array()
        .expect("weakening array")
        .iter()
        .filter(|signal| signal["kind"] == "unique-constraint-removed")
        .collect();
    assert_eq!(signals.len(), 1, "{brief}");
    assert_eq!(signals[0]["file"], "prisma/schema.prisma");
    assert_eq!(
        signals[0]["evidence"],
        "unique constraint on Subscription(userId, planId) removed"
    );

    // A saved brief is an input of `fallow report`.
    let root_path = root.to_str().expect("UTF-8 path");
    let brief = run_fallow_raw(&[
        "audit", "--root", root_path, "--base", "main", "--brief", "--quiet", "--format", "json",
    ]);
    write_file(root, "brief.json", &brief.stdout);
    let brief_path = root.join("brief.json");
    let saved = run_fallow_raw(&[
        "report",
        "--from",
        brief_path.to_str().expect("UTF-8 path"),
        "--format",
        "sarif",
    ]);
    assert_eq!(saved.code, 0, "{}", saved.stderr);
}

/// The schema cannot express a partial index, so only the migrations have it.
#[test]
fn the_audit_gate_fails_on_a_unique_index_that_a_migration_drops() {
    let dir = project();
    let root = dir.path();
    write_file(
        root,
        "prisma/migrations/1_active/migration.sql",
        "CREATE UNIQUE INDEX active ON \"Subscription\" (\"userId\", \"planId\") WHERE \"deletedAt\" IS NULL;\n",
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    let gate = ["--fail-on-weakening=unique-constraint-removed"];
    write_file(
        root,
        "prisma/migrations/2_drop/migration.sql",
        "DROP INDEX active;\n",
    );
    let (code, json) = audit_json(root, &gate);
    assert_eq!(code, 1, "{json}");

    write_file(
        root,
        "prisma/migrations/2_drop/migration.sql",
        "DROP INDEX active;\nCREATE UNIQUE INDEX active2 ON \"Subscription\" (\"userId\", \"planId\");\n",
    );
    let (code, json) = audit_json(root, &gate);
    assert_eq!(code, 0, "{json}");
}

/// The base run in memory reads the Drizzle tables of the head from disk. It
/// would report the finding as inherited.
#[test]
fn a_changed_drizzle_table_makes_the_finding_introduced() {
    let dir = project();
    let root = dir.path();
    write_file(
        root,
        "src/schema.ts",
        &DRIZZLE_SCHEMA
            .replace("text }", "text, unique }")
            .replace("\n});", "\n}, (t) => [unique().on(t.teamId, t.userId)]);"),
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    write_file(root, "src/schema.ts", DRIZZLE_SCHEMA);
    write_file(root, "src/join-team.ts", &format!("{JOIN_TEAM}// edited\n"));

    let (_, json) = audit_json(root, &[]);
    let findings = json
        .pointer("/dead_code/missing_unique_constraints")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("missing_unique_constraints: {json}"));
    assert_eq!(findings.len(), 1, "{json}");
    assert_eq!(findings[0]["introduced"], true, "{json}");
}
