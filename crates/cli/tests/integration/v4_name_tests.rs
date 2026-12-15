//! v3 accepts the v4 names for duplication and findings next to the v3 names.

use crate::common::{canonical_report, parse_json, run_fallow_raw};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

/// A project with one clone group of two instances.
fn project(config_name: &str, config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"fx","version":"1.0.0","main":"src/index.ts"}"#,
    )
    .unwrap();
    let mut body = String::new();
    for i in 0..12 {
        let (offset, limit) = (i * 3, i * 10);
        writeln!(
            body,
            "  const v{i} = input * {i} + {offset};\n  if (v{i} > {limit}) {{ total += v{i}; }} else {{ total -= {i}; }}"
        )
        .unwrap();
    }
    for name in ["a", "b"] {
        fs::write(
            root.join(format!("src/{name}.ts")),
            format!("export function work{name}(input: number): number {{\n  let total = 0;\n{body}  return total;\n}}\n"),
        )
        .unwrap();
    }
    fs::write(
        root.join("src/index.ts"),
        "import { worka } from './a';\nimport { workb } from './b';\nconsole.log(worka(1) + workb(2));\n",
    )
    .unwrap();
    fs::write(root.join(config_name), config).unwrap();
    dir
}

fn run(root: &Path, args: &[&str]) -> crate::common::CommandOutput {
    let mut all = args.to_vec();
    let root = root.to_str().unwrap();
    all.extend(["--root", root, "--quiet"]);
    run_fallow_raw(&all)
}

fn dupes_report(root: &Path, command: &str) -> String {
    let output = run(root, &[command, "--format", "json"]);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    canonical_report(&output)
}

