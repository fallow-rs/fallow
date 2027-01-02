//! `override-rule-ineffective`: the `overrides` rules that cannot change a
//! result (issue #4065).
//!
//! Each table row runs the rule three ways. A positive control proves that
//! the fixture has the finding. The override run proves that the override
//! changes nothing and that fallow reports it. The remedy run proves that the
//! mechanism that the message names clears the finding.

use std::path::Path;

use serde_json::{Value, json};

use crate::common::{CommandOutput, commit_all, fixture_path, git, parse_analysis, run_fallow_raw};

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    std::fs::write(path, content).expect("write file");
}

fn set_config(root: &Path, config: &Value) {
    write(root, ".fallowrc.json", &config.to_string());
}

fn run(root: &Path, args: &[&str]) -> CommandOutput {
    let root = root.to_string_lossy();
    // `--root` is a global option, so it can follow the options of a command
    // and also start a bare run.
    let mut all = args.to_vec();
    all.extend(["--root", root.as_ref()]);
    run_fallow_raw(&all)
}

fn json_run(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["dead-code", "--format", "json", "--quiet"];
    args.extend_from_slice(extra);
    parse_analysis(&run(root, &args))
}

fn count(envelope: &Value, key: &str) -> usize {
    envelope[key].as_array().map_or(0, Vec::len)
}

/// `(rule, files, reason)` of each `override-rule-ineffective` entry.
fn entries(envelope: &Value) -> Vec<(String, Vec<String>, String)> {
    envelope["workspace_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|diagnostic| diagnostic["kind"] == "override-rule-ineffective")
        .map(|diagnostic| {
            (
                diagnostic["rule"].as_str().expect("rule").to_owned(),
                diagnostic["files"]
                    .as_array()
                    .expect("files")
                    .iter()
                    .map(|file| file.as_str().expect("glob").to_owned())
                    .collect(),
                diagnostic["reason"].as_str().expect("reason").to_owned(),
            )
        })
        .collect()
}

fn entry(rule: &str, glob: &str, reason: &str) -> (String, Vec<String>, String) {
    (rule.to_owned(), vec![glob.to_owned()], reason.to_owned())
}

fn override_off(rule: &str, glob: &str) -> Value {
    json!({ "files": [glob], "rules": { rule: "off" } })
}

fn issue_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","devDependencies":{"left-pad":"1.3.0"}}"#,
    );
    write(root, "src/index.js", "export const app = 1;\n");
    write(
        root,
        "tools/report.js",
        "import leftPad from 'left-pad';\n\nconsole.log(leftPad('x', 4));\n",
    );
    write(
        root,
        "node_modules/left-pad/package.json",
        r#"{"name":"left-pad","version":"1.3.0"}"#,
    );
    set_config(
        root,
        &json!({
            "entry": ["src/index.js", "tools/*.js"],
            "rules": { "dev-dependency-in-production": "error" },
            "overrides": [override_off("dev-dependency-in-production", "tools/**")],
        }),
    );
    dir
}

#[test]
fn finding_repro_reports_the_override_and_keeps_the_finding() {
    let dir = issue_project();
    let output = run(dir.path(), &["dead-code", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 1, "the finding still fails: {}", output.stdout);
    let envelope = parse_analysis(&output);
    assert_eq!(count(&envelope, "dev_dependencies_in_production"), 1);
    assert_eq!(
        entries(&envelope),
        vec![entry(
            "dev-dependency-in-production",
            "tools/**",
            "project-level"
        )]
    );
    let diagnostic = envelope["workspace_diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .find(|diagnostic| diagnostic["kind"] == "override-rule-ineffective")
        .expect("entry");
    assert_eq!(diagnostic["path"], ".");
    assert_ne!(diagnostic["degrades_analysis"], true);
    assert_eq!(
        diagnostic["message"],
        "overrides.rules.dev-dependency-in-production has no effect for files matching \
         [tools/**]: dev-dependency-in-production is a project-level rule, so fallow reads \
         only the top-level severity. To hide one package, add it to `ignoreDependencies`. That \
         entry applies to the whole project. To change the rule for all packages, set \
         `rules.dev-dependency-in-production`."
    );
}

/// One finding for each project-level rule. `--production` shows
/// `type-only-dependency`, so that row has its own test.
fn project_level_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"r","private":true,"type":"module","main":"src/index.ts",
            "dependencies":{"un-prod":"1.0.0","only-type":"1.0.0","only-test":"1.0.0"},
            "devDependencies":{"un-dev":"1.0.0","dev-in-prod":"1.0.0"},
            "optionalDependencies":{"un-opt":"1.0.0"}}"#,
    );
    write(
        root,
        "pnpm-workspace.yaml",
        "packages:\n  - .\ncatalog:\n  unused-cat: 1.0.0\n",
    );
    for package in [
        "un-prod",
        "only-type",
        "only-test",
        "un-dev",
        "dev-in-prod",
        "un-opt",
    ] {
        write(
            root,
            &format!("node_modules/{package}/package.json"),
            &format!(r#"{{"name":"{package}","version":"1.0.0"}}"#),
        );
    }
    write(
        root,
        "src/index.ts",
        "export * from './b1.js';\nimport './a/x.js'; import './a/y.js'; import './t.ts';\n\
         import d from 'dev-in-prod'; import l from 'not-listed'; console.log(d, l);\n",
    );
    write(
        root,
        "src/t.ts",
        "import type { T } from 'only-type'; export type U = T;\n",
    );
    write(
        root,
        "src/index.test.ts",
        "import t from 'only-test'; import { it } from 'node:test'; console.log(t, it);\n",
    );
    write(root, "src/b1.js", "export * from './b2.js';\n");
    write(root, "src/b2.js", "export * from './b1.js';\n");
    write(root, "src/a/x.js", "export const dup = 1;\n");
    write(root, "src/a/y.js", "export const dup = 2;\n");
    dir
}

