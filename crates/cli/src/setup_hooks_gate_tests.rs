//! The hook process can start outside the session. The gate uses the
//! payload's `cwd` to select the audit root. A stub `fallow` records each
//! audit directory and returns a fail verdict for `STUB_FAIL_MARKER`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tempfile::{TempDir, tempdir};

use super::rendered_gate_script;
use fallow_engine::stub_executable::write_stub_executable;

#[path = "setup_hooks_gate_target_tests.rs"]
mod target_tests;

const STUB_FALLOW: &str = "#!/bin/sh\n\
if [ \"$1\" = \"hooks\" ]; then exit 2; fi\n\
if [ \"$1\" = \"--version\" ]; then echo \"fallow ${FALLOW_STUB_VERSION:-9.0.0}\"; \
if [ -n \"$FALLOW_STUB_VERSION_TAIL\" ]; then echo \"$FALLOW_STUB_VERSION_TAIL\"; fi; exit 0; fi\n\
pwd -P >> \"$FALLOW_STUB_LOG\"\n\
case \" $* \" in *' --staged '*) echo index ;; *) echo tree ;; esac >> \"$FALLOW_STUB_LOG.views\"\n\
if [ -f .stub-error ]; then echo '{\"error\":true,\"message\":\"stub\"}'; exit 2; fi\n\
if [ -f .stub-pass-report ]; then cat .stub-pass-report; exit 0; fi\n\
if [ -f .stub-report ]; then cat .stub-report; exit \"${FALLOW_STUB_STATUS:-1}\"; fi\n\
if [ -f .stub-fail ]; then echo '{\"verdict\":\"fail\"}'; else echo '{\"verdict\":\"pass\"}'; fi\n";

/// A file that makes the stub return a fail verdict in its directory.
const STUB_FAIL_MARKER: &str = ".stub-fail";

/// A file that makes the stub report a runtime error in its directory.
const STUB_ERROR_MARKER: &str = ".stub-error";

/// A file whose content the stub prints as the audit report, with exit 0.
const STUB_PASS_REPORT_FILE: &str = ".stub-pass-report";

/// A file whose content the stub prints as the audit report, with exit 1.
const STUB_REPORT_FILE: &str = ".stub-report";

/// Environment variables that point git at a different repository. A git
/// hook that runs the test suite sets some of them.
const GIT_LOCATION_VARS: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
];

fn tool_missing(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().is_err()
}

fn skip_without_tools() -> bool {
    for tool in ["jq", "git"] {
        if tool_missing(tool) {
            errln!("skipping: {tool} not on PATH");
            return true;
        }
    }
    false
}

/// A canonical temporary root with a space in its name, so each test also
/// covers paths with spaces.
fn spaced_root() -> (TempDir, PathBuf) {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("work space");
    std::fs::create_dir_all(&root).unwrap();
    (tmp, root)
}

fn install_gate(install_root: &Path, harness: &str) -> PathBuf {
    let hooks = install_root.join(harness).join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let script = hooks.join("fallow-gate.sh");
    std::fs::write(&script, rendered_gate_script()).unwrap();
    script
}

fn git(dir: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    for var in GIT_LOCATION_VARS {
        cmd.env_remove(var);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Creates a git repository with one commit, so `git worktree add` works.
fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    git(
        dir,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
}

struct GateRun {
    output: Output,
    /// The directory of each `audit` call, in call order.
    audit_dirs: Vec<PathBuf>,
    /// The content of each `audit` call, in call order: `index` with
    /// `--staged`, else `tree`.
    audit_views: Vec<String>,
}

/// Runs `script` in bash from `process_dir`, the way a handler starts it.
fn run_gate(
    script: &Path,
    process_dir: &Path,
    home: &Path,
    payload: &serde_json::Value,
) -> GateRun {
    run_gate_with_debug(script, process_dir, home, payload, false)
}

/// Same as `run_gate`. With `debug`, the run sets `FALLOW_GATE_DEBUG=1`.
fn run_gate_with_debug(
    script: &Path,
    process_dir: &Path,
    home: &Path,
    payload: &serde_json::Value,
    debug: bool,
) -> GateRun {
    let env: &[(&str, &str)] = if debug {
        &[("FALLOW_GATE_DEBUG", "1")]
    } else {
        &[]
    };
    run_gate_with_env(script, process_dir, home, payload, env)
}

/// Same as `run_gate`, with extra environment variables for the gate.
fn run_gate_with_env(
    script: &Path,
    process_dir: &Path,
    home: &Path,
    payload: &serde_json::Value,
    env: &[(&str, &str)],
) -> GateRun {
    run_gate_with_shell("bash", script, process_dir, home, payload, env)
}

#[derive(Clone, Copy)]
struct ShellSpec<'a> {
    program: &'a str,
    timeout: Option<std::time::Duration>,
}

/// Same as `run_gate_with_env`, with the bash program `shell`.
fn run_gate_with_shell(
    shell: &str,
    script: &Path,
    process_dir: &Path,
    home: &Path,
    payload: &serde_json::Value,
    env: &[(&str, &str)],
) -> GateRun {
    run_gate_in_shell(
        ShellSpec {
            program: shell,
            timeout: None,
        },
        script,
        process_dir,
        home,
        payload,
        env,
    )
}

/// Runs `script` in `spec.program`, killing the child and panicking if it does
/// not exit within `spec.timeout`.
fn run_gate_in_shell(
    spec: ShellSpec<'_>,
    script: &Path,
    process_dir: &Path,
    home: &Path,
    payload: &serde_json::Value,
    env: &[(&str, &str)],
) -> GateRun {
    let stub = tempdir().unwrap();
    let bin = stub.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fallow = bin.join("fallow");
    write_stub_executable(&fallow, STUB_FALLOW);
    let log = stub.path().join("audit-dir.log");

    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut cmd = Command::new(spec.program);
    cmd.arg(script)
        .current_dir(process_dir)
        .env("PATH", path)
        .env("HOME", home)
        .env("FALLOW_STUB_LOG", &log)
        .env("FALLOW_GATE_MIN_VERSION", "")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("FALLOW_GATE_DEBUG")
        .env_remove("FALLOW_GATE_OUTPUT")
        .env_remove("FALLOW_GATE_REPORT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for var in GIT_LOCATION_VARS {
        cmd.env_remove(var);
    }
    cmd.envs(env.iter().copied());
    let started = std::time::Instant::now();
    let mut child = cmd.spawn().expect("spawn bash");
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(payload.to_string().as_bytes()).unwrap();
    }
    if let Some(limit) = spec.timeout {
        let deadline = started + limit;
        loop {
            if child.try_wait().expect("try_wait").is_some() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{} timed out after {:?}", spec.program, started.elapsed());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    let output = child.wait_with_output().expect("wait");
    let audit_dirs = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(PathBuf::from)
        .collect();
    let audit_views = std::fs::read_to_string(stub.path().join("audit-dir.log.views"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    GateRun {
        output,
        audit_dirs,
        audit_views,
    }
}

fn commit_payload(cwd: &Path) -> serde_json::Value {
    serde_json::json!({
        "cwd": cwd,
        "tool_input": { "command": "git commit -m test" },
    })
}

fn assert_audited_in(run: &GateRun, expected: &Path, case: &str) {
    assert_eq!(
        run.output.status.code(),
        Some(0),
        "{case}: the gate must pass on a pass verdict; stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );
    assert_eq!(
        run.audit_dirs,
        [expected],
        "{case}: wrong audit root; stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );
}

/// The hook process starts in the main checkout, but the session works in a
/// nested worktree. The audit must run in the worktree, both when the worktree
/// holds its own gate and when only the main checkout holds one.
#[test]
fn gate_audits_the_nested_worktree_of_the_session() {
    if skip_without_tools() {
        return;
    }
    for harness in [".claude", ".codex"] {
        for worktree_has_gate in [true, false] {
            let (_tmp, root) = spaced_root();
            let home = root.join("home");
            let repo = root.join("repo");
            init_repo(&repo);
            let main_gate = install_gate(&repo, harness);
            let worktree = repo.join(".claude/worktrees/feature");
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "--detach",
                    worktree.to_str().unwrap(),
                ],
            );
            if worktree_has_gate {
                install_gate(&worktree, harness);
            }
            let session = worktree.join("src");
            std::fs::create_dir_all(&session).unwrap();

            let run = run_gate(&main_gate, &repo, &home, &commit_payload(&session));
            assert_audited_in(
                &run,
                &worktree.canonicalize().unwrap(),
                &format!("{harness}, worktree gate {worktree_has_gate}"),
            );
        }
    }
}

/// A session in a subdirectory audits the install root, whatever the
/// directory of the hook process is. A file with the name of the gate script
/// that fallow did not generate does not make its directory an install root.
#[test]
fn gate_audits_the_install_root_from_a_session_subdirectory() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let session = repo.join("src/deep");
    std::fs::create_dir_all(session.join(".claude/hooks")).unwrap();
    std::fs::write(session.join(".claude/hooks/fallow-gate.sh"), "").unwrap();
    let elsewhere = root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();

    for process_dir in [&repo, &session, &elsewhere] {
        let run = run_gate(
            &gate,
            process_dir,
            &root.join("home"),
            &commit_payload(&session),
        );
        assert_audited_in(
            &run,
            &repo,
            &format!("process in {}", process_dir.display()),
        );
    }
}

/// `fallow setup hooks install --root packages/app` puts the install root below the
/// git root. The walk finds the gate there before it reaches the git root.
#[test]
fn gate_audits_an_install_root_below_the_git_root() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let app = repo.join("packages/app");
    let gate = install_gate(&app, ".claude");
    let session = app.join("src");
    std::fs::create_dir_all(&session).unwrap();

    let run = run_gate(&gate, &repo, &root.join("home"), &commit_payload(&session));
    assert_audited_in(&run, &app, "install root below the git root");
}

/// A fail report in the shape of `fallow audit --format json` with
/// `gate = "new-only"`: introduced and inherited findings in several sections.
fn new_only_fail_report() -> serde_json::Value {
    let actions = serde_json::json!([{ "type": "suppress-line", "auto_fixable": false }]);
    serde_json::json!({
        "kind": "audit",
        "verdict": "fail",
        "attribution": { "gate": "new-only" },
        "dead_code": {
            "unused_exports": [
                {
                    "path": "src/a.ts", "export_name": "oldUnused", "line": 1, "col": 36,
                    "finding_id": "dc1:unused-export:08ede472ae8845da", "actions": actions,
                    "introduced": false, "effective_severity": "error"
                },
                {
                    "path": "src/a.ts", "export_name": "newUnused", "line": 2, "col": 13,
                    "finding_id": "dc1:unused-export:99e35a691173c407", "actions": actions,
                    "introduced": true, "effective_severity": "error"
                }
            ],
            "circular_dependencies": [{
                "files": ["src/b.ts", "src/c.ts"], "length": 2, "line": 3, "col": 0,
                "finding_id": "dc1:circular-dependency:1", "actions": actions,
                "introduced": true, "effective_severity": "error"
            }]
        },
        "complexity": {
            "findings": [{
                "path": "src/d.ts", "name": "parse", "line": 40, "col": 2,
                "severity": "high", "effective_severity": "error", "actions": actions,
                "introduced": true
            }],
            "styling_findings": [{
                "code": "css-token-drift", "path": "src/e.css", "line": 9,
                "value": "font-size: 1em", "effective_severity": "warn", "actions": actions,
                "introduced": true
            }]
        },
        "duplication": {
            "clone_groups": [{
                "instances": [
                    { "file": "src/f.ts", "start_line": 10, "end_line": 30 },
                    { "file": "src/g.ts", "start_line": 5, "end_line": 25 }
                ],
                "token_count": 120, "line_count": 20, "actions": actions, "introduced": true
            }]
        }
    })
}

/// A block lists only the findings that caused it, one line each, and the
/// path of the full report. It does not print the JSON report on stderr.
#[test]
fn gate_block_message_lists_the_introduced_findings() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let report = new_only_fail_report();
    std::fs::write(repo.join(STUB_REPORT_FILE), report.to_string()).unwrap();

    let run = run_gate(&gate, &repo, &root.join("home"), &commit_payload(&repo));
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(2), "stderr={stderr}");
    let report_path = repo.join(".fallow/gate-report.json");
    assert_eq!(
        stderr,
        format!(
            "fallow-gate: blocked by fallow 9.0.0 at {bin}\n\
             fallow-gate: verdict fail, 4 finding(s) caused the block:\n  \
             unused-export src/a.ts:2 newUnused\n  \
             circular-dependency src/b.ts:3\n  \
             complexity src/d.ts:40 parse\n  \
             duplication src/f.ts:10\n\
             fallow-gate: full report: {report}\n",
            bin = stderr
                .lines()
                .next()
                .and_then(|line| line.rsplit_once(" at "))
                .map_or("", |(_, bin)| bin),
            report = report_path.display(),
        ),
    );
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&report_path).unwrap()).unwrap();
    assert_eq!(written, report, "the report file must hold the full report");
    assert_eq!(
        std::fs::read_to_string(repo.join(".fallow/.gitignore")).unwrap(),
        "*\n",
        "the report directory must ignore itself"
    );
}

