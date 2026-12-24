//! End-to-end tests of the `policy_changes` records for `boundaries`,
//! `bannedDependencies` and `rulePacks` (issue #6139). The audit evaluates
//! the base policy and the head policy on the head files, so a record is
//! `relaxed` only when a concrete site loses a finding.

use std::fs;
use std::path::Path;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};
use tempfile::TempDir;

/// A project with `files` whose base commit has `config` as its Fallow
/// config.
fn fixture(config: &str, files: &[(&str, &str)]) -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    write(
        dir,
        "package.json",
        r#"{"name": "policy-witness", "main": "src/index.ts"}"#,
    );
    for (path, text) in files {
        write(dir, path, text);
    }
    write(dir, ".fallowrc.json", config);
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    tmp
}

fn write(dir: &Path, path: &str, text: &str) {
    let abs = dir.join(path);
    fs::create_dir_all(abs.parent().expect("parent")).unwrap();
    fs::write(abs, text).unwrap();
}

fn audit_json(dir: &Path) -> (i32, serde_json::Value) {
    let root = dir.to_str().unwrap();
    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--base",
        "main",
        "--quiet",
        "--format",
        "json",
        "--fail-on-weakening=policy-relaxed",
    ]);
    let json = parse_json(&output);
    (output.code, json)
}

/// The records of `key`.
fn records<'a>(json: &'a serde_json::Value, key: &str) -> Vec<&'a serde_json::Value> {
    json["policy_changes"]
        .as_array()
        .map(|changes| {
            changes
                .iter()
                .filter(|change| change["key"] == key)
                .collect()
        })
        .unwrap_or_default()
}

const LAYERS: &[(&str, &str)] = &[
    (
        "src/index.ts",
        "import { view } from \"./ui/view\";\nexport const run = view;\n",
    ),
    (
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nexport const view = query;\n",
    ),
    ("src/db/query.ts", "export const query = 1;\n"),
];

fn layers_config(allow: &str) -> String {
    format!(
        r#"{{"boundaries": {{"zones": [{{"name": "ui", "patterns": ["src/ui/**"]}}, {{"name": "db", "patterns": ["src/db/**"]}}], "rules": [{{"from": "ui", "allow": [{allow}]}}]}}}}"#
    )
}

#[test]
fn an_allowed_edge_that_the_base_forbids_relaxes_with_its_witness() {
    let tmp = fixture(&layers_config(""), LAYERS);
    write(tmp.path(), ".fallowrc.json", &layers_config(r#""db""#));

    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 1, "{json}");
    let boundaries = records(&json, "boundaries");
    assert_eq!(boundaries.len(), 1, "{json}");
    let change = boundaries[0];
    assert_eq!(change["classification"], "relaxed", "{json}");
    assert_eq!(change["base_path"], ".fallowrc.json");
    let witness = &change["witness"];
    assert_eq!(witness["rule"], "boundary-violation", "{json}");
    assert_eq!(witness["path"], "src/ui/view.ts");
    assert_eq!(witness["line"], 1);
    assert_eq!(witness["base_severity"], "error");
    assert!(witness["head_severity"].is_null(), "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["status"],
        "fail"
    );
}

#[test]
fn a_neutral_rewrite_of_the_boundaries_is_an_edit() {
    let tmp = fixture(&layers_config(""), LAYERS);
    // The rule moves into a new order of keys and gets an allow entry for a
    // zone that no file imports.
    write(
        tmp.path(),
        ".fallowrc.json",
        r#"{"boundaries": {"rules": [{"allow": ["ui"], "from": "ui"}], "zones": [{"name": "ui", "patterns": ["src/ui/**"]}, {"name": "db", "patterns": ["src/db/**"]}]}}"#,
    );
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 0, "{json}");
    let boundaries = records(&json, "boundaries");
    assert_eq!(boundaries.len(), 1, "{json}");
    assert_eq!(boundaries[0]["classification"], "edited", "{json}");
    assert!(boundaries[0].get("witness").is_none(), "{json}");
}

#[test]
fn a_reorder_of_overlapping_zones_evaluates_the_concrete_files() {
    let zones = |first: &str, second: &str| {
        format!(
            r#"{{"boundaries": {{"zones": [{first}, {second}], "rules": [{{"from": "ui", "allow": []}}]}}}}"#
        )
    };
    let ui = r#"{"name": "ui", "patterns": ["src/ui/**"]}"#;
    let core = r#"{"name": "core", "patterns": ["src/**"]}"#;
    let tmp = fixture(&zones(ui, core), LAYERS);
    // The first matching zone wins, so `src/ui/view.ts` moves to `core`,
    // which has no rule.
    write(tmp.path(), ".fallowrc.json", &zones(core, ui));
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 1, "{json}");
    let change = records(&json, "boundaries")[0];
    assert_eq!(change["classification"], "relaxed", "{json}");
    assert_eq!(change["witness"]["path"], "src/ui/view.ts");
}

