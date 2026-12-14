//! Adopted laws (`fallow mutation laws`) through real calls of the
//! `node:test` runner companion.

use std::fs;
use std::path::{Path, PathBuf};

use fallow_engine::git_fixture::fixture_git as git;
use fallow_output::{
    MutationLawCalibrationStatus, MutationLawCaseVerdict, MutationLawChallengeStatus,
    MutationLawResult, MutationLawsOutput, serialize_mutation_laws_json_output,
};

use crate::mutation::MutationLawsOptions;
use crate::{AnalysisOptions, validate_mutation_laws};

/// A ratio that puts the first value on top, so a swap changes it.
const BROKEN: &str = "export const ratio = (a, b) => a / b;\n";
/// A ratio that puts the larger value on top.
const FIXED: &str = "export const ratio = (a, b) => Math.max(a, b) / Math.min(a, b);\n";
const CODEC: &str = "export const encode = (text) => [...text].reverse().join(\"\");\nexport const decode = (text) => [...text].reverse().join(\"\");\nexport const clamp = (value, limit) => Math.min(value, limit);\n";
const TEST: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { ratio } from \"../src/fixed.mjs\";\n\ntest(\"ratio of equal values\", () => {\n  assert.equal(ratio(3, 3), 1);\n});\n";

fn write(root: &Path, file: &str, text: &str) {
    let target = root.join(file);
    fs::create_dir_all(target.parent().expect("parent")).expect("dir");
    fs::write(target, text).expect("write");
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    write(
        &root,
        "package.json",
        r#"{"name":"p","private":true,"type":"module","scripts":{"test":"node --test test/ratio.test.mjs"}}"#,
    );
    write(
        &root,
        ".fallowrc.json",
        r#"{"entry":["src/*.mjs","test/*.test.mjs"],"mutation":{"runner":"node-test"}}"#,
    );
    write(&root, "src/broken.mjs", BROKEN);
    write(&root, "src/fixed.mjs", FIXED);
    write(&root, "src/codec.mjs", CODEC);
    write(&root, "test/ratio.test.mjs", TEST);
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "user.name", "Test"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "init"]);
    (dir, root)
}

fn symmetry(id: &str, file: &str, extra: &str) -> String {
    format!(
        r#"{{"id":"{id}","target":{{"file":"{file}","export":"ratio"}},"predicate":{{"kind":"symmetry","swap":[0,1]}},"cases":[{{"id":"same","args":[3,3]}},{{"id":"pair","args":[4,2]}}],"calibration":{{"case":{{"id":"equal","args":[5,5]}},"wrong":2}}{extra}}}"#
    )
}

fn challenge(id: &str, find: &str, replace: &str) -> String {
    format!(
        r#"{{"id":"{id}","source":"src/fixed.mjs","find":"{find}","replace":"{replace}","intent":"breaks the ratio","author":"maintainer"}}"#
    )
}

fn laws() -> Vec<String> {
    let challenges = [
        challenge("drop-max", "Math.max(a, b) / Math.min(a, b)", "a / b"),
        challenge("throws", "Math.max(a, b) / Math.min(a, b)", "null.ratio"),
        challenge("same-order", "Math.max(a, b)", "Math.max(b, a)"),
    ]
    .join(",");
    vec![
        symmetry("broken", "src/broken.mjs", ""),
        symmetry("fixed", "src/fixed.mjs", &format!(r#","challenge":[{challenges}]"#)),
        symmetry(
            "loose",
            "src/broken.mjs",
            r#","equality":{"kind":"absolute","tolerance":10}"#,
        ),
        r#"{"id":"codec","target":{"file":"src/codec.mjs","export":"encode"},"predicate":{"kind":"round-trip","inverse":"decode"},"cases":[{"id":"text","args":["abc"]}],"calibration":{"case":{"id":"empty","args":[""]},"wrong":"x"}}"#.to_owned(),
        r#"{"id":"clamp","target":{"file":"src/codec.mjs","export":"clamp"},"predicate":{"kind":"idempotent"},"cases":[{"id":"high","args":[12,10]}],"calibration":{"case":{"id":"low","args":[1,10]},"wrong":2}}"#.to_owned(),
        r#"{"id":"no-export","target":{"file":"src/codec.mjs","export":"nope"},"predicate":{"kind":"idempotent"},"cases":[{"id":"one","args":[1]}],"calibration":{"case":{"id":"two","args":[2]},"wrong":3}}"#.to_owned(),
    ]
}

fn run(root: &Path, laws: &[String]) -> Result<MutationLawsOutput, crate::ProgrammaticError> {
    let document = format!(r#"{{"schema_version":"1","laws":[{}]}}"#, laws.join(","));
    validate_mutation_laws(&MutationLawsOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        document: document.into_bytes(),
        ..MutationLawsOptions::default()
    })
}

fn law<'a>(output: &'a MutationLawsOutput, id: &str) -> &'a MutationLawResult {
    output.laws.iter().find(|law| law.id == id).expect("law")
}