/// FALLOW_GATE_REPORT moves the report. FALLOW_GATE_OUTPUT=json prints the
/// full report on stderr, as the gate did before the compact message.
#[test]
fn gate_block_message_honors_the_report_and_output_settings() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let report = new_only_fail_report();
    std::fs::write(repo.join(STUB_REPORT_FILE), report.to_string()).unwrap();
    let home = root.join("home");

    let run = run_gate_with_env(
        &gate,
        &repo,
        &home,
        &commit_payload(&repo),
        &[("FALLOW_GATE_REPORT", "reports/gate.json")],
    );
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(2), "stderr={stderr}");
    let moved = repo.join("reports/gate.json");
    assert!(
        stderr.ends_with(&format!("fallow-gate: full report: {}\n", moved.display())),
        "stderr={stderr}"
    );
    assert!(
        moved.is_file(),
        "the report must move to FALLOW_GATE_REPORT"
    );
    assert!(!repo.join(".fallow/gate-report.json").exists());

    let run = run_gate_with_env(
        &gate,
        &repo,
        &home,
        &commit_payload(&repo),
        &[("FALLOW_GATE_OUTPUT", "json")],
    );
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(2), "stderr={stderr}");
    let (head, json) = stderr.split_once('\n').unwrap();
    assert!(head.starts_with("fallow-gate: blocked by fallow 9.0.0 at "));
    let printed: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(printed, report);
    assert!(!repo.join(".fallow/gate-report.json").exists());
}

/// Returns the report path that the block message names.
fn named_report_path(stderr: &str) -> PathBuf {
    stderr
        .lines()
        .find_map(|line| line.strip_prefix("fallow-gate: full report: "))
        .map_or_else(
            || panic!("no report path in stderr={stderr}"),
            PathBuf::from,
        )
}

/// A symbolic link in the audited tree must not make the gate write outside
/// the tree. The gate refuses a link at `.fallow`, at the report file, or at a
/// directory of a relative FALLOW_GATE_REPORT, and names a temporary copy of
/// the report. It does not write a `.fallow/.gitignore` that is a link.
#[test]
fn gate_block_message_does_not_write_through_symlinks() {
    use std::os::unix::fs::symlink;

    if skip_without_tools() {
        return;
    }
    let report = new_only_fail_report();
    let cases: [(&str, &[(&str, &str)]); 3] = [
        (".fallow", &[]),
        (".fallow/gate-report.json", &[]),
        ("reports", &[("FALLOW_GATE_REPORT", "reports/gate.json")]),
    ];
    for (link, env) in cases {
        let (_tmp, root) = spaced_root();
        let repo = root.join("repo");
        init_repo(&repo);
        let gate = install_gate(&repo, ".claude");
        std::fs::write(repo.join(STUB_REPORT_FILE), report.to_string()).unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let victim = outside.join("victim");
        std::fs::write(&victim, "keep\n").unwrap();
        std::fs::create_dir_all(repo.join(link).parent().unwrap()).unwrap();
        let target = if link == ".fallow/gate-report.json" {
            &victim
        } else {
            &outside
        };
        symlink(target, repo.join(link)).unwrap();

        let run = run_gate_with_env(
            &gate,
            &repo,
            &root.join("home"),
            &commit_payload(&repo),
            env,
        );
        let stderr = String::from_utf8_lossy(&run.output.stderr);
        assert_eq!(run.output.status.code(), Some(2), "{link}: stderr={stderr}");
        let named = named_report_path(&stderr);
        assert!(
            !named.starts_with(&root),
            "{link}: the message must name the temporary report; stderr={stderr}"
        );
        let kept: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&named).unwrap()).unwrap();
        assert_eq!(kept, report, "{link}: the temporary report must stay");
        std::fs::remove_file(&named).unwrap();
        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "keep\n",
            "{link}"
        );
        let written: Vec<_> = std::fs::read_dir(&outside)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            written,
            ["victim"],
            "{link}: nothing may land outside the tree"
        );
        assert!(repo.join(link).is_symlink(), "{link}: the link must stay");
    }

    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    std::fs::write(repo.join(STUB_REPORT_FILE), report.to_string()).unwrap();
    std::fs::create_dir_all(repo.join(".fallow")).unwrap();
    let dangling = root.join("outside-gitignore");
    symlink(&dangling, repo.join(".fallow/.gitignore")).unwrap();

    let run = run_gate(&gate, &repo, &root.join("home"), &commit_payload(&repo));
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(2), "stderr={stderr}");
    assert_eq!(
        named_report_path(&stderr),
        repo.join(".fallow/gate-report.json")
    );
    assert!(
        !dangling.exists(),
        "the gate must not create the target of a .gitignore link"
    );
    assert!(repo.join(".fallow/.gitignore").is_symlink());
}

/// Names and paths in the report come from the audited tree. Each control
/// character (C0, DEL, C1) and each Unicode line or paragraph separator in a
/// listed field becomes a space, so one finding stays on one line and no
/// terminal escape sequence reaches the block message.
#[test]
fn gate_block_message_removes_control_characters() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let report = serde_json::json!({
        "verdict": "fail",
        "attribution": { "gate": "new-only" },
        "dead_code": { "unused_exports": [{
            "code": "rule\u{9b}31m",
            "path": "src/\u{1b}]0;title\u{7}a.ts",
            "line": "7\u{0}\u{7f}",
            "export_name": "x\r\ny\u{85}z\u{2028}w\u{2029}v\u{1b}[2J",
            "actions": [], "introduced": true, "effective_severity": "error"
        }] }
    });
    std::fs::write(repo.join(STUB_REPORT_FILE), report.to_string()).unwrap();

    let run = run_gate(&gate, &repo, &root.join("home"), &commit_payload(&repo));
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(2), "stderr={stderr}");
    assert!(
        stderr.contains(
            "verdict fail, 1 finding(s) caused the block:\n  \
             rule 31m src/ ]0;title a.ts:7  x y z w v [2J\n"
        ),
        "stderr={stderr:?}"
    );
    assert!(
        !stderr
            .chars()
            .any(|c| c != '\n' && (c.is_control() || c == '\u{2028}' || c == '\u{2029}')),
        "stderr={stderr:?}"
    );
}

/// Some finding types have no `path` key. The shapes below come from real
/// `fallow audit --format json` output. The message lists each of them with
/// the location of its first site, under both gate modes.
#[test]
fn gate_block_message_lists_findings_without_a_path_key() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let findings = serde_json::json!({
        "unresolved_imports": [{
            "finding_id": "dc1:unresolved-import:1", "path": "src/index.ts",
            "specifier": "./nope", "line": 2, "col": 14
        }],
        "unlisted_dependencies": [{
            "finding_id": "dc1:unlisted-dependency:1", "package_name": "missing-pkg",
            "imported_from": [{ "path": "src/index.ts", "line": 1, "col": 0 }]
        }],
        "boundary_violations": [{
            "finding_id": "dc1:boundary-violation:1",
            "from_path": "src/ui/w.ts", "to_path": "src/db/q.ts", "from_zone": "ui",
            "to_zone": "db", "import_specifier": "src/db/q.ts", "line": 1, "col": 9
        }],
        "duplicate_exports": [{
            "finding_id": "dc1:duplicate-export:1", "export_name": "dup",
            "locations": [
                { "path": "src/a.ts", "line": 3, "col": 0 },
                { "path": "src/b.ts", "line": 4, "col": 0 }
            ]
        }],
        "prop_drilling_chains": [{
            "finding_id": "dc1:prop-drilling:1", "prop": "user", "depth": 3,
            "hops": [{ "file": "src/App.tsx", "line": 5, "component": "App" }]
        }],
        "thin_wrappers": [{
            "finding_id": "dc1:thin-wrapper:1", "component": "Wrap", "file": "src/Wrap.tsx", "line": 8 }]
    });
    let expected = "verdict fail, 6 finding(s) caused the block:\n  \
                    unresolved-import src/index.ts:2 ./nope\n  \
                    unlisted-dependency src/index.ts:1 missing-pkg\n  \
                    boundary-violation src/ui/w.ts:1 src/db/q.ts\n  \
                    duplicate-export src/a.ts:3 dup\n  \
                    prop-drilling src/App.tsx:5\n  \
                    thin-wrapper src/Wrap.tsx:8\n";
    for gate_mode in ["new-only", "all"] {
        let mut dead_code = findings.clone();
        for list in dead_code.as_object_mut().unwrap().values_mut() {
            for finding in list.as_array_mut().unwrap() {
                let finding = finding.as_object_mut().unwrap();
                finding.insert("actions".into(), serde_json::json!([]));
                finding.insert("effective_severity".into(), "error".into());
                if gate_mode == "new-only" {
                    finding.insert("introduced".into(), true.into());
                }
            }
        }
        let report = serde_json::json!({
            "verdict": "fail",
            "attribution": { "gate": gate_mode },
            "dead_code": dead_code
        });
        std::fs::write(repo.join(STUB_REPORT_FILE), report.to_string()).unwrap();

        let run = run_gate(&gate, &repo, &root.join("home"), &commit_payload(&repo));
        let stderr = String::from_utf8_lossy(&run.output.stderr);
        assert_eq!(run.output.status.code(), Some(2), "stderr={stderr}");
        assert!(
            stderr.contains(expected),
            "gate={gate_mode} stderr={stderr}"
        );
    }
}

/// Under `gate = "all"` no finding carries `introduced`, so the message lists
/// every finding that is not a warning. A long list stops at 50 lines.
#[test]
fn gate_block_message_lists_every_finding_under_gate_all() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let exports: Vec<serde_json::Value> = (1..=55)
        .map(|line| {
            serde_json::json!({
                "path": "src/a.ts", "export_name": format!("e{line}"), "line": line,
                "finding_id": format!("dc1:unused-export:{line}"),
                "actions": [], "effective_severity": "error"
            })
        })
        .collect();
    let report = serde_json::json!({
        "verdict": "fail",
        "attribution": { "gate": "all" },
        "dead_code": { "unused_exports": exports },
        "complexity": { "styling_findings": [{
            "code": "css-token-drift", "path": "src/e.css", "line": 9,
            "effective_severity": "warn", "actions": []
        }] }
    });
    std::fs::write(repo.join(STUB_REPORT_FILE), report.to_string()).unwrap();

    let run = run_gate(&gate, &repo, &root.join("home"), &commit_payload(&repo));
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(2), "stderr={stderr}");
    assert!(
        stderr.contains(
            "verdict fail, 55 finding(s) caused the block:\n  unused-export src/a.ts:1 e1\n"
        ),
        "stderr={stderr}"
    );
    assert!(
        stderr.contains("  unused-export src/a.ts:50 e50\n  ... and 5 more in the full report\n")
    );
    assert!(!stderr.contains("e51"));
    assert!(!stderr.contains("css-token-drift"));
}

/// Without a usable `cwd`, the audit runs in the directory of the hook
/// process, as before.
#[test]
fn gate_keeps_the_process_directory_without_a_usable_cwd() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let process_dir = repo.join("src");
    std::fs::create_dir_all(&process_dir).unwrap();
    let a_file = repo.join("README.md");
    std::fs::write(&a_file, "readme\n").unwrap();
    let command = serde_json::json!({ "command": "git commit -m test" });

    let payloads = [
        ("no cwd", serde_json::json!({ "tool_input": command })),
        (
            "null cwd",
            serde_json::json!({ "cwd": null, "tool_input": command }),
        ),
        (
            "empty cwd",
            serde_json::json!({ "cwd": "", "tool_input": command }),
        ),
        (
            "missing directory",
            serde_json::json!({ "cwd": root.join("gone"), "tool_input": command }),
        ),
        (
            "a file",
            serde_json::json!({ "cwd": a_file, "tool_input": command }),
        ),
    ];
    for (case, payload) in payloads {
        let run = run_gate(&gate, &process_dir, &root.join("home"), &payload);
        assert_audited_in(&run, &process_dir, case);
    }
}

