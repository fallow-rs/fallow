#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! The regression flags work only on the commands that own a regression
//! baseline. Every other command rejects them with exit code 2, instead of a
//! run that exits 0 and writes or compares nothing.

use std::path::{Path, PathBuf};

use crate::common::{CommandOutput, parse_json, run_fallow_raw_in_dir};

/// A small project with one source file.
///
/// The returned root has no links, so a test can compare it with a path that
/// the process prints. The macOS temp directory is behind a link.
fn write_project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dunce::canonicalize(dir.path()).unwrap().join("project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name": "regression-scope"}"#).unwrap();
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
    (dir, root)
}

/// Run `fallow <command...> --root <root> <args...> --format json --quiet`
/// from `root`, so a relative save path resolves inside the project.
fn run(root: &Path, command: &[&str], args: &[&str]) -> CommandOutput {
    let root_arg = root.to_string_lossy().into_owned();
    let mut full: Vec<&str> = command.to_vec();
    full.extend(["--root", root_arg.as_str()]);
    full.extend(args);
    full.extend(["--format", "json", "--quiet"]);
    run_fallow_raw_in_dir(root, &full)
}

/// The `message` of the JSON error envelope.
fn error_message(output: &CommandOutput) -> String {
    parse_json(output)["message"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Each regression flag, with the arguments that turn it on.
const REGRESSION_FLAGS: [(&str, &[&str]); 4] = [
    (
        "--save-regression-baseline",
        &["--save-regression-baseline"],
    ),
    (
        "--save-regression-baseline",
        &["--save-regression-baseline", "regression.json"],
    ),
    ("--fail-on-regression", &["--fail-on-regression"]),
    (
        "--regression-baseline",
        &["--regression-baseline", "regression.json"],
    ),
];

#[test]
fn analysis_commands_without_a_regression_baseline_reject_every_regression_flag() {
    let (_dir, root) = write_project();
    for command in [&["duplication"][..], &["health"][..], &["audit"][..]] {
        for (flag, args) in REGRESSION_FLAGS {
            let output = run(&root, command, args);
            assert_eq!(
                output.code, 2,
                "{command:?} {args:?}: stdout: {}\nstderr: {}",
                output.stdout, output.stderr
            );
            let message = error_message(&output);
            assert!(message.contains(flag), "{command:?} {args:?}: {message}");
            assert!(
                message.contains(&format!("`fallow {}`", command[0])),
                "{command:?} {args:?}: {message}"
            );
        }
    }
    assert!(!root.join("regression.json").exists());
    assert!(!root.join(".fallowrc.json").exists());
}

#[test]
fn a_tolerance_that_is_not_finite_is_rejected() {
    let (_dir, root) = write_project();
    for tolerance in ["NaN%", "inf%"] {
        let output = run(
            &root,
            &["dead-code"],
            &["--fail-on-regression", "--tolerance", tolerance],
        );
        assert_eq!(output.code, 2, "{tolerance}: {}", output.stdout);
        let message = error_message(&output);
        assert!(message.contains("finite"), "{tolerance}: {message}");
    }
}

#[test]
fn a_non_default_tolerance_is_rejected_where_no_regression_gate_runs() {
    let (_dir, root) = write_project();
    let output = run(&root, &["duplication"], &["--tolerance", "2"]);
    assert_eq!(output.code, 2, "{}", output.stdout);
    assert!(error_message(&output).contains("--tolerance"));
}

#[test]
fn a_bare_run_without_dead_code_rejects_the_regression_flags() {
    let (_dir, root) = write_project();
    for selection in [
        &["--only-analyses", "duplication"][..],
        &["--only-analyses", "health"][..],
        &["--skip-analyses", "dead-code,architecture"][..],
    ] {
        let mut args = selection.to_vec();
        args.extend(["--save-regression-baseline", "regression.json"]);
        let output = run(&root, &[], &args);
        assert_eq!(output.code, 2, "{selection:?}: {}", output.stdout);
        let message = error_message(&output);
        assert!(
            message.contains("dead-code") && message.contains("--save-regression-baseline"),
            "{selection:?}: {message}"
        );
    }
    assert!(!root.join("regression.json").exists());
}

#[test]
fn commands_with_a_regression_baseline_still_save_it() {
    let (_dir, root) = write_project();
    for (command, file) in [
        (&["dead-code"][..], "dead-code.json"),
        (&["architecture"][..], "architecture.json"),
        (&[][..], "bare.json"),
        (
            &["project", "info", "--entry-weight"][..],
            "entry-weight.json",
        ),
    ] {
        let output = run(&root, command, &["--save-regression-baseline", file]);
        assert_ne!(
            output.code, 2,
            "{command:?}: stdout: {}\nstderr: {}",
            output.stdout, output.stderr
        );
        assert!(root.join(file).exists(), "{command:?}: {}", output.stderr);
    }
}

#[test]
fn a_command_outside_the_analysis_commands_rejects_the_regression_flags() {
    let (_dir, root) = write_project();
    let output = run(&root, &["fix"], &["--dry-run", "--fail-on-regression"]);
    assert_eq!(
        output.code, 2,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let message = error_message(&output);
    assert!(
        message.contains("This command") && message.contains("--fail-on-regression"),
        "{message}"
    );
}

#[test]
fn file_only_commands_recover_their_own_baseline() {
    let (_dir, root) = write_project();
    let file = "regression data.json";
    let path = root.join(file);
    let old = r#"{"schema_version":99,"fallow_version":"9","timestamp":"t"}"#;
    let quoted = if cfg!(windows) {
        r#""regression data.json""#
    } else {
        "'regression data.json'"
    };
    for (command, section) in [
        (&["flags", "--retirement"][..], "flags"),
        (&["project", "info", "--entry-weight"][..], "entry_weight"),
    ] {
        let save = format!(
            "fallow {} --save-regression-baseline {quoted}",
            command.join(" ")
        );
        let check = ["--fail-on-regression", "--regression-baseline", file];
        let missing = run(&root, command, &check);
        assert_eq!(missing.code, 2);
        assert!(
            error_message(&missing).contains(&save),
            "{}",
            missing.stdout
        );
        std::fs::write(&path, old).unwrap();
        for args in [&check[..], &["--save-regression-baseline", file][..]] {
            let rejected = run(&root, command, args);
            assert_eq!(rejected.code, 2);
            let message = error_message(&rejected);
            assert!(
                message.contains(&save) && message.contains("backup"),
                "{message}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        }
        std::fs::rename(&path, root.join(format!("{section}.bak"))).unwrap();
        let saved = run(&root, command, &["--save-regression-baseline", file]);
        assert_eq!(saved.code, 0, "{}", saved.stdout);
        let baseline: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(baseline[section].is_object());
        assert_eq!(run(&root, command, &check).code, 0);
        std::fs::remove_file(&path).unwrap();
    }
}

#[test]
#[cfg(feature = "connect")]
fn recovery_preserves_remote_config_permission_and_a_dash_prefixed_filename() {
    let (_dir, root) = write_project();
    let output = run_fallow_raw_in_dir(
        &root,
        &[
            "dead-code",
            "--allow-remote-extends",
            "--fail-on-regression",
            "--regression-baseline=--quiet",
            "--format",
            "json",
        ],
    );
    assert_eq!(output.code, 2);
    let message = error_message(&output);
    let (_, command) = message.rsplit_once(": fallow ").unwrap();
    assert_eq!(
        command,
        "dead-code --save-regression-baseline=--quiet --allow-remote-extends"
    );
    let args: Vec<_> = command.split_whitespace().collect();
    assert_eq!(run_fallow_raw_in_dir(&root, &args).code, 0);
    let baseline: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("--quiet")).unwrap()).unwrap();
    assert!(baseline["dead_code"].is_object());
}

#[test]
fn entry_weight_gate_without_a_baseline_path_recovers_the_selected_project_and_config() {
    use std::fs;

    use crate::common::{copy_fixture_tree, fixture_path};

    let caller = tempfile::tempdir().unwrap();
    let root = caller.path().join("project");
    copy_fixture_tree(&fixture_path("startup-import-weight"), &root);
    fs::write(root.join("src/extra-entry.ts"), "console.log(42);\n").unwrap();
    fs::write(
        caller.path().join("custom.json"),
        r#"{"entry":["project/src/extra-entry.ts"]}"#,
    )
    .unwrap();
    let output = run_fallow_raw_in_dir(
        caller.path(),
        &[
            "project",
            "info",
            "--entry-weight",
            "--root",
            "project",
            "--config",
            "custom.json",
            "--fail-on-regression",
            "--format",
            "json",
        ],
    );
    assert_eq!(output.code, 2, "stdout: {}", output.stdout);
    let error = parse_json(&output);
    let (_, hint) = error["message"]
        .as_str()
        .unwrap()
        .rsplit_once(": fallow ")
        .expect("recovery command");
    let command = hint.replace("<PATH>", "chosen.json");
    let args: Vec<_> = command.split_whitespace().collect();
    let saved = run_fallow_raw_in_dir(caller.path(), &args);
    assert_eq!(saved.code, 0, "{}", saved.stderr);
    let baseline: serde_json::Value =
        serde_json::from_slice(&fs::read(caller.path().join("chosen.json")).unwrap()).unwrap();
    let paths: Vec<_> = baseline["entry_weight"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["src/extra-entry.ts", "src/index.ts"]);
}

#[test]
fn pathless_save_requires_migration() {
    let (_dir, root) = write_project();
    let save = run(&root, &["dead-code"], &["--save-regression-baseline"]);
    assert_eq!(save.code, 2, "{}", save.stdout);
    assert!(error_message(&save).contains("fallow migrate"));
    assert!(!root.join(".fallowrc.json").exists());
}

#[test]
fn regression_deltas_only_use_counts_the_baseline_can_store() {
    let fixture = crate::common::copy_fixture("unused-component-prop");
    let root = fixture.path();
    let save = run(
        root,
        &["dead-code"],
        &["--save-regression-baseline", "saved.json"],
    );
    assert_eq!(save.code, 0, "{}", save.stdout);
    std::fs::write(root.join("src/orphan.ts"), "export const orphan = 1;").unwrap();
    let check = run_fallow_raw_in_dir(
        root,
        &[
            "dead-code",
            "--fail-on-regression",
            "--regression-baseline",
            "saved.json",
        ],
    );
    assert_eq!(check.code, 1);
    assert!(
        check.stderr.contains("unused_files: +1"),
        "{}",
        check.stderr
    );
    assert!(
        !check.stderr.contains("unused_component_props:"),
        "{}",
        check.stderr
    );

    let file = "zero.json";
    std::fs::write(root.join(file), r#"{"schema_version":3,"fallow_version":"3","timestamp":"t","dead_code":{"unused_component_props":0}}"#).unwrap();
    let check = run_fallow_raw_in_dir(
        root,
        &[
            "dead-code",
            "--fail-on-regression",
            "--regression-baseline",
            file,
        ],
    );
    assert_eq!(check.code, 1);
    assert!(
        check.stderr.contains("unused_component_props: +2"),
        "{}",
        check.stderr
    );
}

#[test]
fn recovery_runs_from_the_original_directory_with_the_selected_project() {
    let (_dir, root) = write_project();
    let caller = root.parent().unwrap();
    let config = "custom.json";
    std::fs::write(caller.join(config), r#"{"typeAware":{"enabled":true}}"#).unwrap();
    for command in [
        &["dead-code", "--no-type-aware"][..],
        &["flags", "--retirement"],
        &["project", "info", "--entry-weight"],
    ] {
        let mut args = command.to_vec();
        args.extend([
            "--root",
            "project",
            "--config",
            config,
            "--regression-baseline",
            "counts.json",
            "--fail-on-regression",
            "--format",
            "json",
            "--quiet",
        ]);
        let error = run_fallow_raw_in_dir(caller, &args);
        assert_eq!(error.code, 2, "{}", error.stdout);
        let message = error_message(&error);
        let (_, hint) = message
            .rsplit_once(": fallow ")
            .expect("a runnable recovery command");
        // These fixture paths contain no shell metacharacters.
        let mut save: Vec<_> = hint.split_whitespace().collect();
        assert!(
            save.contains(&"--root") && save.contains(&"--config"),
            "{hint}"
        );
        if command[0] == "dead-code" {
            assert!(save.contains(&"--no-type-aware"), "{hint}");
        }
        save.extend(["--format", "json", "--quiet"]);
        let saved = run_fallow_raw_in_dir(caller, &save);
        assert_eq!(saved.code, 0, "{}", saved.stdout);
        assert!(caller.join("counts.json").is_file());
        assert!(!root.join("counts.json").exists());
        std::fs::remove_file(caller.join("counts.json")).unwrap();
    }
}

#[test]
fn recovery_saves_the_production_counts() {
    let project = crate::common::copy_fixture("production-mode");
    let root = project.path();
    let counts = |path: &str| {
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join(path)).unwrap()).unwrap();
        saved["dead_code"].clone()
    };
    for (flag, path) in [
        ("--no-production", "all.json"),
        ("--production", "prod.json"),
    ] {
        let saved = run_fallow_raw_in_dir(
            root,
            &["dead-code", flag, "--save-regression-baseline", path],
        );
        assert_ne!(saved.code, 2, "{}", saved.stderr);
    }
    assert_ne!(counts("all.json"), counts("prod.json"));
    let output = run_fallow_raw_in_dir(
        root,
        &[
            "dead-code",
            "--production",
            "--regression-baseline",
            "missing.json",
            "--fail-on-regression",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 2);
    let message = error_message(&output);
    let (_, hint) = message.rsplit_once(": fallow ").expect("recovery command");
    assert_eq!(
        hint,
        "dead-code --save-regression-baseline missing.json --production"
    );
    let args: Vec<_> = hint.split_whitespace().collect();
    assert_ne!(run_fallow_raw_in_dir(root, &args).code, 2);
    assert_eq!(counts("missing.json"), counts("prod.json"));
}

#[test]
fn combined_recovery_saves_dead_code_identity_without_type_coupling() {
    let project = crate::common::copy_fixture("type-aware-unused-export-refinement");
    std::fs::write(
        project.path().join(".fallowrc.json"),
        r#"{"typeAware":{"require":"complete"}}"#,
    )
    .unwrap();
    let run = |args: &[&str]| {
        let output = crate::common::type_aware_sidecar_command(args)
            .current_dir(project.path())
            .args(["--format", "json", "--quiet"])
            .output()
            .unwrap();
        CommandOutput::from_process(output)
    };
    let gate = [
        "--type-aware",
        "--type-aware-require",
        "best-effort",
        "--fail-on-regression",
        "--regression-baseline",
        "counts.json",
    ];
    let missing = run(&gate);
    assert_eq!(missing.code, 2, "{}", missing.stdout);
    let message = error_message(&missing);
    let (_, hint) = message.rsplit_once(": fallow ").expect("recovery command");
    let saved = run(&hint.split_whitespace().collect::<Vec<_>>());
    assert_ne!(saved.code, 2, "{}", saved.stdout);
    let baseline: serde_json::Value =
        serde_json::from_slice(&std::fs::read(project.path().join("counts.json")).unwrap())
            .unwrap();
    assert!(
        !baseline["analysis_identity"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|capability| capability == "type-coupling"),
        "{baseline}"
    );
    let checked = run(&gate);
    let gates = &parse_json(&checked)["gate_outcomes"];
    assert_eq!(gates["regression"]["status"], "pass");
    assert_eq!(gates["error-severity-findings"]["status"], "fail");
    assert_eq!(checked.code, 1, "{}", checked.stdout);
}

#[test]
fn recovery_explains_syntactic_fallback_and_saves_with_the_sidecar() {
    let project = crate::common::copy_fixture("type-aware-unused-export-refinement");
    let root = project.path();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"typeAware":{"enabled":true,"require":"best-effort"}}"#,
    )
    .unwrap();
    let missing = root.join("missing-sidecar");
    let output = crate::common::run_fallow_raw_in_dir_with_env(
        root,
        &[
            "dead-code",
            "--regression-baseline",
            "missing.json",
            "--fail-on-regression",
            "--format",
            "json",
            "--quiet",
        ],
        &[("FALLOW_TYPE_AWARE_BIN", missing.to_str().unwrap())],
    );
    assert_eq!(output.code, 2);
    let message = error_message(&output);
    assert_eq!(
        message,
        "no regression baseline found at 'missing.json'.\n\
         The comparison ran in fallback syntactic mode. When the type-aware sidecar is available, \
         run: fallow dead-code --type-aware --save-regression-baseline missing.json"
    );
}

#[test]
fn recovery_keeps_the_selected_rules_and_entry_exports() {
    let project = crate::common::copy_fixture("production-mode");
    let root = project.path();
    let output = run_fallow_raw_in_dir(
        root,
        &[
            "dead-code",
            "--only-rules=unused-export",
            "--include-entry-exports",
            "--max-file-size",
            "2",
            "--fail-on-regression",
            "--regression-baseline",
            "missing.json",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 2);
    let message = error_message(&output);
    let (_, hint) = message.rsplit_once(": fallow ").expect("recovery command");
    assert_eq!(
        hint,
        "dead-code --save-regression-baseline missing.json --max-file-size 2 --only-rules unused-export --include-entry-exports"
    );
}

/// A v3 regression total can include used packages. That allowance can hide
/// a new unused package even when the current run has no misplaced packages.
#[test]
fn unused_deps_rejects_regression_counts_that_include_misplaced_packages() {
    let dir = crate::common::copy_fixture("type-only-deps");
    let root = dir.path();
    let both = [
        "dead-code",
        "--production",
        "--only-rules=unused-deps",
        "--only-rules=misplaced-deps",
    ];
    let save = run(root, &both, &["--save-regression-baseline", "counts.json"]);
    assert_eq!(
        parse_json(&save)["summary"]["by_rule"]["type-only-dependency"],
        1
    );
    let gate = [
        "--fail-on-regression",
        "--regression-baseline",
        "counts.json",
    ];
    let compatible = run(root, &both, &gate);
    assert_eq!(compatible.code, 0, "{}", compatible.stdout);
    std::fs::write(root.join("src/index.ts"), "import 'express';\n").unwrap();
    let narrow = run(root, &both[..3], &gate);
    assert_eq!(narrow.code, 2, "{}", narrow.stdout);
    assert!(error_message(&narrow).contains("--only-rules unused-deps,misplaced-deps"));
}

#[test]
fn legacy_regression_recovery_upgrades_the_saved_counts_at_their_original_path() {
    let (_dir, root) = write_project();
    // The printed command is the same when `--root` is a link to the project.
    #[cfg(unix)]
    let other_root = {
        let link = root.with_file_name("linked-project");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        link
    };
    #[cfg(not(unix))]
    let other_root = root.clone();
    for (version, root) in [(1, root), (2, other_root)] {
        let source = serde_json::json!({
            "schema_version":version,
            "timestamp":"2025-01-01T00:00:00Z",
            "fallow_version":"3.58.0",
            "check":{"unused_exports":27},
            "git_sha":"abc123"
        })
        .to_string();
        for file in ["fallow-regression.json", "saved counts.json"] {
            let path = root.join(file);
            std::fs::write(&path, &source).unwrap();
            for command in [
                &["dead-code"][..],
                &["architecture"][..],
                &["flags", "--retirement"][..],
                &["project", "info", "--entry-weight"][..],
            ] {
                let output = run(
                    &root,
                    command,
                    &["--fail-on-regression", "--regression-baseline", file],
                );
                assert_eq!(output.code, 2, "{command:?}: {}", output.stdout);
                let message = error_message(&output);
                let quoted = fallow_engine::shell_quote::shell_quote(file);
                assert!(
                    message.contains("fallow migrate v4")
                        && message.contains(&format!("--regression-baseline {quoted}"))
                        && message.contains("--write"),
                    "{message}"
                );
                assert!(!message.contains("--save-regression-baseline"), "{message}");
                assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
            }
        }
    }
}

#[test]
fn schema_two_recovery_from_another_directory_targets_the_file_that_was_read() {
    let (parent, root) = write_project();
    let path = root.join("counts.json");
    std::fs::write(
        &path,
        r#"{"schema_version":2,"timestamp":"t","fallow_version":"3","check":{}}"#,
    )
    .unwrap();
    // The command prints the working directory as the process reports it. The
    // canonical spelling gives the same text on each platform: the temp folder
    // is a symlink on macOS and can be an 8.3 short name on Windows.
    let output = run_fallow_raw_in_dir(
        root.parent().unwrap(),
        &[
            "dead-code",
            "--root",
            "project",
            "--fail-on-regression",
            "--regression-baseline",
            "project/counts.json",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 2, "{}", output.stdout);
    let message = error_message(&output);
    let quoted = fallow_engine::shell_quote::shell_quote(&path.to_string_lossy());
    assert!(
        message.contains(&format!(
            "fallow migrate v4 --regression-baseline {quoted} --root project"
        )),
        "{message}"
    );

    // The command must also upgrade the file through the other spelling of
    // the same folder, which is the printed path when the shell uses it.
    let other_spelling = parent.path().join("project").join("counts.json");
    let migrated = run_fallow_raw_in_dir(
        parent.path(),
        &[
            "migrate",
            "v4",
            "--regression-baseline",
            &other_spelling.to_string_lossy(),
            "--root",
            "project",
            "--write",
        ],
    );
    assert_eq!(migrated.code, 0, "{}{}", migrated.stdout, migrated.stderr);
    let upgraded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(upgraded["schema_version"], 3);
}
