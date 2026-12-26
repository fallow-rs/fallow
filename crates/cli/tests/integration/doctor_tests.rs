#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{parse_json, run_fallow_raw, run_fallow_raw_with_env};

fn cache_snapshot(
    path: &std::path::Path,
) -> Vec<(std::ffi::OsString, Vec<u8>, std::time::SystemTime)> {
    let mut files: Vec<_> = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name(),
                std::fs::read(entry.path()).unwrap(),
                entry.metadata().unwrap().modified().unwrap(),
            )
        })
        .collect();
    files.sort_by(|left, right| left.0.cmp(&right.0));
    files
}

#[test]
fn doctor_honors_cache_env_precedence_without_mutating_the_cache() {
    let absolute_cache = tempfile::tempdir().unwrap();
    for cache_value in [
        "cache-env".to_string(),
        absolute_cache.path().to_string_lossy().into_owned(),
        String::new(),
    ] {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("package.json"),
            r#"{"name":"doctor-cache-env","main":"index.ts"}"#,
        )
        .unwrap();
        std::fs::write(root.path().join("index.ts"), "console.log('cache');\n").unwrap();
        std::fs::write(
            root.path().join("fallow.toml"),
            "[cache]\ndir = 'configured-cache'\n",
        )
        .unwrap();
        let root_text = root.path().to_string_lossy();
        let env = [("FALLOW_CACHE_DIR", cache_value.as_str())];
        let analysis = run_fallow_raw_with_env(
            &[
                "dead-code",
                "--root",
                &root_text,
                "--format",
                "json",
                "--quiet",
            ],
            &env,
        );
        assert!(matches!(analysis.code, 0 | 1), "{}", analysis.stderr);
        let cache_dir = root.path().join(if cache_value.is_empty() {
            "configured-cache"
        } else {
            &cache_value
        });
        assert!(cache_dir.join("cache.bin").exists());
        assert!(cache_dir.join("graph-cache.bin").exists());
        let before = cache_snapshot(&cache_dir);

        let output = run_fallow_raw_with_env(
            &[
                "doctor", "--root", &root_text, "--format", "json", "--quiet",
            ],
            &env,
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        let json = parse_json(&output);
        for (id, expected) in [("cache", "reusable"), ("graph-cache", "loads")] {
            let check = json["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|check| check["id"] == id)
                .unwrap();
            assert_eq!(check["status"], "pass");
            assert!(
                check["message"].as_str().unwrap().contains(expected),
                "{check}"
            );
        }
        assert_eq!(
            cache_snapshot(&cache_dir),
            before,
            "doctor must only read the selected cache"
        );

        let no_cache_output = run_fallow_raw_with_env(
            &[
                "doctor",
                "--no-cache",
                "--root",
                &root_text,
                "--format",
                "json",
                "--quiet",
            ],
            &env,
        );
        assert_eq!(no_cache_output.code, 0, "{}", no_cache_output.stderr);
        assert_eq!(parse_json(&no_cache_output), json);
        assert_eq!(
            cache_snapshot(&cache_dir),
            before,
            "doctor --no-cache must not delete or mutate the existing cache"
        );
        assert!(!root.path().join(".fallow/cache.bin").exists());
        if !cache_value.is_empty() {
            assert!(!root.path().join("configured-cache").exists());
        }
    }
}

#[test]
fn output_file_is_rejected_without_creating_or_modifying_a_target() {
    let root = tempfile::tempdir().expect("temp root");
    let output_path = root.path().join("doctor.json");
    let root_text = root.path().to_string_lossy();
    let output_text = output_path.to_string_lossy();
    let output = run_fallow_raw(&[
        "doctor",
        "--root",
        root_text.as_ref(),
        "--format",
        "json",
        "--output-file",
        output_text.as_ref(),
        "--quiet",
    ]);

    assert_eq!(output.code, 2);
    assert!(!output_path.exists());
    assert!(output.stderr.is_empty());
    let json = parse_json(&output);
    assert_eq!(json["error"], true);
    assert!(
        json["message"]
            .as_str()
            .is_some_and(|message| message.contains("writes its report to stdout"))
    );

    let original = b"important user content\n";
    std::fs::write(&output_path, original).expect("write existing file");
    let output = run_fallow_raw(&[
        "doctor",
        "--root",
        root_text.as_ref(),
        "--output-file",
        output_text.as_ref(),
        "--quiet",
    ]);
    assert_eq!(output.code, 2);
    assert_eq!(std::fs::read(&output_path).expect("read output"), original);
    assert!(output.stderr.contains("writes its report to stdout"));
}

#[test]
fn zero_config_json_is_stable_and_path_free() {
    let root = tempfile::tempdir().expect("temp root");
    let root_text = root.path().to_string_lossy();
    let output = run_fallow_raw(&[
        "doctor",
        "--root",
        root_text.as_ref(),
        "--format",
        "json",
        "--quiet",
    ]);

    assert_eq!(output.code, 0, "doctor failed: {}", output.stderr);
    assert!(output.stderr.is_empty());
    assert!(!output.stdout.contains(root_text.as_ref()));
    let json = parse_json(&output);
    assert_eq!(json["kind"], "doctor");
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["root"], ".");
    // A bare temp root has no node_modules, which is exactly the state the
    // dependencies check exists to report, so the aggregate is advisory.
    assert_eq!(json["status"], "warn");
    assert_eq!(
        json["checks"]
            .as_array()
            .expect("checks array")
            .iter()
            .map(|check| check["id"].as_str().expect("check id"))
            .collect::<Vec<_>>(),
        [
            "root",
            "config",
            "workspaces",
            "plugins",
            "type-aware",
            "dependencies",
            "cache",
            "graph-cache",
            "mutation-runner"
        ]
    );
}

