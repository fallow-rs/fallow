#![allow(dead_code, reason = "shared harness included by multiple test crates")]

use std::path::{Path, PathBuf};
use std::process::Command;

/// Typed return from a CLI binary invocation.
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

/// The exit code of a finished process.
///
/// # Panics
///
/// Panics when a signal ended the process, so an abort cannot pass an
/// assertion such as `code <= 1`.
pub fn exit_code(output: &std::process::Output) -> i32 {
    output.status.code().unwrap_or_else(|| {
        panic!(
            "the process was ended by a signal: {}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

impl CommandOutput {
    /// Convert the output of a finished process. Panics on a signal exit,
    /// see [`exit_code`].
    pub fn from_process(output: std::process::Output) -> Self {
        let code = exit_code(&output);
        let std::process::Output { stdout, stderr, .. } = output;
        Self {
            code,
            stdout: lossy_string(stdout),
            stderr: lossy_string(stderr),
        }
    }
}

/// Convert process output to a string, and replace each invalid UTF-8
/// sequence with U+FFFD.
fn lossy_string(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

/// How long one sweep of [`remove_orphaned_audit_caches`] holds for the later
/// test processes. The scan reads the whole temp directory, so each test
/// process must not repeat it.
const ORPHAN_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_mins(10);

/// Remove the audit base worktrees that earlier test runs left in the system
/// temp directory, at most once per [`ORPHAN_SWEEP_INTERVAL`].
///
/// `fallow audit` keeps a reusable base worktree in the temp directory, keyed
/// by the repository. Each test audits its own short-lived repository, so
/// each run leaves one worktree that no later run uses. The audit removes
/// such an entry only after its age limit, so the entries collect (#4671).
fn sweep_orphaned_audit_caches() {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    SWEPT.call_once(|| {
        let temp = std::env::temp_dir();
        let marker = temp.join("fallow-cli-tests-orphan-sweep.stamp");
        let recent = std::fs::metadata(&marker)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|stamped| stamped.elapsed().ok())
            .is_some_and(|elapsed| elapsed < ORPHAN_SWEEP_INTERVAL);
        if recent {
            return;
        }
        let _ = std::fs::write(&marker, "");
        for dir in fallow_engine::audit_snapshot_dir::audit_snapshot_scan_dirs() {
            remove_orphaned_audit_caches_in(&dir, &temp);
        }
    });
}

/// Remove each audit base worktree in `temp` whose owner repository was a
/// directory below `temp` and is gone. Returns the number of removed entries.
///
/// The `.last-used` file next to an entry holds the path of the owner
/// repository. Only a test makes a repository below the temp directory. An
/// entry with an owner at another place stays, also when that owner is
/// missing: it can be a repository on a volume that is not mounted now.
pub fn remove_orphaned_audit_caches(temp: &Path) -> usize {
    remove_orphaned_audit_caches_in(temp, temp)
}

/// Remove each audit base worktree in the checked snapshot directories whose
/// owner repository is `owner_root` (or below it) and lives below the system
/// temp directory. Returns the number of removed entries.
pub fn remove_audit_caches_owned_by(owner_root: &Path) -> usize {
    let temp = std::env::temp_dir();
    let canonical_temp = dunce::canonicalize(&temp).unwrap_or_else(|_| temp.clone());
    let canonical_owner =
        dunce::canonicalize(owner_root).unwrap_or_else(|_| owner_root.to_path_buf());
    let mut removed = 0;
    for dir in fallow_engine::audit_snapshot_dir::audit_snapshot_scan_dirs() {
        removed += remove_audit_caches_matching_in(&dir, |owner| {
            let below_temp = owner.starts_with(&canonical_temp) || owner.starts_with(&temp);
            below_temp
                && (owner == owner_root
                    || owner.starts_with(owner_root)
                    || owner == canonical_owner
                    || owner.starts_with(&canonical_owner))
        });
    }
    removed
}

/// [`remove_orphaned_audit_caches`] for the entries in `dir`, which can be
/// the snapshot directory of the user inside `temp`.
fn remove_orphaned_audit_caches_in(dir: &Path, temp: &Path) -> usize {
    let canonical_temp = dunce::canonicalize(temp).unwrap_or_else(|_| temp.to_path_buf());
    remove_audit_caches_matching_in(dir, |owner| {
        let below_temp = owner.starts_with(&canonical_temp) || owner.starts_with(temp);
        let gone = matches!(
            std::fs::symlink_metadata(owner),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        below_temp && gone
    })
}

fn remove_audit_caches_matching_in(dir: &Path, should_remove: impl Fn(&Path) -> bool) -> usize {
    const PREFIX: &str = "fallow-audit-base-cache-";
    const OWNER_SUFFIX: &str = ".last-used";

    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(entry_name) = name.strip_suffix(OWNER_SUFFIX) else {
            continue;
        };
        if !entry_name.starts_with(PREFIX) {
            continue;
        }
        let marker_path = entry.path();
        #[expect(
            clippy::filetype_is_file,
            reason = "refuse symlinks, FIFOs and special files before reading a snapshot marker"
        )]
        let is_regular = std::fs::symlink_metadata(&marker_path)
            .is_ok_and(|metadata| metadata.file_type().is_file());
        if !is_regular {
            continue;
        }
        let Ok(owner) = std::fs::read_to_string(&marker_path) else {
            continue;
        };
        let owner = Path::new(owner.trim());
        if !should_remove(owner) {
            continue;
        }
        let _ = std::fs::remove_dir_all(dir.join(entry_name));
        let _ = std::fs::remove_dir_all(dir.join(format!("{entry_name}.cache")));
        for suffix in [OWNER_SUFFIX, ".sha", ".lock", ".overlays", ".size"] {
            let _ = std::fs::remove_file(dir.join(format!("{entry_name}{suffix}")));
        }
        removed += 1;
    }
    removed
}

/// Returns the path to the compiled `fallow` binary for testing.
///
/// The first call in a test process also removes the audit base worktrees
/// that earlier test runs left behind (see [`sweep_orphaned_audit_caches`]).
pub fn fallow_bin() -> PathBuf {
    sweep_orphaned_audit_caches();
    std::env::var_os("CARGO_BIN_EXE_fallow").map_or_else(
        || {
            // Test binaries live in `<target>/<profile>/deps`, next to the
            // `fallow` binary one level up, so this follows CARGO_TARGET_DIR.
            let exe = std::env::current_exe().expect("test binary path");
            let dir = exe.parent().expect("test binary directory");
            let profile_dir = if dir.ends_with("deps") {
                dir.parent().expect("profile directory")
            } else {
                dir
            };
            let mut path = profile_dir.join("fallow");
            if cfg!(windows) {
                path.set_extension("exe");
            }
            path
        },
        PathBuf::from,
    )
}

/// Returns the absolute path to a test fixture directory.
pub fn fixture_path(name: &str) -> PathBuf {
    let mut path = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    path.pop(); // crates/
    path.pop(); // project root
    path.push("tests/fixtures");
    path.push(name);
    path
}

/// Copy a test fixture into a new temporary directory, so a test can write
/// files (for example a saved baseline) inside the project root.
pub fn copy_fixture(name: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("create fixture copy");
    copy_fixture_tree(&fixture_path(name), dir.path());
    dir
}

/// Copy a fixture tree without its `.fallow` cache directory and without
/// symlinks. Other tests run fallow directly on the shared fixture and write
/// cache files there in parallel, so a cache file can disappear between the
/// listing and the copy. The fixtures track no symlinks, but some `fallow-core`
/// tests link workspace packages into the `node_modules` folder of a shared
/// fixture. Such a link points at a folder, which `fs::copy` cannot copy.
pub fn copy_fixture_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create fixture copy dir");
    for entry in std::fs::read_dir(from).expect("read fixture dir") {
        let entry = entry.expect("fixture entry");
        let file_type = entry.file_type().expect("fixture entry type");
        if entry.file_name() == ".fallow" || file_type.is_symlink() {
            continue;
        }
        let target = to.join(entry.file_name());
        if file_type.is_dir() {
            copy_fixture_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

/// Drop the variables a developer shell may export that change what a run
/// analyzes: the Istanbul coverage inputs (`FALLOW_COVERAGE`,
/// `FALLOW_COVERAGE_ROOT`), `FALLOW_PACKAGE_BASELINES`, which turns the
/// package map off, and the diff inputs that a CI shell exports
/// (`FALLOW_DIFF_FILE`, `FALLOW_DIFF_FILTER`). Call before applying a test's
/// own env.
pub fn scrub_analysis_env(cmd: &mut Command) {
    cmd.env_remove("FALLOW_COVERAGE")
        .env_remove("FALLOW_COVERAGE_ROOT")
        .env_remove("FALLOW_PACKAGE_BASELINES")
        .env_remove("FALLOW_DIFF_FILE")
        .env_remove("FALLOW_DIFF_FILTER")
        // A key that `fallow cloud login` stored on the developer machine must
        // not reach a test.
        .env("FALLOW_CREDENTIAL_STORE", "none")
        // A test suite started inside a Claude Code session must not get the
        // plugin hint on stderr.
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_CHILD_SESSION")
        // A test suite that `npx` or `npm exec` started must not get the
        // `npx fallow` form of the human hints.
        .env_remove("npm_command")
        // Keep integration tests offline unless a test explicitly clears these.
        .env("FALLOW_TELEMETRY_DISABLED", "1")
        .env("FALLOW_UPDATE_CHECK", "off");
}

/// Build a fallow command with deterministic output settings.
///
/// Sets `NO_COLOR=1` and `RUST_LOG=""` and removes the ambient coverage
/// variables. A test applies its own env after this setup.
pub fn fallow_command() -> Command {
    let mut cmd = Command::new(fallow_bin());
    cmd.env("RUST_LOG", "").env("NO_COLOR", "1");
    scrub_analysis_env(&mut cmd);
    cmd
}

/// Default wait limit for one CLI subprocess in integration tests.
pub const DEFAULT_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Run `cmd` in a process tree with [`DEFAULT_COMMAND_TIMEOUT`].
///
/// # Panics
///
/// Panics with the command line and captured output when the process does not
/// start or does not exit within the wait limit.
pub fn output_bounded(cmd: &mut Command) -> std::process::Output {
    output_bounded_with_timeout(cmd, DEFAULT_COMMAND_TIMEOUT)
}

/// Run `cmd` in a process tree with an explicit `timeout`.
///
/// # Panics
///
/// Panics with the command line and captured output when the process does not
/// start or does not exit within `timeout`.
pub fn output_bounded_with_timeout(
    cmd: &mut Command,
    timeout: std::time::Duration,
) -> std::process::Output {
    match fallow_process::output_with_timeout(cmd, timeout).expect("failed to run child binary") {
        fallow_process::BoundedOutput::Exited(output) => output,
        fallow_process::BoundedOutput::TimedOut(captured) => {
            let program = cmd.get_program().to_string_lossy();
            let args: Vec<String> = cmd
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            panic!(
                "command timed out after {}s and its process tree was stopped: {program} {args:?}\nstdout:\n{}\nstderr:\n{}",
                timeout.as_secs(),
                lossy_string(captured.stdout),
                lossy_string(captured.stderr),
            );
        }
    }
}

/// Run a prepared command and convert its output to [`CommandOutput`].
pub fn execute_command(mut cmd: Command) -> CommandOutput {
    let output = CommandOutput::from_process(output_bounded(&mut cmd));
    assert_json_file_exit_code(&cmd, &output);
    output
}

/// Run a prepared command and convert its output to [`CommandOutput`].
fn execute(cmd: Command) -> CommandOutput {
    execute_command(cmd)
}

/// Run an arbitrary fallow command against a fixture, returning structured output.
///
/// Injects `--root <fixture_path>` before the caller's args.
pub fn run_fallow(subcommand: &str, fixture: &str, args: &[&str]) -> CommandOutput {
    let root = fixture_path(fixture);
    run_fallow_in_root(subcommand, &root, args)
}

/// Run an arbitrary fallow command against an explicit project root.
pub fn run_fallow_in_root(subcommand: &str, root: &Path, args: &[&str]) -> CommandOutput {
    let mut cmd = fallow_command();
    cmd.args(subcommand.split_ascii_whitespace())
        .arg("--root")
        .arg(root)
        .args(args);
    execute(cmd)
}

/// Bind a fixture write to the preview of the same project and options.
pub fn apply_fix_plan(root: &Path, args: &[&str]) -> CommandOutput {
    let run = |options: &[&str]| {
        let mut cmd = fallow_command();
        if args.contains(&"--type-aware") {
            configure_type_aware_sidecar(&mut cmd);
        }
        cmd.arg("fix")
            .arg("--root")
            .arg(root)
            .args(args)
            .args(options);
        execute(cmd)
    };
    let mut flags = vec!["--dry-run", "--no-cache"];
    if !args.contains(&"--format") {
        flags.extend(["--format", "json"]);
    }
    let preview = run(&flags);
    assert_eq!(preview.code, 0, "{} {}", preview.stdout, preview.stderr);
    let plan = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(plan.path(), preview.stdout).unwrap();
    run(&["--plan", plan.path().to_str().unwrap()])
}

/// Run fallow with no subcommand (combined mode) against a fixture.
pub fn run_fallow_combined(fixture: &str, args: &[&str]) -> CommandOutput {
    let mut cmd = fallow_command();
    cmd.arg("--root").arg(fixture_path(fixture)).args(args);
    execute(cmd)
}

/// Run fallow with raw args (no --root injection). Useful for error path tests.
pub fn run_fallow_raw(args: &[&str]) -> CommandOutput {
    run_fallow_raw_with_env(args, &[])
}

/// Run fallow with raw args (no --root injection) in the working directory
/// `dir`, so that a relative path argument resolves against `dir`.
pub fn run_fallow_raw_in_dir(dir: &Path, args: &[&str]) -> CommandOutput {
    run_fallow_raw_in_dir_with_env(dir, args, &[])
}

/// Run fallow with raw args in the working directory `dir` and with string
/// environment variables.
pub fn run_fallow_raw_in_dir_with_env(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &str)],
) -> CommandOutput {
    let mut cmd = fallow_command();
    cmd.current_dir(dir).envs(env.iter().copied()).args(args);
    execute(cmd)
}

/// Run fallow with raw args and string environment variables.
/// Run fallow with an empty global and system Git config, for a command
/// that reads Git settings such as `core.hooksPath`. A developer machine and
/// the hostile-home CI job can set such a setting.
pub fn run_fallow_raw_with_clean_git(args: &[&str]) -> CommandOutput {
    let config = tempfile::NamedTempFile::new().expect("create an empty Git config");
    let path = config.path().to_str().expect("UTF-8 temp path");
    run_fallow_raw_with_env(
        args,
        &[("GIT_CONFIG_GLOBAL", path), ("GIT_CONFIG_SYSTEM", path)],
    )
}

pub fn run_fallow_raw_with_env(args: &[&str], env: &[(&str, &str)]) -> CommandOutput {
    let mut cmd = fallow_command();
    cmd.envs(env.iter().copied()).args(args);
    execute(cmd)
}

/// Configure a command to use the repository's real type-aware sidecar.
///
/// Windows cannot execute the `.mjs` entry point directly, so the harness
/// mirrors the editor integration by launching the script through Node.
pub fn configure_type_aware_sidecar(cmd: &mut Command) {
    let mut sidecar = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    sidecar.pop(); // crates/
    sidecar.pop(); // project root
    sidecar.push("tools/type-aware-sidecar/fallow-type-aware.mjs");

    #[cfg(windows)]
    let sidecar_bin = {
        let path = std::env::var_os("PATH").expect("PATH must contain the Node.js runtime");
        std::env::split_paths(&path)
            .map(|entry| entry.join("node.exe"))
            .find(|candidate| candidate.is_file())
            .expect("Node.js executable must be available for type-aware CLI tests")
    };
    #[cfg(not(windows))]
    let sidecar_bin = sidecar.clone();

    cmd.env("FALLOW_TYPE_AWARE_BIN", sidecar_bin);
    #[cfg(windows)]
    cmd.env("FALLOW_TYPE_AWARE_SCRIPT", sidecar);
}

/// A fallow command with the repository's real type-aware sidecar and the
/// scrubbed analysis environment.
pub fn type_aware_sidecar_command(args: &[&str]) -> Command {
    let mut cmd = fallow_command();
    configure_type_aware_sidecar(&mut cmd);
    cmd.args(args);
    cmd
}

/// Run fallow with the repository's real type-aware sidecar.
pub fn run_fallow_raw_with_type_aware_sidecar(args: &[&str]) -> CommandOutput {
    execute(type_aware_sidecar_command(args))
}

/// Parse stdout as JSON, panicking with the raw output on failure.
///
/// Checks the exit code of a report with [`report_exit_code_error`].
pub fn parse_json(output: &CommandOutput) -> serde_json::Value {
    let value: serde_json::Value = serde_json::from_str(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "failed to parse JSON: {e}\nstdout was:\n{}\nstderr was:\n{}",
            output.stdout, output.stderr
        )
    });
    if let Some(error) = report_exit_code_error(&value, output.code) {
        panic!("stdout: {error}. stderr: {}", output.stderr);
    }
    value
}