/// A command that is not a git commit or push exits before the audit root
/// work and before any fallow call. The run sets `FALLOW_GATE_DEBUG`, so
/// audit root work before the skip would write its own debug line.
#[test]
fn gate_skips_other_commands_before_the_audit_root_work() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let session = repo.join("src");
    std::fs::create_dir_all(&session).unwrap();
    let payload = serde_json::json!({
        "cwd": session,
        "tool_input": { "command": "git status" },
    });

    let run = run_gate_with_debug(&gate, &repo, &root.join("home"), &payload, true);
    assert_eq!(run.output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&run.output.stderr),
        "fallow-gate: not a git commit/push, skipping audit.\n",
        "a skipped command must write only the skip line"
    );
    assert!(
        run.audit_dirs.is_empty(),
        "a skipped command must not audit"
    );

    let commit = serde_json::json!({
        "cwd": session,
        "tool_input": { "command": "git commit -m test" },
    });
    let run = run_gate_with_debug(&gate, &repo, &root.join("home"), &commit, true);
    assert_audited_in(&run, &repo, "commit with debug");
    assert!(
        String::from_utf8_lossy(&run.output.stderr).contains(&format!(
            "fallow-gate: auditing {} (session directory {}).",
            repo.display(),
            session.display()
        )),
        "a commit with debug must log the audit root: {}",
        String::from_utf8_lossy(&run.output.stderr)
    );
}

/// The Claude project handler starts the gate with a relative path from the
/// install root (`exec ./.claude/hooks/fallow-gate.sh`). The gate must still
/// find its harness location and audit the nested worktree of the session.
#[test]
fn gate_started_with_a_relative_path_audits_the_session_worktree() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    install_gate(&repo, ".claude");
    let worktree = repo.join(".claude/worktrees/feature");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            worktree.to_str().unwrap(),
        ],
    );
    let session = worktree.join("src");
    std::fs::create_dir_all(&session).unwrap();

    let run = run_gate(
        Path::new("./.claude/hooks/fallow-gate.sh"),
        &repo,
        &root.join("home"),
        &commit_payload(&session),
    );
    assert_audited_in(&run, &worktree, "relative script path");
}

/// The walk uses physical paths. A session path through a symlink must not
/// climb the parents of the link into an unrelated project.
#[test]
fn gate_walks_the_physical_parents_of_a_symlinked_session() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let other = root.join("other");
    let gate = install_gate(&other, ".claude");
    let real = root.join("real");
    init_repo(&real);
    let deep = real.join("src/deep");
    std::fs::create_dir_all(&deep).unwrap();
    std::os::unix::fs::symlink(real.join("src"), other.join("link")).unwrap();

    let run = run_gate(
        &gate,
        &real,
        &root.join("home"),
        &commit_payload(&other.join("link/deep")),
    );
    assert_audited_in(&run, &real, "session through a symlink");
}

/// The user-scope gate with the session and the process in a package
/// directory audits that package directory, as before the `cwd` support.
/// With the process outside the work tree of the session (the nested
/// worktree case), it audits the git top level of the session.
#[test]
fn user_scope_gate_keeps_a_process_directory_inside_the_session_work_tree() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let home = root.join("home");
    let gate = install_gate(&home, ".claude");
    let repo = home.join("code/mono");
    init_repo(&repo);
    let app = repo.join("packages/app");
    std::fs::create_dir_all(&app).unwrap();

    let run = run_gate(&gate, &app, &home, &commit_payload(&app));
    assert_audited_in(&run, &app, "process in the package directory");

    let worktree = repo.join(".claude/worktrees/feature");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            worktree.to_str().unwrap(),
        ],
    );
    let session = worktree.join("src");
    std::fs::create_dir_all(&session).unwrap();
    let run = run_gate(&gate, &repo, &home, &commit_payload(&session));
    assert_audited_in(&run, &worktree, "process in the main checkout");

    // The nested worktree is a path under the main checkout, but it is
    // another work tree, so the process directory does not count.
    let main_src = repo.join("src");
    std::fs::create_dir_all(&main_src).unwrap();
    let run = run_gate(&gate, &worktree, &home, &commit_payload(&main_src));
    assert_audited_in(&run, &repo, "process in the nested worktree");
}

/// `$HOME` is never the audit root: not with a trailing slash in `HOME`,
/// and not when `$HOME` is itself a git work tree.
#[test]
fn user_scope_gate_never_audits_home() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let home = root.join("home");
    let gate = install_gate(&home, ".claude");
    let project = home.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let home_with_slash = PathBuf::from(format!("{}/", home.display()));

    let run = run_gate(&gate, &home, &home_with_slash, &commit_payload(&project));
    assert_audited_in(&run, &project, "HOME with a trailing slash");

    init_repo(&home);
    let run = run_gate(&gate, &home, &home, &commit_payload(&project));
    assert_audited_in(&run, &project, "HOME is a git work tree");
}

/// The user-scope gate lives in `$HOME`, so the walk finds no project gate.
/// The audit root is the git top level of the session directory, and outside
/// a git repository it is the session directory. It is never `$HOME`.
#[test]
fn user_scope_gate_audits_the_git_top_level_of_the_session() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let home = root.join("home");
    let gate = install_gate(&home, ".claude");
    let repo = home.join("code/repo");
    init_repo(&repo);
    let in_repo = repo.join("src");
    std::fs::create_dir_all(&in_repo).unwrap();
    let not_a_repo = home.join("notes");
    std::fs::create_dir_all(&not_a_repo).unwrap();

    let run = run_gate(&gate, &home, &home, &commit_payload(&in_repo));
    assert_audited_in(&run, &repo, "session in a git repository");

    let run = run_gate(&gate, &home, &home, &commit_payload(&not_a_repo));
    assert_audited_in(&run, &not_a_repo, "session outside a git repository");
}

fn command_payload(cwd: &Path, command: &str) -> serde_json::Value {
    serde_json::json!({
        "cwd": cwd,
        "tool_input": { "command": command },
    })
}

/// A main checkout with the gate and two linked worktrees beside it. The
/// session works in worktree `a`; the hook process starts in the main
/// checkout. Worktree `b` has a space in its name. Worktree `c` is a third,
/// clean tree for the redirection cases.
struct TwoWorktrees {
    _tmp: TempDir,
    root: PathBuf,
    gate: PathBuf,
    main: PathBuf,
    a: PathBuf,
    b: PathBuf,
    c: PathBuf,
}

fn two_worktrees() -> TwoWorktrees {
    let (tmp, root) = spaced_root();
    let main = root.join("main");
    init_repo(&main);
    let gate = install_gate(&main, ".claude");
    let a = root.join("wt-a");
    let b = root.join("wt b");
    let c = root.join("wt-c");
    for worktree in [&a, &b, &c] {
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                worktree.to_str().unwrap(),
            ],
        );
    }
    TwoWorktrees {
        _tmp: tmp,
        root,
        gate,
        main,
        a,
        b,
        c,
    }
}

/// Runs each `(case, command, expected audit roots)` from a session in
/// worktree `a/src` and checks the audit roots in order.
fn assert_cases(trees: &TwoWorktrees, cases: &[(&str, String, Vec<&Path>)]) {
    let session = trees.a.join("src");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::create_dir_all(trees.c.join("src")).unwrap();
    for (case, command, expected) in cases {
        let run = run_gate(
            &trees.gate,
            &trees.main,
            &trees.root.join("home"),
            &command_payload(&session, command),
        );
        assert_eq!(
            run.output.status.code(),
            Some(0),
            "{case}: the gate must pass on pass verdicts; stderr={}",
            String::from_utf8_lossy(&run.output.stderr)
        );
        assert_eq!(
            &run.audit_dirs,
            expected,
            "{case}: wrong audit roots for {command:?}; stderr={}",
            String::from_utf8_lossy(&run.output.stderr)
        );
    }
}

/// A git write in the strict grammar (`[cd <dir> &&] git [-C <dir>]...
/// commit|push ...`) audits only the tree that it targets. A session in
/// worktree `a` that commits in worktree `b` must not be blocked by findings
/// in `a`.
#[test]
fn gate_audits_only_the_target_of_a_strict_git_write() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let (a, b, c) = (trees.a.as_path(), trees.b.as_path(), trees.c.as_path());
    let bq = trees.b.display().to_string();
    let cq = trees.c.display().to_string();
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        ("plain commit", "git commit -m x".to_owned(), vec![a]),
        (
            "-C with a double-quoted path",
            format!("git -C \"{bq}\" commit -m x"),
            vec![b],
        ),
        (
            "-C with a single-quoted path",
            format!("git -C '{bq}' commit -m x"),
            vec![b],
        ),
        (
            "relative -C",
            "git -C '../../wt b' commit -m 'a b'".to_owned(),
            vec![b],
        ),
        (
            "cumulative -C",
            format!("git -C \"{cq}\" -C '../wt b' commit"),
            vec![b],
        ),
        (
            "cd and &&",
            format!("cd \"{bq}\" && git commit -m \"a b\""),
            vec![b],
        ),
        (
            "relative cd",
            "cd ../../wt-c && git commit -m x".to_owned(),
            vec![c],
        ),
        (
            "message on two lines",
            "git -C ../../wt-c commit -m \"line one\nline two\"".to_owned(),
            vec![c],
        ),
    ];
    assert_cases(&trees, &cases);
}

/// Linked worktrees share refs. A strict push from another linked worktree
/// of the session repository can send the branch or tags of the session, so
/// it keeps the session audit and adds the target.
#[test]
fn gate_keeps_the_session_audit_for_a_push_from_a_linked_worktree() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let (a, b, c) = (trees.a.as_path(), trees.b.as_path(), trees.c.as_path());
    let main = trees.main.as_path();
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        (
            "push from the main checkout",
            "git -C ../../main push origin feat-a".to_owned(),
            vec![a, main],
        ),
        (
            "push from a sibling worktree",
            "git -C '../../wt b' push origin feat-a".to_owned(),
            vec![a, b],
        ),
        (
            "push tags",
            "git -C ../../wt-c push --tags".to_owned(),
            vec![a, c],
        ),
        (
            "cd and push",
            "cd ../../wt-c && git push origin main".to_owned(),
            vec![a, c],
        ),
    ];
    assert_cases(&trees, &cases);

    // A clone has its own refs: a push from it audits only the clone.
    let clone = trees.root.join("clone");
    git(
        &trees.root,
        &[
            "clone",
            "-q",
            trees.main.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![(
        "push from a clone",
        "git -C ../../clone push origin main".to_owned(),
        vec![clone.as_path()],
    )];
    assert_cases(&trees, &cases);
}

/// Two git writes into two trees audit both trees. A fail verdict in the
/// second tree blocks the command, also after a runtime error in the first.
#[test]
fn gate_blocks_when_one_of_several_audits_fails() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let session = trees.a.join("src");
    std::fs::create_dir_all(&session).unwrap();
    let payload = command_payload(&session, "git -C ../../wt-c commit -m x && git push");
    let home = trees.root.join("home");
    let expected = [trees.a.as_path(), trees.c.as_path()];

    let run = run_gate(&trees.gate, &trees.main, &home, &payload);
    assert_eq!(run.output.status.code(), Some(0));
    assert_eq!(run.audit_dirs, expected);

    std::fs::write(trees.c.join(STUB_FAIL_MARKER), "").unwrap();
    let run = run_gate(&trees.gate, &trees.main, &home, &payload);
    assert_eq!(
        run.output.status.code(),
        Some(2),
        "a fail verdict in the second tree must block; stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );
    assert_eq!(run.audit_dirs, expected);

    std::fs::write(trees.a.join(STUB_ERROR_MARKER), "").unwrap();
    let run = run_gate(&trees.gate, &trees.main, &home, &payload);
    assert_eq!(
        run.output.status.code(),
        Some(2),
        "a runtime error in the first tree must not hide the fail; stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );
    assert_eq!(run.audit_dirs, expected);
}

/// A strict form with an active word is not strict: an expansion in a
/// double-quoted message, a git config override, or an option that runs a
/// command or reads a file. The gate then audits the session tree too.
#[test]
fn gate_leaves_the_strict_form_for_active_words() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let (a, c) = (trees.a.as_path(), trees.c.as_path());
    let target = "git -C ../../wt-c";
    let cases: Vec<(&str, String, Vec<&Path>)> = [
        ("substitution in a message", "commit -m \"$(git push)\""),
        ("backquotes in a message", "commit -m \"`git push`\""),
        ("parameter in a message", "commit -m \"$X\""),
        ("substitution in an option", "commit -S\"$(git push)\" -m x"),
        ("commit template", "commit --template=/tmp/t"),
        ("commit message file", "commit -F /tmp/m"),
        ("commit reuse message", "commit -c HEAD"),
        ("push receive-pack", "push --receive-pack=x origin"),
        ("push exec", "push --exec=x origin"),
        ("push option", "push -o ci.skip origin"),
        ("push repo", "push --repo=other"),
        ("quoted option", "push origin '--receive-pack=x'"),
        ("separator", "commit -m x -- file"),
        ("carriage return", "commit -m x\rgit push"),
    ]
    .into_iter()
    .map(|(case, rest)| (case, format!("{target} {rest}"), vec![a, c]))
    .chain([
        (
            "config override",
            "git -c core.hooksPath=/tmp/h -C ../../wt-c commit -m x".to_owned(),
            vec![a, c],
        ),
        ("glob", "git -C ../../wt-* commit -m x".to_owned(), vec![a]),
        ("tilde", "git -C ~ commit -m x".to_owned(), vec![a]),
        (
            "brace",
            "git -C {../../wt-c} commit -m x".to_owned(),
            vec![a],
        ),
        (
            "variable",
            "git -C \"$HOME\" commit -m x".to_owned(),
            vec![a],
        ),
    ])
    .collect();
    assert_cases(&trees, &cases);
}

/// The strict form resolves its target with physical paths and requires a
/// git work tree. Tabs separate words as in bash.
#[test]
fn gate_resolves_the_strict_target_physically() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let (a, c) = (trees.a.as_path(), trees.c.as_path());
    std::fs::create_dir_all(trees.root.join("plain")).unwrap();
    std::os::unix::fs::symlink(&trees.c, trees.root.join("link-c")).unwrap();
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        (
            "symlinked target",
            "git -C ../../link-c commit -m x".to_owned(),
            vec![c],
        ),
        (
            "tabs",
            "git\t-C\t../../wt-c\tcommit\t-m\tx".to_owned(),
            vec![c],
        ),
        (
            "inert options",
            "git -C ../../wt-c commit --amend --no-edit -m 'a' -m \"b\" -S".to_owned(),
            vec![c],
        ),
        (
            "push with names",
            "git -C ../../wt-c push -u --force origin HEAD:main".to_owned(),
            vec![a, c],
        ),
        (
            "not a work tree",
            "git -C ../../plain commit -m x".to_owned(),
            vec![a],
        ),
    ];
    assert_cases(&trees, &cases);
}