/// One finding for each rule whose detector needs the top-level rule on.
fn base_off_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"r","private":true,"type":"module","main":"src/index.ts"}"#,
    );
    write(
        root,
        "src/leak.ts",
        "type Hidden = { a: number };\nexport const leak = (): Hidden => ({ a: 1 });\n",
    );
    write(root, "src/orphan.ts", "export const z = 1;\n");
    write(
        root,
        "src/m.ts",
        "export enum E { A, B }\n\
         export class C { a() { return 1; } b() { return 2; } }\n\
         export const used = 1;\n\
         export const dead = 2;\n\
         export type DeadT = string;\n\
         /** @deprecated use other */\n\
         export const D = 3;\n",
    );
    write(root, "src/c1.ts", "import './c2.ts'; export const a = 1;\n");
    write(root, "src/c2.ts", "import './c1.ts'; export const b = 1;\n");
    write(
        root,
        "src/index.ts",
        "import { E, C, used, D } from './m.ts';\n\
         import { leak } from './leak.ts';\n\
         import './c1.ts';\n\
         import './missing-file.ts';\n\
         export const main = () => [E.A, new C().a(), used, D, leak()];\n",
    );
    dir
}

const BASE_OFF_RULES: [(&str, &str); 9] = [
    ("unused-file", "unused_files"),
    ("unused-export", "unused_exports"),
    ("unused-type", "unused_types"),
    ("private-type-leak", "private_type_leaks"),
    ("unused-enum-member", "unused_enum_members"),
    ("unused-class-member", "unused_class_members"),
    ("unresolved-import", "unresolved_imports"),
    ("circular-dependency", "circular_dependencies"),
    ("deprecated-export-in-use", "deprecated_exports_in_use"),
];

#[test]
fn a_raised_override_of_a_top_level_off_rule_is_reported_and_the_remedy_works() {
    let dir = base_off_fixture();
    let root = dir.path();
    for (rule, key) in BASE_OFF_RULES {
        let report = || {
            if key == "circular_dependencies" {
                parse_analysis(&run(root, &["architecture", "--format", "json", "--quiet"]))
            } else {
                json_run(root, &[])
            }
        };
        set_config(root, &json!({ "rules": { rule: "error" } }));
        let control = report();
        assert!(count(&control, key) >= 1, "control for {rule}: {control}");
        assert!(entries(&control).is_empty(), "{rule}: {control}");

        for severity in ["error", "warn"] {
            set_config(
                root,
                &json!({
                    "rules": { rule: "off" },
                    "overrides": [{ "files": ["src/**"], "rules": { rule: severity } }],
                }),
            );
            let raised = report();
            assert_eq!(count(&raised, key), 0, "{rule} {severity}: {raised}");
            assert_eq!(
                entries(&raised),
                vec![entry(rule, "src/**", "base-rule-off")],
                "{rule} {severity}"
            );
        }

        // The remedy: the top-level rule on, and `off` for the other paths.
        set_config(
            root,
            &json!({
                "rules": { rule: "error" },
                "overrides": [override_off(rule, "src/**")],
            }),
        );
        let scoped_off = report();
        assert_eq!(count(&scoped_off, key), 0, "{rule}: {scoped_off}");
        assert!(entries(&scoped_off).is_empty(), "{rule}: {scoped_off}");

        set_config(
            root,
            &json!({
                "rules": { rule: "error" },
                "overrides": [override_off(rule, "other/**")],
            }),
        );
        let other_path = report();
        assert!(count(&other_path, key) >= 1, "{rule}: {other_path}");
        assert!(entries(&other_path).is_empty(), "{rule}: {other_path}");
    }
}

/// What an override does for a rule that is `off` at the top level.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Raised {
    /// It does nothing, so fallow reports the entry.
    Reported,
    /// It turns the rule on, so fallow reports the finding.
    Works,
}
use Raised::{Reported, Works};