/// Why `document` breaks the `exit_code` contract, or `None`.
///
/// CI integrations fail a job from the report alone, so a fallow report
/// must carry the exit code of its process as an integer. `fallow report
/// --from` exits 0 and renders a review envelope with the exit code of the
/// saved run, so a process that exits 0 can print each code. A document in a
/// foreign format, such as SARIF, has no `kind` and no exit code.
fn report_exit_code_error(document: &serde_json::Value, process_code: i32) -> Option<String> {
    let is_report = document
        .get("kind")
        .is_some_and(serde_json::Value::is_string)
        || document["error"] == true
        || document.get("exit_code").is_some();
    if !is_report {
        return None;
    }
    let Some(reported) = document["exit_code"].as_i64() else {
        return Some(format!(
            "the report has no integer exit_code: {}",
            document["exit_code"]
        ));
    };
    let can_be_saved_code = document["kind"] == "review-envelope" && process_code == 0;
    (reported != i64::from(process_code) && !can_be_saved_code).then(|| {
        format!("the report has exit_code {reported}, and the process exited with {process_code}")
    })
}

/// The path that `cmd` gives to `--json-file`.
fn json_file_path(cmd: &Command) -> Option<std::path::PathBuf> {
    let args: Vec<_> = cmd
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let path = args.iter().enumerate().find_map(|(index, arg)| {
        if arg == "--json-file" {
            args.get(index + 1).map(String::as_str)
        } else {
            arg.strip_prefix("--json-file=")
        }
    })?;
    Some(
        cmd.get_current_dir()
            .map_or_else(|| path.into(), |dir| dir.join(path)),
    )
}

