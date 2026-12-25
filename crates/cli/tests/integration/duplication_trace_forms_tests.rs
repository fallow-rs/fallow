//! `fallow duplication --trace` accepts a location (`FILE:LINE`) and a clone group
//! fingerprint (`dup:<fingerprint>`). The help and the input error name both
//! forms (issue #4830).

use crate::common::{run_fallow, run_fallow_raw_with_env};

#[test]
fn duplication_trace_input_error_names_both_forms() {
    let output = run_fallow(
        "duplication",
        "basic-project",
        &["--trace", "src/index.ts", "--format", "json", "--quiet"],
    );

    assert_eq!(output.code, 2, "stderr: {}", output.stderr);
    assert!(output.stdout.contains("FILE:LINE"), "{}", output.stdout);
    assert!(
        output.stdout.contains("dup:<fingerprint>"),
        "{}",
        output.stdout
    );
}

#[test]
fn duplication_trace_rejects_unsupported_formats_including_ci_and_env() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing_root = dir.path().join("does-not-exist");
    let root = missing_root.to_str().expect("utf8 path");

    for args in [
        &[
            "duplication",
            "--root",
            root,
            "--trace",
            "dup:deadbeef",
            "--format",
            "sarif",
            "--quiet",
        ][..],
        &[
            "duplication",
            "--root",
            root,
            "--trace",
            "src/a.js:3",
            "--format",
            "compact",
            "--quiet",
        ],
        &[
            "duplication",
            "--root",
            root,
            "--trace",
            "dup:deadbeef",
            "--format",
            "markdown",
        ],
        &[
            "duplication",
            "--root",
            root,
            "--trace",
            "dup:deadbeef",
            "--format",
            "codeclimate",
        ],
        &[
            "duplication",
            "--root",
            root,
            "--trace",
            "dup:deadbeef",
            "--format",
            "github-summary",
        ],
        &[
            "duplication",
            "--root",
            root,
            "--trace",
            "dup:deadbeef",
            "--ci",
        ],
    ] {
        let output = run_fallow_raw_with_env(args, &[]);
        assert_eq!(
            output.code, 2,
            "{args:?} must exit 2 before analysis: stdout={} stderr={}",
            output.stdout, output.stderr
        );
        let combined = format!("{}{}", output.stdout, output.stderr);
        assert!(
            combined.contains(
                "`fallow duplication --trace` supports only `--format human` or `--format json`."
            ),
            "{args:?}: {combined}"
        );
    }

    let env_rejected = run_fallow_raw_with_env(
        &["duplication", "--root", root, "--trace", "dup:deadbeef"],
        &[("FALLOW_FORMAT", "sarif")],
    );
    assert_eq!(
        env_rejected.code, 2,
        "FALLOW_FORMAT=sarif must exit 2 before analysis: stdout={} stderr={}",
        env_rejected.stdout, env_rejected.stderr
    );
    let combined = format!("{}{}", env_rejected.stdout, env_rejected.stderr);
    assert!(
        combined.contains(
            "`fallow duplication --trace` supports only `--format human` or `--format json`."
        ),
        "{combined}"
    );
}
