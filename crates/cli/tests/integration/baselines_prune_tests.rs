//! `fallow baselines prune` (issue #3281).
//!
//! A fixed finding leaves its entry in a committed baseline, and a whole-project
//! `--fail-on-stale-baseline` run then fails. Prune removes exactly the entries
//! that match no current finding, so the stale gate passes and the baseline
//! still hides the same findings.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fmt::Write as _;
use std::path::Path;

use crate::common::{CommandOutput, parse_json, run_fallow_raw};
use serde_json::Value;
use tempfile::TempDir;

const CONFIG: &str = r#"{
  "audit": {
    "deadCodeBaseline": "baselines/dead-code.json",
    "healthBaseline": "baselines/health.json",
    "dupesBaseline": "baselines/dupes.json"
  }
}
"#;

/// A function long enough to form a clone group with a copy of itself.
fn clone_source(name: &str, constant: u32) -> String {
    format!(
        "export function {name}(items: number[], factor: number): number[] {{
  const out: number[] = [];
  for (const item of items) {{
    if (item > {constant}) {{
      out.push(item * factor + {constant});
    }} else if (item < -{constant}) {{
      out.push(item - factor * {constant});
    }} else {{
      out.push(item);
    }}
  }}
  const total = out.reduce((a, b) => a + b, 0);
  if (total > {constant} * 100) {{
    console.log(\"big total {constant}\", total);
  }}
  const sorted = [...out].sort((a, b) => a - b);
  const mid = sorted[Math.floor(sorted.length / 2)];
  console.log(\"median {constant}\", mid);
  return out.map((v) => v + mid - {constant});
}}
"
    )
}

/// A function above the default cyclomatic threshold.
fn complex_source(name: &str) -> String {
    let mut branches = String::new();
    for value in 0..30 {
        writeln!(branches, "  if (input === {value}) return {value};").unwrap();
    }
    format!("export function {name}(input: number): number {{\n{branches}  return -1;\n}}\n")
}

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Two unused files, two clone pairs and two complex functions, all reached
/// from the entry point except the unused files.
fn project() -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"prune-fx","version":"1.0.0","private":true,"main":"src/index.ts"}"#,
    );
    write(root, ".fallowrc.json", CONFIG);
    write(
        root,
        "src/index.ts",
        "import { a1 } from './a';\nimport { a2 } from './b';\nimport { c1 } from './c';\n\
         import { c2 } from './d';\nimport { first, second } from './complex';\n\
         console.log(a1, a2, c1, c2, first, second);\n",
    );
    write(root, "src/a.ts", &clone_source("a1", 7));
    write(root, "src/b.ts", &clone_source("a2", 7));
    write(root, "src/c.ts", &clone_source("c1", 13));
    write(root, "src/d.ts", &clone_source("c2", 13));
    write(
        root,
        "src/complex.ts",
        &format!("{}{}", complex_source("first"), complex_source("second")),
    );
    write(root, "src/old.ts", "export const old = 1;\n");
    write(root, "src/dead.ts", "export const dead = 2;\n");
    dir
}

fn root_arg(dir: &TempDir) -> &str {
    dir.path().to_str().expect("temp path is UTF-8")
}

fn save_all(dir: &TempDir) {
    for kind in ["dead-code", "health", "dupes"] {
        let path = dir.path().join(format!("baselines/{kind}.json"));
        let output = run_fallow_raw(&[
            kind,
            "--root",
            root_arg(dir),
            "--quiet",
            "--no-cache",
            "--save-baseline",
            path.to_str().unwrap(),
        ]);
        assert!(
            path.is_file(),
            "{kind} saved no baseline: {}",
            output.stderr
        );
    }
}

fn prune(dir: &TempDir, extra: &[&str]) -> (CommandOutput, Value) {
    let mut args = vec![
        "baselines",
        "prune",
        "--root",
        root_arg(dir),
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    let json = parse_json(&output);
    (output, json)
}

fn file_status<'a>(json: &'a Value, kind: &str) -> &'a Value {
    json["files"]
        .as_array()
        .expect("files array")
        .iter()
        .find(|file| file["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} file in {json}"))
}