/// The arguments of each command that reports the rules of a case.
type Commands = &'static [&'static [&'static str]];

/// Repository fixtures with a finding for each rule, by command.
const FIXTURES: [(&str, Commands, Raised, &[&str]); 36] = [
    (
        "unused-namespace-members",
        &[&["dead-code"], BARE],
        Reported,
        &["unused-namespace-member"],
    ),
    (
        "unused-protected-class-members",
        &[&["dead-code"], BARE],
        Reported,
        &["unused-protected-class-member"],
    ),
    (
        "duplicate-export-aliases",
        &[&["dead-code"], BARE],
        Reported,
        &["namespace-escape", "duplicate-export-alias"],
    ),
    (
        "pinia-inline-store-member",
        &[&["dead-code"], BARE],
        Reported,
        &["unused-store-member"],
    ),
    (
        "unprovided-inject-vue",
        &[&["dead-code"], BARE],
        Reported,
        &["unprovided-inject"],
    ),
    (
        "write-outside-transaction",
        &[&["dead-code"], BARE],
        Works,
        &["write-outside-transaction"],
    ),
    (
        "angular-component-io-inherited",
        &[&["dead-code"], BARE],
        Reported,
        &["unused-component-input", "unused-component-output"],
    ),
    (
        "angular-unrendered-component",
        &[&["dead-code"], BARE],
        Reported,
        &["unrendered-component"],
    ),
    (
        "astro-unused-prop",
        &[&["dead-code"], BARE],
        Reported,
        &["unused-component-prop"],
    ),
    (
        "unused-component-emit",
        &[&["dead-code"], BARE],
        Reported,
        &["unused-component-emit"],
    ),
    (
        "svelte-dead-event",
        &[&["dead-code"], BARE],
        Reported,
        &["unused-svelte-event"],
    ),
    (
        "effect-dead-code",
        &[&["dead-code"], BARE],
        Reported,
        &[
            "unused-effect-layer",
            "unused-tagged-error",
            "unproduced-catch-tag",
        ],
    ),
    (
        "unused-server-action",
        &[&["dead-code"], BARE],
        Reported,
        &["unused-server-action"],
    ),
    (
        "remix-loader-data",
        &[&["dead-code"], BARE],
        Reported,
        &["unused-load-data-key"],
    ),
    (
        "package-cycle-workspace",
        &[&["architecture"], BARE],
        Reported,
        &["package-cycle"],
    ),
    (
        "boundary-violations",
        &[&["dead-code"], BARE],
        Reported,
        &["missing-suppression-reason"],
    ),
    (
        "flow-style-pnpm-workspace",
        &[&["dead-code"], BARE],
        Reported,
        &[
            "empty-catalog-group",
            "unresolved-catalog-reference",
            "unused-dependency-override",
        ],
    ),
    (
        "issue-336-unused-overrides",
        &[&["dead-code"], BARE],
        Reported,
        &["misconfigured-dependency-override"],
    ),
    (
        "invalid-client-export",
        &[&["dead-code"], BARE],
        Reported,
        &["invalid-client-export"],
    ),
    (
        "mixed-client-server-barrel",
        &[&["dead-code"], BARE],
        Reported,
        &["mixed-client-server-barrel"],
    ),
    (
        "misplaced-directive",
        &[&["dead-code"], BARE],
        Reported,
        &["misplaced-directive"],
    ),
    (
        "nextjs-route-tree",
        &[&["dead-code"], BARE],
        Reported,
        &["route-collision", "dynamic-segment-name-conflict"],
    ),
    (
        "ignore-exports-used-in-file",
        &[&["dead-code"]],
        Works,
        &["test-only-export"],
    ),
    (
        "dev-dep-in-prod",
        &[&["dead-code"]],
        Works,
        &["low-signal-test"],
    ),
    (
        "absent-component-prop",
        &[&["dead-code"]],
        Works,
        &["absent-component-prop"],
    ),
    (
        "constant-parameter",
        &[&["dead-code"]],
        Works,
        &["constant-parameter"],
    ),
    (
        "unused-argument-key",
        &[&["dead-code"]],
        Works,
        &["unused-argument-key"],
    ),
    (
        "unused-return-key",
        &[&["dead-code"]],
        Works,
        &["unused-return-key"],
    ),
    (
        "unused-frozen-object-member",
        &[&["dead-code"]],
        Works,
        &["unused-frozen-object-member"],
    ),
    (
        "absent-component-slot",
        &[&["dead-code"]],
        Works,
        &["absent-component-slot"],
    ),
    (
        "absent-component-listener",
        &[&["dead-code"]],
        Works,
        &["absent-component-listener"],
    ),
    (
        "prop-drilling",
        &[&["dead-code"]],
        Works,
        &["prop-drilling"],
    ),
    ("thin-wrapper", &[&["dead-code"]], Works, &["thin-wrapper"]),
    (
        "duplicate-prop-shape",
        &[&["dead-code"]],
        Works,
        &["duplicate-prop-shape"],
    ),
    (
        "complexity-project",
        &[&["health"]],
        Works,
        &["high-crap-score"],
    ),
    (
        "angular-template-complexity",
        &[&["health"]],
        Works,
        &["high-cyclomatic-complexity", "high-cognitive-complexity"],
    ),
];

/// Rules whose own test files run an override against a finding.
const TESTED_ELSEWHERE: [&str; 6] = [
    "boundary-violation",
    "boundary-coverage",
    "boundary-call-violation",
    "test-only-file",
    "untested-file",
    "untested-export",
];

const BARE: &[&str] = &[];
const AUDIT: &[&str] = &["audit", "--base", "main"];
const HEALTH_CSS: &[&str] = &["health", "--css"];

struct Case {
    root: std::path::PathBuf,
    /// The commands that report each rule of the case.
    commands: Commands,
    raised: Raised,
    rules: &'static [&'static str],
    extra: Value,
}