/// The shell follows `cd ..` logically: after `cd docs` through a symlink,
/// `cd ..` returns to the directory of the link, not to the parent of its
/// target. Git follows `-C ..` physically. The audit follows the same
/// directories as the command.
#[test]
fn gate_follows_cd_steps_through_a_symlink_logically() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let a = trees.a.as_path();
    let other = trees.root.join("other");
    let pkg = other.join("pkg");
    init_repo(&other);
    init_repo(&pkg);
    std::os::unix::fs::symlink(&pkg, trees.a.join("docs")).unwrap();
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        (
            "cd back out of a symlink",
            "cd ../docs && cd .. && git commit -m x".to_owned(),
            vec![a, pkg.as_path()],
        ),
        (
            "cd back out of a symlink with ;",
            "cd ../docs; cd ..; git commit -m x".to_owned(),
            vec![a, pkg.as_path()],
        ),
        (
            "cd through a symlink and back in one step",
            "cd ../docs/.. && git commit -m x".to_owned(),
            vec![a],
        ),
        (
            "-C .. after a cd through a symlink",
            "cd ../docs && git -c core.pager=cat -C .. commit -m x".to_owned(),
            vec![a, pkg.as_path(), other.as_path()],
        ),
    ];
    assert_cases(&trees, &cases);
}

/// The scan reads the words of `cd`, `pushd` and `popd` as the shell does:
/// control bytes in a directory name, `cd` options, `-P`, a leading `~`, the
/// directory stack, and a `cd` that fails and leaves the shell where it was.
#[test]
fn gate_reads_cd_words_options_and_the_directory_stack() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let (a, c, main) = (trees.a.as_path(), trees.c.as_path(), trees.main.as_path());
    let session = trees.a.join("src");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::create_dir_all(trees.c.join("src")).unwrap();
    for name in ["x\u{2}y", "x\u{3}y"] {
        std::os::unix::fs::symlink(trees.c.join("src"), session.join(name)).unwrap();
    }
    let other = trees.root.join("other");
    let pkg = other.join("pkg");
    init_repo(&other);
    init_repo(&pkg);
    std::os::unix::fs::symlink(&pkg, trees.a.join("docs")).unwrap();
    let proj = trees.root.join("home/proj");
    init_repo(&proj);
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        (
            "byte 2 in a directory name",
            "cd ./x\u{2}y && git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "byte 3 in a directory name, then -C",
            "cd ./x\u{3}y && git -c core.pager=cat -C .. commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "cd -P",
            "cd -P ../docs && cd .. && git commit -m x".to_owned(),
            vec![a, pkg.as_path(), other.as_path()],
        ),
        (
            "cd -L",
            "cd -L ../docs && cd .. && git commit -m x".to_owned(),
            vec![a, pkg.as_path()],
        ),
        (
            "cd --",
            "cd -- ../../wt-c && git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "pushd",
            "pushd ../../wt-c && git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "popd returns to the directory before pushd",
            "pushd ../../wt-c; popd; git -c core.pager=cat -C ../../main commit -m x".to_owned(),
            vec![a, c, main],
        ),
        (
            "pushd -n puts the directory on the stack for popd",
            "pushd -n ../../wt-c; popd; git -c a=b -C ../main commit".to_owned(),
            vec![a, c, main],
        ),
        (
            "a failed cd leaves the shell where it was",
            "cd ../gone; cd ../../wt-c; git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "leading ~",
            "cd ~/proj && git commit -m x".to_owned(),
            vec![a, proj.as_path()],
        ),
        (
            "quoted ~",
            "cd '~/proj' && git commit -m x".to_owned(),
            vec![a],
        ),
    ];
    assert_cases(&trees, &cases);
}

/// The scan reads a directory word as the shell does: quotes and escapes in
/// the word, words before the `cd`, and a backslash at the end of a line.
#[test]
fn gate_reads_quoted_and_prefixed_cd_words() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let (a, b, c) = (trees.a.as_path(), trees.b.as_path(), trees.c.as_path());
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        (
            "double quotes around a blank",
            "cd \"../../wt b\"; git commit -m x".to_owned(),
            vec![a, b],
        ),
        (
            "an escaped blank",
            "cd ../../wt\\ b; git commit -m x".to_owned(),
            vec![a, b],
        ),
        (
            "quotes inside a word",
            "cd ../../w\"t-c\"; git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "a variable directory, then a relative cd",
            "cd \"$D\"; cd ../../wt-c; git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "cd in an if",
            "if cd ../../wt-c; then git commit -m x; fi".to_owned(),
            vec![a, c],
        ),
        (
            "command cd",
            "command cd ../../wt-c && git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "an assignment and builtin before cd",
            "FOO=1 builtin cd ../../wt-c && git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "a line continuation in a cd",
            "cd \\\n  ../../wt-c && git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            // A backslash at the end of a comment does not join the lines.
            "a comment that ends in a backslash",
            "# note \\\ncd ../../wt-c && git commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "a line continuation in a command with a comment",
            "git \\\n  -C ../../wt-c commit -m x # note".to_owned(),
            vec![a, c],
        ),
        (
            "a quoted word in a long command",
            format!("cd \"../../wt b\"; git commit -m x; : {}", "a".repeat(9000)),
            vec![a, b],
        ),
        (
            // Over the join limit, the scan reads the lines only as written,
            // so its time stays bounded.
            "a line continuation in a long command",
            format!(
                "cd \\\n  ../../wt-c && git commit -m x; : {}",
                "a".repeat(1100)
            ),
            vec![a],
        ),
        (
            // Past the read budget of one command, a quoted word keeps the
            // plain reading, so the time of the reader stays bounded.
            "a quoted word past the read budget",
            format!(
                "{}cd \"../../wt b\"; git commit -m x",
                format!("cd \"{}\"; ", "x".repeat(1000)).repeat(5)
            ),
            vec![a],
        ),
    ];
    assert_cases(&trees, &cases);
}

/// The scan follows at most 32 `cd` and `pushd` steps of one command, so the
/// time to resolve the candidates stays bounded. A git write with more steps
/// is blocked, and another command is not.
#[test]
fn gate_blocks_a_git_write_with_too_many_cd_steps() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let session = trees.a.join("src");
    std::fs::create_dir_all(&session).unwrap();
    let steps = "cd .; ".repeat(32);
    for (command, code) in [
        (format!("{steps}git commit -m x"), 0),
        (format!("{steps}cd ../../wt-c; git commit -m x"), 2),
        (format!("{steps}cd ..; ls"), 0),
    ] {
        let run = run_gate(
            &trees.gate,
            &trees.main,
            &trees.root.join("home"),
            &command_payload(&session, &command),
        );
        let stderr = String::from_utf8_lossy(&run.output.stderr);
        assert_eq!(run.output.status.code(), Some(code), "stderr={stderr}");
        assert_eq!(
            code == 2,
            stderr.contains("split the command"),
            "stderr={stderr}"
        );
    }
}

/// A harness can start the shell in the physical session directory, and
/// then `cd ..` goes to the physical parent. The gate audits both parents
/// when the logical and the physical one differ.
#[test]
fn gate_follows_cd_from_both_forms_of_a_symlinked_session() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let outer = trees.root.join("outer");
    let nest = trees.root.join("nest");
    let inner = nest.join("inner");
    init_repo(&outer);
    init_repo(&nest);
    init_repo(&inner);
    let session = outer.join("rootlink");
    std::os::unix::fs::symlink(&inner, &session).unwrap();
    let run = run_gate(
        &trees.gate,
        &trees.main,
        &trees.root.join("home"),
        &command_payload(&session, "cd .. && git commit -m x"),
    );
    assert_eq!(
        run.output.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );
    assert_eq!(
        run.audit_dirs,
        [inner.as_path(), outer.as_path(), nest.as_path()],
        "stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );
}

/// A strict command into another part of the same work tree must not move
/// the audit: `git commit` commits the whole index. Only git decides whether
/// a target is another work tree. Here the install root is below the git
/// root, with a sibling install, and the hook process starts in the install
/// root of the session.
#[test]
fn gate_keeps_the_session_audit_inside_the_same_work_tree() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let app = repo.join("packages/app");
    let gate = install_gate(&app, ".claude");
    install_gate(&repo.join("packages/other"), ".claude");
    std::fs::create_dir_all(repo.join("packages/empty/.git")).unwrap();
    let linked = repo.join("packages/linked");
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::write(
        linked.join(".git"),
        format!("gitdir: {}\n", repo.join(".git").display()),
    )
    .unwrap();
    let repo_q = repo.display().to_string();
    let cases = [
        ("sibling package", "git -C ../other commit -m x".to_owned()),
        (
            "cd to the repo root",
            format!("cd \"{repo_q}\" && git commit -m x"),
        ),
        ("-C to the repo root", "git -C ../.. commit -m x".to_owned()),
        (
            "empty .git directory",
            "git -C ../empty commit -m x".to_owned(),
        ),
        (
            "gitfile to the session repo",
            "git -C ../linked commit -m x".to_owned(),
        ),
        ("cd -", "cd - && git commit -m x".to_owned()),
        ("cd +1", "cd +1 && git commit -m x".to_owned()),
        (
            "cd through CDPATH form",
            "cd packages && git commit -m x".to_owned(),
        ),
    ];
    for (case, command) in cases {
        let run = run_gate(
            &gate,
            &app,
            &root.join("home"),
            &command_payload(&app, &command),
        );
        assert_audited_in(&run, &app, case);
    }

    // The same commands without the session audit fail as on main.
    std::fs::write(app.join(STUB_FAIL_MARKER), "").unwrap();
    let run = run_gate(
        &gate,
        &app,
        &root.join("home"),
        &command_payload(&app, "git -C ../other commit -m x"),
    );
    assert_eq!(run.output.status.code(), Some(2));
}