#[test]
fn invalid_config_returns_complete_failed_json_report() {
    let root = tempfile::tempdir().expect("temp root");
    std::fs::write(root.path().join(".fallowrc.json"), "{").expect("write invalid config");
    let root_text = root.path().to_string_lossy();
    let output = run_fallow_raw(&[
        "doctor",
        "--root",
        root_text.as_ref(),
        "--format",
        "json",
        "--quiet",
    ]);

    assert_eq!(output.code, 2);
    assert!(output.stderr.is_empty());
    assert!(!output.stdout.contains(root_text.as_ref()));
    let json = parse_json(&output);
    assert_eq!(json["kind"], "doctor");
    assert_eq!(json["status"], "fail");
    assert_eq!(json["exit_code"], 2);
    assert_eq!(json["checks"].as_array().map(Vec::len), Some(9));
    assert_eq!(json["checks"][1]["id"], "config");
    assert_eq!(json["checks"][1]["status"], "fail");
}

#[test]
fn human_report_is_readable_and_path_free() {
    let root = tempfile::tempdir().expect("temp root");
    let root_text = root.path().to_string_lossy();
    let output = run_fallow_raw(&["doctor", "--root", root_text.as_ref(), "--quiet"]);

    assert_eq!(output.code, 0, "doctor failed: {}", output.stderr);
    assert!(output.stdout.starts_with("Fallow doctor (.)\n"));
    assert!(output.stdout.contains("[OK] root:"));
    assert!(output.stdout.contains("Status: ready"));
    assert!(!output.stdout.contains(root_text.as_ref()));
}

#[test]
fn invalid_root_uses_shared_failure_prefix_and_actionable_private_message() {
    let root = tempfile::tempdir().expect("temp root");
    let missing = root.path().join("missing");
    let missing_text = missing.to_string_lossy();
    let output = run_fallow_raw(&["doctor", "--root", missing_text.as_ref(), "--quiet"]);

    assert_eq!(output.code, 2);
    assert!(output.stderr.is_empty());
    assert!(output.stdout.contains("[X] root:"));
    assert!(
        output
            .stdout
            .contains("Set --root to an existing, readable directory.")
    );
    assert!(!output.stdout.contains(missing_text.as_ref()));
}

