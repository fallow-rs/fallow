//! Runs a unit test alone in a child process.
//!
//! The run records, for example those in [`crate::requests`], are process-wide,
//! and most cannot be reset. Tests of one binary run in parallel in one
//! process, so a record that one test sets changes the reports that another
//! test renders. Isolate a test that sets a record that changes `exit_code`,
//! that arms `--json-file`, or that compares the reports of two live runs.

use std::process::Command;

const CHILD_ENV: &str = "FALLOW_ISOLATED_TEST_CHILD";

/// Whether the caller is the child process and must run the test body.
///
/// In the parent, this starts the child, fails when the child fails, and
/// returns `false`. `test` is the full path of the calling test, without the
/// crate name.
pub fn is_isolated_child(test: &str) -> bool {
    if std::env::var_os(CHILD_ENV).is_some_and(|value| value == test) {
        return true;
    }
    let output = Command::new(std::env::current_exe().expect("test binary path"))
        .args(["--exact", test])
        .env(CHILD_ENV, test)
        .output()
        .expect("isolated test process should start");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // The harness also succeeds when the name matches no test.
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "isolated test {test} failed: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}