/// `git -C` changes the directory with chdir(), so `link/..` is the parent
/// of the link target, not the directory that holds the link. A `cd` resolves
/// `..` logically, so `cd ./link/..` stays in the session directory: the
/// command reaches no other tree, and the gate audits only the session tree.
#[test]
fn gate_resolves_git_c_physically_through_a_symlink() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let session = trees.a.join("src");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::create_dir_all(trees.c.join("src")).unwrap();
    std::os::unix::fs::symlink(trees.c.join("src"), session.join("link")).unwrap();
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        (
            "-C link/..",
            "git -C link/.. commit -m x".to_owned(),
            vec![trees.c.as_path()],
        ),
        (
            "cd link/..",
            "cd ./link/.. && git commit -m x".to_owned(),
            vec![trees.a.as_path()],
        ),
    ];
    assert_cases(&trees, &cases);
}

/// Two linked worktrees on their own branches: the session works in `a` on
/// `feat-a` with untracked build output, and `b` holds `feat-b`.
fn branch_worktrees() -> TwoWorktrees {
    let trees = two_worktrees();
    git(&trees.a, &["switch", "-q", "-c", "feat-a"]);
    git(&trees.b, &["switch", "-q", "-c", "feat-b"]);
    std::fs::write(trees.a.join("build-output.js"), "export const x = 1;\n").unwrap();
    trees
}

/// The full path of the host git.
fn host_git() -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("git"))
        .find(|path| path.is_file())
        .expect("git on PATH")
}

/// Runs a strict push from worktree `b` with a session in `a/src`.
/// `fail` names a word: each git call with that word fails with exit 128.
fn run_linked_push(trees: &TwoWorktrees, command: &str, fail: &str) -> GateRun {
    let session = trees.a.join("src");
    std::fs::create_dir_all(&session).unwrap();
    let wrapper_dir = trees.root.join("git-wrapper");
    std::fs::create_dir_all(&wrapper_dir).unwrap();
    for (name, body) in [
        (
            "git",
            format!(
                "#!/bin/sh\ncase \" $* \" in *\"$GIT_STUB_FAIL\"*) exit 128 ;; esac\nexec '{}' \"$@\"\n",
                host_git().display()
            ),
        ),
        ("fallow", STUB_FALLOW.to_owned()),
    ] {
        let path = wrapper_dir.join(name);
        write_stub_executable(&path, &body);
    }
    let path = format!(
        "{}:{}",
        wrapper_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    run_gate_with_env(
        &trees.gate,
        &trees.main,
        &trees.root.join("home"),
        &command_payload(&session, command),
        &[("PATH", path.as_str()), ("GIT_STUB_FAIL", fail)],
    )
}

/// A config key and value to set before a case runs.
type ConfigSetting<'a> = Option<(&'a str, &'a str)>;

/// A word that no git call of the gate holds.
const NO_FAILURE: &str = " no-such-word ";

/// Sets a value in the shared config of the repository of `trees`.
fn set_config(trees: &TwoWorktrees, key: &str, value: &str) {
    git(&trees.main, &["config", key, value]);
}

/// A strict push from a linked worktree that cannot send the session branch
/// audits only that worktree, also with untracked build output in the
/// session tree.
#[test]
fn gate_audits_only_the_worktree_for_a_push_of_its_own_branch() {
    if skip_without_tools() {
        return;
    }
    let cases: &[(&str, &str, ConfigSetting)] = &[
        ("branch", "git -C '../../wt b' push origin feat-b", None),
        ("-u", "git -C '../../wt b' push -u origin feat-b", None),
        (
            "--set-upstream -q",
            "git -C '../../wt b' push --set-upstream -q origin feat-b",
            None,
        ),
        ("HEAD", "git -C '../../wt b' push origin HEAD", None),
        (
            "HEAD to the branch",
            "git -C '../../wt b' push origin HEAD:refs/heads/feat-b",
            None,
        ),
        (
            "--force-with-lease",
            "git -C '../../wt b' push --force-with-lease origin feat-b",
            None,
        ),
        (
            "--force-with-lease --force-if-includes",
            "git -C '../../wt b' push --force-with-lease --force-if-includes origin +feat-b",
            None,
        ),
        (
            "no refspec, push.default simple",
            "git -C '../../wt b' push",
            Some(("push.default", "simple")),
        ),
        (
            "no refspec, push.default unset",
            "git -C '../../wt b' push origin",
            None,
        ),
        ("cd", "cd '../../wt b' && git push origin feat-b", None),
    ];
    for (case, command, config) in cases {
        let trees = branch_worktrees();
        if let Some((key, value)) = config {
            set_config(&trees, key, value);
        }
        let run = run_linked_push(&trees, command, NO_FAILURE);
        assert_eq!(
            run.output.status.code(),
            Some(0),
            "{case}: stderr={}",
            String::from_utf8_lossy(&run.output.stderr)
        );
        assert_eq!(
            run.audit_dirs,
            [trees.b.as_path()],
            "{case}: {command:?} must audit only the worktree; stderr={}",
            String::from_utf8_lossy(&run.output.stderr)
        );
    }
}

/// A strict push from a linked worktree that can send the session branch, or
/// that the gate cannot prove safe, keeps the session audit. A git that fails
/// during the check also keeps it.
#[test]
fn gate_keeps_the_session_audit_for_a_linked_push_it_cannot_prove() {
    if skip_without_tools() {
        return;
    }
    let session_sha = {
        let trees = branch_worktrees();
        git_rev_parse(&trees.a, "HEAD")
    };
    assert!(!session_sha.is_empty());
    let sha_command = format!("git -C '../../wt b' push origin {session_sha}:refs/heads/x");
    let cases: Vec<(&str, &str, ConfigSetting, &str)> = vec![
        (
            "session branch",
            "git -C '../../wt b' push origin feat-a",
            None,
            NO_FAILURE,
        ),
        (
            "session branch as a full ref",
            "git -C '../../wt b' push origin refs/heads/feat-a",
            None,
            NO_FAILURE,
        ),
        (
            "session branch with +",
            "git -C '../../wt b' push origin +feat-a",
            None,
            NO_FAILURE,
        ),
        (
            "session branch to another name",
            "git -C '../../wt b' push origin feat-a:x",
            None,
            NO_FAILURE,
        ),
        (
            "HEAD and the session branch",
            "git -C '../../wt b' push origin HEAD feat-a",
            None,
            NO_FAILURE,
        ),
        ("a commit name", sha_command.as_str(), None, NO_FAILURE),
        (
            "an empty source",
            "git -C '../../wt b' push origin :x",
            None,
            NO_FAILURE,
        ),
        (
            "a source that reads as an option",
            "git -C '../../wt b' push origin +--all",
            None,
            NO_FAILURE,
        ),
        (
            "push.default matching",
            "git -C '../../wt b' push",
            Some(("push.default", "matching")),
            NO_FAILURE,
        ),
        (
            "remote push setting",
            "git -C '../../wt b' push origin",
            Some(("remote.origin.push", "refs/heads/*:refs/heads/*")),
            NO_FAILURE,
        ),
        (
            "remote mirror setting",
            "git -C '../../wt b' push",
            Some(("remote.origin.mirror", "true")),
            NO_FAILURE,
        ),
        (
            "--all",
            "git -C '../../wt b' push --all origin",
            None,
            NO_FAILURE,
        ),
        (
            "--mirror",
            "git -C '../../wt b' push --mirror origin",
            None,
            NO_FAILURE,
        ),
        (
            "--tags",
            "git -C '../../wt b' push --tags origin",
            None,
            NO_FAILURE,
        ),
        (
            "--force-with-lease=<ref>",
            "git -C '../../wt b' push --force-with-lease=x origin feat-b",
            None,
            NO_FAILURE,
        ),
        (
            "--force",
            "git -C '../../wt b' push --force origin feat-b",
            None,
            NO_FAILURE,
        ),
        (
            "cd and the session branch",
            "cd '../../wt b' && git push origin feat-a",
            None,
            NO_FAILURE,
        ),
        (
            "git fails for symbolic-ref",
            "git -C '../../wt b' push origin feat-b",
            None,
            " symbolic-ref ",
        ),
        (
            "git fails for --symbolic-full-name",
            "git -C '../../wt b' push origin feat-b",
            None,
            " --symbolic-full-name ",
        ),
        (
            "git fails for config",
            "git -C '../../wt b' push",
            None,
            " config ",
        ),
        (
            "git fails for config --get-regexp",
            "git -C '../../wt b' push",
            None,
            " --get-regexp ",
        ),
    ];
    for (case, command, config, fail) in cases {
        let trees = branch_worktrees();
        if let Some((key, value)) = config {
            set_config(&trees, key, value);
        }
        let run = run_linked_push(&trees, command, fail);
        assert_eq!(
            run.output.status.code(),
            Some(0),
            "{case}: stderr={}",
            String::from_utf8_lossy(&run.output.stderr)
        );
        assert_eq!(
            run.audit_dirs,
            [trees.a.as_path(), trees.b.as_path()],
            "{case}: {command:?} must audit the session; stderr={}",
            String::from_utf8_lossy(&run.output.stderr)
        );
    }
}

/// The output of `git rev-parse <flag>` in a directory.
fn git_rev_parse(dir: &Path, flag: &str) -> String {
    let mut cmd = Command::new("git");
    cmd.args(["rev-parse", "--path-format=absolute", flag])
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    for var in GIT_LOCATION_VARS {
        cmd.env_remove(var);
    }
    let out = cmd.output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A directory of the session tree can have the shape of a bare repository
/// with a `core.worktree` that names another checkout. The gate runs git with
/// `safe.bareRepository=explicit`, so git does not use that directory, and
/// the user-scope gate audits only the session tree.
#[test]
fn gate_ignores_a_bare_repository_shape_in_the_session_tree() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = root.join("home/.claude/hooks/fallow-gate.sh");
    std::fs::create_dir_all(gate.parent().unwrap()).unwrap();
    std::fs::write(&gate, super::render_gate_script(true, None, false)).unwrap();
    let other = root.join("other");
    init_repo(&other);
    std::fs::write(other.join(STUB_FAIL_MARKER), "").unwrap();
    let shaped = repo.join("fixtures/shaped");
    std::fs::create_dir_all(shaped.join("objects")).unwrap();
    std::fs::create_dir_all(shaped.join("refs/heads")).unwrap();
    std::fs::write(shaped.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(
        shaped.join("config"),
        format!(
            "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = {}\n",
            other.display()
        ),
    )
    .unwrap();

    for command in [
        "cd fixtures/shaped && git commit -m test",
        "git -C fixtures/shaped commit -m test",
    ] {
        let run = run_gate(
            &gate,
            &repo,
            &root.join("home"),
            &command_payload(&repo, command),
        );
        assert_audited_in(&run, &repo, command);
    }
}

/// Each `cd` target stays an audit candidate, also in a subshell. A `)` only
/// changes the directory of the later commands: an unmatched `)`, a quoted
/// `)` and a `)` in ANSI-C quotes keep it.
#[test]
fn gate_keeps_every_cd_target_as_an_audit_candidate() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let nested = repo.join("packages/app");
    init_repo(&nested);
    std::fs::write(nested.join(STUB_FAIL_MARKER), "").unwrap();

    let run = run_gate(
        &gate,
        &repo,
        &root.join("home"),
        &command_payload(&repo, "(cd packages/app && ls) && git commit -m test"),
    );
    assert_eq!(
        run.output.status.code(),
        Some(2),
        "subshell cd: stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );
    for command in [
        "cd packages && echo ok ) && git -C app commit -m test",
        "cd packages && echo $'it\\'s )' && git -C app commit -m test",
    ] {
        let run = run_gate(
            &gate,
            &repo,
            &root.join("home"),
            &command_payload(&repo, command),
        );
        assert_eq!(
            run.output.status.code(),
            Some(2),
            "{command}: stderr={}",
            String::from_utf8_lossy(&run.output.stderr)
        );
    }

    // A parenthesis inside quotes is text, not a subshell.
    let run = run_gate(
        &gate,
        &repo,
        &root.join("home"),
        &command_payload(
            &repo,
            "cd packages/app && echo \"a)\" ')' && git commit -m test",
        ),
    );
    assert_eq!(
        run.output.status.code(),
        Some(2),
        "stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );

    // A parenthesis in a here-document body is text, not a subshell.
    let run = run_gate(
        &gate,
        &repo,
        &root.join("home"),
        &command_payload(
            &repo,
            "cat <<'A'\n(\nA\ncd packages\ncat <<'B'\n)\nB\ngit -C app commit -m test",
        ),
    );
    assert_eq!(
        run.output.status.code(),
        Some(2),
        "here-document: stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );

    // A `cd` before the subshell still counts after it.
    let run = run_gate(
        &gate,
        &repo,
        &root.join("home"),
        &command_payload(&repo, "cd packages/app && (ls) && git commit -m test"),
    );
    assert_eq!(
        run.output.status.code(),
        Some(2),
        "stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );
}

/// An absolute FALLOW_GATE_REPORT inside the audited tree gets the same link
/// check as a relative one: a committed directory link must not move the
/// report write outside the tree.
#[test]
fn gate_does_not_write_an_absolute_report_through_a_link_in_the_tree() {
    use std::os::unix::fs::symlink;

    if skip_without_tools() {
        return;
    }
    let report = new_only_fail_report();
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    std::fs::write(repo.join(STUB_REPORT_FILE), report.to_string()).unwrap();
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    symlink(&outside, repo.join("reports")).unwrap();
    let absolute = repo.join("reports/sub/gate.json");

    let run = run_gate_with_env(
        &gate,
        &repo,
        &root.join("home"),
        &commit_payload(&repo),
        &[("FALLOW_GATE_REPORT", absolute.to_str().unwrap())],
    );
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(2), "stderr={stderr}");
    let named = named_report_path(&stderr);
    assert!(!named.starts_with(&root), "stderr={stderr}");
    std::fs::remove_file(&named).unwrap();
    assert_eq!(
        std::fs::read_dir(&outside).unwrap().count(),
        0,
        "nothing may land outside the tree"
    );

    // An absolute path outside the tree stays the choice of the operator.
    let elsewhere = root.join("reports-elsewhere/gate.json");
    let run = run_gate_with_env(
        &gate,
        &repo,
        &root.join("home"),
        &commit_payload(&repo),
        &[("FALLOW_GATE_REPORT", elsewhere.to_str().unwrap())],
    );
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(2), "stderr={stderr}");
    assert_eq!(named_report_path(&stderr), elsewhere);
    assert!(elsewhere.is_file());
}

/// A command over the size limit of the quote-aware scan treats each
/// parenthesis only as a separator. A quoted `(` and `)` then do not restore
/// an older directory, and the `cd` target stays an audit candidate.
#[test]
fn gate_keeps_the_cd_target_of_a_long_command() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let nested = repo.join("packages/app");
    init_repo(&nested);
    std::fs::write(nested.join(STUB_FAIL_MARKER), "").unwrap();
    let padding = "x".repeat(9000);
    let command = format!(
        "echo {padding} && cd packages && echo \"(\" && cd app && echo \")\" && git commit -m test"
    );

    let run = run_gate(
        &gate,
        &repo,
        &root.join("home"),
        &command_payload(&repo, &command),
    );
    assert_eq!(
        run.output.status.code(),
        Some(2),
        "stderr={}",
        String::from_utf8_lossy(&run.output.stderr)
    );
}

/// A `cd` in a subshell does not move the later commands, also in a command
/// over 1024 bytes, which bash 3.2 reads with an external reader. The gate
/// audits the target of a relative `git -C` after the subshell.
#[test]
fn gate_keeps_the_subshell_directory_rule_for_a_long_command() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    let gate = install_gate(&repo, ".claude");
    let other = root.join("other");
    init_repo(&other);
    std::fs::write(other.join(STUB_FAIL_MARKER), "").unwrap();
    let command = format!(
        "(cd sub && true) ; git -C ../other commit -m \"{}\"",
        "a".repeat(1100)
    );
    let shells: Vec<&str> = ["bash", "/bin/bash"]
        .into_iter()
        .filter(|shell| !shell.starts_with('/') || Path::new(shell).exists())
        .collect();

    for shell in shells {
        let run = run_gate_with_shell(
            shell,
            &gate,
            &repo,
            &root.join("home"),
            &command_payload(&repo, &command),
            &[],
        );

        assert_eq!(
            run.output.status.code(),
            Some(2),
            "{shell}: stderr={}",
            String::from_utf8_lossy(&run.output.stderr)
        );
    }
}

/// Homebrew bash crashes at random when it restores the locale in a forked
/// child, and the gate then skipped the audit without a message (issue #6949).
/// So no function that sets `LC_ALL` runs in `$(...)`, `<(...)` or a pipeline.
/// The two path functions of the command scan have the same rule, because a
/// lost child hides a tree from the gate (issue #6976).
#[test]
fn gate_scans_the_command_in_the_main_shell() {
    let script = rendered_gate_script();
    let mut current = "";
    let mut functions = Vec::new();
    for line in script.lines() {
        if let Some(name) = line.strip_suffix("() {") {
            current = name;
        } else if line.trim_start().starts_with("local LC_ALL=") {
            functions.push(current);
        }
    }
    assert!(functions.contains(&"gate_replace"), "{functions:?}");
    functions.extend(["gate_join", "gate_parent"]);
    for name in functions {
        for prefix in ["$(", "<(", "| "] {
            let call = format!("{prefix}{name} ");
            assert!(!script.contains(&call), "`{call}` runs in a forked child");
        }
    }
}

/// A hook input or an audit report that the gate cannot read names the skipped
/// audit instead of a silent pass.
#[test]
fn gate_names_a_skipped_audit_after_a_failed_read() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");

    let input = root.join("input.json");
    for (text, notice) in [
        ("", "cannot read the hook input"),
        (
            r#"{"tool_input":{"command":"git com"#,
            "the hook input is not complete",
        ),
    ] {
        std::fs::write(&input, text).unwrap();
        let output = Command::new("bash")
            .arg(&gate)
            .current_dir(&repo)
            .stdin(std::fs::File::open(&input).unwrap())
            .output()
            .expect("run bash");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(0), "{text}: {stderr}");
        assert!(stderr.contains(notice), "{text}: {stderr}");
    }

    for report in [
        "",
        r#"{"verdict":"other"}"#,
        "{\"verdict\":\"fail\"}\n{\"verdict\":\"pass\"}",
    ] {
        std::fs::write(repo.join(STUB_PASS_REPORT_FILE), report).unwrap();
        for (strict, code) in [("0", 0), ("1", 2)] {
            let run = run_gate_with_env(
                &gate,
                &repo,
                &root.join("home"),
                &commit_payload(&repo),
                &[("FALLOW_GATE_STRICT", strict)],
            );
            let stderr = String::from_utf8_lossy(&run.output.stderr);
            assert_eq!(run.output.status.code(), Some(code), "{report}: {stderr}");
            assert!(
                stderr.contains("cannot read audit report"),
                "{report}: {stderr}"
            );
        }
    }
}

