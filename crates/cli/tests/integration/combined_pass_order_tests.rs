//! The bare `fallow` run runs the duplication pass before the dead-code pass
//! when health shares the dead-code parse. A failed duplication pass must not
//! stop the dead-code pass: it still saves its baseline, and its error keeps
//! precedence.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use crate::common::run_fallow_raw;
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