#[test]
fn a_removed_forbidden_call_relaxes_with_the_call_site() {
    let config = |forbidden: &str| {
        format!(
            r#"{{"boundaries": {{"zones": [{{"name": "app", "patterns": ["src/**"]}}], "rules": [], "calls": {{"forbidden": [{forbidden}]}}}}}}"#
        )
    };
    let files = [(
        "src/index.ts",
        "export const now = () => Date.now();\nexport const rnd = () => Math.random();\n",
    )];
    let tmp = fixture(
        &config(
            r#"{"from": "app", "callee": "Date.now"}, {"from": "app", "callee": "Math.random"}"#,
        ),
        &files,
    );
    write(
        tmp.path(),
        ".fallowrc.json",
        &config(r#"{"from": "app", "callee": "Math.random"}"#),
    );
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 1, "{json}");
    let change = records(&json, "boundaries")[0];
    assert_eq!(change["classification"], "relaxed", "{json}");
    assert_eq!(change["witness"]["path"], "src/index.ts");
    assert_eq!(change["witness"]["line"], 1);
    assert!(
        change["witness"]["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("Date.now"),
        "{json}"
    );
}

const LEGACY: &[(&str, &str)] = &[(
    "src/index.ts",
    "import { a } from \"@legacy/a\";\nimport m from \"moment\";\nexport const x = [a, m];\n",
)];

#[test]
fn a_ban_that_another_ban_still_covers_is_an_edit() {
    let tmp = fixture(
        r#"{"bannedDependencies": {"@legacy/*": "Legacy scope.", "@legacy/a": "Old package."}}"#,
        LEGACY,
    );
    write(
        tmp.path(),
        ".fallowrc.json",
        r#"{"bannedDependencies": {"@legacy/*": "Legacy scope."}}"#,
    );
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 0, "{json}");
    let change = records(&json, "bannedDependencies");
    assert_eq!(change.len(), 1, "{json}");
    assert_eq!(change[0]["classification"], "edited", "{json}");
}

#[test]
fn a_removed_ban_relaxes_with_the_import_site() {
    let tmp = fixture(
        r#"{"bannedDependencies": {"@legacy/*": "Legacy scope.", "moment": "Too large."}}"#,
        LEGACY,
    );
    write(
        tmp.path(),
        ".fallowrc.json",
        r#"{"bannedDependencies": {"@legacy/*": "Legacy scope."}}"#,
    );
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 1, "{json}");
    let change = records(&json, "bannedDependencies")[0];
    assert_eq!(change["classification"], "relaxed", "{json}");
    // The record gives the value as the config file spells it.
    assert_eq!(change["before"]["moment"], "Too large.", "{json}");
    assert_eq!(change["witness"]["rule"], "policy-violation");
    assert_eq!(change["witness"]["line"], 2, "{json}");
}

fn pack(severity: &str) -> String {
    format!(
        r#"{{"version": 1, "name": "p", "rules": [{{"id": "no-console", "kind": "banned-call", "callees": ["console.*"], "severity": "{severity}"}}]}}"#
    )
}

const CONSOLE: &[(&str, &str)] = &[("src/index.ts", "export const log = () => console.log(1);\n")];

#[test]
fn issue_6708_audit_uses_the_same_ancestor_glob_and_rule_pack_on_both_sides() {
    let tmp = fixture(
        r#"{"rulePacks":["rules/pack.json"],"ignorePatterns":["packages/app/src/generated/**"]}"#,
        &[
            ("rules/pack.json", &pack("error")),
            (
                "packages/app/package.json",
                r#"{"name":"app","main":"src/index.ts"}"#,
            ),
            ("packages/app/src/index.ts", "export const ok = 1;"),
            ("packages/app/src/generated/bad.ts", "export const bad = 1;"),
        ],
    );
    let app = tmp.path().join("packages/app");
    write(&app, "src/index.ts", "export const ok = 2;");
    write(&app, "src/generated/bad.ts", "console.log('changed');");
    let output = run_fallow_raw(&[
        "audit",
        "--root",
        app.to_str().unwrap(),
        "--base",
        "main",
        "--quiet",
        "--format",
        "json",
        "--no-cache",
        "--report-only",
    ]);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["summary"]["total_findings"], 0, "{json}");
    assert_eq!(json["attribution"]["dead_code_introduced"], 0);
}

