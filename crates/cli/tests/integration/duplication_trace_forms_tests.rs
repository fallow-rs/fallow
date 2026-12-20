//! `fallow duplication --trace` accepts a location (`FILE:LINE`) and a clone group
//! fingerprint (`dup:<fingerprint>`). The help and the input error name both
//! forms (issue #4830).

use crate::common::run_fallow;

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
