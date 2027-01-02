//! The public parts of a custom capture, used from another crate.
//!
//! The file has one test: the signal cleanup runs once per process.

#![cfg(unix)]
#![expect(clippy::expect_used, reason = "a failed setup step must stop the test")]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use fallow_process::{
    DEFAULT_MAX_CAPTURE_BYTES, POST_EXIT_DRAIN_GRACE, POST_KILL_DRAIN_GRACE, ScopedChild,
    TreeWaitOutcome, create_cleanup_paths_dynamic, drain_and_kill, spawn_pipe_collector,
};

/// A caller that also writes to stdin cannot use `output_with_timeout`, so it
/// builds the same capture from the public parts.
#[test]
fn a_custom_capture_is_bounded_and_its_directory_goes_with_the_cleanup() {
    let (dir, _id) = create_cleanup_paths_dynamic(|| {
        let dir = tempfile::tempdir()?;
        let path = dir.path().to_path_buf();
        Ok((dir, vec![path]))
    })
    .expect("register a directory");

    let mut command = Command::new("sh");
    command
        .args(["-c", "printf out; sleep 30 &"])
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let started = Instant::now();
    let mut child = ScopedChild::spawn_process_tree(&mut command).expect("spawn the child");
    let stdout = spawn_pipe_collector(child.take_stdout(), DEFAULT_MAX_CAPTURE_BYTES);
    let outcome = child
        .wait_tree_timeout(started.checked_add(Duration::from_secs(10)))
        .expect("wait for the child");
    let TreeWaitOutcome::Exited(reaped) = outcome else {
        panic!("the child did not exit");
    };
    assert!(
        !stdout.wait_done(POST_EXIT_DRAIN_GRACE),
        "the background process does not hold the pipe"
    );
    child.terminate_registered_tree();
    assert!(
        stdout.wait_done(POST_KILL_DRAIN_GRACE * 20),
        "the background process survived the termination"
    );
    let status = child.finish_tree(reaped).expect("reap the child");
    assert!(status.success());
    assert!(!stdout.truncated());
    assert_eq!(stdout.take_bytes(), b"out");

    assert!(dir.path().is_dir());
    drain_and_kill();
    assert!(!dir.path().exists(), "the cleanup kept the directory");
}
