//! Exercise both sides of the migration against the live 3.59 CLI. Some
//! options pass clap and fail only when the command resolves its scope or gates.

use std::fs;
use std::path::Path;

use crate::common::{
    CommandOutput, canonical_report, commit_all, copy_fixture, execute_command, fallow_command,
    git, parse_json, required_array, run_fallow_raw,
};
use serde_json::Value;

#[path = "../../src/migrate/v4/unread.rs"]
mod unread;
use unread::{Migration, Target, canonical};

fn run(root: &Path, line: &str) -> CommandOutput {
    let mut cmd = fallow_command();
    cmd.current_dir(root)
        .args(line.split_ascii_whitespace().skip(1))
        .args(["--no-cache", "--threads", "1"]);
    execute_command(cmd)
}

fn accepted(root: &Path, line: &str) -> CommandOutput {
    let output = run(root, line);
    assert!(
        matches!(output.code, 0 | 1),
        "{line}: {}\n{}",
        output.stderr,
        output.stdout
    );
    output
}

fn assert_equivalent(root: &Path, before: &str, after: &str) {
    let original = accepted(root, before);
    // All candidate output options point here. The committed input baseline
    // has a different name so even an empty output file is observable.
    assert!(
        !root.join("report.json").try_exists().unwrap(),
        "{before} wrote report.json"
    );
    let migrated = accepted(root, after);
    assert_eq!(original.code, migrated.code, "{before} -> {after}");
    if before.ends_with("--format json") {
        // Elapsed times and telemetry run IDs change in nested inspect reports too.
        assert_eq!(
            canonical_report(&original),
            canonical_report(&migrated),
            "{before} -> {after}"
        );
    } else {
        assert_eq!(original.stdout, migrated.stdout, "{before} -> {after}");
    }
}

fn options() -> Vec<String> {
    let reference = parse_json(&run_fallow_raw(&["schema", "--cli-reference"]));
    // The v4 spelling is absent from the 3.59 command tree.
    let mut names = vec!["--report-only".to_owned()];
    for arg in required_array(&reference, "/global_options") {
        names.push(arg["long"].as_str().unwrap().to_owned());
        if let Some(short) = arg["short"].as_str() {
            names.push(short.to_owned());
        }
        for alias in required_array(arg, "/aliases") {
            names.push(alias["name"].as_str().unwrap().to_owned());
        }
    }
    names
}

fn argument(target: Target, option: &str) -> String {
    let value = match canonical(option) {
        "--type-aware-require" => " complete",
        "--type-aware-project" => " tsconfig.json",
        "--baseline-mode" => " identity",
        "--group-by" => " package",
        "--group" => " core",
        "--tolerance" => " 0",
        "--changed-since" | "--changed-workspaces" | "--baseline-base" => " HEAD",
        "--workspace" => " @myorg/core",
        "--report-path-prefix" => " packages",
        "--diff-file" => " change.diff",
        "--baseline" => " baseline.json",
        "--save-baseline"
        | "--sarif-file"
        | "--json-file"
        | "--output-file"
        | "--save-regression-baseline"
        | "--regression-baseline" => " report.json",
        "--full-tables" => " --lean",
        "--fail-on-baseline-growth" if target == Target::ImpactClosure => {
            " --baseline baseline.json --baseline-base HEAD"
        }
        _ => "",
    };
    format!("{option}{value}")
}

struct Case {
    before: String,
    after: String,
    migration: Migration,
}

fn cases() -> Vec<Case> {
    let names = options();
    let mut cases = Vec::new();
    for mode in [
        "security",
        "dupes",
        "list --files",
        "list --entry-weight",
        "list --affected-tests --base HEAD",
        "inspect --file packages/core/src/helpers.ts",
        "inspect --symbol packages/core/src/helpers.ts:internalUsed",
        "dead-code --impact-closure packages/core/src/helpers.ts",
    ] {
        let command = mode.split_ascii_whitespace().next().unwrap();
        let target = Target::from_command(command, |flag| {
            mode.split_ascii_whitespace().any(|arg| arg == flag)
        })
        .unwrap();
        let replacement =
            mode.replacen("list", "project info", 1)
                .replacen("dupes", "duplication", 1);
        for name in &names {
            let option = canonical(name);
            let Some(migration) = target.classify(option, option == "--fail-on-baseline-growth")
            else {
                continue;
            };
            let format = if option == "--report-path-prefix" {
                "github-annotations"
            } else {
                "json"
            };
            let keep = if matches!(migration, Migration::QuietTrace) {
                " --quiet"
            } else {
                ""
            };
            cases.push(Case {
                before: format!("fallow {mode} {} --format {format}", argument(target, name)),
                after: format!("fallow {replacement}{keep} --format {format}"),
                migration,
            });
        }
    }
    cases
}

fn migrate(root: &Path, cases: &[Case]) -> Value {
    let path = root.join("package.json");
    let mut package: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (index, case) in cases.iter().enumerate() {
        package["scripts"][index.to_string()] = Value::String(case.before.clone());
    }
    fs::write(&path, serde_json::to_vec_pretty(&package).unwrap()).unwrap();
    let output = run(root, "fallow migrate v4 --write --format json");
    assert_eq!(output.code, 0, "{}\n{}", output.stderr, output.stdout);
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn every_migration_cell_matches_the_v3_command() {
    let dir = copy_fixture("workspace-cross-imports");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    fs::write(root.join("tsconfig.json"), "{}").unwrap();
    fs::write(
        root.join("change.diff"),
        "--- a/packages/core/src/helpers.ts\n+++ b/packages/core/src/helpers.ts\n\
         @@ -0,0 +1 @@\n+export const x = 1;\n",
    )
    .unwrap();
    accepted(
        root,
        "fallow dead-code --save-baseline baseline.json --format json",
    );
    commit_all(root, "baseline");
    let cases = cases();
    assert!(!cases.is_empty());
    let package = migrate(root, &cases);
    for (index, case) in cases.iter().enumerate() {
        let before = &case.before;
        let after = package["scripts"][index.to_string()].as_str().unwrap();
        let config = if before.contains("type-aware") {
            r#"{"typeAware":{"enabled":true}}"#
        } else {
            "{}"
        };
        fs::write(root.join(".fallowrc.json"), config).unwrap();
        match case.migration {
            Migration::Remove | Migration::QuietTrace => {
                assert_eq!(after, case.after, "{before}");
                assert_equivalent(root, before, after);
            }
            Migration::Unavailable | Migration::Manual(_) => {
                let output = run(root, before);
                assert_eq!(output.code, 2, "{before}: {}", output.stderr);
                if matches!(case.migration, Migration::Manual(_)) {
                    assert_eq!(before, after);
                }
            }
            Migration::SplitGate => {
                assert_eq!(before, after);
                accepted(root, before);
            }
        }
    }
}