#[test]
fn duplication_command_and_fail_on_findings_match_the_v3_names() {
    let dir = project(".fallowrc.json", r#"{"duplicates":{"minLines":5}}"#);
    let root = dir.path();
    let report = dupes_report(root, "dupes");
    assert!(report.contains("\"clone_groups\":[{"), "{report}");
    assert_eq!(dupes_report(root, "duplication"), report);
    for flag in ["--fail-on-issues", "--fail-on-findings"] {
        assert_eq!(run(root, &["dupes", flag]).code, 1, "{flag}");
        assert_eq!(run(root, &["duplication", flag]).code, 1, "{flag}");
    }
    assert_eq!(run(root, &["dupes"]).code, 0);
}

/// The exit code and the canonical JSON report of one run.
fn outcome(root: &Path, command: &str) -> (i32, String) {
    let output = run(root, &[command, "--format", "json"]);
    assert!(output.code < 2, "{} {}", output.stdout, output.stderr);
    (output.code, canonical_report(&output))
}

#[test]
fn v4_config_key_names_load_like_the_v3_names() {
    let default = project(".fallowrc.json", "{}");
    let v3 = project(".fallowrc.json", r#"{"duplicates":{"minLines":30}}"#);
    let v4 = project(".fallowrc.json", r#"{"duplication":{"minLines":30}}"#);
    // The 27-line clone is shorter than `minLines`, so the setting shows.
    assert_ne!(
        outcome(v3.path(), "dupes"),
        outcome(default.path(), "dupes")
    );
    assert_eq!(outcome(v4.path(), "dupes"), outcome(v3.path(), "dupes"));

    // Each source maps its own keys before `extends` merges them, so the
    // values of both spellings apply.
    let v3 = project(
        ".fallowrc.json",
        r#"{"duplicates":{"minLines":5,"threshold":1}}"#,
    );
    let merged = project(
        ".fallowrc.json",
        r#"{"extends":"base.json","duplication":{"minLines":5}}"#,
    );
    fs::write(
        merged.path().join("base.json"),
        r#"{"duplicates":{"threshold":1}}"#,
    )
    .unwrap();
    let expected = outcome(v3.path(), "dupes");
    assert_eq!(expected.0, 1, "the threshold gate fails the run");
    assert_eq!(outcome(merged.path(), "dupes"), expected);
}

#[test]
fn both_spellings_of_one_key_fail_with_exit_code_2() {
    for config in [
        r#"{"duplicates":{},"duplication":{}}"#,
        r#"{"audit":{"dupes":true,"duplication":true}}"#,
        r#"{"baselines":{"dupes":"a.json","duplication":"a.json"}}"#,
    ] {
        let dir = project(".fallowrc.json", config);
        let output = run(dir.path(), &["dupes", "--format", "json"]);
        assert_eq!(output.code, 2, "{config}: {}", output.stdout);
        let message = parse_json(&output)["message"].as_str().unwrap().to_owned();
        assert!(message.contains("sets both"), "{message}");
    }
}

/// A project whose clone candidates reuse one identifier where the other
/// copy has three, so `consistentIdentifiers` changes the report.
fn identifier_project(duplicates: &str) -> tempfile::TempDir {
    let dir = project(".fallowrc.json", duplicates);
    let root = dir.path();
    let copies = |name: &str, args: [&str; 3], body: &str| {
        let [a, b, c] = args;
        let mut text = String::new();
        for i in 0..4 {
            writeln!(
                text,
                "export function {name}{i}({a}: number, {b}: number, {c}: number): number {{\n{body}}}"
            )
            .unwrap();
        }
        text
    };
    fs::write(
        root.join("src/a.ts"),
        copies(
            "f",
            ["a", "b", "c"],
            "  const r = a + b * c;\n  return r - a + b;\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("src/b.ts"),
        copies(
            "g",
            ["x", "y", "z"],
            "  const r = x + x * z;\n  return r - x + x;\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "export * from './a';\nexport * from './b';\n",
    )
    .unwrap();
    dir
}

#[test]
fn v4_mode_names_load_like_their_v3_modes_with_the_v4_default() {
    // Each case: the v4 config, then the v3 config with
    // `consistentIdentifiers` set to the v4 default and to the v3 default.
    let cases = [
        (
            r#"{"duplication":{"mode":"exact","normalization":{"ignoreIdentifiers":true},"minTokens":10,"minLines":2}}"#,
            r#"{"duplicates":{"mode":"mild","normalization":{"ignoreIdentifiers":true,"consistentIdentifiers":true},"minTokens":10,"minLines":2}}"#,
            r#"{"duplicates":{"mode":"mild","normalization":{"ignoreIdentifiers":true},"minTokens":10,"minLines":2}}"#,
        ),
        (
            r#"{"duplication":{"mode":"loose","minTokens":10,"minLines":2}}"#,
            r#"{"duplicates":{"mode":"semantic","normalization":{"consistentIdentifiers":true},"minTokens":10,"minLines":2}}"#,
            r#"{"duplicates":{"mode":"semantic","minTokens":10,"minLines":2}}"#,
        ),
    ];
    for (v4, v4_default, v3_default) in cases {
        let expected = outcome(identifier_project(v4_default).path(), "dupes");
        assert_ne!(
            outcome(identifier_project(v3_default).path(), "dupes"),
            expected,
            "the fixture must show consistentIdentifiers"
        );
        assert_eq!(
            outcome(identifier_project(v4).path(), "dupes"),
            expected,
            "{v4}"
        );
    }
}

#[test]
fn migrate_v4_renames_keys_in_place_and_a_second_run_changes_nothing() {
    let source = "{\n  // Clone settings.\n  \"duplicates\": { \"minLines\": 5 },\n  \"audit\": { \"dupes\": false },\n  \"production\": { \"deadCode\": false, \"dupes\": true }\n}\n";
    let dir = project(".fallowrc.json", source);
    let root = dir.path();
    let before = dupes_report(root, "dupes");
    let migrate = |write: bool| {
        let mut args = vec![
            "migrate",
            "v4",
            "--preserve-v3-severities",
            "--format",
            "json",
        ];
        if write {
            args.push("--write");
        }
        run(root, &args)
    };
    let preview = migrate(false);
    assert_eq!(preview.code, 0, "{}", preview.stderr);
    assert_eq!(
        fs::read_to_string(root.join(".fallowrc.json")).unwrap(),
        source
    );
    assert_eq!(migrate(true).code, 0);
    let text = fs::read_to_string(root.join(".fallowrc.json")).unwrap();
    assert!(
        text.starts_with("{\n  // Clone settings.\n  \"duplication\": { \"minLines\": 5 },\n  \"audit\": { \"duplication\": false },\n  \"production\": { \"deadCode\": false, \"duplication\": true },"),
        "{text}"
    );
    assert_eq!(dupes_report(root, "dupes"), before);
    let again = migrate(true);
    assert_eq!(parse_json(&again)["changes"], serde_json::json!([]));
}

#[test]
fn migrate_v4_refuses_an_extended_config_with_v3_key_names() {
    let dir = project(".fallowrc.json", r#"{"extends":"base.json"}"#);
    let root = dir.path();
    fs::write(root.join("base.json"), r#"{"duplicates":{"minLines":5}}"#).unwrap();
    let output = run(root, &["migrate", "v4", "--format", "json"]);
    assert_eq!(output.code, 2, "{}", output.stdout);
    let message = parse_json(&output)["message"].as_str().unwrap().to_owned();
    assert!(message.contains("Migrate the extended config"), "{message}");
}
