//! Companion processes that write too much, hang, or leave processes behind.

use super::*;

/// Far below the 30 seconds that the fixtures block and far above a slow
/// start on a loaded machine.
const HANG_LIMIT: Duration = Duration::from_secs(20);

struct Fixture {
    root: PathBuf,
    sidecar: PathBuf,
    _dirs: [tempfile::TempDir; 2],
}

/// A project root and a companion script. Each start of the companion adds a
/// line to `launches` in the directory of the script.
fn fixture(script: &str) -> Fixture {
    let project = tempfile::tempdir().expect("project directory");
    let install = tempfile::tempdir().expect("install directory");
    let sidecar = install.path().join("sidecar.sh");
    fallow_engine::stub_executable::write_stub_executable(
        &sidecar,
        &format!("#!/bin/sh\necho start >> launches\n{script}"),
    );
    Fixture {
        root: dunce::canonicalize(project.path()).expect("canonical root"),
        sidecar: dunce::canonicalize(&sidecar).expect("canonical sidecar"),
        _dirs: [project, install],
    }
}

impl Fixture {
    /// A session with a companion that already runs, so `timeout` does not
    /// include the start of the shell.
    fn session(&self, timeout: Duration) -> TypeAwareSession {
        let mut session =
            TypeAwareSession::new_with_sidecar(&self.root, sibling(&self.sidecar), false)
                .expect("start the session");
        session.timeout = timeout;
        let launches = self.sidecar.with_file_name("launches");
        let started = Instant::now();
        while std::fs::read(&launches).map_or(true, |text| text.is_empty()) {
            assert!(started.elapsed() < Duration::from_mins(2), "no start");
            std::thread::sleep(Duration::from_millis(5));
        }
        session
    }

    fn launches(&self) -> usize {
        std::fs::read_to_string(self.sidecar.with_file_name("launches"))
            .expect("read launches")
            .lines()
            .count()
    }
}

fn send(
    session: &mut TypeAwareSession,
    request: &str,
    changes: Option<&TypeAwareFileChanges>,
) -> Result<u32, String> {
    let root = session.root.clone();
    session
        .run_semantic_request(&root, request, changes)
        .map_err(|error| error.to_string())
}

/// A shell companion that runs `before` for each request and then answers
/// with its process ID.
fn answering(before: &str) -> String {
    format!(
        r#"while IFS= read -r line; do
  case "$line" in *shutdown*) exit 0;; esac
  id=$(printf '%s' "$line" | sed 's/.*"request_id":\([0-9]*\).*/\1/')
  revision=$(printf '%s' "$line" | sed 's/.*"revision":\([0-9]*\).*/\1/')
  {before}
  printf '{{"request_id":%s,"revision":%s,"response":%s}}\n' "$id" "$revision" "$$"
done
"#
    )
}

#[test]
fn stderr_warnings_do_not_end_a_persistent_session() {
    // Each request writes more than half of the stderr limit.
    let _lifecycle_lock = tests::lock_sidecar_lifecycle_tests();
    let fixture = fixture(&answering("head -c 10000 /dev/zero | tr '\\0' w >&2"));
    let mut session = fixture.session(HANG_LIMIT);

    let first = send(&mut session, "1", None).expect("first answer");
    for _ in 0..4 {
        assert_eq!(send(&mut session, "n", None), Ok(first));
    }
    assert_eq!(fixture.launches(), 1);
}

#[test]
fn the_error_of_a_session_has_the_end_of_stderr() {
    let _lifecycle_lock = tests::lock_sidecar_lifecycle_tests();
    let fixture = fixture(
        "read -r line\nhead -c 40000 /dev/zero | tr '\\0' w >&2\necho 'the cause' >&2\nexit 1\n",
    );
    let mut session = fixture.session(HANG_LIMIT);

    let error = send(&mut session, "1", None).expect_err("the companion exits");
    assert!(error.ends_with("the cause"), "{error}");
}

/// A request larger than the pipe buffer blocks the write. The timeout must
/// cover it, and a second attempt would only double the wait.
#[test]
fn a_blocked_session_write_times_out_without_a_retry() {
    let _lifecycle_lock = tests::lock_sidecar_lifecycle_tests();
    let fixture = fixture("exec sleep 30\n");
    let mut session = fixture.session(Duration::from_secs(1));

    let started = Instant::now();
    let error = send(&mut session, &"x".repeat(2 * 1024 * 1024), None).expect_err("timeout");

    assert!(error.contains("timed out"), "{error}");
    assert!(!error.contains("after one restart"), "{error}");
    assert!(started.elapsed() < HANG_LIMIT);
    assert_eq!(fixture.launches(), 1);
}

#[test]
fn a_session_starts_a_new_process_after_a_timeout() {
    let _lifecycle_lock = tests::lock_sidecar_lifecycle_tests();
    let fixture = fixture(&format!(
        "if [ \"$(wc -l < launches)\" -eq 1 ]; then exec sleep 30; fi\n{}",
        answering(":")
    ));
    let mut session = fixture.session(Duration::from_secs(1));
    send(&mut session, "1", None).expect_err("timeout");

    session.timeout = HANG_LIMIT;
    send(&mut session, "2", None).expect("answer of the new process");
    assert_eq!(fixture.launches(), 2);
}