/// A committed project whose edit gives one finding for each CSS rule.
fn styled_project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name":"styled","private":true,"main":"src/index.js"}"#,
    );
    write(
        root,
        "src/index.js",
        "import './app.css';\nimport './card.css';\n\
         document.body.innerHTML = '<p class=\"title spinner\">x</p>';\n",
    );
    let tokens = ":root { --text-size: 1rem; }\n.title { font-size: var(--text-size); }\n";
    write(root, "src/app.css", tokens);
    write(root, "src/card.css", ".title { margin: 0; }\n");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    let block = "color: #112234; padding: 1px; margin: 2px; display: flex; \
                 border: 1px solid red; background: blue;";
    write(
        root,
        "src/app.css",
        &format!(
            "{tokens}.near {{ font-size: 15.75px; }}\n\
             .spinner {{ animation: missing 1s; }}\n.card {{ {block} }}\n\
             #a .b .c .d .e .f > .g {{ color: red !important; }}\n\
             @keyframes never {{ from {{ opacity: 0 }} to {{ opacity: 1 }} }}\n"
        ),
    );
    write(
        root,
        "src/card.css",
        &format!(".title {{ margin: 0; }}\n.other {{ {block} }}\n"),
    );
}

/// A committed project whose edit gives one finding for each audit rule.
fn edited_project(root: &Path) {
    let steps = |name: &str, last: usize| {
        use std::fmt::Write as _;
        let mut body = format!("export function {name}(input: number[]) {{\n");
        for i in 0..14 {
            let add = if i == 5 { last } else { i + 3 };
            writeln!(
                body,
                "  const v{i} = input.map((x) => x * {i} + {add}).filter((y) => y > {i});"
            )
            .expect("write");
        }
        body.push_str(
            "  return [v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13];\n}\n",
        );
        body
    };
    write(
        root,
        "package.json",
        r#"{"name":"d","main":"src/index.ts","dependencies":{}}"#,
    );
    write(root, "src/a.ts", &steps("alpha", 8));
    write(root, "src/b.ts", &steps("beta", 8));
    let index =
        "export * from './a';\nexport * from './b';\nexport const price = (n: number) => n * 2;\n";
    write(root, "src/index.ts", index);
    write(
        root,
        "src/index.test.ts",
        "import { price } from './index';\nit('a', () => { expect(price(1)).toBe(2); });\n",
    );
    write(
        root,
        "prisma/schema.prisma",
        "model User {\n  id Int @id\n  name String\n}\n",
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    write(
        root,
        "prisma/migrations/1_drop/migration.sql",
        "ALTER TABLE \"User\" DROP COLUMN \"name\";\n",
    );
    write(root, "src/a.ts", &steps("alpha", 9));
    write(
        root,
        "src/index.ts",
        &format!(
            "{index}// @ts-ignore\nexport const z = price('x');\n\
             export const m = process.env.NODE_ENV === 'test' ? 1 : 2;\n"
        ),
    );
    write(
        root,
        "src/index.test.ts",
        "import { price } from './index';\nit('a', () => { price(1); });\n",
    );
    write(
        root,
        "package.json",
        r#"{"name":"d","main":"src/index.ts","dependencies":{"left-pad":"1.3.0"}}"#,
    );
}

fn repository_cases() -> impl Iterator<Item = Case> {
    FIXTURES.iter().map(|(fixture, commands, raised, rules)| {
        let root = fixture_path(fixture);
        let extra = std::fs::read_to_string(root.join(".fallowrc.json")).map_or_else(
            |_| json!({}),
            |text| serde_json::from_str(&text).expect("config"),
        );
        Case {
            root,
            commands,
            raised: *raised,
            rules,
            extra,
        }
    })
}

/// Markers, a rule pack, a file length limit and a Prisma schema.
fn local_cases(dir: &Path) -> [Case; 5] {
    let local = dir.join("local");
    write(
        &local,
        "package.json",
        r#"{"name":"p","private":true,"main":"src/index.js"}"#,
    );
    write(
        &local,
        "src/index.js",
        "console.log(Date.now());\n// fallow-ignore-start code-duplication\n\
         // fallow-override-threshold-next-line max-bogus=3 -- reason\nexport function a() { return 1; }\n",
    );
    write(
        &local,
        "pack.json",
        r#"{"version":1,"name":"p","rules":[{"id":"no-clock","kind":"banned-call","callees":["Date.now"]}]}"#,
    );
    let clone_marker = dir.join("clone-marker");
    write(
        &clone_marker,
        "package.json",
        r#"{"name":"m","private":true,"main":"src/index.js"}"#,
    );
    write(
        &clone_marker,
        "src/index.js",
        "// fallow-ignore-next-line code-duplication -- kept\nconsole.log(1);\n",
    );
    let schema = dir.join("schema");
    write(
        &schema,
        "package.json",
        r#"{"name":"s","private":true,"main":"src/index.js"}"#,
    );
    write(
        &schema,
        "prisma/schema.prisma",
        "model User {\n  id Int @id\n  email String\n}\n",
    );
    write(
        &schema,
        "src/index.js",
        "export async function join(prisma, email) {\n  const user = await prisma.user.findFirst({ where: { email } });\n  if (user) return user;\n  return prisma.user.create({ data: { email } });\n}\n",
    );
    [
        Case {
            root: local.clone(),
            commands: &[&["architecture"], BARE],
            raised: Reported,
            rules: &["policy-violation"],
            extra: json!({ "rulePacks": ["local/pack.json"] }),
        },
        Case {
            root: local.clone(),
            commands: &[&["duplication"]],
            raised: Works,
            rules: &["invalid-suppression-marker"],
            extra: json!({}),
        },
        Case {
            root: local,
            commands: &[&["health"]],
            raised: Works,
            rules: &["long-file", "invalid-threshold-override"],
            extra: json!({ "health": { "maxFileLines": 2 } }),
        },
        // Only clone detection reads the override of this rule.
        Case {
            root: clone_marker,
            commands: &[BARE],
            raised: Works,
            rules: &["stale-suppression"],
            extra: json!({}),
        },
        Case {
            root: schema,
            commands: &[&["dead-code"], BARE],
            raised: Works,
            rules: &["missing-unique-constraint"],
            extra: json!({}),
        },
    ]
}

/// Projects with a base commit and an edit.
fn edited_cases(dir: &Path) -> [Case; 4] {
    let edited = dir.join("edited");
    edited_project(&edited);
    let styled = dir.join("styled");
    styled_project(&styled);
    let case = |root: &Path, commands, raised, rules| Case {
        root: root.to_path_buf(),
        commands,
        raised,
        rules,
        extra: json!({}),
    };
    // `health` does not report `css-token-drift`.
    let css: &'static [&'static str] = &[
        "css-token-drift",
        "css-duplicate-block",
        "css-selector-complexity",
        "css-dead-surface",
        "css-broken-reference",
    ];
    [
        case(&styled, &[AUDIT], Reported, css),
        case(&styled, &[HEALTH_CSS], Reported, &css[1..]),
        case(&edited, &[&["duplication"]], Works, &["code-duplication"]),
        case(
            &edited,
            &[AUDIT],
            Works,
            &[
                "weakened-test",
                "added-suppression",
                "test-only-branch",
                "added-dependency",
                "diverged-clone-sibling",
                "dropped-mapped-column",
            ],
        ),
    ]
}