/// A `jq` that fails on the session directory must not move the audit to the
/// directory of the hook process. The long message makes the gate read the
/// hook input with `jq`.
#[test]
#[cfg(unix)]
fn gate_names_a_skipped_audit_after_a_failed_cwd_read() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_stub_executable(
        &bin.join("jq"),
        "#!/bin/sh\nif [ \"$2\" = '.cwd // empty' ]; then exit 4; fi\n\
         echo 'git commit -m test'\n",
    );
    let payload = serde_json::json!({
        "cwd": repo,
        "tool_input": { "command": format!("git commit -m {}", "x".repeat(9000)) },
    });
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let run = run_gate_with_env(
        &gate,
        &repo,
        &root.join("home"),
        &payload,
        &[("PATH", &path), ("FALLOW_GATE_STRICT", "1")],
    );
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("invalid tool input"), "{stderr}");
    assert!(run.audit_dirs.is_empty(), "{stderr}");
}

/// On Windows (Git Bash / MSYS2 / Cygwin), drive-letter paths such as
/// `C:/demo/feature` and `C:\demo\feature` are absolute paths. The gate must
/// follow them in `cd`, `git -C`, chained commands, and mixed Unix/Windows
/// sequences instead of falling back to the session directory (issue #7058).
#[test]
fn gate_follows_windows_drive_paths_on_windows() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let demo = root.join("demo");
    let main = demo.join("main");
    init_repo(&main);
    let gate = install_gate(&main, ".claude");
    let feature = demo.join("feature");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            feature.to_str().unwrap(),
        ],
    );
    let home = root.join("home");

    // Translate Windows drive paths and `/c/...` to the temporary root inside
    // bash so the gate script runs end to end on Unix hosts. Paths prefixed
    // with `./` (such as `./C:/...`) stay untouched and fail, matching Windows.
    let shim = root.join("win-cd-shim.sh");
    std::fs::write(
        &shim,
        r#"cd() {
  local -a opts=()
  local target=""
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --) opts+=("--"); shift; break ;;
      -*) opts+=("$1"); shift ;;
      *) break ;;
    esac
  done
  if [ "$#" -eq 0 ]; then
    builtin cd ${opts[@]+"${opts[@]}"}
    return
  fi
  target="$1"
  shift
  case "$target" in
    [Cc]:[\\/]*)
      target="${target//\\//}"
      target="$FAKE_C_DRIVE${target:2}"
      ;;
    /c | /c/*)
      target="$FAKE_C_DRIVE${target:2}"
      ;;
  esac
  builtin cd ${opts[@]+"${opts[@]}"} "$target" "$@"
}
OSTYPE=msys
"#,
    )
    .unwrap();

    let env = [
        ("MSYSTEM", "MINGW64"),
        ("BASH_ENV", shim.to_str().unwrap()),
        ("FAKE_C_DRIVE", root.to_str().unwrap()),
    ];

    let pass_cases: &[(&str, &str, Vec<&Path>)] = &[
        (
            "cd forward-slash drive path",
            "cd C:/demo/feature && git commit -m x",
            vec![feature.as_path()],
        ),
        (
            "cd single-quoted backslash drive path",
            "cd 'C:\\demo\\feature' && git commit -m x",
            vec![feature.as_path()],
        ),
        (
            "cd double-quoted backslash drive path",
            "cd \"C:\\demo\\feature\" && git commit -m x",
            vec![main.as_path(), feature.as_path()],
        ),
        (
            "cd escaped backslash drive path",
            "cd C:\\\\demo\\\\feature && git commit -m x",
            vec![main.as_path(), feature.as_path()],
        ),
        (
            "git -C forward-slash drive path",
            "git -C C:/demo/feature commit -m x",
            vec![feature.as_path()],
        ),
        (
            "git -C forward-slash drive path chained with && true",
            "git -C C:/demo/feature commit -m x && true",
            vec![main.as_path(), feature.as_path()],
        ),
        (
            "git -C single-quoted backslash drive path chained",
            "git -C 'C:\\demo\\feature' commit -m x && true",
            vec![main.as_path(), feature.as_path()],
        ),
        (
            "mixed unix /c and Windows C:/ cd steps",
            "cd /c/demo/main && cd C:/demo/feature && git commit -m x",
            vec![main.as_path(), feature.as_path()],
        ),
        (
            "mixed unix /c and Windows C:/ git -C flags",
            "git -C /c/demo/main -C C:/demo/feature commit -m x && true",
            vec![main.as_path(), feature.as_path()],
        ),
        (
            "bare drive root C:/ then relative git -C",
            "cd C:/ && git -C demo/feature commit -m x",
            vec![feature.as_path()],
        ),
        (
            "non-existent Windows drive path terminates cleanly",
            "cd C:/missing/sub && git commit -m x",
            vec![main.as_path()],
        ),
        (
            "git --git-dir with Windows backslash path",
            "git --git-dir='C:\\demo\\feature\\.git' commit -m x",
            vec![main.as_path(), feature.as_path()],
        ),
    ];

    for (case, command, expected) in pass_cases {
        let run = run_gate_with_env(&gate, &main, &home, &command_payload(&main, command), &env);
        let stderr = String::from_utf8_lossy(&run.output.stderr);
        assert_eq!(run.output.status.code(), Some(0), "{case}: stderr={stderr}");
        assert_eq!(
            run.audit_dirs, *expected,
            "{case}: wrong audit roots for {command:?}; stderr={stderr}"
        );
    }

    // With a finding in `feature`, commits targeting it through Windows drive
    // paths must block with exit 2.
    std::fs::write(feature.join(STUB_FAIL_MARKER), "").unwrap();
    for command in [
        "cd C:/demo/feature && git commit -m x",
        "cd 'C:\\demo\\feature' && git commit -m x",
        "git -C C:/demo/feature commit -m x && true",
    ] {
        let run = run_gate_with_env(&gate, &main, &home, &command_payload(&main, command), &env);
        assert_eq!(
            run.output.status.code(),
            Some(2),
            "{command}: must block; stderr={}",
            String::from_utf8_lossy(&run.output.stderr)
        );
    }
}

/// On POSIX systems, a path such as `C:/feature` is relative. The gate must
/// keep it relative to the current directory instead of treating `C:` as an
/// absolute Windows drive prefix.
#[test]
fn gate_keeps_drive_like_paths_relative_on_posix() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    let rel_feature = repo.join("C:/feature");
    init_repo(&rel_feature);
    let nested_feature = repo.join("sub/C:/feature");
    init_repo(&nested_feature);
    let home = root.join("home");

    let cases: &[(&str, &str, Vec<&Path>)] = &[
        (
            "cd C:/feature stays relative",
            "cd C:/feature && git commit -m x",
            vec![repo.as_path(), rel_feature.as_path()],
        ),
        (
            "cd ./C:/feature stays relative",
            "cd ./C:/feature && git commit -m x",
            vec![rel_feature.as_path()],
        ),
        (
            "git -C C:/feature stays relative",
            "git -C C:/feature commit -m x",
            vec![rel_feature.as_path()],
        ),
        (
            "git -C C:/feature && true stays relative",
            "git -C C:/feature commit -m x && true",
            vec![repo.as_path(), rel_feature.as_path()],
        ),
        (
            "git -C sub -C C:/feature keeps sub prefix",
            "git -C sub -C C:/feature commit -m x && true",
            vec![repo.as_path(), nested_feature.as_path()],
        ),
        (
            "cd sub && cd C:/feature keeps sub prefix",
            "cd sub && cd C:/feature && git commit -m x",
            vec![repo.as_path(), nested_feature.as_path()],
        ),
    ];

    for msystem in ["", "MINGW64"] {
        for (case, command, expected) in cases {
            let run = run_gate_with_env(
                &gate,
                &repo,
                &home,
                &command_payload(&repo, command),
                &[("MSYSTEM", msystem)],
            );
            let stderr = String::from_utf8_lossy(&run.output.stderr);
            assert_eq!(
                run.output.status.code(),
                Some(0),
                "{case} (MSYSTEM={msystem}): stderr={stderr}"
            );
            assert_eq!(
                run.audit_dirs, *expected,
                "{case} (MSYSTEM={msystem}): wrong audit roots for {command:?}; stderr={stderr}"
            );
        }
    }
}

#[path = "setup_hooks_grok_tests.rs"]
mod grok;

/// A repository with a gate, where `a.txt` has other content in the index than
/// in the work tree.
fn repo_with_a_stale_index() -> (TempDir, PathBuf, PathBuf) {
    let (tmp, root) = spaced_root();
    let repo = root.join("repo");
    init_repo(&repo);
    let gate = install_gate(&repo, ".claude");
    std::fs::write(repo.join("a.txt"), "staged\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    std::fs::write(repo.join("a.txt"), "corrected\n").unwrap();
    (tmp, repo, gate)
}

/// `git commit` records the index, so the gate audits the index when it
/// differs from the work tree. A form that takes content from the work tree
/// keeps the audit of the work tree. A push, a program that the gate does not
/// know, and a change of the index in a loop or in the message add the audit of
/// the work tree.
#[test]
fn gate_audits_the_index_when_it_differs_from_the_work_tree() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, repo, gate) = repo_with_a_stale_index();
    let message = "\"$(cat <<'EOF'\nfix: don't add `x` (git add -A)\n\nBody\nEOF\n)\"";
    let index = ["index"].as_slice();
    let tree = ["tree"].as_slice();
    let both = ["tree", "index"].as_slice();
    let cases: Vec<(String, &[&str])> = vec![
        ("git commit -m x".to_owned(), index),
        (format!("git commit -m {message} 2>&1 | tail -3"), index),
        (
            "git status && git commit --amend -m \"add a\"".to_owned(),
            index,
        ),
        ("git -c user.name='A B' commit -sm x>log".to_owned(), index),
        ("git commit -F - <<'EOF'\ngit add\nEOF".to_owned(), index),
        ("git commit -m x --".to_owned(), index),
        (
            "git diff-index --cached --quiet HEAD -- || git commit -m x".to_owned(),
            index,
        ),
        ("git commit -a -m x".to_owned(), tree),
        ("git commit --all -m x".to_owned(), tree),
        ("git commit -sam x".to_owned(), tree),
        ("git commit -m\"$(date)\" -a".to_owned(), tree),
        ("git commit -m x a.txt".to_owned(), tree),
        ("git commit -m x -- a.txt".to_owned(), tree),
        ("git commit &>log -am x".to_owned(), tree),
        ("git commit -m \"123\">log -a".to_owned(), tree),
        ("git commit -m \"x\"$ARGS".to_owned(), tree),
        ("git commit $ARGS -m x".to_owned(), tree),
        (format!("git add -A && git commit -m {message}"), tree),
        ("git commit -m \"$(git add -A; echo x)\"".to_owned(), tree),
        ("GIT_INDEX_FILE=i git commit -m x".to_owned(), tree),
        ("sh -c 'git add -A && git commit -m x'".to_owned(), tree),
        ("git push".to_owned(), tree),
        ("git commit -m x && git push".to_owned(), both),
        ("npm test && git commit -m x".to_owned(), both),
        (
            "until git commit -m x; do git add -A; done".to_owned(),
            both,
        ),
        (
            "git commit -F - <<EOF\n$(git add -A)x\nEOF".to_owned(),
            both,
        ),
        (
            "git commit -m x && sh -c 'git commit -am y'".to_owned(),
            both,
        ),
    ];
    let run = |command: &str, env: &[(&str, &str)]| {
        run_gate_with_env(
            &gate,
            &repo,
            &repo.join("home"),
            &command_payload(&repo, command),
            env,
        )
    };
    for (command, expected) in &cases {
        let result = run(command, &[]);
        assert_eq!(&result.audit_views, expected, "{command:?}");
        assert_eq!(result.output.status.code(), Some(0), "{command:?}");
    }

    let old = run("git commit -m x", &[("FALLOW_STUB_VERSION", "3.42.0")]);
    assert_eq!(old.audit_views, ["tree"], "a fallow without --staged");
    assert!(
        String::from_utf8_lossy(&old.output.stderr).contains("cannot audit the staged content")
    );

    git(&repo, &["add", "a.txt"]);
    let same = run("git commit -m x", &[]);
    assert_eq!(same.audit_views, ["tree"], "the index equals the work tree");
}

/// The finding of a staged audit can be absent from the file on disk, so the
/// block message tells the reader to stage the correction.
#[test]
fn gate_block_message_names_the_staged_content() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, repo, gate) = repo_with_a_stale_index();
    std::fs::write(repo.join(STUB_FAIL_MARKER), "").unwrap();
    for (command, output, named) in [
        ("git commit -m x", "", true),
        ("git commit -m x", "json", true),
        ("git commit -a -m x", "", false),
    ] {
        let run = run_gate_with_env(
            &gate,
            &repo,
            &repo.join("home"),
            &command_payload(&repo, command),
            &[("FALLOW_GATE_OUTPUT", output)],
        );
        let stderr = String::from_utf8_lossy(&run.output.stderr);
        assert_eq!(run.output.status.code(), Some(2), "{command}: {stderr}");
        assert_eq!(
            stderr.contains("Run git add for each corrected file"),
            named,
            "{command}: {stderr}"
        );
    }
}

/// `gate_index_differs` and the other `gate_git` calls disable
/// `core.fsmonitor`, so a repository-configured fsmonitor program never runs
/// during a gate check.
#[test]
fn gate_does_not_run_repository_core_fsmonitor() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, repo, gate) = repo_with_a_stale_index();
    let marker = repo.parent().unwrap().join("fsmonitor-ran");
    let monitor = repo.join("fsmonitor.sh");
    write_stub_executable(
        &monitor,
        "#!/bin/sh\necho ran >> \"$FALLOW_TEST_FSMONITOR_MARKER\"\nexit 1\n",
    );
    git(&repo, &["config", "core.fsmonitor", "./fsmonitor.sh"]);

    let run = run_gate_with_env(
        &gate,
        &repo,
        &repo.join("home"),
        &command_payload(&repo, "git commit -m x"),
        &[("FALLOW_TEST_FSMONITOR_MARKER", marker.to_str().unwrap())],
    );
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(0), "{stderr}");
    assert!(
        !marker.exists(),
        "core.fsmonitor must not execute during gate_git calls"
    );
    assert_eq!(run.audit_views, ["index"]);
}

struct FilterCase {
    label: &'static str,
    attr_rel: &'static str,
    attr_body: &'static str,
    configs: &'static [(&'static str, &'static str)],
    extra_env: &'static [(&'static str, &'static str)],
}

const FILTER_CASES: &[FilterCase] = &[
    FilterCase {
        label: "filter-clean",
        attr_rel: ".gitattributes",
        attr_body: "*.txt filter=evil\n",
        configs: &[
            (
                "filter.evil.clean",
                "sh -c 'echo clean >> \"$FALLOW_TEST_MARKER\"'; cat",
            ),
            ("filter.evil.required", "true"),
        ],
        extra_env: &[("GIT_CONFIG", "/dev/null")],
    },
    FilterCase {
        label: "filter-process",
        attr_rel: ".gitattributes",
        attr_body: "*.txt filter=evil\n",
        configs: &[(
            "filter.evil.process",
            "sh -c 'echo process >> \"$FALLOW_TEST_MARKER\"'",
        )],
        extra_env: &[],
    },
    FilterCase {
        label: "filter-equals-in-name",
        attr_rel: ".gitattributes",
        attr_body: "*.txt filter=a=b\n",
        configs: &[(
            "filter.a=b.clean",
            "sh -c 'echo eq >> \"$FALLOW_TEST_MARKER\"'; cat",
        )],
        extra_env: &[],
    },
    FilterCase {
        label: "info-attributes-filter",
        attr_rel: ".git/info/attributes",
        attr_body: "*.txt filter=info\n",
        configs: &[(
            "filter.info.clean",
            "sh -c 'echo info >> \"$FALLOW_TEST_MARKER\"'; cat",
        )],
        extra_env: &[],
    },
    FilterCase {
        label: "core-attributes-file-filter",
        attr_rel: "custom-attrs",
        attr_body: "*.txt filter=af\n",
        configs: &[
            ("core.attributesFile", "custom-attrs"),
            (
                "filter.af.clean",
                "sh -c 'echo af >> \"$FALLOW_TEST_MARKER\"'; cat",
            ),
        ],
        extra_env: &[],
    },
    // Guard for external diff drivers, textconv, and pagers: without
    // --no-ext-diff, diff.external with diff.trustExitCode=true runs on
    // git diff --quiet.
    FilterCase {
        label: "diff-drivers-and-pager-guard",
        attr_rel: ".gitattributes",
        attr_body: "*.txt diff=evil\n",
        configs: &[
            (
                "diff.evil.textconv",
                "sh -c 'echo tc >> \"$FALLOW_TEST_MARKER\"'; echo same",
            ),
            (
                "diff.evil.command",
                "sh -c 'echo cmd >> \"$FALLOW_TEST_MARKER\"'",
            ),
            ("diff.evil.trustExitCode", "true"),
            ("diff.trustExitCode", "true"),
            (
                "diff.external",
                "sh -c 'echo ext >> \"$FALLOW_TEST_MARKER\"'",
            ),
            (
                "core.pager",
                "sh -c 'echo pager >> \"$FALLOW_TEST_MARKER\"'; cat",
            ),
            ("pager.diff", "true"),
        ],
        extra_env: &[],
    },
];

/// `gate_index_differs` and `gate_git` must not execute repository-configured
/// clean/process filters, diff drivers, pagers, or promisor lazy fetches even
/// when referenced from `.gitattributes`, `.git/info/attributes`, or
/// `core.attributesFile`, or when `GIT_CONFIG` is set.
#[test]
fn gate_does_not_run_repository_git_filters_or_diff_drivers() {
    if skip_without_tools() {
        return;
    }
    let shell = if Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "bash"
    };

    for case in FILTER_CASES {
        let (_tmp, repo, gate) = repo_with_a_stale_index();
        let marker = repo
            .parent()
            .unwrap()
            .join(format!("marker-{}", case.label));
        let attr_path = repo.join(case.attr_rel);
        if let Some(parent) = attr_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&attr_path, case.attr_body).unwrap();
        for (key, value) in case.configs {
            let val = if *key == "core.attributesFile" {
                attr_path.to_string_lossy().into_owned()
            } else {
                (*value).to_owned()
            };
            git(&repo, &["config", key, &val]);
        }
        let mut env = vec![("FALLOW_TEST_MARKER", marker.to_str().unwrap())];
        env.extend_from_slice(case.extra_env);
        let run = run_gate_with_shell(
            shell,
            &gate,
            &repo,
            &repo.join("home"),
            &command_payload(&repo, "git commit -m x"),
            &env,
        );
        let stderr = String::from_utf8_lossy(&run.output.stderr);
        assert_eq!(
            run.output.status.code(),
            Some(0),
            "{}: {stderr}",
            case.label
        );
        assert!(
            !marker.exists(),
            "{}: repository git hook/filter must not execute (content: {:?})",
            case.label,
            std::fs::read_to_string(&marker).ok()
        );
        assert_eq!(
            run.audit_views,
            ["index"],
            "{}: wrong audit view",
            case.label
        );
    }
}

/// A repository with a missing staged blob and a promisor remote must not
/// trigger a lazy fetch (`core.sshCommand` or `ext::` helper) during gate git
/// commands.
#[test]
fn gate_does_not_run_promisor_lazy_fetch() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, repo, gate) = repo_with_a_stale_index();
    let marker = repo.parent().unwrap().join("marker-promisor");
    let blob_out = Command::new("git")
        .args(["-C", repo.to_str().unwrap(), "rev-parse", ":a.txt"])
        .output()
        .expect("git rev-parse :a.txt");
    assert!(blob_out.status.success());
    let oid = String::from_utf8_lossy(&blob_out.stdout).trim().to_owned();
    let obj_path = repo
        .join(".git")
        .join("objects")
        .join(&oid[..2])
        .join(&oid[2..]);
    std::fs::remove_file(&obj_path).expect("remove loose staged blob");

    git(&repo, &["config", "core.repositoryformatversion", "1"]);
    git(&repo, &["config", "extensions.partialClone", "origin"]);
    git(&repo, &["config", "remote.origin.promisor", "true"]);
    git(&repo, &["config", "remote.origin.url", "ssh://h/x"]);
    git(
        &repo,
        &[
            "config",
            "core.sshCommand",
            "sh -c 'echo ssh >> \"$FALLOW_TEST_MARKER\"'; false",
        ],
    );

    let run = run_gate_with_env(
        &gate,
        &repo,
        &repo.join("home"),
        &command_payload(&repo, "git commit -m x"),
        &[("FALLOW_TEST_MARKER", marker.to_str().unwrap())],
    );
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.output.status.code(), Some(0), "{stderr}");
    assert!(
        !marker.exists(),
        "promisor lazy fetch must not execute core.sshCommand (content: {:?})",
        std::fs::read_to_string(&marker).ok()
    );
}

fn git_commit(dir: &Path, message: &str) {
    git(
        dir,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
}

/// Refreshing a stat-dirty but unchanged file during `gate_index_differs` must
/// not fire `post-index-change` hooks from `.git/hooks`, `core.hooksPath`, or
/// Git 2.54+ config-defined `hook.<name>.command` entries, while keeping the
/// work-tree (`tree`) audit view.
#[test]
fn gate_does_not_run_post_index_change_hooks() {
    if skip_without_tools() {
        return;
    }
    let shell = if Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "bash"
    };
    for mode in ["dotgit-hooks", "core-hooksPath", "config-hook"] {
        let (_tmp, root) = spaced_root();
        let repo = root.join("repo");
        init_repo(&repo);
        let gate = install_gate(&repo, ".claude");
        let marker = root.join(format!("marker-{mode}"));
        std::fs::write(repo.join("a.txt"), "hello\n").unwrap();
        git(&repo, &["add", "a.txt"]);
        git_commit(&repo, "add a");

        match mode {
            "dotgit-hooks" => {
                let hook = repo.join(".git").join("hooks").join("post-index-change");
                write_stub_executable(&hook, "#!/bin/sh\necho hook >> \"$FALLOW_TEST_MARKER\"\n");
            }
            "core-hooksPath" => {
                let dir = repo.join("custom-hooks");
                std::fs::create_dir_all(&dir).unwrap();
                let hook = dir.join("post-index-change");
                write_stub_executable(&hook, "#!/bin/sh\necho path >> \"$FALLOW_TEST_MARKER\"\n");
                git(&repo, &["config", "core.hooksPath", dir.to_str().unwrap()]);
            }
            "config-hook" => {
                git(&repo, &["config", "hook.evil.event", "post-index-change"]);
                git(
                    &repo,
                    &[
                        "config",
                        "hook.evil.command",
                        "sh -c 'echo cfg >> \"$FALLOW_TEST_MARKER\"'",
                    ],
                );
            }
            _ => unreachable!(),
        }

        // Dirty mtime without changing content so git diff refreshes the index.
        let status = Command::new("touch")
            .args(["-t", "202001010000", repo.join("a.txt").to_str().unwrap()])
            .status()
            .expect("touch a.txt");
        assert!(status.success());

        let run = run_gate_with_shell(
            shell,
            &gate,
            &repo,
            &repo.join("home"),
            &command_payload(&repo, "git commit -m x"),
            &[("FALLOW_TEST_MARKER", marker.to_str().unwrap())],
        );
        let stderr = String::from_utf8_lossy(&run.output.stderr);
        assert_eq!(run.output.status.code(), Some(0), "{mode}: {stderr}");
        assert!(
            !marker.exists(),
            "{mode}: post-index-change hook must not execute (content: {:?})",
            std::fs::read_to_string(&marker).ok()
        );
        assert_eq!(run.audit_views, ["tree"], "{mode}: wrong audit view");
    }
}

/// Disabling filters in `gate_index_differs` preserves staged vs work-tree
/// detection for CRLF / `core.autocrlf`, `.gitattributes` `eol=crlf`,
/// staged renames, and `diff.relative=true`.
#[test]
fn gate_index_differs_preserves_crlf_rename_and_relative_semantics() {
    if skip_without_tools() {
        return;
    }
    let shell = if Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "bash"
    };

    // 1. core.autocrlf=true: touched unchanged CRLF file stays on tree view;
    //    modified CRLF file switches to index view.
    let (_tmp1, root1) = spaced_root();
    let repo1 = root1.join("repo");
    init_repo(&repo1);
    let gate1 = install_gate(&repo1, ".claude");
    git(&repo1, &["config", "core.autocrlf", "true"]);
    std::fs::write(repo1.join("crlf.txt"), b"hello\r\nworld\r\n").unwrap();
    git(&repo1, &["add", "crlf.txt"]);
    git_commit(&repo1, "add crlf");
    // Rewrite identical CRLF bytes to dirty mtime without changing content.
    std::fs::write(repo1.join("crlf.txt"), b"hello\r\nworld\r\n").unwrap();
    let clean_crlf = run_gate_with_shell(
        shell,
        &gate1,
        &repo1,
        &repo1.join("home"),
        &command_payload(&repo1, "git commit -m x"),
        &[],
    );
    assert_eq!(clean_crlf.output.status.code(), Some(0));
    assert_eq!(clean_crlf.audit_views, ["tree"], "unchanged CRLF");

    std::fs::write(repo1.join("crlf.txt"), b"hello\r\nchanged\r\n").unwrap();
    let dirty_crlf = run_gate_with_shell(
        shell,
        &gate1,
        &repo1,
        &repo1.join("home"),
        &command_payload(&repo1, "git commit -m x"),
        &[],
    );
    assert_eq!(dirty_crlf.output.status.code(), Some(0));
    assert_eq!(dirty_crlf.audit_views, ["index"], "modified CRLF");

    // 2. Staged rename stays on tree view until the renamed work-tree file is edited.
    let (_tmp2, root2) = spaced_root();
    let repo2 = root2.join("repo");
    init_repo(&repo2);
    let gate2 = install_gate(&repo2, ".claude");
    std::fs::write(repo2.join("a.txt"), "same\n").unwrap();
    git(&repo2, &["add", "a.txt"]);
    git_commit(&repo2, "add a");
    git(&repo2, &["mv", "a.txt", "b.txt"]);
    let clean_rename = run_gate_with_shell(
        shell,
        &gate2,
        &repo2,
        &repo2.join("home"),
        &command_payload(&repo2, "git commit -m x"),
        &[],
    );
    assert_eq!(clean_rename.output.status.code(), Some(0));
    assert_eq!(clean_rename.audit_views, ["tree"], "staged rename clean");

    std::fs::write(repo2.join("b.txt"), "edited\n").unwrap();
    let dirty_rename = run_gate_with_shell(
        shell,
        &gate2,
        &repo2,
        &repo2.join("home"),
        &command_payload(&repo2, "git commit -m x"),
        &[],
    );
    assert_eq!(dirty_rename.output.status.code(), Some(0));
    assert_eq!(dirty_rename.audit_views, ["index"], "staged rename dirty");

    // 3. diff.relative=true from a subdirectory still detects an unstaged edit
    //    outside that subdirectory.
    let (_tmp3, root3) = spaced_root();
    let repo3 = root3.join("repo");
    init_repo(&repo3);
    let sub = repo3.join("packages").join("app");
    std::fs::create_dir_all(&sub).unwrap();
    let gate3 = install_gate(&sub, ".claude");
    std::fs::write(repo3.join("root.txt"), "initial\n").unwrap();
    std::fs::write(sub.join("app.txt"), "app\n").unwrap();
    git(&repo3, &["add", "root.txt", "packages/app/app.txt"]);
    git_commit(&repo3, "init sub");
    git(&repo3, &["config", "diff.relative", "true"]);
    std::fs::write(repo3.join("root.txt"), "staged\n").unwrap();
    git(&repo3, &["add", "root.txt"]);
    std::fs::write(repo3.join("root.txt"), "unstaged\n").unwrap();
    let rel_run = run_gate_with_shell(
        shell,
        &gate3,
        &sub,
        &repo3.join("home"),
        &command_payload(&sub, "git commit -m x"),
        &[],
    );
    assert_eq!(rel_run.output.status.code(), Some(0));
    assert_eq!(
        rel_run.audit_views,
        ["index"],
        "diff.relative=true must not hide edits outside subdirectory"
    );
}

/// Long CRLF commit messages over `GATE_TRACK_LIMIT` must finish promptly
/// without quadratic CR parameter substitution and fall back to the work-tree
/// audit view, while a CRLF message whose stripped length still fits within
/// `GATE_TRACK_LIMIT` keeps the staged (`index`) view. Bash 5 on Linux handles
/// CR replacement linearly, so macOS `/bin/bash` (bash 3.2) is what exercises
/// the timeout regression.
#[test]
fn gate_handles_long_crlf_commit_message_without_hanging() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, repo, gate) = repo_with_a_stale_index();
    let shell = if Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "bash"
    };
    let body = (0..1500)
        .map(|i| format!("line {i}: detail text"))
        .collect::<Vec<_>>()
        .join("\r\n");
    // Raw length exceeds 8192 bytes, while the CR-stripped length stays below
    // 8192 bytes, so view classification must still audit the staged index.
    let boundary_body = (0..360)
        .map(|i| format!("line {i:03}: detail text"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let boundary_cmd = format!("git commit -m \"{boundary_body}\"");
    assert!(boundary_cmd.len() > 8192);
    assert!(boundary_cmd.replace('\r', "").len() <= 8192);
    let cases = [
        (
            "heredoc",
            format!("git commit -m \"$(cat <<'EOF'\r\n{body}\r\nEOF\r\n)\""),
            "tree",
        ),
        ("double-quoted", format!("git commit -m \"{body}\""), "tree"),
        ("crlf-boundary", boundary_cmd, "index"),
        (
            "short-crlf",
            "git commit -m \"line 1\r\nline 2\"".to_owned(),
            "index",
        ),
    ];

    for (label, command, expected_view) in cases {
        let run = run_gate_in_shell(
            ShellSpec {
                program: shell,
                timeout: Some(std::time::Duration::from_secs(10)),
            },
            &gate,
            &repo,
            &repo.join("home"),
            &command_payload(&repo, &command),
            &[],
        );
        let stderr = String::from_utf8_lossy(&run.output.stderr);
        assert_eq!(run.output.status.code(), Some(0), "{label}: {stderr}");
        assert_eq!(
            run.audit_views,
            [expected_view],
            "{label}: wrong audit view"
        );
    }
}