/// The rule scopes the package by its path from the config directory, so the
/// base policy and the head policy must both use that directory.
#[test]
fn a_package_audit_evaluates_a_changed_pack_of_the_repository_config() {
    let pack = |rule: &str| format!(r#"{{"version":1,"name":"team","rules":[{rule}]}}"#);
    let ban = |module: &str| {
        format!(
            r#"{{"id":"no-{module}","kind":"banned-import","specifiers":["{module}"],"files":["packages/app/src/**"],"severity":"error"}}"#
        )
    };
    let tmp = fixture(
        r#"{"rulePacks":["rules/pack.json"]}"#,
        &[
            (
                "packages/app/package.json",
                r#"{"name":"app","main":"src/index.ts"}"#,
            ),
            (
                "packages/app/src/index.ts",
                "import { readFile } from \"fs\";\nconsole.log(readFile);\n",
            ),
            ("rules/pack.json", &pack(&ban("fs"))),
        ],
    );
    let app = tmp.path().join("packages/app");

    write(
        tmp.path(),
        "rules/pack.json",
        &pack(&[ban("fs"), ban("net")].join(",")),
    );
    let (code, json) = audit_json(&app);
    assert_eq!(code, 0, "{json}");
    assert_eq!(
        records(&json, "rulePacks")[0]["classification"],
        "edited",
        "{json}"
    );

    write(tmp.path(), "rules/pack.json", &pack(&ban("net")));
    let (code, json) = audit_json(&app);
    assert_eq!(code, 1, "{json}");
    let change = records(&json, "rulePacks")[0];
    assert_eq!(change["classification"], "relaxed", "{json}");
    assert_eq!(change["witness"]["path"], "src/index.ts", "{json}");
}

fn pack_fixture(pack_text: &str) -> TempDir {
    let mut files = CONSOLE.to_vec();
    files.push(("policy.json", pack_text));
    fixture(r#"{"rulePacks": ["policy.json"]}"#, &files)
}

#[test]
fn an_edited_pack_file_with_an_untouched_root_config_is_evaluated() {
    let error = pack("error");
    let tmp = pack_fixture(&error);
    write(tmp.path(), "policy.json", &pack("warn"));
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 1, "{json}");
    let change = records(&json, "rulePacks")[0];
    assert_eq!(change["classification"], "relaxed", "{json}");
    assert_eq!(change["witness"]["base_severity"], "error");
    assert_eq!(change["witness"]["head_severity"], "warn");
}

#[test]
fn a_reformatted_or_renamed_pack_does_not_relax() {
    let error = pack("error");
    let tmp = pack_fixture(&error);
    let pretty =
        serde_json::to_string_pretty(&serde_json::from_str::<serde_json::Value>(&error).unwrap())
            .unwrap();
    write(tmp.path(), "policy.json", &pretty);
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 0, "{json}");
    assert!(records(&json, "rulePacks").is_empty(), "{json}");

    fs::remove_file(tmp.path().join("policy.json")).unwrap();
    write(tmp.path(), "packs/renamed.json", &error);
    write(
        tmp.path(),
        ".fallowrc.json",
        r#"{"rulePacks": ["packs/renamed.json"]}"#,
    );
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 0, "{json}");
    let change = records(&json, "rulePacks");
    assert_eq!(change.len(), 1, "{json}");
    assert_eq!(change[0]["classification"], "edited", "{json}");
}

#[test]
fn a_missing_base_pack_is_unknown() {
    let tmp = fixture(r#"{"rulePacks": ["policy.json"]}"#, CONSOLE);
    write(tmp.path(), "policy.json", &pack("warn"));
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 2, "{json}");
    let change = records(&json, "rulePacks")[0];
    assert_eq!(change["classification"], "unknown", "{json}");
}

#[test]
fn an_unchanged_policy_gives_no_record() {
    let tmp = fixture(&layers_config(""), LAYERS);
    write(tmp.path(), "src/db/query.ts", "export const query = 2;\n");
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 0, "{json}");
    assert!(json.get("policy_changes").is_none(), "{json}");
}

