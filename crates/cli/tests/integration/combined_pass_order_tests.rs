//! The bare `fallow` run runs the duplication pass before the dead-code pass
//! when health shares the dead-code parse. A failed duplication pass must not
//! stop the dead-code pass: it still saves its baseline, and its error keeps
//! precedence.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{parse_json, run_fallow_raw};
use tempfile::TempDir;

fn project() -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"pass-order","version":"1.0.0","private":true,"main":"src/index.js"}"#,
    )
    .expect("package.json");
    std::fs::write(root.join("src/index.js"), "export const used = 1;\n").expect("entry");
    std::fs::write(root.join("src/unused.js"), "export const unused = 2;\n").expect("unused");
    dir
}

#[test]
fn a_failed_duplication_pass_still_saves_the_dead_code_baseline() {
    let dir = project();
    let root = dir.path().to_str().expect("UTF-8 path");
    let saved = dir.path().join("dead-code-baseline.json");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"baselines":{"duplication":"invalid-duplication-baseline.json"}}"#,
    )
    .unwrap();

    std::fs::write(dir.path().join("invalid-duplication-baseline.json"), "{").unwrap();
    let output = run_fallow_raw(&[
        "--root",
        root,
        "--save-baseline",
        saved.to_str().expect("UTF-8 path"),
        "--format",
        "json",
        "--quiet",
    ]);

    assert_eq!(
        output.code, 2,
        "an invalid duplication baseline is an input error"
    );
    assert!(
        saved.exists(),
        "the dead-code pass saved no baseline: {}",
        output.stderr
    );
}

/// The two passes run at the same time, and the missing workspace fails both.
/// `parse_json` reads the complete stdout, so a second error document fails
/// the test.
#[test]
fn two_failed_passes_report_one_error() {
    let dir = project();
    let output = run_fallow_raw(&[
        "--root",
        dir.path().to_str().expect("UTF-8 path"),
        "--only-analyses",
        "dead-code,duplication",
        "--workspace",
        "missing",
        "--format",
        "json",
        "--quiet",
    ]);

    assert_eq!(output.code, 2, "{}", output.stderr);
    assert_eq!(parse_json(&output)["error"], true);
}

/// The duplication pass runs on the parse of the dead-code pass, and each pass
/// fails on its own malformed baseline.
#[test]
fn two_malformed_baselines_report_one_json_error_and_one_text_error() {
    let dir = project();
    std::fs::write(dir.path().join("malformed.json"), "{bad").expect("baseline");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"baselines":{"dead_code":"malformed.json","duplication":"malformed.json"}}"#,
    )
    .expect("config");
    let output = run_fallow_raw(&[
        "--root",
        dir.path().to_str().expect("UTF-8 path"),
        "--format",
        "json",
        "--quiet",
    ]);

    assert_eq!(output.code, 2, "{}", output.stderr);
    let document = parse_json(&output);
    assert_eq!(document["error"], true);
    // Either pass can fail first.
    let errors = format!("{} {}", document["message"], output.stderr);
    assert!(
        errors.contains("failed to apply duplication baseline"),
        "{errors}"
    );
    assert!(errors.contains("failed to parse baseline"), "{errors}");
}