/// The `--json-file` document follows the same contract as stdout. An empty
/// file means that the run printed no report, so the process must exit with 2
/// and stdout must not hold a report.
fn assert_json_file_exit_code(cmd: &Command, output: &CommandOutput) {
    // A second read of a named pipe waits for a writer and never returns.
    let Some(text) = json_file_path(cmd)
        .filter(|path| path.is_file())
        .and_then(|path| std::fs::read_to_string(path).ok())
    else {
        return;
    };
    if text.is_empty() {
        let printed_report = serde_json::from_str::<serde_json::Value>(&output.stdout)
            .is_ok_and(|document| document["error"] != true && document.get("kind").is_some());
        assert!(
            output.code == 2 && !printed_report,
            "--json-file is empty, the process exited with {} and stdout holds a report: {printed_report}. stderr: {}",
            output.code,
            output.stderr
        );
        return;
    }
    let document = serde_json::from_str(&text).expect("--json-file holds one JSON document");
    if let Some(error) = report_exit_code_error(&document, output.code) {
        panic!("--json-file: {error}. stderr: {}", output.stderr);
    }
}

#[test]
fn the_exit_code_guard_rejects_a_report_that_disagrees_with_the_process() {
    use serde_json::json;
    for (document, process_code, accepted) in [
        (json!({"kind": "audit", "exit_code": 2}), 2, true),
        (json!({"kind": "audit", "exit_code": 0}), 2, false),
        (json!({"kind": "audit"}), 0, false),
        (json!({"kind": "audit", "exit_code": "0"}), 0, false),
        (json!({"error": true}), 2, false),
        (json!({"kind": "review-envelope", "exit_code": 0}), 2, false),
        (json!({"kind": "review-envelope", "exit_code": 2}), 2, true),
        (json!({"kind": "review-envelope", "exit_code": 1}), 0, true),
        (json!({"version": "2.1.0", "runs": []}), 1, true),
    ] {
        assert_eq!(
            report_exit_code_error(&document, process_code).is_none(),
            accepted,
            "{document} with process exit code {process_code}"
        );
    }
}

