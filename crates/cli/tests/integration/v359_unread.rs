//! Exercise both sides of the migration against the live 3.59 CLI. Some
//! options pass clap and fail only when the command resolves its scope or gates.

use std::fs;
use std::path::Path;

use crate::common::{parse_json, required_array, run_fallow_raw};
use serde_json::Value;

use fallow_cli::migration_options::{Migration, canonical, classify};

#[path = "v359_matrix/architecture.rs"]
mod architecture;
#[path = "v359_matrix/fixture.rs"]
mod fixture;
#[path = "v359_matrix/inputs.rs"]
mod inputs;
#[path = "v359_matrix/modes.rs"]
mod modes;
#[path = "v359_matrix/production.rs"]
mod production;
#[path = "v359_matrix/selection.rs"]
mod selection;

use fixture::{Fixture, run};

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

fn argument(mode: &str, option: &str) -> String {
    let value = match canonical(option) {
        "--type-aware-require" => " complete",
        "--type-aware-project" => " tsconfig.json",
        "--baseline-mode" => " identity",
        "--group-by" => " package",
        "--group" => " core",
        "--tolerance" => " 0",
        "--changed-since" | "--changed-workspaces" => " main",
        "--baseline-base" => " HEAD",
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
        "--fail-on-baseline-growth" if mode.contains("--impact-closure") => {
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

fn cases(old: &str, new: &str, args: &str, names: &[String]) -> Vec<Case> {
    let mut cases = Vec::new();
    let command = old.split(" --").next().unwrap();
    let words: Vec<_> = old.split_ascii_whitespace().collect();
    for name in names {
        let option = canonical(name);
        let Some(migration) = classify(command, &words, option) else {
            continue;
        };
        let format = if option == "--report-path-prefix" {
            " --format github-annotations"
        } else if args.contains("--format") {
            ""
        } else {
            " --format json"
        };
        let keep = if matches!(migration, Migration::QuietTrace) {
            " --quiet"
        } else {
            ""
        };
        let tail = if args.is_empty() {
            String::new()
        } else {
            format!(" {args}")
        };
        let argument = argument(old, name);
        let mut add = |value: &str| {
            cases.push(Case {
                before: format!("fallow {old} {value}{format}{tail}"),
                after: format!("fallow {new}{keep}{format}{tail}"),
                migration,
            });
        };
        add(&argument);
        if migration == Migration::Applied && argument.contains(' ') {
            add(&argument.replacen(' ', "=", 1));
        }
    }
    assert!(!cases.is_empty(), "{old}");
    cases
}

fn migrate<'a>(root: &Path, lines: impl IntoIterator<Item = &'a str>) -> Value {
    let path = root.join("package.json");
    let mut package = serde_json::json!({"name":"bridge","scripts":{}});
    for (index, line) in lines.into_iter().enumerate() {
        package["scripts"][index.to_string()] = Value::String(line.to_owned());
    }
    fs::write(&path, serde_json::to_vec_pretty(&package).unwrap()).unwrap();
    let output = run(root, "fallow migrate v4 --write --format json");
    assert_eq!(output.code, 0, "{}\n{}", output.stderr, output.stdout);
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn analysis_and_listing_options() {
    check_modes(&[
        ("security", "security", ""),
        ("dupes", "duplication", ""),
        ("list --files", "project info --files", ""),
        ("list --entry-weight", "project info --entry-weight", ""),
        (
            "list --affected-tests",
            "project info --affected-tests",
            "--base HEAD",
        ),
        (
            "inspect --file packages/core/src/helpers.ts",
            "inspect --file packages/core/src/helpers.ts",
            "",
        ),
        (
            "inspect --symbol packages/core/src/helpers.ts:internalUsed",
            "inspect --symbol packages/core/src/helpers.ts:internalUsed",
            "",
        ),
        (
            "dead-code --impact-closure packages/core/src/helpers.ts",
            "dead-code --impact-closure packages/core/src/helpers.ts",
            "",
        ),
    ]);
}

fn check_modes(modes: &[(&str, &str, &str)]) {
    check_fixture(&Fixture::new(), modes);
}

fn check_fixture(fixture: &Fixture, modes: &[(&str, &str, &str)]) {
    let names = options();
    let scripts = tempfile::tempdir().unwrap();
    for &(old, new, args) in modes {
        let cases = cases(old, new, args, &names);
        let package = migrate(
            scripts.path(),
            cases.iter().map(|case| case.before.as_str()),
        );
        for (index, case) in cases.iter().enumerate() {
            let before = &case.before;
            let after = package["scripts"][index.to_string()].as_str().unwrap();
            fixture.prepare(old, before);
            match case.migration {
                Migration::Remove | Migration::QuietTrace => {
                    // setup-hooks always needs a human choice of replacement.
                    if old == "setup-hooks" {
                        assert_eq!(before, after);
                    } else {
                        assert_eq!(after, case.after, "{before}");
                    }
                    fixture.assert_equivalent(old, before, &case.after);
                }
                Migration::Applied => {
                    assert_eq!(after, before.replacen(old, new, 1), "{before}");
                    let stderr = fixture.assert_equivalent(old, before, &case.after);
                    let command = old.split(" packages/").next().unwrap();
                    let option = before["fallow ".len() + old.len() + 1..]
                        .split([' ', '='])
                        .next()
                        .unwrap();
                    let expected = format!(
                        "warning: {option} has no effect on fallow {command}. Version 4 applies it. Remove the option to keep this result after the upgrade."
                    );
                    assert_eq!(
                        stderr.lines().filter(|&line| line == expected).count(),
                        1,
                        "{before}: {stderr}"
                    );
                }
                Migration::Unavailable | Migration::Manual(_) => {
                    let output = fixture.invoke(before, None);
                    assert_eq!(
                        output.code, 2,
                        "{before}: {} {}",
                        output.stderr, output.stdout
                    );
                    if matches!(case.migration, Migration::Manual(_)) {
                        assert_eq!(before, after);
                    }
                }
                Migration::SplitGate => {
                    assert_eq!(before, after);
                    fixture.accepted(old, before, None);
                }
            }
        }
    }
}
