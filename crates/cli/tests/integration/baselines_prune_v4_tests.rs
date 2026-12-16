//! `fallow config baselines prune` with the version 4 files of `fallow migrate v4`.
//!
//! Prune must judge a migrated file as it judges the v3 file, and a write
//! must keep the version 4 format.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::fmt::Write as _;
use std::path::Path;

use crate::common::{CommandOutput, copy_fixture, parse_json, run_fallow_raw_in_dir};
use serde_json::{Value, json};
use tempfile::TempDir;

fn complex(name: &str) -> String {
    let mut body = String::new();
    for value in 0..30 {
        writeln!(body, "  if (input === {value}) return {value};").unwrap();
    }
    format!("export function {name}(input: number): number {{\n{body}  return -1;\n}}\n")
}

fn clone(name: &str) -> String {
    format!(
        "export function {name}(items: number[], factor: number): number[] {{
  const out: number[] = [];
  for (const item of items) {{
    if (item > 7) {{ out.push(item * factor + 7); }} else if (item < -7) {{ out.push(item - factor); }} else {{ out.push(item); }}
  }}
  const total = out.reduce((a, b) => a + b, 0);
  console.log(\"total\", total);
  const sorted = [...out].sort((a, b) => a - b);
  return sorted.map((v) => v + total);
}}
"
    )
}

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn read(root: &Path, path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(root.join(path)).unwrap()).unwrap()
}

/// Run fallow in `root`, so relative paths resolve inside the project.
fn fallow(root: &Path, args: &[&str]) -> CommandOutput {
    let mut all = vec!["--root", root.to_str().unwrap(), "--quiet", "--no-cache"];
    all.extend_from_slice(args);
    run_fallow_raw_in_dir(root, &all)
}

fn prune(root: &Path, extra: &[&str]) -> (CommandOutput, Value) {
    let mut args = vec!["config", "baselines", "prune", "--format", "json"];
    args.extend_from_slice(extra);
    let output = fallow(root, &args);
    let json = parse_json(&output);
    (output, json)
}

fn status<'a>(json: &'a Value, kind: &str) -> &'a Value {
    &json["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} in {json}"))["status"]
}

/// A project with a complex function, a clone pair and an unused file, with
/// v4 baselines saved in production mode. Migration must leave them readable.
fn migrated(config: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"v4-prune","version":"1.0.0","main":"src/index.ts"}"#,
    );
    write(root, ".fallowrc.json", config);
    write(
        root,
        "src/index.ts",
        "import { a } from './a';\nimport { b } from './b';\nimport { big } from './complex';\nconsole.log(a, b, big);\n",
    );
    write(root, "src/a.ts", &clone("a"));
    write(root, "src/b.ts", &clone("b"));
    write(root, "src/complex.ts", &complex("big"));
    write(root, "src/dead.ts", "export const dead = 1;\n");
    let config: Value = serde_json::from_str(config).unwrap();
    for (kind, key, extra) in [
        ("dead-code", "dead_code", &[][..]),
        ("health", "health", &["--baseline-mode", "identity"]),
        ("duplication", "duplication", &[]),
    ] {
        let path = config["baselines"][key].as_str().unwrap();
        let mut args = vec![kind, "--production", "--save-baseline", path];
        args.extend_from_slice(extra);
        fallow(root, &args);
        assert!(root.join(path).is_file(), "{kind} saved no baseline");
    }
    let migrate = fallow(root, &["migrate", "v4", "--write"]);
    assert_eq!(migrate.code, 0, "{}", migrate.stderr);
    dir
}

const SEPARATE: &str = r#"{"baselines":{"dead_code":"dead.json","health":"health.json","duplication":"duplication.json"}}"#;