/// Decode a report for assertions about analysis results and saved rendering.
/// Wire contract tests use `parse_json` to inspect the serialized document.
pub fn parse_analysis(output: &CommandOutput) -> serde_json::Value {
    analysis(parse_json(output))
}

pub fn analysis(mut report: serde_json::Value) -> serde_json::Value {
    if report.get("protocol_version").is_some() && report.get("findings").is_some()
        || matches!(
            report["kind"].as_str(),
            Some(
                "combined" | "audit" | "audit-brief" | "dead-code-grouped" | "architecture-grouped"
            )
        )
    {
        fallow_output::wire::read_report(&mut report).expect("valid saved analysis report");
    }
    report
}

/// The array at the JSON pointer `pointer` (RFC 6901, for example
/// `/dead_code/unused_files`).
///
/// # Panics
///
/// Panics when the value is absent or is not an array, so a report that lost
/// a section cannot pass as an empty list.
pub fn required_array<'a>(json: &'a serde_json::Value, pointer: &str) -> &'a [serde_json::Value] {
    json.pointer(pointer)
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("no array at `{pointer}` in:\n{json:#}"))
}

/// Fields a report is allowed to change between two runs over the same commit.
///
/// `docs/backwards-compatibility.md` publishes this as the definition of a
/// volatile field: everything else in a report must be byte-identical across
/// reruns of the same analysis. Keep the two in step; a determinism gate that
/// quietly grows its allowlist stops being a gate.
///
/// - `elapsed_ms`: measured duration.
/// - `head_sha`: the base snapshot's own commit, which moves when a fixture
///   commits during the test.
/// - `_meta.telemetry.analysis_run_id`: a per-run identifier by construction.
pub const VOLATILE_REPORT_FIELDS: &[&str] = &["elapsed_ms", "head_sha"];