#[test]
fn analysis_flags_are_rejected_instead_of_ignored() {
    for (args, expected_flag) in [
        (
            &["doctor", "--changed-since", "main", "--format", "json"][..],
            "--changed-since",
        ),
        (
            &["doctor", "--performance", "--format", "json"],
            "--performance",
        ),
        (
            &["doctor", "--type-aware", "--format", "json"],
            "--type-aware",
        ),
    ] {
        let output = run_fallow_raw(args);

        assert_eq!(output.code, 2, "{args:?}");
        let json = parse_json(&output);
        assert_eq!(json["error"], true, "{args:?}");
        assert!(
            json["message"]
                .as_str()
                .is_some_and(|message| message.contains(expected_flag)),
            "{args:?}: {json}"
        );
    }
}

#[test]
fn no_cache_and_threads_are_accepted_as_noops() {
    let root = tempfile::tempdir().expect("temp root");
    let root_text = root.path().to_string_lossy();
    let baseline = run_fallow_raw(&[
        "doctor",
        "--root",
        root_text.as_ref(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(baseline.code, 0, "doctor failed: {}", baseline.stderr);
    let baseline_json = parse_json(&baseline);

    for extra in [&["--no-cache"][..], &["--threads", "1"]] {
        let mut args = vec![
            "doctor",
            "--root",
            root_text.as_ref(),
            "--format",
            "json",
            "--quiet",
        ];
        args.extend_from_slice(extra);
        let output = run_fallow_raw(&args);
        assert_eq!(output.code, 0, "{extra:?}: {}", output.stderr);
        assert!(output.stderr.is_empty(), "{extra:?}: {}", output.stderr);
        assert_eq!(parse_json(&output), baseline_json, "{extra:?}");
    }
}

#[test]
fn type_aware_environment_requirement_controls_readiness() {
    let root = tempfile::tempdir().expect("temp root");
    let root_text = root.path().to_string_lossy();
    let output = run_fallow_raw_with_env(
        &[
            "doctor",
            "--root",
            root_text.as_ref(),
            "--format",
            "json",
            "--quiet",
        ],
        &[
            ("FALLOW_TYPE_AWARE", "true"),
            ("FALLOW_TYPE_AWARE_REQUIRE", "complete"),
            (
                "FALLOW_TYPE_AWARE_BIN",
                "/definitely/missing/fallow-type-aware",
            ),
        ],
    );

    assert_eq!(output.code, 2);
    let json = parse_json(&output);
    assert_eq!(json["status"], "fail");
    assert_eq!(json["exit_code"], 2);
    assert_eq!(json["checks"][4]["id"], "type-aware");
    assert_eq!(json["checks"][4]["status"], "fail");
    assert_eq!(json["checks"][4]["required"], true);
    assert_eq!(json["checks"][4]["remediation"]["cwd"], ".");
    assert_eq!(json["checks"][4]["remediation"]["mutating"], true);
}

/// The doctor reports a type-aware variable that it cannot parse as a failed
/// readiness check, with its own text for each variable and problem.
#[test]
fn doctor_reports_an_unknown_type_aware_value_as_a_check() {
    let root = tempfile::tempdir().expect("temp root");
    let root_text = root.path().to_string_lossy();
    let args = [
        "doctor",
        "--root",
        root_text.as_ref(),
        "--format",
        "json",
        "--quiet",
    ];
    for (name, value, message) in [
        (
            "FALLOW_TYPE_AWARE",
            "maybe",
            "FALLOW_TYPE_AWARE must contain a supported boolean value.",
        ),
        (
            "FALLOW_TYPE_AWARE_REQUIRE",
            "sometimes",
            "FALLOW_TYPE_AWARE_REQUIRE must be best-effort or complete.",
        ),
        (
            "FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE",
            "maybe",
            "FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE must contain a supported boolean value.",
        ),
    ] {
        let output = run_fallow_raw_with_env(&args, &[(name, value)]);
        let json = parse_json(&output);
        assert_eq!(json["checks"][4]["id"], "type-aware", "{name}");
        assert_eq!(json["checks"][4]["status"], "fail", "{name}");
        assert_eq!(json["checks"][4]["message"], message, "{name}");
    }
}

#[test]
fn doctor_lists_retired_commands_in_managed_files_and_keeps_the_gate_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".claude/hooks")).unwrap();
    std::fs::write(
        root.join(".claude/settings.json"),
        r#"{"statusLine":{"command":"fallow impact statusline"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join(".claude/hooks/fallow-gate.sh"),
        "# Generated by fallow setup-hooks.\nfallow hooks gate-runtime probe\n",
    )
    .unwrap();
    std::fs::write(root.join("AGENTS.md"), "Use `fallow list`.\n<!-- fallow:setup-hooks:start -->\nRun `fallow agent install`.\n<!-- fallow:setup-hooks:end -->\n").unwrap();
    for format in ["human", "json"] {
        let result = run_fallow_raw(&[
            "doctor",
            "--root",
            root.to_str().unwrap(),
            "--format",
            format,
        ]);
        assert!(
            result.stdout.contains("fallow setup agent install"),
            "{}",
            result.stdout
        );
        assert!(result.stdout.contains("fallow project impact statusline"));
        assert!(!result.stdout.contains("gate-runtime"));
        assert!(!result.stdout.contains("fallow project info"));
        assert_eq!(result.stdout.matches("command-path").count(), 2);
    }
}