/// The companion exits while a background process holds its stdout open.
#[test]
fn a_session_sees_the_exit_of_a_companion_whose_stdout_stays_open() {
    let _lifecycle_lock = tests::lock_sidecar_lifecycle_tests();
    let fixture = fixture("read -r line\nsleep 30 &\necho 'the cause' >&2\nexit 1\n");
    let mut session = fixture.session(Duration::from_secs(25));

    let started = Instant::now();
    let error = send(&mut session, "1", None).expect_err("the companion exits");

    assert!(error.contains("the cause"), "{error}");
    assert!(started.elapsed() < HANG_LIMIT);
    assert_eq!(fixture.launches(), 2);
}

#[test]
fn an_oversized_request_keeps_the_process_and_the_revision() {
    let _lifecycle_lock = tests::lock_sidecar_lifecycle_tests();
    let fixture = fixture(&answering(":"));
    let mut session = fixture.session(HANG_LIMIT);
    let first = send(&mut session, "1", None).expect("first answer");

    let oversized = "x".repeat(MAX_REQUEST_BYTES);
    let error = send(&mut session, &oversized, None).expect_err("oversized");
    assert!(error.contains("byte limit"), "{error}");
    assert_eq!((session.request_id, session.revision), (1, 1));
    assert_eq!(send(&mut session, "2", None), Ok(first));

    // The process never got these changes, so its state is stale.
    let changes = TypeAwareFileChanges {
        changed: vec![PathBuf::from("src/a.ts")],
        ..TypeAwareFileChanges::default()
    };
    send(&mut session, &oversized, Some(&changes)).expect_err("oversized");
    let last = send(&mut session, "3", None).expect("answer of a new process");
    assert_ne!(last, first);
}

#[test]
fn a_change_list_that_is_too_long_becomes_a_full_invalidation() {
    let _lifecycle_lock = tests::lock_sidecar_lifecycle_tests();
    let fixture = fixture(&answering(
        "case \"$line\" in *invalidate_all*) ;; *) exit 1;; esac",
    ));
    let mut session = fixture.session(HANG_LIMIT);
    let changes = TypeAwareFileChanges {
        changed: vec![PathBuf::from("x".repeat(MAX_REQUEST_BYTES))],
        ..TypeAwareFileChanges::default()
    };

    send(&mut session, "1", Some(&changes)).expect("answer after the invalidation");
    assert_eq!(session.request_id, 1);
}

/// The companion exits while a background process holds its stdout and
/// stderr. The response is complete, so the request must not wait for the
/// timeout.
#[test]
fn a_descendant_that_holds_the_pipes_does_not_block_a_finished_request() {
    let _lifecycle_lock = tests::lock_sidecar_lifecycle_tests();
    let fixture = fixture("cat >/dev/null\nsleep 30 &\necho 7\n");

    let started = Instant::now();
    let response = run_sidecar_json::<_, u32>(
        sibling(&fixture.sidecar),
        &fixture.root,
        &(),
        Duration::from_secs(25),
        MAX_RESPONSE_BYTES,
        false,
    );

    assert_eq!(response, Ok(7));
    assert!(started.elapsed() < HANG_LIMIT);
}

#[test]
fn an_oversized_response_ends_the_companion_early() {
    let _lifecycle_lock = tests::lock_sidecar_lifecycle_tests();
    let fixture = fixture("cat >/dev/null\nhead -c 1000 /dev/zero\nexec sleep 30\n");

    let started = Instant::now();
    let error = run_sidecar_json::<_, u32>(
        sibling(&fixture.sidecar),
        &fixture.root,
        &(),
        Duration::from_secs(25),
        64,
        false,
    )
    .expect_err("oversized response");

    assert!(error.contains("exceeded the 64-byte limit"), "{error}");
    assert!(started.elapsed() < HANG_LIMIT);
}

/// `status` passes the root as the user wrote it, for example `/tmp/app` on
/// macOS, where `/tmp` is a link. A package of a monorepo also gets the tools
/// of the workspace root on `PATH`.
#[test]
fn child_path_removes_shims_of_a_linked_root_and_of_the_workspace_root() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let top = dunce::canonicalize(dir.path()).expect("canonical directory");
    let workspace = top.join("workspace");
    let app_bin = workspace.join("packages/app/node_modules/.bin");
    let workspace_bin = workspace.join("node_modules/.bin");
    let trusted = top.join("trusted");
    for dir in [&app_bin, &workspace_bin, &trusted] {
        std::fs::create_dir_all(dir).expect("create directory");
    }
    let link = top.join("link");
    std::os::unix::fs::symlink(&workspace, &link).expect("link the workspace");
    let value = std::env::join_paths([&app_bin, &workspace_bin, &trusted]).expect("PATH");
    let entries = |root: &Path, scope: &Path| {
        let path = sanitize_search_path(root, scope, &value).expect("sanitized PATH");
        std::env::split_paths(&path).collect::<Vec<_>>()
    };

    let app = link.join("packages/app");
    assert_eq!(entries(&app, &app), [workspace_bin, trusted.clone()]);
    assert_eq!(entries(&app, &link), [trusted]);
}