/// Strip every volatile field from a parsed report, in place and at any depth,
/// so what remains can be compared byte for byte between runs.
pub fn strip_volatile_fields(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            for field in VOLATILE_REPORT_FIELDS {
                map.remove(*field);
            }
            if let Some(telemetry) = map
                .get_mut("_meta")
                .and_then(|meta| meta.get_mut("telemetry"))
                .and_then(|telemetry| telemetry.as_object_mut())
            {
                telemetry.remove("analysis_run_id");
            }
            for nested in map.values_mut() {
                strip_volatile_fields(nested);
            }
        }
        serde_json::Value::Array(items) => {
            for nested in items {
                strip_volatile_fields(nested);
            }
        }
        _ => {}
    }
}

/// Parse a report and reduce it to its comparable form: one string that two
/// runs over the same commit must agree on exactly.
pub fn canonical_report(output: &CommandOutput) -> String {
    let mut value = parse_json(output);
    strip_volatile_fields(&mut value);
    serde_json::to_string(&value).expect("re-serialize canonical report")
}

/// [`canonical_report`] with `gate_outcomes` removed, at the root and inside
/// each combined section.
///
/// Check the process status separately. An opt-in gate can change the
/// enforcement flag and the exit code while the findings stay the same.
pub fn canonical_report_without_gate_outcomes(output: &CommandOutput) -> String {
    let mut value = parse_json(output);
    strip_volatile_fields(&mut value);
    assert_eq!(value["exit_code"], output.code);
    value.as_object_mut().expect("report").remove("exit_code");
    strip_gate_outcomes(&mut value);
    serde_json::to_string(&value).expect("re-serialize canonical report")
}

