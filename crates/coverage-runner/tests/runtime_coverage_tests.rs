#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! End-to-end integration tests for `fallow health --runtime-coverage`.
//!
//! Exercises the full CLI → sidecar pipeline with a signed stub sidecar:
//! discovery via `FALLOW_COV_BIN`, Ed25519 signature verification, Request
//! marshalling over stdin, Response parsing, protocol-version check, and the
//! 3 / 4 / 5 / 6 exit-code matrix. Pairs with the source-level
//! network-prohibition assertion in
//! `crates/coverage-runner/src/health/coverage.rs::tests::runtime_coverage_module_has_no_network_code`
//! to cover the Phase 2 step 4 roadmap gate:
//!
//! > integration test asserting zero network calls during analysis.
//!
//! Gated behind the `test-sidecar-key` cargo feature: the feature swaps both
//! the sidecar binary-signing pubkey and the license JWT pubkey for
//! deterministic test keypairs, and activates the `stub_sidecar` bin target.
//! A `compile_error!` in `coverage.rs` blocks the feature from release builds.
//!
//! Run: `cargo test -p fallow-coverage-runner --features test-sidecar-key runtime_coverage`.

#[path = "common/mod.rs"]
mod common;

#[cfg(feature = "test-sidecar-key")]
#[path = "common/sign.rs"]
mod sign;

#[cfg(feature = "test-sidecar-key")]
mod gated {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use tempfile::TempDir;

    use super::common::{fallow_bin, fixture_path};
    use super::sign;

    struct Harness {
        tmp: TempDir,
        home: PathBuf,
        coverage_file: PathBuf,
        stub_bin: PathBuf,
    }