#[test]
fn a_reorder_of_overlapping_overrides_lowers_the_severity_of_a_site() {
    let config = |first: &str, second: &str| {
        let mut value: serde_json::Value = serde_json::from_str(&layers_config("")).unwrap();
        value["overrides"] = serde_json::from_str(&format!("[{first}, {second}]")).unwrap();
        value.to_string()
    };
    let wide = r#"{"files": ["src/**"], "rules": {"boundary-violation": "warn"}}"#;
    let narrow = r#"{"files": ["src/ui/**"], "rules": {"boundary-violation": "error"}}"#;
    let tmp = fixture(&config(wide, narrow), LAYERS);
    // A later entry wins, so `src/ui/view.ts` goes from `error` to `warn`.
    write(tmp.path(), ".fallowrc.json", &config(narrow, wide));
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 1, "{json}");
    let change = records(&json, "overrides");
    assert_eq!(change.len(), 1, "{json}");
    assert_eq!(change[0]["classification"], "relaxed", "{json}");
    assert_eq!(change[0]["witness"]["path"], "src/ui/view.ts");
    assert_eq!(change[0]["witness"]["base_severity"], "error");
    assert_eq!(change[0]["witness"]["head_severity"], "warn");
}

#[test]
fn a_first_ban_is_an_edit() {
    let tmp = fixture("{}", LEGACY);
    write(
        tmp.path(),
        ".fallowrc.json",
        r#"{"bannedDependencies": {"moment": "Too large."}}"#,
    );
    let (_, json) = audit_json(tmp.path());
    let change = records(&json, "bannedDependencies");
    assert_eq!(change.len(), 1, "{json}");
    assert_eq!(change[0]["classification"], "edited", "{json}");
}

#[test]
fn a_ban_removed_from_a_parent_list_relaxes() {
    let files = [
        LEGACY[0],
        ("shared.json", r#"{"bannedDependencies": ["moment"]}"#),
    ];
    let tmp = fixture(
        r#"{"extends": "./shared.json", "bannedDependencies": ["lodash"]}"#,
        &files,
    );
    write(tmp.path(), "shared.json", r#"{"bannedDependencies": []}"#);
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 1, "{json}");
    let change = records(&json, "bannedDependencies")[0];
    assert_eq!(change["classification"], "relaxed", "{json}");
    assert_eq!(change["witness"]["line"], 2, "{json}");
}

#[test]
fn a_call_that_a_pack_still_forbids_is_no_loss() {
    let config = |forbidden: &str| {
        format!(
            r#"{{"boundaries": {{"zones": [{{"name": "app", "patterns": ["src/**"]}}], "rules": [], "calls": {{"forbidden": [{forbidden}]}}}}, "rulePacks": ["policy.json"]}}"#
        )
    };
    let pack = r#"{"version": 1, "name": "p", "rules": [{"id": "no-now", "kind": "banned-call", "callees": ["Date.now"], "severity": "error"}]}"#;
    let files = [
        ("src/index.ts", "export const now = () => Date.now();\n"),
        ("policy.json", pack),
    ];
    let tmp = fixture(&config(r#"{"from": "app", "callee": "Date.now"}"#), &files);
    write(tmp.path(), ".fallowrc.json", &config(""));
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 0, "{json}");
    assert_eq!(records(&json, "boundaries")[0]["classification"], "edited");
}

#[cfg(unix)]
#[test]
fn a_symlinked_pack_with_a_source_edit_gives_no_record() {
    let mut files = CONSOLE.to_vec();
    let error = pack("error");
    files.push(("packs/p.json", error.as_str()));
    let tmp = fixture(r#"{"rulePacks": ["policy.json"]}"#, &files);
    std::os::unix::fs::symlink("packs/p.json", tmp.path().join("policy.json")).unwrap();
    commit_all(tmp.path(), "link the pack");
    write(
        tmp.path(),
        "src/index.ts",
        "export const log = () => console.log(2);\n",
    );
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 0, "{json}");
    assert!(json.get("policy_changes").is_none(), "{json}");

    // An edit of the target lowers the rule.
    write(tmp.path(), "packs/p.json", &pack("warn"));
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 1, "{json}");
    assert_eq!(records(&json, "rulePacks")[0]["classification"], "relaxed");
}

#[cfg(unix)]
#[test]
fn a_pack_in_a_symlinked_folder_reads_its_real_file() {
    let mut files = CONSOLE.to_vec();
    let error = pack("error");
    files.push(("shared/p.json", error.as_str()));
    let tmp = fixture(r#"{"rulePacks": ["packs/p.json"]}"#, &files);
    std::os::unix::fs::symlink("shared", tmp.path().join("packs")).unwrap();
    commit_all(tmp.path(), "link the pack folder");
    write(tmp.path(), "shared/p.json", &pack("warn"));
    let (code, json) = audit_json(tmp.path());
    assert_eq!(code, 1, "{json}");
    assert_eq!(records(&json, "rulePacks")[0]["classification"], "relaxed");
}