fn strip_gate_outcomes(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.remove("gate_outcomes");
            for nested in map.values_mut() {
                strip_gate_outcomes(nested);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                strip_gate_outcomes(item);
            }
        }
        _ => {}
    }
}

/// Replace absolute fixture paths with `[ROOT]` and normalize separators.
pub fn redact_paths(s: &str, root: &Path) -> String {
    let root_str = root.to_string_lossy();
    s.replace(root_str.as_ref(), "[ROOT]").replace('\\', "/")
}

/// Replace the crate version with `[VERSION]`.
pub fn redact_version(s: &str) -> String {
    s.replace(env!("CARGO_PKG_VERSION"), "[VERSION]")
}

/// Redact absolute paths and crate version for deterministic snapshots.
pub fn redact_all(s: &str, root: &Path) -> String {
    let s = redact_paths(s, root);
    redact_version(&s)
}

/// Build a `git` command for a test fixture in `dir`. See
/// [`fallow_engine::git_fixture::fixture_git_command`].
pub fn git_command(dir: &Path) -> Command {
    fallow_engine::git_fixture::fixture_git_command(dir)
}

/// Run git in `dir` and return trimmed stdout. Panics when git fails.
pub fn git_capture(dir: &Path, args: &[&str]) -> String {
    fallow_engine::git_fixture::fixture_git_capture(dir, args)
}