fn stale_gate(dir: &TempDir, kind: &str) -> CommandOutput {
    let path = dir.path().join(format!("baselines/{kind}.json"));
    run_fallow_raw(&[
        kind,
        "--root",
        root_arg(dir),
        "--quiet",
        "--no-cache",
        "--baseline",
        path.to_str().unwrap(),
        "--fail-on-stale-baseline",
    ])
}

/// Fix one finding of each kind: delete an unused file, one copy of a clone
/// pair, and one complex function.
fn fix_one_of_each(dir: &TempDir) {
    let root = dir.path();
    std::fs::remove_file(root.join("src/dead.ts")).unwrap();
    write(root, "src/d.ts", "export const c2 = 2;\n");
    write(
        root,
        "src/complex.ts",
        &format!("{}export const second = 2;\n", complex_source("first")),
    );
}

#[test]
fn prune_removes_fixed_entries_so_the_stale_gate_passes() {
    let dir = project();
    save_all(&dir);
    fix_one_of_each(&dir);
    for kind in ["dead-code", "health", "dupes"] {
        assert_eq!(
            stale_gate(&dir, kind).code,
            1,
            "{kind}: the fix leaves a stale entry"
        );
    }

    let (output, json) = prune(&dir, &[]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    for kind in ["dead-code", "health", "dupes"] {
        let file = file_status(&json, kind);
        assert_eq!(file["status"], "pruned", "{json}");
        assert!(
            file["entries_after"].as_u64() < file["entries_before"].as_u64(),
            "{file}"
        );
    }
    assert_eq!(json["actions"][0]["type"], "stage-baselines");

    for kind in ["dead-code", "health", "dupes"] {
        let gate = stale_gate(&dir, kind);
        assert_eq!(gate.code, 0, "{kind}: {}", gate.stderr);
    }
}

/// A dupes baseline names the duplication analysis, so prune runs it also when
/// `duplicates.enabled` is `false` in the config.
#[test]
fn prune_runs_duplication_for_a_dupes_baseline_when_the_config_disables_it() {
    let dir = project();
    save_all(&dir);
    write(
        dir.path(),
        ".fallowrc.json",
        r#"{
  "duplicates": { "enabled": false },
  "audit": { "dupesBaseline": "baselines/dupes.json" }
}
"#,
    );
    let (output, json) = prune(&dir, &["--check"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert_eq!(file_status(&json, "dupes")["status"], "unchanged", "{json}");
}

#[test]
fn check_reports_prunable_entries_and_writes_nothing() {
    let dir = project();
    save_all(&dir);
    fix_one_of_each(&dir);
    let before = std::fs::read(dir.path().join("baselines/dead-code.json")).unwrap();

    let (output, json) = prune(&dir, &["--check"]);
    assert_eq!(output.code, 1, "{}", output.stderr);
    assert_eq!(file_status(&json, "dead-code")["status"], "would-prune");
    assert_eq!(
        std::fs::read(dir.path().join("baselines/dead-code.json")).unwrap(),
        before
    );
    assert!(
        json["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|action| action["type"] == "prune-baselines"),
        "{json}"
    );
}

#[test]
fn prune_never_adds_a_new_finding() {
    let dir = project();
    save_all(&dir);
    write(dir.path(), "src/new-unused.ts", "export const fresh = 3;\n");
    let (output, json) = prune(&dir, &[]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert_eq!(file_status(&json, "dead-code")["status"], "unchanged");
}

#[test]
fn prune_skips_a_baseline_with_shared_clone_keys() {
    let dir = project();
    save_all(&dir);
    let legacy =
        r#"{"kind":"dupes","normalized_clone_fingerprints":["dup:c77b3abb6f87acd9-r1:2"]}"#;
    write(dir.path(), "baselines/dupes.json", legacy);

    let (output, json) = prune(&dir, &[]);
    assert_eq!(output.code, 2, "{}", output.stderr);
    let dupes = file_status(&json, "dupes");
    assert_eq!(dupes["status"], "refused");
    assert_eq!(dupes["reason_code"], "shared-clone-keys");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("baselines/dupes.json")).unwrap(),
        legacy
    );
    assert!(
        json["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|action| action["type"] == "resave-baseline"
                && action["command"] == "fallow dupes --save-baseline baselines/dupes.json"),
        "{json}"
    );
}

#[test]
fn prune_rejects_a_narrowed_run() {
    let dir = project();
    save_all(&dir);
    let (output, _) = prune(&dir, &["--changed-since", "HEAD"]);
    assert_eq!(output.code, 2, "{}", output.stdout);
    assert!(
        output.stdout.contains("--changed-since"),
        "{}",
        output.stdout
    );
}

#[test]
fn prune_without_a_configured_baseline_exits_2() {
    let dir = project();
    std::fs::remove_file(dir.path().join(".fallowrc.json")).unwrap();
    let (output, _) = prune(&dir, &[]);
    assert_eq!(output.code, 2, "{}", output.stdout);
    assert!(
        output.stdout.contains("baselines.deadCode"),
        "{}",
        output.stdout
    );
}

#[test]
fn a_cli_path_overrides_the_config_and_prunes_one_file() {
    let dir = project();
    save_all(&dir);
    std::fs::remove_file(dir.path().join(".fallowrc.json")).unwrap();
    std::fs::remove_file(dir.path().join("src/dead.ts")).unwrap();
    let path = dir.path().join("baselines/dead-code.json");
    let (output, json) = prune(&dir, &["--dead-code-baseline", path.to_str().unwrap()]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let files = json["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{json}");
    assert_eq!(files[0]["status"], "pruned");
}

#[test]
fn a_missing_file_fails_alone_and_the_others_are_pruned() {
    let dir = project();
    save_all(&dir);
    std::fs::remove_file(dir.path().join("baselines/health.json")).unwrap();
    std::fs::remove_file(dir.path().join("src/dead.ts")).unwrap();

    let (output, json) = prune(&dir, &[]);
    assert_eq!(output.code, 2, "{}", output.stderr);
    assert_eq!(file_status(&json, "health")["status"], "error");
    assert_eq!(file_status(&json, "dead-code")["status"], "pruned");
}

#[test]
fn prune_notices_and_replay_follow_the_baselines_that_exist() {
    let dir = project();
    save_all(&dir);
    fix_one_of_each(&dir);
    for args in [
        &[][..],
        &["--only", "dupes", "--only", "health"],
        &["--dupes-baseline", "baselines/dupes.json"],
    ] {
        let config = if args.contains(&"--dupes-baseline") {
            "{}"
        } else {
            r#"{"baselines":{"duplication":"baselines/dupes.json"}}"#
        };
        write(dir.path(), ".fallowrc.json", config);
        let mut inputs = vec![
            "baselines",
            "prune",
            "--check",
            "--root",
            root_arg(&dir),
            "--format",
            "json",
        ];
        inputs.extend_from_slice(args);
        let control = run_fallow_raw(&inputs);
        assert_eq!(control.code, 1, "{}", control.stdout);
        let expected = parse_json(&control)["actions"][0]["command"]
            .as_str()
            .unwrap()
            .to_owned();
        inputs.push("--no-type-aware");
        let output = run_fallow_raw(&inputs);
        assert_eq!(output.code, 1, "{}", output.stdout);
        assert_eq!(
            output
                .stderr
                .matches("this prune runs only the duplication analysis")
                .count(),
            1,
            "{}",
            output.stderr
        );
        assert_eq!(parse_json(&output)["actions"][0]["command"], expected);
    }
}

#[test]
fn prune_replay_keeps_type_aware_flags_for_readers() {
    let dir = project();
    save_all(&dir);
    fix_one_of_each(&dir);
    for kind in ["dead-code", "health"] {
        let (output, report) = prune(&dir, &["--check", "--only", kind, "--no-type-aware"]);
        assert_eq!(output.code, 1, "{report}");
        let command = report["actions"][0]["command"].as_str().unwrap();
        assert!(command.contains(" --no-type-aware "), "{command}");
    }
}

#[test]
fn only_filters_targets_repeats_flags_and_rejects_conflicting_baseline_flags() {
    let dir = project();
    save_all(&dir);
    fix_one_of_each(&dir);
    let health_before = std::fs::read(dir.path().join("baselines/health.json")).unwrap();

    let (check, check_json) = prune(
        &dir,
        &[
            "--check",
            "--only",
            "dead-code",
            "--dead-code-baseline",
            "baselines/dead-code.json",
        ],
    );
    assert_eq!(check.code, 1, "{}", check.stderr);
    let files = check_json["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{check_json}");
    assert_eq!(files[0]["kind"], "dead-code");
    assert_eq!(files[0]["status"], "would-prune");
    let expected_replay = format!(
        "fallow baselines prune --root {} --only dead-code --dead-code-baseline baselines/dead-code.json",
        fallow_engine::shell_quote::shell_quote(root_arg(&dir))
    );
    assert_eq!(check_json["actions"][0]["command"], expected_replay);

    let human = run_fallow_raw(&[
        "baselines",
        "prune",
        "--root",
        root_arg(&dir),
        "--no-cache",
        "--check",
        "--only",
        "dead-code",
        "--dead-code-baseline",
        "baselines/dead-code.json",
    ]);
    assert_eq!(human.code, 1, "{}", human.stderr);
    assert!(
        human
            .stderr
            .contains(&format!("Run `{expected_replay}` to remove these entries.")),
        "{}",
        human.stderr
    );

    // Leading-hyphen baseline names use `--flag=value` so the replay parses cleanly.
    std::fs::copy(
        dir.path().join("baselines/dead-code.json"),
        dir.path().join("-prod.json"),
    )
    .unwrap();
    let (hyphen, hyphen_json) = prune(
        &dir,
        &[
            "--check",
            "--only",
            "dead-code",
            "--dead-code-baseline=-prod.json",
        ],
    );
    assert_eq!(hyphen.code, 1, "{}", hyphen.stderr);
    assert!(
        hyphen_json["actions"][0]["command"]
            .as_str()
            .unwrap()
            .contains("--dead-code-baseline=-prod.json"),
        "{hyphen_json}"
    );

    let (multi, multi_json) = prune(&dir, &["--only", "dupes", "--only", "dead-code"]);
    assert_eq!(multi.code, 0, "{}", multi.stderr);
    let kinds: Vec<&str> = multi_json["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["dead-code", "dupes"]);
    assert_eq!(
        std::fs::read(dir.path().join("baselines/health.json")).unwrap(),
        health_before,
        "--only must leave unselected baselines untouched"
    );

    let (conflict, _) = prune(
        &dir,
        &[
            "--only",
            "dead-code",
            "--health-baseline",
            "baselines/health.json",
        ],
    );
    assert_eq!(conflict.code, 2, "{}", conflict.stdout);
    assert!(
        conflict.stdout.contains("--health-baseline") && conflict.stdout.contains("--only"),
        "{}",
        conflict.stdout
    );
}

#[test]
fn only_reports_matching_missing_flags_and_misplaced_position() {
    let dir = project();
    std::fs::remove_file(dir.path().join(".fallowrc.json")).unwrap();
    let (missing, _) = prune(&dir, &["--only", "health"]);
    assert_eq!(missing.code, 2, "{}", missing.stdout);
    assert!(
        missing.stdout.contains("baselines.health")
            && missing.stdout.contains("--health-baseline")
            && !missing.stdout.contains("--dead-code-baseline"),
        "{}",
        missing.stdout
    );

    let misplaced = run_fallow_raw(&[
        "--only",
        "health",
        "baselines",
        "prune",
        "--root",
        root_arg(&dir),
    ]);
    assert_eq!(misplaced.code, 2, "{}", misplaced.stderr);
    assert!(
        misplaced.stderr.contains("fallow baselines prune --only"),
        "{}",
        misplaced.stderr
    );
}

fn type_aware_mixed_mode_project() -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro-6160","private":true,"type":"module"}"#,
    );
    write(
        root,
        "tsconfig.json",
        r#"{"compilerOptions":{"target":"ES2022","module":"ESNext","moduleResolution":"bundler","strict":true,"allowImportingTsExtensions":true,"noEmit":true},"include":["src/**/*.ts"]}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"entry":["src/entry.ts"],"typeAware":{"enabled":true},"rules":{"complexity-crap":"off"}}"#,
    );
    write(
        root,
        "src/entry.ts",
        &format!("{}console.log(complex(1));\n", complex_source("complex")),
    );
    write(root, "src/dead.ts", "export const unused = 1;\n");
    dir
}

/// Regression test for issue #6160: adding `baselines.health` in another mode
/// must not change dead-code semantic identity, and `--only dead-code` prunes
/// only the dead-code baseline.
#[test]
fn prune_type_aware_dead_code_identity_ignores_configured_health_baseline() {
    let dir = type_aware_mixed_mode_project();
    let root = dir.path();
    let run_sidecar = |args: &[&str]| {
        let mut full = vec!["--root", root_arg(&dir), "--no-cache", "--quiet"];
        full.extend_from_slice(args);
        let output = crate::common::type_aware_sidecar_command(&full)
            .output()
            .unwrap();
        CommandOutput::from_process(output)
    };

    let save_dead = run_sidecar(&[
        "dead-code",
        "--production",
        "--save-baseline",
        root.join("prod.json").to_str().unwrap(),
    ]);
    assert!(root.join("prod.json").is_file(), "{}", save_dead.stderr);
    let save_health = run_fallow_raw(&[
        "health",
        "--root",
        root_arg(&dir),
        "--complexity",
        "--save-baseline",
        root.join("health.json").to_str().unwrap(),
        "--no-cache",
        "--quiet",
    ]);
    assert!(root.join("health.json").is_file(), "{}", save_health.stderr);
    write(
        root,
        ".fallowrc.json",
        r#"{"entry":["src/entry.ts"],"baselines":{"health":"health.json"},"typeAware":{"enabled":true},"rules":{"complexity-crap":"off"}}"#,
    );

    let without_only = run_sidecar(&[
        "baselines",
        "prune",
        "--check",
        "--production",
        "--dead-code-baseline",
        "prod.json",
        "--format",
        "json",
    ]);
    assert_eq!(without_only.code, 2, "{}", without_only.stderr);
    let without_only_json = parse_json(&without_only);
    assert_eq!(
        file_status(&without_only_json, "dead-code")["status"],
        "unchanged",
        "{without_only_json}"
    );
    let health_outcome = file_status(&without_only_json, "health");
    assert_eq!(health_outcome["status"], "refused", "{without_only_json}");
    assert_eq!(
        health_outcome["reason_code"], "scope-mismatch",
        "{without_only_json}"
    );
    assert!(
        health_outcome["reason"]
            .as_str()
            .unwrap()
            .contains("--only"),
        "{without_only_json}"
    );

    let with_only = run_sidecar(&[
        "baselines",
        "prune",
        "--check",
        "--production",
        "--only",
        "dead-code",
        "--dead-code-baseline",
        "prod.json",
        "--format",
        "json",
    ]);
    assert_eq!(with_only.code, 0, "{}", with_only.stderr);
    let with_only_json = parse_json(&with_only);
    let files = with_only_json["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{with_only_json}");
    assert_eq!(files[0]["kind"], "dead-code");
    assert_eq!(files[0]["status"], "unchanged");
}

/// The pre-commit hook of `fallow hooks install --target git --prune-baselines`,
/// run through a real `git commit`. The hook is a POSIX shell script.
#[cfg(unix)]
mod git_hook {
    use super::{project, root_arg, save_all, write};
    use crate::common::{
        commit_all, fallow_bin, git, git_capture, git_command, run_fallow_raw_with_clean_git,
    };
    use tempfile::TempDir;

    /// A committed project with saved baselines and the pruning pre-commit hook,
    /// on a feature branch off `main`.
    fn project_with_prune_hook() -> TempDir {
        let dir = project();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        save_all(&dir);
        commit_all(dir.path(), "baselines");
        git(dir.path(), &["checkout", "-q", "-b", "feature"]);
        let install = run_fallow_raw_with_clean_git(&[
            "hooks",
            "install",
            "--target",
            "git",
            "--prune-baselines",
            "--root",
            root_arg(&dir),
        ]);
        assert_eq!(install.code, 0, "{}", install.stderr);
        dir
    }

    /// Commit through the installed hook, with this build of fallow on `PATH`.
    fn commit_through_hook(dir: &TempDir, args: &[&str]) -> std::process::Output {
        let bin_dir = fallow_bin().parent().unwrap().to_path_buf();
        let path = std::env::join_paths(
            std::iter::once(bin_dir)
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        git_command(dir.path())
            .env("PATH", path)
            .args(["-c", "commit.gpgsign=false", "commit", "-q", "-m", "change"])
            .args(args)
            .output()
            .unwrap()
    }

    #[test]
    fn the_pre_commit_hook_prunes_and_stages_the_baselines() {
        let dir = project_with_prune_hook();
        std::fs::remove_file(dir.path().join("src/dead.ts")).unwrap();
        git(dir.path(), &["add", "-A"]);

        let commit = commit_through_hook(&dir, &[]);
        assert!(
            commit.status.success(),
            "{}",
            String::from_utf8_lossy(&commit.stderr)
        );
        let changed = git_capture(dir.path(), &["show", "--name-only", "--format=", "HEAD"]);
        assert!(changed.contains("baselines/dead-code.json"), "{changed}");
        assert_eq!(git_capture(dir.path(), &["status", "--porcelain"]), "");
        let committed = git_capture(dir.path(), &["show", "HEAD:baselines/dead-code.json"]);
        assert!(!committed.contains("src/dead.ts"), "{committed}");
    }

    #[test]
    fn the_pre_commit_hook_skips_the_prune_with_unstaged_changes() {
        let dir = project_with_prune_hook();
        std::fs::remove_file(dir.path().join("src/dead.ts")).unwrap();
        git(dir.path(), &["add", "-A"]);
        write(dir.path(), "src/old.ts", "export const old = 10;\n");

        assert_prune_skipped(&dir, &[], "unstaged or untracked changes");
    }

    /// Commit through the hook, and check that the hook skipped the prune and
    /// that the commit carries no baseline change.
    fn assert_prune_skipped(dir: &TempDir, args: &[&str], reason: &str) {
        let commit = commit_through_hook(dir, args);
        let stderr = String::from_utf8_lossy(&commit.stderr);
        assert!(commit.status.success(), "{stderr}");
        assert!(stderr.contains(reason), "{stderr}");
        let changed = git_capture(dir.path(), &["show", "--name-only", "--format=", "HEAD"]);
        assert!(!changed.contains("baselines/"), "{changed}");
    }

    #[test]
    fn the_pre_commit_hook_skips_the_prune_for_a_commit_with_paths() {
        let dir = project_with_prune_hook();
        git(dir.path(), &["rm", "-q", "src/dead.ts"]);

        assert_prune_skipped(&dir, &["--", "src/dead.ts"], "temporary index");
        assert_eq!(git_capture(dir.path(), &["status", "--porcelain"]), "");
    }

    #[test]
    fn the_pre_commit_hook_prunes_on_commit_all() {
        let dir = project_with_prune_hook();
        std::fs::remove_file(dir.path().join("src/dead.ts")).unwrap();

        let commit = commit_through_hook(&dir, &["-a"]);
        assert!(
            commit.status.success(),
            "{}",
            String::from_utf8_lossy(&commit.stderr)
        );
        let changed = git_capture(dir.path(), &["show", "--name-only", "--format=", "HEAD"]);
        assert!(changed.contains("baselines/dead-code.json"), "{changed}");
        assert_eq!(git_capture(dir.path(), &["status", "--porcelain"]), "");
    }
}

fn nested_ifs_source(count: usize) -> String {
    let mut body = String::from("export function work(x: number): number {\n  let s = 0;\n");
    for i in 0..count {
        writeln!(body, "  if (x === {i}) {{ if (x > -1) {{ s += {i}; }} }}").unwrap();
    }
    body.push_str("  return s;\n}\n");
    body
}

fn setup_downgrade_repro_project() -> (TempDir, String) {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro-6157","private":true,"type":"module"}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"entry":["src/work.ts"],"health":{"maxCrap":0},"rules":{"complexity-crap":"off","complexity-cognitive":"error","complexity-cyclomatic":"error"}}"#,
    );
    write(root, "src/work.ts", &nested_ifs_source(9));
    crate::common::git(root, &["init", "-b", "main"]);
    let baseline = root.join("baseline.json");
    let baseline_str = baseline.to_str().unwrap().to_owned();
    let saved = run_fallow_raw(&[
        "health",
        "--complexity",
        "--root",
        root_arg(&dir),
        "--save-baseline",
        &baseline_str,
        "--quiet",
        "--no-cache",
    ]);
    assert!(baseline.is_file(), "{}", saved.stderr);
    crate::common::commit_all(root, "initial high complexity");
    // Refactor down from complexity_high (cognitive 27) to complexity_moderate (cognitive 18).
    write(root, "src/work.ts", &nested_ifs_source(6));
    (dir, baseline_str)
}

fn assert_downgrade_prune_and_tighten(dir: &TempDir, baseline_str: &str) {
    let (check_out, check_json) = prune(dir, &["--health-baseline", baseline_str, "--check"]);
    assert_eq!(check_out.code, 1, "{}", check_out.stderr);
    let file = file_status(&check_json, "health");
    assert_eq!(file["status"], "would-prune", "{check_json}");
    assert_eq!(file["entries_before"], 1);
    assert_eq!(file["entries_after"], 1);
    assert_eq!(file["removed"], serde_json::json!([]));
    assert_eq!(
        file["tightened"],
        serde_json::json!([{
            "key": "src/work.ts",
            "from": "complexity_high",
            "to": "complexity_moderate",
            "count": 1
        }])
    );

    let human_prune = run_fallow_raw(&[
        "baselines",
        "prune",
        "--root",
        root_arg(dir),
        "--health-baseline",
        baseline_str,
        "--no-cache",
    ]);
    assert_eq!(human_prune.code, 0, "{}", human_prune.stderr);
    assert!(
        human_prune.stderr.contains("Tightened 1 entry")
            && human_prune
                .stderr
                .contains("complexity_high -> complexity_moderate"),
        "{}",
        human_prune.stderr
    );

    let (recheck_out, recheck_json) = prune(dir, &["--health-baseline", baseline_str, "--check"]);
    assert_eq!(recheck_out.code, 0, "{}", recheck_out.stderr);
    assert_eq!(file_status(&recheck_json, "health")["status"], "unchanged");
    assert_eq!(
        file_status(&recheck_json, "health")["tightened"],
        serde_json::json!([])
    );
}

/// Regression test for issue #6157: refactoring a baselined complexity finding
/// to a lower severity trips `--fail-on-stale-baseline`, tightens under
/// `baselines prune`, passes `--fail-on-baseline-growth`, and catches a later
/// regression back to the higher severity.
#[test]
fn health_severity_downgrade_trips_stale_gate_tightens_on_prune_and_passes_growth_gate() {
    let (dir, baseline_str) = setup_downgrade_repro_project();
    let run_health = |extra: &[&str]| {
        let mut args = vec![
            "health",
            "--complexity",
            "--root",
            root_arg(&dir),
            "--baseline",
            &baseline_str,
            "--quiet",
            "--no-cache",
        ];
        args.extend_from_slice(extra);
        run_fallow_raw(&args)
    };

    let stale_out = run_health(&["--fail-on-stale-baseline", "--format", "json"]);
    assert_eq!(stale_out.code, 1, "stderr: {}", stale_out.stderr);
    assert!(
        stale_out
            .stderr
            .contains("can be tightened to a lower severity"),
        "{}",
        stale_out.stderr
    );
    let stale_json = parse_json(&stale_out);
    let s = &stale_json["summary"]["baseline_staleness"];
    assert_eq!(s["matched_entries"], 1);
    assert_eq!(s["stale_entries"], 0);
    assert_eq!(s["tightenable_entries"], 1);
    assert_eq!(s["gate_trips"], true);
    assert_eq!(
        stale_json["gate_outcomes"]["stale-baseline"]["status"],
        "fail"
    );

    assert_downgrade_prune_and_tighten(&dir, &baseline_str);

    let clean_stale = run_health(&[
        "--fail-on-stale-baseline",
        "--fail-on-baseline-growth",
        "--baseline-base",
        "HEAD",
        "--format",
        "json",
    ]);
    assert_eq!(clean_stale.code, 0, "stderr: {}", clean_stale.stderr);
    let clean_json = parse_json(&clean_stale);
    assert_eq!(
        clean_json["summary"]["baseline_staleness"]["tightenable_entries"],
        0
    );
    assert_eq!(
        clean_json["summary"]["baseline_staleness"]["gate_trips"],
        false
    );
    assert_eq!(
        clean_json["gate_outcomes"]["baseline-growth"]["status"],
        "pass"
    );

    write(dir.path(), "src/work.ts", &nested_ifs_source(9));
    assert_eq!(
        run_health(&[]).code,
        1,
        "ratchet must catch regression back to high"
    );
}

fn read_json(dir: &TempDir, path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.path().join(path)).unwrap()).unwrap()
}