/// The engine tests compare this class with the code that sets the severity.
fn is_project_level(rule: &str) -> bool {
    let rules = serde_json::from_value(json!({ rule: "off" })).expect("rule");
    !fallow_config::project_level_override_rules(&rules).is_empty()
}

/// The rules of `rules` that have a finding in the report, or in a section
/// of a bare or an `audit` report.
fn found(envelope: &Value, rules: &[&'static str]) -> Vec<&'static str> {
    const LISTS: [&str; 6] = [
        "/findings",
        "/dead_code/findings",
        "/architecture/findings",
        "/duplication/findings",
        "/health/findings",
        "/diff_risk/findings",
    ];
    let reported = |rule: &str| {
        LISTS
            .iter()
            .filter_map(|list| envelope.pointer(list)?.as_array())
            .flatten()
            .any(|finding| finding["rule"] == rule)
    };
    rules
        .iter()
        .copied()
        .filter(|rule| reported(rule))
        .collect()
}

/// Each rule runs on a fixture, so the class that decides the diagnostic
/// cannot differ from what the override does (issue #7316).
#[test]
fn the_entry_matches_what_a_raised_override_does_for_each_rule() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let config_path = dir.path().join("config.json");
    let mut tested: Vec<&str> = TESTED_ELSEWHERE.to_vec();
    tested.extend(BASE_OFF_RULES.iter().map(|(rule, _)| *rule));
    for Case {
        root,
        commands,
        raised,
        rules,
        extra,
    } in repository_cases()
        .chain(local_cases(dir.path()))
        .chain(edited_cases(dir.path()))
    {
        let report = |command: &[&str], top_level: &str, in_override: Option<&str>| -> Value {
            let set = |severity: &str| -> serde_json::Map<String, Value> {
                rules
                    .iter()
                    .map(|rule| ((*rule).to_owned(), json!(severity)))
                    .collect()
            };
            let mut config = extra.clone();
            for (rule, severity) in set(top_level) {
                config["rules"][rule] = severity;
            }
            config["overrides"] = in_override.map_or_else(
                || json!([]),
                |severity| json!([{ "files": ["**/*"], "rules": set(severity) }]),
            );
            std::fs::write(&config_path, config.to_string()).expect("write config");
            let config_arg = config_path.to_string_lossy();
            let mut all = command.to_vec();
            all.extend([
                "--config",
                config_arg.as_ref(),
                "--no-cache",
                "--format",
                "json",
                "--quiet",
            ]);
            serde_json::from_str(&run(&root, &all).stdout).expect("report")
        };
        let mut expected = rules.to_vec();
        expected.sort_unstable();
        for command in commands {
            let name = format!("{} {command:?}", root.display());
            assert_eq!(
                found(&report(command, "warn", None), rules),
                rules,
                "control for {name}"
            );

            let result = report(command, "off", Some("error"));
            let mut listed: Vec<String> = entries(&result)
                .into_iter()
                .map(|(rule, ..)| rule)
                .collect();
            listed.sort_unstable();
            match raised {
                Reported => {
                    assert!(found(&result, rules).is_empty(), "{name}: {result}");
                    // `health` carries no entry of this kind.
                    if command.first() != Some(&"health") {
                        assert_eq!(listed, expected, "{name}");
                    }
                }
                Works => {
                    assert_eq!(found(&result, rules), rules, "{name}");
                    assert!(listed.is_empty(), "{name}: {listed:?}");
                }
            }
        }
        tested.extend(rules);
    }

    let untested: Vec<&str> = fallow_types::rules::RULES
        .iter()
        .filter(|row| !row.inventory && row.docs_category != "security")
        .map(|row| row.code)
        .filter(|rule| !tested.contains(rule) && !is_project_level(rule))
        .collect();
    assert!(untested.is_empty(), "add a fixture for {untested:?}");
}

/// An override that lowers a rule or repeats its top-level severity takes
/// nothing from the user, so it gives no entry.
#[test]
fn a_lowered_or_repeated_severity_reports_no_entry() {
    let dir = base_off_fixture();
    let root = dir.path();
    let set = |severity: &str| -> serde_json::Map<String, Value> {
        fallow_types::rules::RULES
            .iter()
            .filter(|row| !row.inventory && !is_project_level(row.code))
            .map(|row| (row.code.to_owned(), json!(severity)))
            .collect()
    };
    for (top_level, in_override) in [
        ("off", "off"),
        ("warn", "warn"),
        ("warn", "error"),
        ("warn", "off"),
    ] {
        set_config(
            root,
            &json!({
                "rules": set(top_level),
                "overrides": [{ "files": ["src/**"], "rules": set(in_override) }],
            }),
        );
        let envelope = json_run(root, &[]);
        assert!(
            entries(&envelope).is_empty(),
            "{top_level} {in_override}: {envelope}"
        );
    }
}

/// A selection lets the path override apply only if the project left the rule enabled or unset.
#[test]
fn selection_respects_a_disabled_base_rule_even_with_a_positive_override() {
    let dir = base_off_fixture();
    let root = dir.path();
    for (rule, key, flag, severity) in [
        (
            "private-type-leak",
            "private_type_leaks",
            "--only-rules=private-type-leak",
            "error",
        ),
        (
            "deprecated-export-in-use",
            "deprecated_exports_in_use",
            "--only-rules=deprecated-export-in-use",
            "warn",
        ),
    ] {
        set_config(
            root,
            &json!({
                "rules": { rule: "off" },
                "overrides": [{ "files": ["src/**"], "rules": { rule: severity } }],
            }),
        );
        let without_flag = json_run(root, &[]);
        assert_eq!(
            entries(&without_flag),
            vec![entry(rule, "src/**", "base-rule-off")],
            "control for {flag}"
        );
        let selected = json_run(root, &[flag]);
        assert_eq!(count(&selected, key), 0, "{flag}: {selected}");
        assert_eq!(entries(&selected), entries(&without_flag), "{flag}");
        assert!(
            selected["workspace_diagnostics"]
                .as_array()
                .expect("diagnostics")
                .iter()
                .any(|note| note["kind"] == "requested-rule-off" && note["rule"] == rule),
            "{flag}: {selected}"
        );

        set_config(
            root,
            &json!({"overrides": [{ "files": ["src/**"], "rules": { rule: severity } }]}),
        );
        let unset = json_run(root, &[flag]);
        assert!(entries(&unset).is_empty(), "{flag}: {unset}");
        let findings = unset[key].as_array().expect("findings");
        assert_eq!(findings.len(), 1, "{flag}: {unset}");
        assert_eq!(findings[0]["effective_severity"], severity, "{flag}");
    }
}

/// An override that does work reports nothing. The `duplicate-export` row is
/// the positive control in the same run.
#[test]
fn an_override_with_an_effect_reports_no_entry() {
    let dir = project_level_fixture();
    let root = dir.path();
    set_config(
        root,
        &json!({
            "rules": { "unused-export": "error", "circular-dependency": "error" },
            "overrides": [{
                "files": ["src/**"],
                "rules": {
                    "unused-export": "off",
                    "circular-dependency": "off",
                    "package-cycle": "off",
                    "duplicate-export": "warn",
                },
            }],
        }),
    );
    assert_eq!(
        entries(&json_run(root, &[])),
        vec![entry("duplicate-export", "src/**", "project-level")]
    );
}

#[test]
fn equal_entries_report_once_and_keep_config_order() {
    let dir = project_level_fixture();
    let root = dir.path();
    set_config(
        root,
        &json!({
            "overrides": [
                override_off("re-export-cycle", "src/**"),
                override_off("duplicate-export", "src/**"),
                override_off("re-export-cycle", "src/**"),
                override_off("re-export-cycle", "lib/**"),
            ],
        }),
    );
    assert_eq!(
        entries(&json_run(root, &[])),
        vec![
            entry("re-export-cycle", "src/**", "project-level"),
            entry("duplicate-export", "src/**", "project-level"),
            entry("re-export-cycle", "lib/**", "project-level"),
        ]
    );
}

/// A `--lean` report keeps the first entry, so the order of the rules in one
/// override decides which entry the reader sees.
#[test]
fn a_lean_report_keeps_the_dependency_entry_first() {
    let dir = project_level_fixture();
    let root = dir.path();
    set_config(
        root,
        &json!({
            "overrides": [{
                "files": ["src/**"],
                "rules": { "duplicate-export": "off", "type-only-dependency": "off" },
            }],
        }),
    );
    assert_eq!(
        entries(&json_run(root, &["--lean"])),
        vec![entry("type-only-dependency", "src/**", "project-level")]
    );
}

#[test]
fn a_run_without_dependency_findings_omits_the_dependency_rows() {
    let dir = project_level_fixture();
    let root = dir.path();
    set_config(
        root,
        &json!({
            "overrides": [
                override_off("unused-dependency", "**"),
                override_off("type-only-dependency", "**"),
                override_off("duplicate-export", "**"),
            ],
        }),
    );
    let all = [
        entry("unused-dependency", "**", "project-level"),
        entry("type-only-dependency", "**", "project-level"),
        entry("duplicate-export", "**", "project-level"),
    ];
    assert_eq!(entries(&json_run(root, &[])), all);
    assert_eq!(entries(&json_run(root, &["--production"])), all);
    assert_eq!(entries(&json_run(root, &["--only-rules=unused-deps"])), all);
    assert_eq!(
        entries(&json_run(root, &["--only-rules=unused-export"])),
        all[2..].to_vec()
    );
    assert_eq!(
        entries(&json_run(root, &["--file", "src/index.ts"])),
        all[2..].to_vec()
    );
}

const RULE: &str = "duplicate-export";
const GLOB: &str = "src/**";
const NOTE: &str = "Note: override rule had no effect: duplicate-export for [src/**] \
     (project-level rule; add the file and export names to ignoreExports).";
const MARKDOWN_LINE: &str = "- `duplicate-export` for `src/**`: project-level rule; add the file \
     and export names to ignoreExports";

fn parity_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"parity","private":true,"main":"src/index.ts"}"#,
    );
    write(
        root,
        "src/index.ts",
        "import './a.ts'; import './b.ts';\nexport const main = 1;\n",
    );
    write(root, "src/a.ts", "export const dup = 1;\n");
    write(root, "src/b.ts", "export const dup = 2;\n");
    set_config(root, &json!({ "overrides": [override_off(RULE, GLOB)] }));
    git(root, &["init", "-q"]);
    commit_all(root, "initial");
    write(
        root,
        "src/a.ts",
        "export const dup = 1;\nexport const second = 2;\n",
    );
    dir
}