#[test]
fn doctor_warns_non_fatally_on_sequential_fallow_invocations_in_scripts_and_ci() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{
  "name": "seq-fixture",
  "scripts": {
    "quality": "npx fallow dead-code && npx fallow dupes",
    "distinct": "fallow dead-code --root packages/a && fallow dead-code --root packages/b",
    "with-flags": "fallow dead-code && fallow flags",
    "ok": "fallow -v && fallow"
  }
}"#,
    )
    .unwrap();
    let wf_dir = root.join(".github/workflows");
    std::fs::create_dir_all(&wf_dir).unwrap();
    std::fs::write(
        wf_dir.join("ci.yml"),
        r"jobs:
  lint:
    runs-on: ubuntu-latest
    steps:
      - run: npx fallow dead-code
      - run: npx fallow health
",
    )
    .unwrap();

    let root_text = root.to_string_lossy();
    let json_run = run_fallow_raw(&[
        "doctor",
        "--root",
        root_text.as_ref(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(
        json_run.code, 0,
        "doctor must stay non-fatal: {}",
        json_run.stderr
    );
    let json = parse_json(&json_run);
    assert_eq!(json["status"], "warn");
    let seq_checks: Vec<_> = json["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|check| check["id"] == "sequential-invocations")
        .collect();
    assert_eq!(seq_checks.len(), 2, "{json}");
    for check in &seq_checks {
        assert_eq!(check["status"], "warn");
        assert_eq!(check["required"], false);
        assert!(
            check["message"]
                .as_str()
                .unwrap()
                .contains("single-pass `fallow` run"),
            "{check}"
        );
    }

    let human_run = run_fallow_raw(&["doctor", "--root", root_text.as_ref(), "--quiet"]);
    assert_eq!(human_run.code, 0, "{}", human_run.stderr);
    assert!(
        human_run.stdout.contains("sequential-invocations:"),
        "{}",
        human_run.stdout
    );
    assert!(
        human_run.stdout.contains("package.json (scripts.quality)"),
        "{}",
        human_run.stdout
    );
    assert!(
        human_run
            .stdout
            .contains(".github/workflows/ci.yml (job 'lint')"),
        "{}",
        human_run.stdout
    );
}