fn verdicts(law: &MutationLawResult) -> Vec<(&str, MutationLawCaseVerdict)> {
    law.cases
        .iter()
        .map(|case| (case.id.as_str(), case.verdict))
        .collect()
}

#[test]
fn each_verdict_comes_from_real_calls_and_the_output_does_not_depend_on_order() {
    let (_dir, root) = project();
    let output = run(&root, &laws()).expect("the check completes");

    let broken = law(&output, "broken");
    assert_eq!(
        broken.calibration.status,
        MutationLawCalibrationStatus::Passed
    );
    assert_eq!(
        verdicts(broken),
        [
            ("pair", MutationLawCaseVerdict::Violated),
            ("same", MutationLawCaseVerdict::Holds)
        ]
    );
    assert_eq!(broken.cases[0].left, Some(serde_json::json!(2)));
    assert_eq!(broken.cases[0].right, Some(serde_json::json!(0.5)));

    let fixed = law(&output, "fixed");
    assert_eq!(
        verdicts(fixed),
        [
            ("pair", MutationLawCaseVerdict::Holds),
            ("same", MutationLawCaseVerdict::Holds)
        ]
    );
    let challenge: Vec<(&str, MutationLawChallengeStatus, Option<&str>)> = fixed
        .challenge
        .iter()
        .map(|entry| (entry.id.as_str(), entry.status, entry.case.as_deref()))
        .collect();
    assert_eq!(
        challenge,
        [
            ("drop-max", MutationLawChallengeStatus::Caught, Some("pair")),
            ("same-order", MutationLawChallengeStatus::Missed, None),
            (
                "throws",
                MutationLawChallengeStatus::ErrorNotPredicate,
                None
            ),
        ]
    );

    let loose = law(&output, "loose");
    assert_eq!(
        loose.calibration.status,
        MutationLawCalibrationStatus::Failed
    );
    assert!(!loose.calibration.rejects_wrong);
    assert_eq!(
        verdicts(loose),
        [
            ("pair", MutationLawCaseVerdict::NotChecked),
            ("same", MutationLawCaseVerdict::NotChecked)
        ]
    );

    assert_eq!(
        verdicts(law(&output, "codec")),
        [("text", MutationLawCaseVerdict::Holds)]
    );
    assert_eq!(
        verdicts(law(&output, "clamp")),
        [("high", MutationLawCaseVerdict::Holds)]
    );
    let no_export = law(&output, "no-export");
    assert_eq!(
        no_export.calibration.status,
        MutationLawCalibrationStatus::Failed
    );
    assert!(
        no_export
            .calibration
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("not a function"))
    );
    assert_eq!(output.summary.violated, 1);
    assert_eq!(output.summary.calibration_failed, 2);
    assert!(output.changed_paths.is_empty());
    assert_eq!(
        fs::read_to_string(root.join("src/fixed.mjs")).expect("read"),
        FIXED
    );

    let mut reversed = laws();
    reversed.reverse();
    let again = run(&root, &reversed).expect("the check completes");
    let bytes = |output: MutationLawsOutput| {
        serde_json::to_string(&serialize_mutation_laws_json_output(output).expect("JSON"))
            .expect("text")
    };
    assert_eq!(bytes(output), bytes(again));
}

