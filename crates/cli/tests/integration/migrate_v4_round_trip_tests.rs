//! `fallow migrate v4 --write` changes only names. Each file that it writes
//! must give the same v3 report as before: the config, the baselines that
//! the config names, the suppression comments and the `package.json`
//! scripts. The test covers the bare run, each analysis command and
//! `fallow audit`.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::common::{commit_all, git, run_fallow_raw, strip_volatile_fields};

/// A function with twelve branches. Two copies form a clone group, and each
/// copy exceeds the cyclomatic limit of the config.
fn branchy(name: &str) -> String {
    let mut body = format!("export function {name}(input: number): number {{\n  let total = 0;\n");
    for step in 0..12 {
        let _ = write!(
            body,
            "  const v{step} = input * {step} + {};\n  if (v{step} > {}) {{ total += v{step}; }} else {{ total -= {step}; }}\n",
            step * 3,
            step * 10
        );
    }
    body.push_str("  return total;\n}\n");
    body
}

const V3_CONFIG: &str = r#"{
  "duplicates": { "minLines": 5, "mode": "mild" },
  "health": { "maxCyclomatic": 10, "maxFileLines": 200 },
  "rules": {
    "unused-exports": "error",
    "unused-files": "warn",
    "unused-dependencies": "error",
    "boundary-violation": "error",
    "coverage-gaps": "warn",
    "complexity-cyclomatic": "warn",
    "complexity-cognitive": "warn",
    "complexity-crap": "warn",
    "complexity-file-lines": "warn",
    "security-sink": "off",
    "security-client-server-leak": "warn"
  },
  "overrides": [
    {
      "files": ["src/gen/**"],
      "rules": {
        "security-sink": "off",
        "security-client-server-leak": "off"
      }
    }
  ]
}
"#;

const SCRIPTS: &[(&str, &str)] = &[
    (
        "dead",
        "fallow dead-code --unused-exports --unused-files --fail-on-issues",
    ),
    ("deps", "fallow check --unused-deps"),
    ("clones", "fallow dupes"),
    ("bare", "fallow --only dupes,health"),
    ("cycles", "fallow architecture --cycles"),
];

fn write_project(root: &Path) {
    let scripts: serde_json::Map<String, serde_json::Value> = SCRIPTS
        .iter()
        .map(|(name, script)| ((*name).to_owned(), serde_json::json!(script)))
        .collect();
    let manifest = serde_json::json!({
        "name": "round-trip",
        "main": "src/index.ts",
        "scripts": scripts,
        "dependencies": { "left-pad": "1.0.0" }
    });
    fs::write(
        root.join("package.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(root.join(".fallowrc.json"), V3_CONFIG).unwrap();
    fs::create_dir_all(root.join("src/gen")).unwrap();
    fs::write(root.join("src/a.ts"), branchy("worka")).unwrap();
    fs::write(root.join("src/b.ts"), branchy("workb")).unwrap();
    fs::write(
        root.join("src/e.ts"),
        "// fallow-ignore-next-line unused-export -- kept for the public API\n\
         export const kept = 1;\nexport const dropped = 2;\nexport const used = 3;\n",
    )
    .unwrap();
    fs::write(
        root.join("src/secret.ts"),
        "export function secret() {\n  return process.env.DATABASE_SECRET;\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/client-suppressed.ts"),
        "\"use client\";\n\
         // fallow-ignore-file security-client-server-leak -- reviewed public facade\n\
         import { secret } from './secret';\n\
         export function renderSafe(input: string, el: { innerHTML: string }) {\n\
           // fallow-ignore-next-line security-sink -- sanitized upstream\n\
           el.innerHTML = input;\n\
           // fallow-ignore-next-line security-sink -- stale sink comment\n\
           const safe = secret();\n\
           return safe;\n\
         }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/gen/ignored.ts"),
        "\"use client\";\n\
         import { secret } from '../secret';\n\
         export function genSink(input: string, el: { innerHTML: string }) {\n\
           el.innerHTML = input;\n\
           return secret();\n\
         }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import { worka } from './a';\nimport { workb } from './b';\nimport { used } from './e';\n\
         import { renderSafe } from './client-suppressed';\n\
         import { genSink } from './gen/ignored';\n\
         console.log(worka(1), workb(2), used, renderSafe, genSink);\n",
    )
    .unwrap();
}

/// Save the v3 baselines and name them in the v3 config.
fn save_baselines(root: &Path) {
    let root_arg = root.to_str().unwrap();
    // The migration needs function identities in the health baseline.
    for (command, file, extra) in [
        ("dead-code", "dead-code-baseline.json", &[][..]),
        (
            "health",
            "health-baseline.json",
            &["--baseline-mode", "identity"][..],
        ),
        ("dupes", "dupes-baseline.json", &[][..]),
    ] {
        let path = root.join(file);
        let mut args = vec![
            command,
            "--root",
            root_arg,
            "--save-baseline",
            path.to_str().unwrap(),
            "--quiet",
        ];
        args.extend_from_slice(extra);
        let saved = run_fallow_raw(&args);
        assert!(saved.code <= 1, "{command}: {}", saved.stderr);
    }
    let config = V3_CONFIG.replacen(
        "{\n",
        "{\n  \"baselines\": { \"deadCode\": \"dead-code-baseline.json\", \"health\": \"health-baseline.json\", \"dupes\": \"dupes-baseline.json\" },\n",
        1,
    );
    fs::write(root.join(".fallowrc.json"), config).unwrap();
}