fn assert_carried(output: &CommandOutput, format: &str, label: &str) {
    let context = format!(
        "{label} --format {format}\nstdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let any_note = output.stderr.contains("Note: override rule");
    match format {
        "json" => {
            let envelope = parse_analysis(output);
            let diagnostics = envelope
                .pointer("/dead_code/workspace_diagnostics")
                .or_else(|| envelope.get("workspace_diagnostics"))
                .expect("diagnostics");
            let found = diagnostics
                .as_array()
                .expect("array")
                .iter()
                .filter(|diagnostic| diagnostic["kind"] == "override-rule-ineffective")
                .count();
            assert_eq!(found, 1, "{context}");
            assert!(!any_note, "{context}");
        }
        "sarif" => {
            let sarif = parse_analysis(output);
            let notification = sarif["runs"]
                .as_array()
                .expect("runs")
                .iter()
                .filter_map(|run| run.pointer("/invocations/0/toolConfigurationNotifications"))
                .flat_map(|notifications| notifications.as_array().expect("array").iter())
                .find(|notification| {
                    notification["descriptor"]["id"] == "override-rule-ineffective"
                })
                .unwrap_or_else(|| panic!("no notification: {context}"));
            assert_eq!(notification["level"], "note", "{context}");
            assert_eq!(
                notification["properties"],
                json!({
                    "setting": "overrides",
                    "rule": RULE,
                    "files": [GLOB],
                    "reason": "project-level",
                }),
                "{context}"
            );
            assert!(!any_note, "{context}");
        }
        "markdown" | "github-summary" | "pr-comment-github" | "pr-comment-gitlab" => {
            assert!(
                output.stdout.contains("## Override rules with no effect"),
                "{context}"
            );
            assert!(output.stdout.contains(MARKDOWN_LINE), "{context}");
            assert!(
                !output.stdout.contains("Redundant config entries"),
                "{context}"
            );
            assert!(!any_note, "{context}");
        }
        "review-github" | "review-gitlab" => {
            let envelope = parse_analysis(output);
            let body = envelope["body"].as_str().unwrap_or_default();
            assert!(
                body.contains("## Override rules with no effect"),
                "{context}"
            );
            assert!(body.contains(MARKDOWN_LINE), "{context}");
            assert!(!any_note, "{context}");
        }
        _ => {
            assert!(output.stderr.contains(NOTE), "{context}");
            assert!(
                !output.stdout.contains("override rule had no effect"),
                "the note stays off stdout: {context}"
            );
        }
    }
}

fn command_args<'a>(command: &'a str, root: &'a str, format: &'a str) -> Vec<&'a str> {
    let mut args = match command {
        "combined" => Vec::new(),
        "audit" => vec!["audit", "--base", "HEAD"],
        other => vec![other],
    };
    args.extend(["--root", root, "--format", format]);
    args
}

