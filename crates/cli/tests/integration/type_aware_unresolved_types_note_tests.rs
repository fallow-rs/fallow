#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! Under `typeAware.require: "complete"`, a run that has the
//! `type-aware-unresolved-types` gate entry prints one warning on stderr with
//! the same count, in each command and format (#7364).

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{
    CommandOutput, commit_all, git, parse_json, run_fallow_raw_with_type_aware_sidecar,
};

const WARNING: &str = "an unresolved import can hide a use or a type from ";

/// A package whose public signature names a type of a package that is not
/// installed. The change on the branch adds no finding.
fn write_project(root: &Path) {
    fs::create_dir_all(root.join("src")).unwrap();
    for (file, content) in [
        (
            "package.json",
            r#"{"name": "own", "exports": {".": "./src/index.ts"}, "dependencies": {"absent": "1.0.0"}}"#,
        ),
        (
            "tsconfig.json",
            r#"{"compilerOptions": {"strict": true}, "include": ["src"]}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"typeAware": {"enabled": true, "require": "complete"}}"#,
        ),
        (
            "src/index.ts",
            "import type { Foo } from \"absent\";\nexport const a = (b: Foo): number => 1;\n",
        ),
    ] {
        fs::write(root.join(file), content).unwrap();
    }
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    fs::write(
        root.join("src/index.ts"),
        "import type { Foo } from \"absent\";\nexport const a = (b: Foo): number => 2;\n",
    )
    .unwrap();
    commit_all(root, "change");
}

fn run(root: &Path, args: &[&str]) -> CommandOutput {
    let root = root.to_str().expect("root should be utf-8");
    let output = run_fallow_raw_with_type_aware_sidecar(&[args, &["--root", root]].concat());
    assert_eq!(
        output.code, 0,
        "{args:?}\nstdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    output
}

/// The counts of the warnings on stderr.
fn warned_counts(output: &CommandOutput) -> Vec<u64> {
    output
        .stderr
        .lines()
        .filter_map(|line| line.split_once(WARNING))
        .map(|(_, rest)| {
            let count = rest.split(' ').next().expect("the warning has a count");
            count.parse().expect("the count is a number")
        })
        .collect()
}

fn observed(output: &CommandOutput) -> u64 {
    let json = parse_json(output);
    let observed = &json["gate_outcomes"]["type-aware-unresolved-types"]["observed"];
    // The entry stores the count as a float without a fraction.
    let count = observed
        .as_f64()
        .unwrap_or_else(|| panic!("the gate entry has a count: {}", json["gate_outcomes"]));
    count
        .to_string()
        .parse()
        .expect("the count is a whole number")
}

#[test]
fn an_audit_without_findings_warns_in_each_output() {
    let tmp = TempDir::new().expect("temp dir should be created");
    write_project(tmp.path());
    let audit = ["audit", "--base", "main"];

    let json = run(tmp.path(), &[&audit[..], &["--format", "json"]].concat());
    assert_eq!(parse_json(&json)["summary"]["dead_code_findings"], 0);
    let count = observed(&json);
    assert_eq!(warned_counts(&json), [count]);

    for extra in [
        &[][..],
        &["--summary"][..],
        &["--format", "sarif"][..],
        &["--format", "pr-comment-github"][..],
        &["--brief"][..],
        &["--brief", "--format", "json"][..],
        &["--walkthrough-guide"][..],
    ] {
        let output = run(tmp.path(), &[&audit[..], extra].concat());
        assert_eq!(
            warned_counts(&output),
            [count],
            "{extra:?}: {}",
            output.stderr
        );
    }
    let quiet = run(tmp.path(), &[&audit[..], &["--quiet"]].concat());
    assert!(warned_counts(&quiet).is_empty(), "{}", quiet.stderr);
}

#[test]
fn a_bare_run_prints_one_warning_with_the_count_of_all_sections() {
    let tmp = TempDir::new().expect("temp dir should be created");
    write_project(tmp.path());

    let json = run(tmp.path(), &["--format", "json"]);
    let count = observed(&json);
    let sections: Vec<u64> = [&["dead-code"][..], &["health", "--type-coupling"][..]]
        .iter()
        .map(|section| {
            let output = run(tmp.path(), &[section, &["--format", "json"][..]].concat());
            let count = observed(&output);
            assert_eq!(warned_counts(&output), [count], "{section:?}");
            count
        })
        .collect();
    assert!(sections.iter().all(|section| *section > 0), "{sections:?}");
    assert_eq!(count, sections.iter().sum::<u64>());

    for format in ["json", "sarif", "human", "compact"] {
        let output = run(tmp.path(), &["--format", format]);
        assert_eq!(
            warned_counts(&output),
            [count],
            "{format}: {}",
            output.stderr
        );
    }
}