#[test]
fn a_shared_v4_file_keeps_the_prune_of_each_analysis() {
    let dir = migrated(SEPARATE);
    let root = dir.path();
    let mut all = json!({"version":4});
    for (file, section) in [
        ("dead.json", "dead_code"),
        ("health.json", "health"),
        ("duplication.json", "duplication"),
    ] {
        all[section] = read(root, file)[section].clone();
    }
    write(root, "all.json", &all.to_string());
    write(
        root,
        ".fallowrc.json",
        r#"{"baselines":{"dead_code":"all.json","health":"all.json","duplication":"all.json"}}"#,
    );
    std::fs::remove_file(root.join("src/dead.ts")).unwrap();
    write(root, "src/b.ts", "export const b = 1;\n");
    write(root, "src/complex.ts", "export const big = 1;\n");
    let (output, json) = prune(root, &["--production"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    for kind in ["dead-code", "health", "duplication"] {
        assert_eq!(status(&json, kind), "pruned", "{json}");
    }
    let (output, json) = prune(root, &["--production", "--check"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    for kind in ["dead-code", "health", "duplication"] {
        assert_eq!(status(&json, kind), "unchanged", "{json}");
    }
}

#[test]
fn a_moved_function_keeps_its_v4_health_entry() {
    let dir = migrated(SEPARATE);
    let root = dir.path();
    std::fs::rename(root.join("src/complex.ts"), root.join("src/moved.ts")).unwrap();
    write(
        root,
        "src/index.ts",
        "import { a } from './a';\nimport { b } from './b';\nimport { big } from './moved';\nconsole.log(a, b, big);\n",
    );
    let (output, json) = prune(
        root,
        &["--production", "--only-analyses", "health", "--check"],
    );
    assert_eq!(output.code, 0, "{}", output.stdout);
    assert_eq!(status(&json, "health"), "unchanged", "{json}");
}

#[test]
fn a_v4_clone_key_matches_on_all_16_hex_digits() {
    let dir = migrated(SEPARATE);
    let root = dir.path();
    let mut file = read(root, "duplication.json");
    let live = file["duplication"]["normalized_clone_fingerprints"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let hash = live.split(':').nth(1).unwrap();
    let stale = format!("dup:00000000{}:2", &hash[8..]);
    assert_ne!(stale, live);
    file["duplication"]["normalized_clone_fingerprints"] = json!([stale, live]);
    write(root, "duplication.json", &file.to_string());
    let (output, json) = prune(root, &["--production", "--only-analyses", "duplication"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    assert_eq!(status(&json, "duplication"), "pruned", "{json}");
    assert_eq!(
        read(root, "duplication.json")["duplication"]["normalized_clone_fingerprints"],
        json!([live])
    );
}

#[test]
fn changed_settings_refuse_a_v4_prune() {
    let dir = migrated(SEPARATE);
    let root = dir.path();
    let mut config = read(root, ".fallowrc.json");
    config["duplication"]["minTokens"] = 1000.into();
    config["health"] = json!({"maxCyclomatic": 5});
    write(root, ".fallowrc.json", &config.to_string());
    let before = std::fs::read_to_string(root.join("duplication.json")).unwrap();
    let (output, json) = prune(root, &["--production"]);
    assert_eq!(output.code, 2, "{}", output.stdout);
    for kind in ["duplication", "health"] {
        let file = json["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["kind"] == kind)
            .unwrap();
        assert_eq!(file["reason_code"], "settings-mismatch", "{json}");
    }
    assert_eq!(
        std::fs::read_to_string(root.join("duplication.json")).unwrap(),
        before
    );
}

#[test]
fn a_type_aware_v4_file_gets_a_type_aware_command() {
    let dir = migrated(SEPARATE);
    let root = dir.path();
    let mut file = read(root, "dead.json");
    file["dead_code"]["analysis_identity"]["mode"] = "type-aware".into();
    file["dead_code"]["settings"]["type_aware"] = true.into();
    write(root, "dead.json", &file.to_string());
    let (output, json) = prune(
        root,
        &[
            "--production",
            "--only-analyses",
            "dead-code",
            "--no-type-aware",
            "--check",
        ],
    );
    assert_eq!(output.code, 2, "{}", output.stdout);
    let command = json["actions"][0]["command"].as_str().unwrap_or_default();
    assert!(command.contains("--type-aware"), "{json}");
    assert!(!command.contains("--save-baseline"), "{json}");
}

#[test]
fn a_v4_rule_filtered_baseline_keeps_its_entries() {
    let dir = copy_fixture("test-only-exports");
    let root = dir.path();
    write(
        root,
        ".fallowrc.json",
        r#"{"baselines":{"dead_code":"dead.json"}}"#,
    );
    let save = fallow(
        root,
        &[
            "dead-code",
            "--only-rules",
            "test-only-export",
            "--no-type-aware",
            "--save-baseline",
            "dead.json",
        ],
    );
    assert!(root.join("dead.json").is_file(), "{}", save.stderr);
    let (output, _) = prune(root, &["--no-type-aware", "--check"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    assert_eq!(fallow(root, &["migrate", "v4", "--write"]).code, 0);
    let (output, json) = prune(root, &["--no-type-aware", "--check"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    assert_eq!(status(&json, "dead-code"), "unchanged", "{json}");
}