fn report(root: &Path, args: &[&str]) -> (i32, serde_json::Value) {
    let mut argv = args.to_vec();
    let root_arg = root.to_str().unwrap();
    argv.extend([
        "--root",
        root_arg,
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]);
    let output = run_fallow_raw(&argv);
    let mut json: serde_json::Value = serde_json::from_str(&output.stdout)
        .unwrap_or_else(|error| panic!("{args:?}: {error}\n{}\n{}", output.stdout, output.stderr));
    strip_volatile_fields(&mut json);
    strip_run_identity(&mut json);
    (output.code, json)
}

/// Remove the values that change with each run or each commit.
fn strip_run_identity(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            for key in [
                "analysis_run_id",
                "epoch_secs",
                "base_sha",
                "head",
                "span_start",
                "span_end",
                // Committing rewritten suppression comments adds one commit to git history.
                "commits_analyzed",
            ] {
                map.remove(key);
            }
            map.values_mut().for_each(strip_run_identity);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip_run_identity),
        _ => {}
    }
}

fn script_words(root: &Path, name: &str) -> Vec<String> {
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("package.json")).unwrap()).unwrap();
    manifest["scripts"][name]
        .as_str()
        .unwrap()
        .split_whitespace()
        .skip(1)
        .map(str::to_owned)
        .collect()
}

type Reports = Vec<(String, (i32, serde_json::Value))>;

fn reports(root: &Path) -> Reports {
    let mut out: Reports = [
        vec![],
        vec!["dead-code"],
        vec!["health"],
        vec!["dupes"],
        vec!["duplication"],
        vec!["security"],
        vec!["audit", "--base", "main"],
    ]
    .into_iter()
    .map(|args| (format!("{args:?}"), report(root, &args)))
    .collect();
    for (name, _) in SCRIPTS {
        let words = script_words(root, name);
        let args: Vec<&str> = words.iter().map(String::as_str).collect();
        out.push(((*name).to_owned(), report(root, &args)));
    }
    out
}

#[test]
fn migrate_v4_write_keeps_each_v3_report() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(root);
    git(root, &["init", "-q", "-b", "main"]);
    commit_all(root, "init");
    save_baselines(root);
    commit_all(root, "baselines");
    git(root, &["checkout", "-q", "-b", "feature"]);
    fs::write(root.join("src/d.ts"), "export const unused = 1;\n").unwrap();
    commit_all(root, "change");

    let before = reports(root);
    for (name, (_, json)) in &before {
        assert!(json.is_object(), "{name}");
    }

    git(root, &["checkout", "-q", "main"]);
    let write = run_fallow_raw(&[
        "migrate",
        "v4",
        "--root",
        root.to_str().unwrap(),
        "--write",
        "--preserve-v3-defaults",
    ]);
    assert_eq!(write.code, 0, "{}\n{}", write.stdout, write.stderr);
    let config = fs::read_to_string(root.join(".fallowrc.json")).unwrap();
    assert!(config.contains("\"duplication\""), "{config}");
    assert!(config.contains("\"unused-export\""), "{config}");
    assert!(
        config.contains("\"high-cyclomatic-complexity\""),
        "{config}"
    );
    assert!(config.contains("\"high-cognitive-complexity\""), "{config}");
    assert!(config.contains("\"high-crap-score\""), "{config}");
    assert!(config.contains("\"long-file\""), "{config}");
    assert!(config.contains("\"coverage-gaps\""), "{config}");
    assert!(config.contains("\"security-sinks\""), "{config}");
    assert!(config.contains("\"server-leaks\""), "{config}");
    let client_src = fs::read_to_string(root.join("src/client-suppressed.ts")).unwrap();
    assert!(
        client_src.contains("fallow-ignore-file server-leaks"),
        "{client_src}"
    );
    assert!(
        client_src.contains("fallow-ignore-next-line security-sinks"),
        "{client_src}"
    );
    assert!(script_words(root, "clones").contains(&"duplication".to_owned()));
    let prune = run_fallow_raw(&[
        "baselines",
        "prune",
        "--check",
        "--root",
        root.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(prune.code, 0, "{}\n{}", prune.stdout, prune.stderr);
    commit_all(root, "migrate");
    git(root, &["checkout", "-q", "feature"]);
    git(
        root,
        &["-c", "commit.gpgsign=false", "rebase", "-q", "main"],
    );

    let after = reports(root);
    for ((name, old), (_, new)) in before.iter().zip(&after) {
        if old != new {
            let pretty = |report: &(i32, serde_json::Value)| {
                format!(
                    "exit {}\n{}",
                    report.0,
                    serde_json::to_string_pretty(&report.1).unwrap()
                )
            };
            let (old, new) = (pretty(old), pretty(new));
            let diff = similar::TextDiff::from_lines(&old, &new)
                .unified_diff()
                .to_string();
            panic!("{name} changed after the migration:\n{diff}");
        }
    }
}
