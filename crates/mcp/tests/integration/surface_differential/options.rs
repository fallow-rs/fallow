//! Each config option in [`CASES`] must have the same effect on each CLI
//! output format, the MCP server, and the language server.
//!
//! Every dotted option path in `schema.json` belongs either in [`CASES`] or in
//! `pending_options.txt`. Adding an option to `schema.json` without listing it
//! in one of those two places fails
//! [`each_option_of_the_schema_has_a_case_or_is_pending`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::project::{Project, materialize};
use super::surfaces::{self, Mcp, Row};

/// `(option path, JSON value, command)`.
type Case = (&'static str, &'static str, &'static str);

const CASES: &[Case] = &[
    (
        "contractConsumers",
        r#"[{"spec":"openapi.json","clients":["ios/**/*.swift"],"handlers":["src/routes/**/*.ts"]}]"#,
        "dead-code",
    ),
    ("creditMergedNamespaces", "true", "dead-code"),
    ("duplication.minTokens", "120", "duplication"),
    ("duplication.near", "true", "duplication"),
    ("duplication.skipLocal", "true", "duplication"),
    (
        "duplication.tests.profile",
        r#""report-only""#,
        "duplication",
    ),
    ("health.maxCyclomatic", "5", "health"),
    ("ignoreDependencies", r#"["left-pad"]"#, "dead-code"),
    ("ignoreExportsUsedInFile.unusedExports", "true", "dead-code"),
    ("ignorePatterns", r#"["src/orphan.ts"]"#, "dead-code"),
    ("includeEntryExports", "true", "dead-code"),
    ("production.deadCode", "true", "dead-code"),
    ("rules.test-only-file", r#""warn""#, "dead-code"),
    (
        "rules.unconsumed-workspace-export",
        r#""warn""#,
        "dead-code",
    ),
    ("rules.unused-package-import", r#""warn""#, "dead-code"),
    ("rules.missing-package-target", r#""warn""#, "dead-code"),
    ("rules.unused-export", r#""off""#, "dead-code"),
    (
        "rules.unused-frozen-object-member",
        r#""warn""#,
        "dead-code",
    ),
    ("rules.unused-return-key", r#""warn""#, "dead-code"),
    ("rules.unused-argument-key", r#""warn""#, "dead-code"),
    ("rules.absent-component-slot", r#""warn""#, "dead-code"),
    ("rules.absent-component-listener", r#""warn""#, "dead-code"),
    ("rules.write-outside-transaction", r#""off""#, "dead-code"),
];

const COMMANDS: [&str; 3] = ["dead-code", "duplication", "health"];
const EDITOR: &str = "editor";
const MCP: &str = "mcp";

const FORMATS: [&str; 11] = [
    "human",
    "sarif",
    "compact",
    "markdown",
    "codeclimate",
    "pr-comment-github",
    "pr-comment-gitlab",
    "review-github",
    "review-gitlab",
    "github-annotations",
    "github-summary",
];

const NEAR_IS_ADVISORY: &str = "near matches are advisory, and this format lists only findings";
const TEST_PROFILE_IS_REPORT_ONLY: &str =
    "test-harness profile is report-only, and this format lists only gating findings";

/// Known gaps where a surface does not show an option's effect.
///
/// Each entry is `(option path, surface name, reason)`. A test fails if an
/// entry is missing for an actual gap or if a listed gap starts passing.
const GAPS: &[(&str, &str, &str)] = &[
    (
        "duplication.near",
        EDITOR,
        "defect: the editor drops near matches",
    ),
    ("duplication.near", "sarif", NEAR_IS_ADVISORY),
    ("duplication.near", "compact", NEAR_IS_ADVISORY),
    ("duplication.near", "codeclimate", NEAR_IS_ADVISORY),
    ("duplication.near", "pr-comment-github", NEAR_IS_ADVISORY),
    ("duplication.near", "pr-comment-gitlab", NEAR_IS_ADVISORY),
    ("duplication.near", "review-github", NEAR_IS_ADVISORY),
    ("duplication.near", "review-gitlab", NEAR_IS_ADVISORY),
    ("duplication.near", "github-annotations", NEAR_IS_ADVISORY),
    ("duplication.near", "github-summary", NEAR_IS_ADVISORY),
    (
        "duplication.tests.profile",
        EDITOR,
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "duplication.tests.profile",
        "sarif",
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "duplication.tests.profile",
        "compact",
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "duplication.tests.profile",
        "codeclimate",
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "duplication.tests.profile",
        "pr-comment-github",
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "duplication.tests.profile",
        "pr-comment-gitlab",
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "duplication.tests.profile",
        "review-github",
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "duplication.tests.profile",
        "review-gitlab",
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "duplication.tests.profile",
        "github-annotations",
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "duplication.tests.profile",
        "github-summary",
        TEST_PROFILE_IS_REPORT_ONLY,
    ),
    (
        "health.maxCyclomatic",
        EDITOR,
        "the editor shows complexity as a code lens, not as a diagnostic",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum View {
    Rows(BTreeSet<Row>),
    Text(String),
}

#[derive(Debug)]
struct Effect {
    added: BTreeSet<Row>,
    removed: BTreeSet<Row>,
}

fn branches(name: &str, count: usize) -> String {
    let mut source = format!(
        "export function {name}(items: number[]): number {{\n  let total = 0;\n  for (const item of items) {{\n"
    );
    for index in 0..count {
        let divisor = index + 2;
        let _ = writeln!(
            source,
            "    if (item % {divisor} === 0) {{\n      total += item * {divisor};\n    }} else {{\n      total -= item + {divisor};\n    }}"
        );
    }
    source.push_str("  }\n  return total;\n}\n");
    source
}

fn close(name: &str, extra: &str) -> String {
    format!(
        "export function {name}(items: number[]): number {{\n\
         \x20 let sum = 0;\n\
         \x20 for (const item of items) {{\n\
         \x20   if (item > 10) {{\n\
         \x20     sum += item + 1;\n\
         \x20   }} else {{\n\
         \x20     sum -= item + 2;\n\
         \x20   }}\n\
         \x20   sum += item & 3;\n\
         {extra}\
         \x20   if (item > 20) {{\n\
         \x20     sum += item * 3;\n\
         \x20   }} else {{\n\
         \x20     sum -= item * 4;\n\
         \x20   }}\n\
         \x20   sum += item & 7;\n\
         \x20 }}\n\
         \x20 return sum;\n\
         }}\n"
    )
}

fn project() -> Project {
    let mut project = Project::default();
    project.file(
        "package.json",
        serde_json::to_string_pretty(&json!({
            "name": "options",
            "private": true,
            "type": "module",
            "main": "src/index.ts",
            "workspaces": ["packages/*"],
            "scripts": {
                "test": "vitest"
            },
            "dependencies": {
                "left-pad": "^1.3.0",
                "vue": "^3.5.0"
            },
            "devDependencies": {
                "vitest": "^5.1.2"
            }
        }))
        .expect("serialize package.json"),
    );
    project.file(
        "src/index.ts",
        "import { used, palette } from './lib';\n\
         import { greet } from './greet';\n\
         import { copyA } from './copies/a';\n\
         import { copyB } from './copies/b';\n\
         import { closeA } from './near/a';\n\
         import { closeB } from './far/b';\n\
         import { branchy } from './branchy';\n\
         import { pay } from './pay';\n\
         import App from './App.vue';\n\
         const stats = () => ({ used, extra: 1 });\n\
         console.log(stats().used, palette.used);\n\
         const name = (input) => input.name;\n\
         console.log(name({ name: used, extra: 1 }));\n\
         export const run = () => [used, greet, copyA, copyB, closeA, closeB, branchy, pay, App];\n",
    );
    project.file(
        "src/App.vue",
        "<script setup>import Notice from './Notice.vue';</script>\n\
         <template><main><Notice /></main></template>\n",
    );
    project.file(
        "src/Notice.vue",
        "<script setup>const emit = defineEmits(['reset']);</script>\n\
         <template><p @click=\"emit('reset')\"><slot name=\"footer\">End</slot></p></template>\n",
    );
    project.file(
        "src/greet.ts",
        "export declare namespace greet {\n\
         \x20 interface Options {\n\
         \x20   name: string;\n\
         \x20 }\n\
         }\n\
         export const greet = ({ name }: greet.Options) => `Hello ${name}`;\n",
    );
    project.file(
        "src/lib.ts",
        "export const used = 1;\n\
         export const spare = 2;\n\
         export const local = 3;\n\
         export const palette = Object.freeze({ used: 1, unused: 2 });\n\
         console.log(local);\n",
    );
    project.file(
        "src/only.test.ts",
        "import { spare } from './lib';\nimport { onlyForTest } from './test-only';\nconsole.log(spare, onlyForTest);\n",
    );
    project.file("src/test-only.ts", "export const onlyForTest = 1;\n");
    project.file(
        "packages/shared/package.json",
        serde_json::to_string_pretty(&json!({
            "name": "@options/shared",
            "private": true,
            "exports": {
                "./legacy": "./src/legacy.ts",
                "./missing": "./src/missing.ts"
            },
            "imports": {
                "#unused": "./src/legacy.ts"
            }
        }))
        .expect("serialize workspace package.json"),
    );
    project.file(
        "packages/shared/src/legacy.ts",
        "export const legacy = 1;\n",
    );
    project.file("src/orphan.ts", "export const orphan = true;\n");
    project.file(
        "src/pay.ts",
        "export const pay = (prisma: any) =>\n\
         \x20 prisma.$transaction(async (tx: any) => {\n\
         \x20   await tx.order.create({ data: {} });\n\
         \x20   await prisma.payment.create({ data: {} });\n\
         \x20 });\n",
    );
    project.file(
        "openapi.json",
        r#"{"openapi":"3.0.3","paths":{"/users/{id}":{"get":{"operationId":"getUserProfile"}}}}"#,
    );
    project.file(
        "src/routes/users.ts",
        "export async function getUserProfile() { return {}; }\n",
    );
    project.file(
        "ios/Client.swift",
        "func load() { client.getUserProfile() }\n",
    );

    let mut branchy = String::from("export function branchy(n: number): number {\n");
    for index in 0..12 {
        let _ = writeln!(branchy, "  if (n === {index}) return {};", index + 1);
    }
    branchy.push_str("  return 0;\n}\n");
    project.file("src/branchy.ts", branchy);

    project.file("src/copies/a.ts", branches("copyA", 3));
    project.file("src/copies/b.ts", branches("copyB", 3));
    let test_copy = format!(
        "{}console.log(testCopy([1]));\n",
        branches("testCopy", 4).replacen("export ", "", 1)
    );
    project.file("src/copies/a.test.ts", test_copy.clone());
    project.file("src/copies/b.test.ts", test_copy);
    project.file("src/near/a.ts", close("closeA", ""));
    project.file("src/far/b.ts", close("closeB", "    sum ^= item;\n"));
    project
}

fn strip_rule(rule: &str) -> String {
    rule.strip_prefix("fallow/").unwrap_or(rule).to_owned()
}

fn push_instances(rows: &mut BTreeSet<Row>, instances: Option<&Vec<Value>>) {
    let Some(instances) = instances else {
        return;
    };
    for instance in instances {
        let Some(file) = instance["file"].as_str() else {
            continue;
        };
        let line = instance["start_line"].as_u64().unwrap_or(1);
        rows.insert(("code-duplication".to_owned(), file.to_owned(), line));
    }
}

fn report_rows(report: &Value) -> BTreeSet<Row> {
    let mut rows = BTreeSet::new();
    if let Some(findings) = report["findings"].as_array() {
        for finding in findings {
            let Some(rule) = finding["rule"].as_str() else {
                continue;
            };
            let rule = strip_rule(rule);
            if rule == "code-duplication" {
                push_instances(&mut rows, finding["details"]["instances"].as_array());
            } else {
                let path = finding["location"]["path"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let line = finding["location"]["line"].as_u64().unwrap_or(1);
                rows.insert((rule, path, line));
            }
        }
    }
    if let Some(groups) = report["near_clone_groups"].as_array() {
        for group in groups {
            push_instances(&mut rows, group["instances"].as_array());
        }
    }
    if let Some(groups) = report["test_harness_profile"]["clone_groups"].as_array() {
        for group in groups {
            push_instances(&mut rows, group["instances"].as_array());
        }
    }
    rows
}

fn sarif_rows(report: &Value) -> BTreeSet<Row> {
    let mut rows = BTreeSet::new();
    if let Some(results) = report["runs"][0]["results"].as_array() {
        for result in results {
            let Some(rule) = result["ruleId"].as_str() else {
                continue;
            };
            let location = &result["locations"][0]["physicalLocation"];
            let path = location["artifactLocation"]["uri"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let line = location["region"]["startLine"].as_u64().unwrap_or(1);
            rows.insert((strip_rule(rule), path, line));
        }
    }
    rows
}

fn codeclimate_rows(report: &Value) -> BTreeSet<Row> {
    let mut rows = BTreeSet::new();
    if let Some(items) = report.as_array() {
        for item in items {
            let Some(rule) = item["check_name"].as_str() else {
                continue;
            };
            let path = item["location"]["path"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let line = item["location"]["lines"]["begin"].as_u64().unwrap_or(1);
            rows.insert((strip_rule(rule), path, line));
        }
    }
    rows
}

fn format_view(root: &Path, command: &str, format: &str) -> View {
    let output = surfaces::command(&crate::fallow_binary(), &[])
        .args([
            command,
            "--no-cache",
            "--quiet",
            "--format",
            format,
            "--root",
        ])
        .arg(root)
        .current_dir(root)
        .output()
        .expect("run fallow");
    assert!(
        matches!(output.status.code(), Some(0 | 1)),
        "fallow {command} --format {format} failed with {:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    match format {
        "sarif" => {
            let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
                panic!(
                    "fallow {command} --format sarif prints JSON ({error}): {}",
                    String::from_utf8_lossy(&output.stdout)
                )
            });
            View::Rows(sarif_rows(&value))
        }
        "codeclimate" => {
            let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
                panic!(
                    "fallow {command} --format codeclimate prints JSON ({error}): {}",
                    String::from_utf8_lossy(&output.stdout)
                )
            });
            View::Rows(codeclimate_rows(&value))
        }
        _ => View::Text(String::from_utf8_lossy(&output.stdout).into_owned()),
    }
}

fn write_config(root: &Path, config: &Value) {
    let path = root.join(".fallowrc.json");
    let text = serde_json::to_string_pretty(config).expect("serialize config");
    std::fs::write(path, text).expect("write .fallowrc.json");
}

fn case_config(option: &str, raw_value: &str) -> Value {
    let value: Value = serde_json::from_str(raw_value)
        .unwrap_or_else(|error| panic!("invalid JSON value for {option}: {error}"));
    let mut parts = option.rsplit('.');
    let mut current = value;
    for part in parts.by_ref() {
        let mut map = Map::new();
        map.insert(part.to_owned(), current);
        current = Value::Object(map);
    }
    current
}

fn cli_rows(root: &Path, command: &str) -> BTreeSet<Row> {
    report_rows(&surfaces::cli(root, &[command, "--no-cache"], &[]))
}

fn shows(effect: &Effect, old: &View, new: &View) -> bool {
    match (old, new) {
        (View::Rows(old_rows), View::Rows(new_rows)) => {
            let added: BTreeSet<Row> = new_rows.difference(old_rows).cloned().collect();
            let removed: BTreeSet<Row> = old_rows.difference(new_rows).cloned().collect();
            effect.added == added && effect.removed == removed
        }
        (View::Text(old_text), View::Text(new_text)) => old_text != new_text,
        _ => panic!("mismatched view variants"),
    }
}

fn gap_reason(option: &str, surface: &str) -> Option<&'static str> {
    GAPS.iter()
        .find(|(gap_option, gap_surface, _)| *gap_option == option && *gap_surface == surface)
        .map(|(_, _, reason)| *reason)
}

fn check(mut views: impl FnMut(&Path, &str) -> BTreeMap<&'static str, View>) {
    let checkout = materialize(&project());
    let root = &checkout.root;

    write_config(root, &json!({}));
    let base_cli: BTreeMap<&str, BTreeSet<Row>> = COMMANDS
        .iter()
        .map(|&command| (command, cli_rows(root, command)))
        .collect();
    let base_views: BTreeMap<&str, BTreeMap<&'static str, View>> = COMMANDS
        .iter()
        .map(|&command| (command, views(root, command)))
        .collect();

    let mut failures = Vec::new();
    for &(option, raw_value, command) in CASES {
        write_config(root, &case_config(option, raw_value));
        let new_cli = cli_rows(root, command);
        let old_cli = &base_cli[command];
        let effect = Effect {
            added: new_cli.difference(old_cli).cloned().collect(),
            removed: old_cli.difference(&new_cli).cloned().collect(),
        };
        assert!(
            !effect.added.is_empty() || !effect.removed.is_empty(),
            "{option} had no effect on CLI JSON for {command}"
        );

        let new_views = views(root, command);
        for (surface, old_view) in &base_views[command] {
            let new_view = &new_views[surface];
            let shown = shows(&effect, old_view, new_view);
            match (shown, gap_reason(option, surface)) {
                (true, None) | (false, Some(_)) => {}
                (false, None) => failures.push(format!(
                    "{option} on {surface} ({command}): expected effect {effect:?}, but surface did not show it"
                )),
                (true, Some(reason)) => failures.push(format!(
                    "{option} on {surface} ({command}): listed in GAPS ({reason}), but surface now shows the effect"
                )),
            }
        }
    }

    assert!(
        failures.is_empty(),
        "option differential failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn each_option_has_the_same_effect_in_each_format() {
    check(|root, command| {
        FORMATS
            .iter()
            .map(|&format| (format, format_view(root, command, format)))
            .collect()
    });
}

#[test]
fn each_option_has_the_same_effect_on_each_server() {
    let outside = tempfile::tempdir().expect("mcp process dir");
    let mut mcp = Mcp::start(outside.path(), &[]);
    check(|root, command| {
        let mut views = BTreeMap::new();
        let report = mcp.call(
            "analyze",
            root,
            &json!({ "kind": command, "no_cache": true }),
        );
        views.insert(MCP, View::Rows(report_rows(&report)));
        views.insert(EDITOR, View::Rows(surfaces::lsp_rows(root, "src/index.ts")));
        views
    });
}

fn collect_object_properties<'a>(
    node: &'a Value,
    defs: &'a Map<String, Value>,
    seen_refs: &BTreeSet<String>,
    out: &mut BTreeMap<String, (&'a Value, BTreeSet<String>)>,
) {
    if let Some(reference) = node.get("$ref").and_then(Value::as_str)
        && let Some(name) = reference.strip_prefix("#/$defs/")
    {
        if seen_refs.contains(name) {
            return;
        }
        if let Some(target) = defs.get(name) {
            let mut next_seen = seen_refs.clone();
            next_seen.insert(name.to_owned());
            collect_object_properties(target, defs, &next_seen, out);
        }
        return;
    }

    if let Some(properties) = node.get("properties").and_then(Value::as_object) {
        for (key, value) in properties {
            out.entry(key.clone())
                .or_insert_with(|| (value, seen_refs.clone()));
        }
    }

    for combiner in ["anyOf", "oneOf", "allOf"] {
        if let Some(branches) = node.get(combiner).and_then(Value::as_array) {
            for branch in branches {
                collect_object_properties(branch, defs, seen_refs, out);
            }
        }
    }
}

fn walk_schema_options(
    prefix: &str,
    node: &Value,
    defs: &Map<String, Value>,
    seen_refs: &BTreeSet<String>,
    options: &mut BTreeSet<String>,
) {
    let mut properties = BTreeMap::new();
    collect_object_properties(node, defs, seen_refs, &mut properties);
    if properties.is_empty() {
        if !prefix.is_empty() {
            options.insert(prefix.to_owned());
        }
        return;
    }
    for (key, (child, child_seen)) in properties {
        let next = if prefix.is_empty() {
            key
        } else {
            format!("{prefix}.{key}")
        };
        walk_schema_options(&next, child, defs, &child_seen, options);
    }
}

fn schema_options() -> BTreeSet<String> {
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let schema_path = Path::new(&manifest_dir).join("../../schema.json");
    let text = std::fs::read_to_string(&schema_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", schema_path.display()));
    let schema: Value = serde_json::from_str(&text).expect("parse schema.json");
    let empty = Map::new();
    let defs = schema
        .get("$defs")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let mut options = BTreeSet::new();
    walk_schema_options("", &schema, defs, &BTreeSet::new(), &mut options);
    options
}

fn pending_options() -> BTreeSet<String> {
    let lines: Vec<String> = include_str!("pending_options.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
    let unique: BTreeSet<String> = lines.iter().cloned().collect();
    assert_eq!(
        lines.len(),
        unique.len(),
        "pending_options.txt must not contain duplicate entries"
    );
    unique
}

#[test]
fn each_option_of_the_schema_has_a_case_or_is_pending() {
    let schema = schema_options();
    let cases: BTreeSet<String> = CASES
        .iter()
        .map(|(option, _, _)| (*option).to_owned())
        .collect();
    let pending = pending_options();

    let overlap: Vec<&String> = cases.intersection(&pending).collect();
    assert!(
        overlap.is_empty(),
        "options listed in both CASES and pending_options.txt: {overlap:?}"
    );

    let covered: BTreeSet<String> = cases.union(&pending).cloned().collect();
    let stale: Vec<&String> = covered.difference(&schema).collect();
    assert!(
        stale.is_empty(),
        "options in CASES or pending_options.txt that are not in schema.json: {stale:?}"
    );

    let uncovered: Vec<&String> = schema.difference(&covered).collect();
    assert!(
        uncovered.is_empty(),
        "options in schema.json missing from both CASES and pending_options.txt: {uncovered:?}"
    );
}

#[test]
fn each_gap_names_a_case_and_a_surface() {
    let cases: BTreeSet<&str> = CASES.iter().map(|(option, _, _)| *option).collect();
    let mut surfaces: BTreeSet<&str> = FORMATS.into_iter().collect();
    surfaces.insert(MCP);
    surfaces.insert(EDITOR);

    for &(option, surface, reason) in GAPS {
        assert!(
            cases.contains(option),
            "GAPS entry names unknown option {option:?}"
        );
        assert!(
            surfaces.contains(surface),
            "GAPS entry names unknown surface {surface:?}"
        );
        assert!(
            !reason.trim().is_empty(),
            "GAPS entry for {option} on {surface} needs a reason"
        );
    }
}