/// Run git in `dir`. Panics when git fails.
pub fn git(dir: &Path, args: &[&str]) {
    fallow_engine::git_fixture::fixture_git(dir, args);
}

/// Stage every file in `dir` and commit it without a signature.
pub fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "."]);
    git(
        dir,
        &["-c", "commit.gpgsign=false", "commit", "-m", message],
    );
}

/// Write a diff that changes one line of `file`.
pub fn write_line_diff(root: &Path, file: &str, line: u32) -> PathBuf {
    let diff = root.join("pr.diff");
    let text = format!(
        "diff --git a/{file} b/{file}\n--- a/{file}\n+++ b/{file}\n@@ -{line} +{line} @@\n-old\n+new\n"
    );
    std::fs::write(&diff, text).expect("write the diff");
    diff
}

/// How long the test waits for the first watch frame.
const FRAME_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Run `fallow watch` with `extra` arguments and return its first JSON frame.
pub fn first_watch_frame(root: &Path, extra: &[&str]) -> serde_json::Value {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::mpsc;

    let mut child = fallow_command()
        .args(["--root", root.to_str().expect("utf8 path")])
        .args(["watch", "--format", "json", "--quiet", "--no-cache"])
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start fallow watch");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 8192];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
            let mut values =
                serde_json::Deserializer::from_slice(&buffer).into_iter::<serde_json::Value>();
            if let Some(Ok(value)) = values.next() {
                let _ = tx.send(value);
                return;
            }
        }
    });
    let frame = rx.recv_timeout(FRAME_TIMEOUT);
    let _ = child.kill();
    let _ = child.wait();
    frame.expect("fallow watch prints a JSON frame")
}