/// Issue #6109: the run directory holds the text of each challenge, and no
/// authored text may stay on disk after the check.
#[test]
fn the_check_leaves_no_file_with_the_challenge_text() {
    let (_dir, root) = project();
    let marker = "ZZ-challenge-text-6109";
    let replace = format!("Math.max(a, b) / Math.min(a, b) + \\\"{marker}\\\".length * 0");
    let challenges = format!(
        r#","challenge":[{}]"#,
        challenge("marker", "Math.max(a, b) / Math.min(a, b)", &replace)
    );
    run(&root, &[symmetry("fixed", "src/fixed.mjs", &challenges)]).expect("the check completes");
    let mut stack = vec![root.join(".fallow")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let text = fs::read(&path).unwrap_or_default();
                assert!(
                    !String::from_utf8_lossy(&text).contains(marker),
                    "{} holds the challenge text",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn a_challenge_that_gives_no_mutant_or_a_missing_target_is_refused_before_any_call() {
    let (_dir, root) = project();
    let missing = format!(
        r#","challenge":[{}]"#,
        challenge("nowhere", "no such text", "x")
    );
    let error = run(&root, &[symmetry("fixed", "src/fixed.mjs", &missing)])
        .expect_err("a challenge that does not bind");
    assert_eq!(error.code.as_deref(), Some("FALLOW_MUTATION_LAWS_INVALID"));
    assert!(
        error.message.contains("gives no mutant"),
        "{}",
        error.message
    );
    let unswitched = format!(
        r#","challenge":[{}]"#,
        challenge(
            "top-level",
            "export const ratio = (a, b) => Math.max(a, b) / Math.min(a, b);",
            "export const ratio = (a, b) => a / b;"
        )
    );
    let error = run(&root, &[symmetry("fixed", "src/fixed.mjs", &unswitched)])
        .expect_err("a challenge without a switch host");
    assert_eq!(error.code.as_deref(), Some("FALLOW_MUTATION_LAWS_INVALID"));
    assert!(
        error.message.contains("not-switchable"),
        "{}",
        error.message
    );
    let error = run(&root, &[symmetry("gone", "src/gone.mjs", "")])
        .expect_err("a target that does not exist");
    assert_eq!(error.code.as_deref(), Some("FALLOW_MUTATION_LAWS_INVALID"));
    assert!(
        error.message.contains("does not exist"),
        "{}",
        error.message
    );
}

#[test]
fn two_paths_of_one_file_share_one_module_of_the_run() {
    let (_dir, root) = project();
    std::os::unix::fs::symlink(root.join("src/fixed.mjs"), root.join("src/alias.mjs"))
        .expect("symlink");
    let output = run(
        &root,
        &[
            symmetry(
                "alias",
                "src/alias.mjs",
                &format!(
                    r#","challenge":[{}]"#,
                    challenge("drop-max", "Math.max(a, b) / Math.min(a, b)", "a / b")
                        .replace("src/fixed.mjs", "src/alias.mjs")
                ),
            ),
            symmetry("fixed", "src/fixed.mjs", ""),
        ],
    )
    .expect("the check completes");
    for id in ["alias", "fixed"] {
        let law = law(&output, id);
        assert_eq!(
            law.calibration.status,
            MutationLawCalibrationStatus::Passed,
            "{:?}",
            law.calibration.reason
        );
        assert_eq!(
            verdicts(law),
            [
                ("pair", MutationLawCaseVerdict::Holds),
                ("same", MutationLawCaseVerdict::Holds)
            ]
        );
    }
    let alias = law(&output, "alias");
    assert_eq!(alias.target_file, "src/alias.mjs");
    assert_eq!(
        alias.challenge[0].status,
        MutationLawChallengeStatus::Caught,
        "a challenge through the alias changes the module that the calls run"
    );
}