/// `fallow migrate v4 --write` turns the three baselines into version 4 files.
/// Prune reads them, and a write keeps the version 4 format.
#[test]
fn prune_reads_and_keeps_migrated_v4_baselines() {
    let dir = project();
    for (kind, extra) in [
        ("dead-code", &["--production"][..]),
        ("health", &["--production", "--baseline-mode", "identity"]),
        ("dupes", &["--production"]),
    ] {
        let path = dir.path().join(format!("baselines/{kind}.json"));
        let mut args = vec![kind, "--root", root_arg(&dir), "--quiet", "--no-cache"];
        args.extend_from_slice(extra);
        args.extend(["--save-baseline", path.to_str().unwrap()]);
        run_fallow_raw(&args);
        assert!(path.is_file(), "{kind} saved no baseline");
    }
    let (output, _) = prune(&dir, &["--check", "--production"]);
    assert_eq!(output.code, 0, "{}", output.stdout);

    let migrate = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root_arg(&dir),
        "--quiet",
    ]);
    assert_eq!(migrate.code, 0, "{}", migrate.stderr);
    for (kind, section) in [
        ("dead-code", "dead_code"),
        ("health", "health"),
        ("dupes", "duplication"),
    ] {
        let file = read_json(&dir, &format!("baselines/{kind}.json"));
        assert_eq!(file["version"], 4, "{kind}");
        assert!(file[section]["settings"].is_object(), "{kind}: {file}");
    }
    let (output, json) = prune(&dir, &["--check", "--production"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    for kind in ["dead-code", "health", "dupes"] {
        assert_eq!(file_status(&json, kind)["status"], "unchanged", "{json}");
    }

    let migrated: Vec<Value> = ["dead-code", "health", "dupes"]
        .iter()
        .map(|kind| read_json(&dir, &format!("baselines/{kind}.json")))
        .collect();
    fix_one_of_each(&dir);
    let (output, json) = prune(&dir, &["--production"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    for ((kind, section), before) in [
        ("dead-code", "dead_code"),
        ("health", "health"),
        ("dupes", "duplication"),
    ]
    .into_iter()
    .zip(&migrated)
    {
        assert_eq!(file_status(&json, kind)["status"], "pruned", "{json}");
        let file = read_json(&dir, &format!("baselines/{kind}.json"));
        assert_eq!(file["version"], 4, "{kind}: {file}");
        let keys: Vec<&String> = file.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["version", section], "{kind}");
        assert_eq!(
            file[section]["settings"], before[section]["settings"],
            "{kind}"
        );
        assert_eq!(file[section]["settings"]["production"], true, "{kind}");
        let members = |value: &Value| {
            let mut names: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
            names.sort();
            names
        };
        assert_eq!(members(&file[section]), members(&before[section]), "{kind}");
    }
    let dead = read_json(&dir, "baselines/dead-code.json");
    let files = dead["dead_code"]["unused_files"].to_string();
    assert!(
        !files.contains("dead.ts") && files.contains("old.ts"),
        "{files}"
    );
    let dupes = read_json(&dir, "baselines/dupes.json");
    let keys = dupes["duplication"]["normalized_clone_fingerprints"]
        .as_array()
        .unwrap();
    assert_eq!(keys.len(), 1, "{dupes}");
    assert_eq!(
        keys[0].as_str().unwrap().split(':').nth(1).unwrap().len(),
        16,
        "a pruned file keeps the full clone keys"
    );
    let health = read_json(&dir, "baselines/health.json");
    assert!(health["health"].get("finding_counts").is_none(), "{health}");
    assert!(
        !health["health"]["identity_finding_counts"]
            .to_string()
            .contains("second"),
        "{health}"
    );

    let (output, json) = prune(&dir, &["--check", "--production"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    for kind in ["dead-code", "health", "dupes"] {
        assert_eq!(file_status(&json, kind)["status"], "unchanged", "{json}");
    }
}