#[test]
fn the_entry_reaches_every_live_format_of_every_command() {
    let dir = parity_project();
    let root = dir.path().to_string_lossy().into_owned();
    std::thread::scope(|scope| {
        for command in ["dead-code", "combined", "audit"] {
            let root = &root;
            scope.spawn(move || {
                let formats: &[&str] = if command == "dead-code" {
                    &[
                        "human",
                        "json",
                        "sarif",
                        "markdown",
                        "compact",
                        "codeclimate",
                        "github-annotations",
                        "github-summary",
                        "pr-comment-github",
                        "pr-comment-gitlab",
                        "review-github",
                        "review-gitlab",
                    ]
                } else {
                    &[
                        "human",
                        "json",
                        "sarif",
                        "codeclimate",
                        "github-annotations",
                        "github-summary",
                        "pr-comment-github",
                        "review-github",
                        "review-gitlab",
                    ]
                };
                for format in formats {
                    let output = run_fallow_raw(&command_args(command, root, format));
                    assert_carried(&output, format, command);
                }
            });
        }
    });
}

#[test]
fn the_entry_reaches_every_format_of_report_from() {
    let dir = parity_project();
    let root = dir.path().to_string_lossy().into_owned();
    for command in ["dead-code", "combined", "audit"] {
        let saved = run_fallow_raw(&command_args(command, &root, "json"));
        assert_carried(&saved, "json", command);
        let saved_path = dir.path().join(format!("{command}.json"));
        std::fs::write(&saved_path, &saved.stdout).expect("write saved envelope");
        let saved_path = saved_path.to_string_lossy().into_owned();
        let markdown: &[&str] = if command == "audit" {
            &[]
        } else {
            &["markdown"]
        };
        for format in [
            "sarif",
            "codeclimate",
            "github-annotations",
            "github-summary",
            "pr-comment-github",
            "pr-comment-gitlab",
            "review-github",
            "review-gitlab",
        ]
        .iter()
        .chain(markdown)
        {
            let output = run_fallow_raw(&[
                "report",
                "--from",
                &saved_path,
                "--root",
                &root,
                "--format",
                format,
            ]);
            assert_carried(&output, format, &format!("report --from {command}"));
        }
    }
}