    impl Harness {
        fn new() -> Self {
            let tmp = tempfile::tempdir().expect("create temp dir");
            let root = tmp.path();

            let home = root.join("home");
            fs::create_dir_all(&home).expect("create fake home");

            let coverage_file = root.join("coverage-final-v8.json");
            fs::write(&coverage_file, br#"{"result":[]}"#).expect("write coverage input");

            let stub_bin = copy_and_sign_stub(root);

            Self {
                tmp,
                home,
                coverage_file,
                stub_bin,
            }
        }

        fn fallow(&self) -> Command {
            let mut cmd = Command::new(fallow_bin());
            cmd.env("NO_COLOR", "1");
            cmd.env("RUST_LOG", "");
            cmd.env_remove("FALLOW_LICENSE");
            cmd.env_remove("FALLOW_LICENSE_PATH");
            cmd.env_remove("FALLOW_COV_BINARY_PATH");
            cmd.env_remove("FALLOW_COVERAGE");
            cmd.env_remove("FALLOW_BIN");
            cmd.env_remove("FALLOW_FORMAT");
            cmd.env_remove("FALLOW_QUIET");
            cmd.env("HOME", &self.home);
            cmd.env("USERPROFILE", &self.home);
            cmd.env("FALLOW_COV_BIN", &self.stub_bin);
            cmd
        }

        fn health_args(&self) -> Vec<String> {
            self.health_args_with_format("json")
        }

        fn health_args_with_format(&self, format: &str) -> Vec<String> {
            Self::health_args_for_path_with_format(&self.coverage_file, format)
        }

        fn health_args_for_path_with_format(coverage_path: &Path, format: &str) -> Vec<String> {
            let fixture = fixture_path("coverage-gaps");
            vec![
                "health".to_owned(),
                "--root".to_owned(),
                fixture.to_string_lossy().into_owned(),
                "--runtime-coverage".to_owned(),
                coverage_path.to_string_lossy().into_owned(),
                "--format".to_owned(),
                format.to_owned(),
                "--quiet".to_owned(),
            ]
        }

        fn security_args(&self) -> Vec<String> {
            let fixture = fixture_path("security-dangerous-html");
            vec![
                "security".to_owned(),
                "--candidates".to_owned(),
                "--root".to_owned(),
                fixture.to_string_lossy().into_owned(),
                "--runtime-coverage".to_owned(),
                self.coverage_file.to_string_lossy().into_owned(),
                "--format".to_owned(),
                "json".to_owned(),
                "--quiet".to_owned(),
            ]
        }

        fn coverage_analyze_args(&self) -> Vec<String> {
            let fixture = fixture_path("coverage-gaps");
            vec![
                "coverage".to_owned(),
                "analyze".to_owned(),
                "--root".to_owned(),
                fixture.to_string_lossy().into_owned(),
                "--runtime-coverage".to_owned(),
                self.coverage_file.to_string_lossy().into_owned(),
                "--format".to_owned(),
                "json".to_owned(),
                "--quiet".to_owned(),
            ]
        }

        fn multi_capture_dir(&self) -> PathBuf {
            let dir = self.tmp.path().join("multi-capture");
            fs::create_dir_all(&dir).expect("create multi-capture dir");
            fs::write(dir.join("capture-a.json"), br#"{"result":[]}"#)
                .expect("write first capture");
            fs::write(dir.join("capture-b.json"), br#"{"result":[]}"#)
                .expect("write second capture");
            dir
        }
    }

    fn copy_and_sign_stub(root: &Path) -> PathBuf {
        let source = PathBuf::from(env!("CARGO_BIN_EXE_stub_sidecar"));
        let target_name = if cfg!(windows) {
            "fallow-cov.exe"
        } else {
            "fallow-cov"
        };
        let target = root.join(target_name);
        #[cfg(unix)]
        fallow_engine::stub_executable::copy_stub_executable(&source, &target);
        #[cfg(not(unix))]
        fs::copy(&source, &target).expect("copy stub sidecar");

        sign::sign_sidecar_binary(&target);
        target
    }

    fn run_with(mut cmd: Command) -> (String, String, i32) {
        let output = cmd.output().expect("run fallow binary");
        (
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
            crate::common::exit_code(&output),
        )
    }

    #[test]
    fn license_missing_local_single_capture_succeeds() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_STUB_MODE", "ok");
        for arg in harness.health_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, 0,
            "missing license must still allow single-capture local analysis; stdout={stdout}, stderr={stderr}"
        );
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|err| {
            panic!(
                "expected JSON output; err={err}; stdout head={}",
                stdout.chars().take(400).collect::<String>()
            )
        });
        assert_eq!(
            json.pointer("/runtime_coverage/schema_version"),
            Some(&serde_json::Value::String("1".to_owned()))
        );
    }