/// The rendered Markdown of one format, from the review body or from stdout.
fn rendered_markdown(output: &CommandOutput, format: &str) -> String {
    if format.starts_with("review-") {
        let envelope = parse_analysis(output);
        return envelope["body"].as_str().unwrap_or_default().to_owned();
    }
    output.stdout.clone()
}

#[test]
fn a_hostile_config_value_stays_in_one_code_span_in_every_markdown_format() {
    let dir = parity_project();
    let root = dir.path();
    let hostile = "gen`x\n\n# injected\n<img src=x>/**";
    set_config(root, &json!({ "overrides": [override_off(RULE, hostile)] }));
    let root = root.to_string_lossy().into_owned();
    let expected = format!("- `{RULE}` for ``gen`x # injected <img src=x>/**``: ");

    let saved = run_fallow_raw(&command_args("dead-code", &root, "json"));
    assert!(saved.stdout.contains("# injected"), "{}", saved.stdout);
    let mut envelope = parse_analysis(&saved);
    let saved_path = dir.path().join("saved.json");
    std::fs::write(&saved_path, &saved.stdout).expect("write saved envelope");
    let saved_path = saved_path.to_string_lossy().into_owned();

    for format in [
        "markdown",
        "github-summary",
        "pr-comment-github",
        "pr-comment-gitlab",
        "review-github",
        "review-gitlab",
    ] {
        let replayed = run_fallow_raw(&[
            "report",
            "--from",
            &saved_path,
            "--root",
            &root,
            "--format",
            format,
        ]);
        let live = run_fallow_raw(&command_args("dead-code", &root, format));
        for (label, output) in [("report --from", replayed), ("live", live)] {
            let body = rendered_markdown(&output, format);
            assert!(body.contains(&expected), "{label} {format}: {body}");
            assert!(
                !body.lines().any(|line| line.starts_with("# injected")),
                "{label} {format}: {body}"
            );
        }
    }

    envelope["workspace_diagnostics"]
        .as_array_mut()
        .expect("diagnostics")
        .iter_mut()
        .filter(|entry| entry["kind"] == "override-rule-ineffective")
        .for_each(|entry| entry["rule"] = json!("x\u{1b}[31m\n# injected"));
    let edited_path = dir.path().join("edited.json");
    std::fs::write(&edited_path, envelope.to_string()).expect("write edited envelope");
    let edited_path = edited_path.to_string_lossy().into_owned();

    let body = run_fallow_raw(&[
        "report",
        "--from",
        &edited_path,
        "--root",
        &root,
        "--format",
        "pr-comment-github",
    ]);
    assert!(
        body.stdout.contains("- `x [31m # injected` for "),
        "{}",
        body.stdout
    );

    let note = run_fallow_raw(&[
        "report",
        "--from",
        &edited_path,
        "--root",
        &root,
        "--format",
        "github-annotations",
    ]);
    assert!(
        note.stderr.contains(
            "Note: override rule had no effect: x [31m # injected for [gen`x # injected <img src=x>/**] ("
        ),
        "{}",
        note.stderr
    );
    assert!(!note.stderr.contains('\u{1b}'), "{}", note.stderr);
}