    #[test]
    fn runtime_coverage_gate_checks_all_new_findings_before_top() {
        let harness = Harness::new();
        let baseline = harness.tmp.path().join("health.json");
        let mut save = harness.fallow();
        save.env("FALLOW_STUB_MODE", "ok")
            .args(harness.health_args())
            .arg("--save-baseline")
            .arg(&baseline);
        let (stdout, stderr, code) = run_with(save);
        assert_eq!(code, 0, "{stdout} {stderr}");
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&baseline).unwrap()).unwrap();
        saved["health"]["runtime_coverage_findings"] =
            serde_json::json!(["fallow:prod:src/covered.ts:covered"]);
        fs::write(&baseline, saved.to_string()).unwrap();

        for top in ["0", "1"] {
            let mut cmd = harness.fallow();
            cmd.env("FALLOW_STUB_MODE", "findings-from-static")
                .args(harness.health_args())
                .arg("--baseline")
                .arg(&baseline)
                .args(["--top", top]);
            let (stdout, stderr, code) = run_with(cmd);
            assert_eq!(code, 1, "--top {top}: {stdout} {stderr}");
            let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
            assert_eq!(
                json["gate_outcomes"]["health-runtime-coverage"]["status"],
                "fail"
            );
            let findings = &json["runtime_coverage"]["findings"];
            if top == "0" {
                assert!(findings.is_null());
            } else {
                assert_eq!(findings.as_array().unwrap().len(), 1);
                assert_eq!(findings[0]["function"], "indirectlyCovered");
            }
        }
    }

    #[test]
    fn runtime_coverage_filters_hot_paths_by_diff_before_top() {
        let harness = Harness::new();
        let diff = harness.tmp.path().join("change.diff");
        fs::write(
            &diff,
            "diff --git a/src/covered.ts b/src/covered.ts\n\
             --- a/src/covered.ts\n+++ b/src/covered.ts\n\
             @@ -6 +6 @@\n-  return \"\";\n+  return covered();\n",
        )
        .unwrap();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_STUB_MODE", "hot-from-static")
            .args(harness.health_args())
            .arg("--diff-file")
            .arg(&diff)
            .args(["--top", "1"]);
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(code, 0, "{stderr}");
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let runtime = &json["runtime_coverage"];
        assert_eq!(runtime["verdict"], "hot-path-touched");
        assert_eq!(runtime["hot_paths"][0]["function"], "indirectlyCovered");
        assert!(runtime["hot_paths"][0]["optimization_target"].is_object());
    }

    #[test]
    fn license_missing_paid_shape_exits_3() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_STUB_MODE", "enforce-license-gate");
        let coverage_dir = harness.multi_capture_dir();
        for arg in Harness::health_args_for_path_with_format(&coverage_dir, "human") {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, 3,
            "missing license for paid shape must exit 3; stdout={stdout}, stderr={stderr}"
        );
        assert!(
            stderr.contains("continuous") || stderr.contains("license"),
            "paid-shape error should mention continuous analysis or license; stderr={stderr}"
        );
    }

    #[test]
    fn license_expired_local_single_capture_succeeds() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_STUB_MODE", "enforce-license-gate");
        cmd.env("FALLOW_LICENSE", sign::mint_expired_runtime_coverage_jwt());
        for arg in harness.health_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, 0,
            "a single local capture needs no license, so an expired license must not block it; stdout={stdout}, stderr={stderr}"
        );
        let json: serde_json::Value = serde_json::from_str(&stdout).expect("JSON output");
        assert!(json.pointer("/runtime_coverage").is_some());
        assert!(
            stderr.contains("license expired"),
            "the run must still tell the user that the license expired; stderr={stderr}"
        );
    }

    #[test]
    fn license_expired_multi_capture_exits_3() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_STUB_MODE", "enforce-license-gate");
        cmd.env("FALLOW_LICENSE", sign::mint_expired_runtime_coverage_jwt());
        let coverage_dir = harness.multi_capture_dir();
        for arg in Harness::health_args_for_path_with_format(&coverage_dir, "json") {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, 3,
            "expired license for a multi-capture run must exit 3; stdout={stdout}, stderr={stderr}"
        );
        assert!(
            format!("{stdout}{stderr}").contains("license expired"),
            "the error must name the expired license; stdout={stdout}, stderr={stderr}"
        );
    }

    #[test]
    fn happy_path_exits_0_and_renders_runtime_coverage() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "ok");
        for arg in harness.health_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code,
            0,
            "happy path must exit 0; stderr={stderr}; stdout head={}",
            stdout.chars().take(400).collect::<String>()
        );
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|err| {
            panic!(
                "expected JSON output; err={err}; stdout head={}",
                stdout.chars().take(400).collect::<String>()
            )
        });
        assert!(
            json.get("runtime_coverage").is_some(),
            "runtime_coverage key missing from JSON output; keys={:?}",
            json.as_object().map(|o| o.keys().collect::<Vec<_>>())
        );
        assert_eq!(
            json.pointer("/runtime_coverage/schema_version"),
            Some(&serde_json::Value::String("1".to_owned())),
            "runtime_coverage schema_version must be stable for agent consumers"
        );
    }

    #[test]
    fn private_member_does_not_inherit_istanbul_coverage_in_sidecar_request() {
        let harness = Harness::new();
        let project_root = harness.tmp.path().join("private-member-project");
        let source_dir = project_root.join("src");
        fs::create_dir_all(&source_dir).expect("create fixture source directory");
        fs::write(
            project_root.join("package.json"),
            r#"{"name":"private-member-fixture","version":"1.0.0","type":"module"}"#,
        )
        .expect("write fixture package manifest");
        let source_path = source_dir.join("vault.js");
        fs::write(
            &source_path,
            "const makeVault = (\n  Vault = class {\n    #wipe() {}\n  }\n) => Vault;\nexport { makeVault };\n",
        )
        .expect("write private-member fixture");

        let coverage_path = project_root.join("coverage-final.json");
        let coverage = serde_json::json!({
            (source_path.to_string_lossy().into_owned()): {
                "path": source_path,
                "statementMap": {},
                "fnMap": {
                    "0": {
                        "name": "(anonymous_0)",
                        "line": 5,
                        "decl": {
                            "start": { "line": 1, "column": 18 },
                            "end": { "line": 1, "column": 19 }
                        },
                        "loc": {
                            "start": { "line": 5, "column": 5 },
                            "end": { "line": 5, "column": 10 }
                        }
                    }
                },
                "branchMap": {},
                "s": {},
                "f": { "0": 1 },
                "b": {}
            }
        });
        fs::write(
            &coverage_path,
            serde_json::to_vec(&coverage).expect("serialize Istanbul fixture"),
        )
        .expect("write Istanbul fixture");

        let mut cmd = harness.fallow();
        cmd.env("FALLOW_STUB_MODE", "assert-private-member-uncovered");
        cmd.arg("health")
            .arg("--root")
            .arg(&project_root)
            .arg("--runtime-coverage")
            .arg(&coverage_path)
            .arg("--format")
            .arg("json")
            .arg("--quiet");
        let (stdout, stderr, code) = run_with(cmd);

        assert_eq!(
            code, 0,
            "private member must remain uncovered in the sidecar request; stdout={stdout}; stderr={stderr}"
        );
    }

    #[test]
    fn coverage_analyze_benchmark_transport_matches_signed_stub_output() {
        let harness = Harness::new();
        let root = fixture_path("coverage-gaps");
        let response = serde_json::to_vec(&serde_json::json!({
            "protocol_version": fallow_cov_protocol::PROTOCOL_VERSION,
            "verdict": "clean",
            "summary": {
                "functions_tracked": 0,
                "functions_hit": 0,
                "functions_unhit": 0,
                "functions_untracked": 0,
                "coverage_percent": 0.0,
                "trace_count": 0,
                "period_days": 0,
                "deployments_seen": 0,
                "capture_quality": null
            },
            "findings": [],
            "hot_paths": [],
            "blast_radius": [],
            "importance": [],
            "watermark": null,
            "errors": [],
            "warnings": []
        }))
        .expect("serialize clean sidecar response");

        let benchmark = fallow_coverage_runner::benchmark_runtime_coverage_analyze_json(
            &root,
            &harness.coverage_file,
            &response,
            1,
        );
        assert_eq!(benchmark.0, std::process::ExitCode::SUCCESS);
        assert!(benchmark.3 > 0, "request JSON must be measured");
        let benchmark_json: serde_json::Value =
            serde_json::from_str(&benchmark.4).expect("benchmark JSON should parse");

        let mut mismatched_response: serde_json::Value =
            serde_json::from_slice(&response).expect("clean response should parse");
        mismatched_response["protocol_version"] = serde_json::json!("99.0.0");
        let mismatch = fallow_coverage_runner::benchmark_runtime_coverage_analyze_json(
            &root,
            &harness.coverage_file,
            &serde_json::to_vec(&mismatched_response).expect("serialize mismatch response"),
            1,
        );
        assert_eq!(
            mismatch.0,
            std::process::ExitCode::from(4),
            "in-process response must pass through the production protocol gate"
        );

        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "enforce-license-gate");
        for arg in harness.coverage_analyze_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(code, 0, "signed stub coverage analyze failed: {stderr}");
        assert!(
            !stdout.trim_end().contains('\n'),
            "compact JSON should stay on one line"
        );
        let signed_json: serde_json::Value =
            serde_json::from_str(&stdout).expect("signed stub JSON should parse");

        assert_eq!(
            benchmark_json.get("runtime_coverage"),
            signed_json.get("runtime_coverage"),
            "in-process benchmark transport must preserve signed sidecar semantics"
        );
    }

    #[test]
    fn security_runtime_coverage_marks_hot_sink_candidate() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "security-hot");
        for arg in harness.security_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code,
            0,
            "security runtime coverage must exit 0; stderr={stderr}; stdout head={}",
            stdout.chars().take(400).collect::<String>()
        );
        let json: serde_json::Value =
            serde_json::from_str(&stdout).expect("security output should be JSON");
        let first = json
            .pointer("/findings/0/details")
            .expect("first security finding");

        assert_eq!(
            first.pointer("/path"),
            Some(&serde_json::Value::String("src/sink.ts".to_owned()))
        );
        assert_eq!(
            first.pointer("/runtime/state"),
            Some(&serde_json::Value::String("runtime-hot".to_owned()))
        );
        assert_eq!(
            first.pointer("/runtime/invocations"),
            Some(&serde_json::Value::Number(250.into()))
        );
    }

    #[test]
    fn sidecar_missing_exits_4() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_COV_BIN", harness.home.join("does-not-exist"));
        for arg in harness.health_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, 4,
            "missing sidecar must exit 4; stdout={stdout}; stderr={stderr}"
        );
        let combined = format!("{stdout}{stderr}");
        assert!(
            combined.contains("FALLOW_COV_BIN"),
            "error message should mention FALLOW_COV_BIN; got:\n{combined}"
        );
    }

    #[test]
    fn sidecar_exits_4_marshalled_to_cli_exit_4() {
        exit_code_case("exit-4", 4);
    }

    #[test]
    fn sidecar_exits_5_marshalled_to_cli_exit_5() {
        exit_code_case("exit-5", 5);
    }

    #[test]
    fn sidecar_exits_6_marshalled_to_cli_exit_6() {
        exit_code_case("exit-6", 6);
    }

    #[test]
    fn sidecar_protocol_mismatch_exits_4() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "protocol-mismatch");
        for arg in harness.health_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, 4,
            "protocol-version mismatch must exit 4; stdout={stdout}; stderr={stderr}"
        );
    }

    #[test]
    fn malformed_sidecar_stdout_exits_4() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "malformed-stdout");
        for arg in harness.health_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, 4,
            "non-JSON sidecar stdout must exit 4; stdout={stdout}; stderr={stderr}"
        );
    }

    #[test]
    fn bad_sidecar_signature_exits_4() {
        let harness = Harness::new();
        let mut sig_os = harness.stub_bin.as_os_str().to_os_string();
        sig_os.push(".sig");
        let sig_path = PathBuf::from(sig_os);
        fs::write(&sig_path, [0u8; 64]).expect("overwrite signature");

        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "ok");
        for arg in harness.health_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, 4,
            "bad signature must exit 4; stdout={stdout}; stderr={stderr}"
        );
    }

    #[test]
    fn capture_quality_short_renders_warning_and_upgrade_prompt_in_human_output() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "capture-quality-short");
        for arg in harness.health_args_with_format("human") {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        let combined = format!("{stdout}{stderr}");
        assert_eq!(
            code, 0,
            "short-capture happy path must exit 0; combined={combined}"
        );
        assert!(
            combined.contains("note: short capture (12 min from 1 instance)"),
            "short-capture warning banner missing; combined={combined}"
        );
        assert!(
            combined.contains("lazy-parsed scripts may not appear"),
            "lazy-parse guidance missing; combined={combined}"
        );
        assert!(
            combined.contains("captured 12 min from 1 instance."),
            "quantified upgrade prompt header missing; combined={combined}"
        );
        assert!(
            combined.contains("continuous monitoring over 30 days"),
            "upgrade prompt body missing; combined={combined}"
        );
        assert!(
            combined.contains("fallow license activate --trial"),
            "trial CTA command missing; combined={combined}"
        );
    }

    #[test]
    fn capture_quality_long_shows_neither_warning_nor_upgrade_prompt() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "capture-quality-long");
        for arg in harness.health_args_with_format("human") {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        let combined = format!("{stdout}{stderr}");
        assert_eq!(
            code, 0,
            "long-capture happy path must exit 0; combined={combined}"
        );
        assert!(
            !combined.contains("short capture"),
            "long capture must not emit the short-capture warning; combined={combined}"
        );
        assert!(
            !combined.contains("start a trial"),
            "long capture must not emit the trial CTA; combined={combined}"
        );
    }

    /// A local capture where 86 of 186 functions are untracked. The headline
    /// names the untracked share, and the source-neutral warning appears in
    /// JSON and in human output.
    #[test]
    fn untracked_heavy_capture_names_the_untracked_share() {
        let harness = Harness::new();
        for format in ["json", "human"] {
            let mut cmd = harness.fallow();
            cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
            cmd.env("FALLOW_STUB_MODE", "untracked-heavy");
            for arg in harness.health_args_with_format(format) {
                cmd.arg(arg);
            }
            let (stdout, stderr, code) = run_with(cmd);
            assert_eq!(code, 0, "{format}: stderr={stderr}");
            if format == "json" {
                let json: serde_json::Value =
                    serde_json::from_str(&stdout).expect("json output must parse");
                let codes: Vec<&str> = json
                    .pointer("/runtime_coverage/warnings")
                    .and_then(serde_json::Value::as_array)
                    .map(|warnings| {
                        warnings
                            .iter()
                            .filter_map(|warning| warning["code"].as_str())
                            .collect()
                    })
                    .unwrap_or_default();
                assert_eq!(codes, vec!["high_untracked_ratio"], "{stdout}");
            } else {
                assert!(
                    stdout.contains("98.0% of tracked; 52.7% of 186 total, 46.2% untracked"),
                    "{stdout}"
                );
                assert!(
                    stdout.contains("warning [high_untracked_ratio]"),
                    "{stdout}"
                );
            }
        }
    }

    #[test]
    fn capture_quality_short_does_not_emit_upgrade_prompt_in_json() {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "capture-quality-short");
        for arg in harness.health_args_with_format("json") {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, 0,
            "json short-capture run must exit 0; stderr={stderr}"
        );
        assert!(
            !stdout.contains("start a trial"),
            "JSON format must never include the trial CTA free text; stdout={stdout}"
        );
        let json: serde_json::Value =
            serde_json::from_str(&stdout).expect("json output must parse");
        let quality = json
            .pointer("/runtime_coverage/summary/capture_quality")
            .expect("capture_quality absent from json summary");
        assert_eq!(
            quality.get("lazy_parse_warning"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(quality.get("window_seconds"), Some(&serde_json::json!(720)));
        assert_eq!(
            quality.get("instances_observed"),
            Some(&serde_json::json!(1))
        );
    }

    /// Write a V8 dump for `tests/fixtures/runtime-optimization-targets`. The
    /// ranges are the output of `NODE_V8_COVERAGE=<dir> node src/app.js` on the
    /// fixture: `lookup` runs 200 times and calls `resolve` 3 times per call,
    /// and the loop body of `resolve` runs 4 times per call. The two counts
    /// differ, so the test shows that the ratio of a function counts its own
    /// loop, not the calls from its caller.
    fn write_optimization_dump(dir: &Path, block_coverage: bool) -> PathBuf {
        let app = fixture_path("runtime-optimization-targets").join("src/app.js");
        let url = url::Url::from_file_path(&app).expect("fixture file url");
        let dump = serde_json::json!({
            "result": [{
                "scriptId": "1",
                "url": url.as_str(),
                "functions": [
                    {
                        "functionName": "",
                        "ranges": [
                            { "startOffset": 0, "endOffset": 324, "count": 1 },
                            { "startOffset": 311, "endOffset": 323, "count": 200 }
                        ],
                        "isBlockCoverage": block_coverage
                    },
                    {
                        "functionName": "resolve",
                        "ranges": [
                            { "startOffset": 0, "endOffset": 130, "count": 600 },
                            { "startOffset": 75, "endOffset": 113, "count": 2400 },
                            { "startOffset": 99, "endOffset": 109, "count": 600 }
                        ],
                        "isBlockCoverage": block_coverage
                    },
                    {
                        "functionName": "lookup",
                        "ranges": [
                            { "startOffset": 147, "endOffset": 275, "count": 200 }
                        ],
                        "isBlockCoverage": block_coverage
                    }
                ]
            }]
        });
        let path = dir.join("coverage-optimization.json");
        fs::write(&path, serde_json::to_vec(&dump).expect("serialize dump")).expect("write dump");
        path
    }

    fn optimization_hot_paths(block_coverage: bool) -> Vec<serde_json::Value> {
        let harness = Harness::new();
        let dump = write_optimization_dump(harness.tmp.path(), block_coverage);
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "hot-from-static");
        let fixture = fixture_path("runtime-optimization-targets");
        cmd.args(["health", "--root"])
            .arg(&fixture)
            .arg("--runtime-coverage")
            .arg(&dump)
            .args(["--format", "json", "--quiet"]);
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(code, 0, "stderr={stderr}; stdout={stdout}");
        let json: serde_json::Value = serde_json::from_str(&stdout).expect("health JSON");
        json.pointer("/runtime_coverage/hot_paths")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .expect("hot paths array")
    }

    fn hot_path<'a>(hot_paths: &'a [serde_json::Value], function: &str) -> &'a serde_json::Value {
        hot_paths
            .iter()
            .find(|entry| entry["function"] == function)
            .unwrap_or_else(|| panic!("hot path {function} missing: {hot_paths:?}"))
    }

    #[test]
    fn hot_paths_rank_speed_work_by_inner_iterations_from_block_coverage() {
        let hot_paths = optimization_hot_paths(true);

        let resolve = &hot_path(&hot_paths, "resolve")["optimization_target"];
        assert_eq!(resolve["cost_basis"], "inner_iterations");
        assert_eq!(resolve["inner_iterations_per_call"], serde_json::json!(4.0));
        assert_eq!(resolve["cost_score"], 4000);
        assert_eq!(resolve["line_count"], 7);

        let lookup = &hot_path(&hot_paths, "lookup")["optimization_target"];
        assert_eq!(lookup["cost_basis"], "inner_iterations");
        assert_eq!(lookup["inner_iterations_per_call"], serde_json::json!(1.0));
        assert_eq!(lookup["cost_score"], 1000);
    }

    #[test]
    fn hot_paths_fall_back_to_cognitive_cost_without_block_coverage() {
        let hot_paths = optimization_hot_paths(false);

        let resolve = &hot_path(&hot_paths, "resolve")["optimization_target"];
        assert_eq!(resolve["cost_basis"], "cognitive");
        assert!(resolve.get("inner_iterations_per_call").is_none());
        let cognitive = resolve["cognitive"].as_u64().expect("cognitive");
        assert!(cognitive > 0, "resolve has a loop and a branch");
        assert_eq!(resolve["cost_score"].as_u64(), Some(1000 * cognitive));

        let lookup = &hot_path(&hot_paths, "lookup")["optimization_target"];
        assert_eq!(lookup["cost_basis"], "cognitive");
        assert_eq!(lookup["cognitive"], 0);
        assert_eq!(
            lookup["cost_score"], 1000,
            "a function with cognitive 0 still costs one unit per call"
        );
    }

    /// Write a project where `src/grade.test.ts` tests `grade`. Production
    /// mode keeps the test file out of discovery.
    fn write_tested_function_project(root: &Path, config: Option<&str>) {
        fs::create_dir_all(root.join("src")).expect("create src");
        fs::write(
            root.join("package.json"),
            r#"{"name":"repro","private":true,"type":"module","main":"src/index.ts","devDependencies":{"vitest":"3.2.0"}}"#,
        )
        .expect("write package.json");
        fs::write(
            root.join("src/grade.ts"),
            "export function grade(score: number): string {\n  return score > 50 ? \"pass\" : \"fail\";\n}\n",
        )
        .expect("write grade.ts");
        fs::write(
            root.join("src/index.ts"),
            "import { grade } from \"./grade\";\nconsole.log(grade(75));\n",
        )
        .expect("write index.ts");
        fs::write(
            root.join("src/grade.test.ts"),
            "import { expect, test } from \"vitest\";\nimport { grade } from \"./grade\";\n\ntest(\"grade\", () => {\n  expect(grade(95)).toBe(\"pass\");\n});\n",
        )
        .expect("write grade.test.ts");
        if let Some(config) = config {
            fs::write(root.join(".fallowrc.json"), config).expect("write config");
        }
    }

    /// Run `health --runtime-coverage` and return the test coverage evidence
    /// for the `grade` function.
    fn grade_test_coverage(harness: &Harness, root: &Path, production: bool) -> String {
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", "findings-from-static");
        cmd.arg("health")
            .arg("--root")
            .arg(root)
            .arg("--runtime-coverage")
            .arg(&harness.coverage_file)
            .args(["--format", "json", "--quiet", "--no-cache"]);
        if production {
            cmd.arg("--production");
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert!(
            code == 0 || code == 1,
            "health must run; code={code}; stderr={stderr}"
        );
        let json: serde_json::Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|err| panic!("expected JSON output; err={err}; stdout={stdout}"));
        let findings = json
            .pointer("/runtime_coverage/findings")
            .and_then(serde_json::Value::as_array)
            .unwrap_or_else(|| panic!("runtime coverage findings missing: {stdout}"));
        let grade = findings
            .iter()
            .find(|finding| finding["function"] == "grade")
            .unwrap_or_else(|| panic!("finding for `grade` missing: {stdout}"));
        grade["evidence"]["test_coverage"]
            .as_str()
            .expect("test_coverage is a string")
            .to_owned()
    }

    #[test]
    fn production_runtime_coverage_credits_the_test_files() {
        let harness = Harness::new();
        let root = harness.tmp.path().join("tested-function-project");
        write_tested_function_project(&root, None);

        assert_eq!(grade_test_coverage(&harness, &root, false), "covered");
        assert_eq!(
            grade_test_coverage(&harness, &root, true),
            "covered",
            "production mode must still credit the test file in the runtime coverage evidence"
        );
    }

    #[test]
    fn production_runtime_coverage_credits_the_test_files_without_file_scores() {
        let harness = Harness::new();
        let root = harness.tmp.path().join("tested-function-project");
        write_tested_function_project(&root, Some(r#"{"health":{"maxCrap":0}}"#));

        assert_eq!(
            grade_test_coverage(&harness, &root, true),
            "covered",
            "production mode must credit the test file when no file scores run"
        );
    }

    fn exit_code_case(mode: &str, expected: i32) {
        let harness = Harness::new();
        let mut cmd = harness.fallow();
        cmd.env("FALLOW_LICENSE", sign::mint_runtime_coverage_jwt());
        cmd.env("FALLOW_STUB_MODE", mode);
        for arg in harness.health_args() {
            cmd.arg(arg);
        }
        let (stdout, stderr, code) = run_with(cmd);
        assert_eq!(
            code, expected,
            "sidecar mode {mode} must map to CLI exit {expected}; stdout={stdout}; stderr={stderr}"
        );
    }
}
