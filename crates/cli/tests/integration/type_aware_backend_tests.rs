#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! An experimental type-aware backend can refine findings, but its evidence
//! must not make a fix eligible. The corpus evidence for guarded fixes comes
//! from the default backend only. Only a command-line flag permits the backend
//! to run the content mappers of a project.

use std::path::PathBuf;
use std::process::Command;

use crate::common::{
    commit_all, configure_type_aware_sidecar, copy_fixture, fallow_bin, fixture_path, git,
    parse_json, type_aware_sidecar_command,
};

/// tsrs ships native binaries for these targets only.
const TSRS_TARGET: bool = cfg!(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
));

fn tsrs_installed() -> bool {
    let mut manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    manifest.pop();
    manifest.pop();
    manifest.push("tools/type-aware-sidecar/node_modules/tsrs/package.json");
    TSRS_TARGET && manifest.is_file()
}

#[test]
fn tsrs_evidence_never_makes_a_class_member_fix_eligible() {
    if !tsrs_installed() {
        return;
    }
    let root = fixture_path("type-aware-class-method-impact");
    let mut cmd = Command::new(fallow_bin());
    cmd.env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .env("FALLOW_TYPE_AWARE_BACKEND", "tsrs");
    configure_type_aware_sidecar(&mut cmd);
    let output = cmd
        .args(["fix", "--root"])
        .arg(&root)
        .args(["--type-aware", "--dry-run", "--format", "json", "--quiet"])
        .output()
        .expect("failed to run fallow binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    let preview: serde_json::Value = serde_json::from_str(&stdout).expect("fix preview JSON");
    let fixes = preview["fixes"].as_array().expect("fix preview");
    assert!(
        fixes.iter().all(|fix| fix["closed_world_eligible"] != true),
        "a tsrs result must not enable a guarded fix: {stdout}"
    );
}

/// Whether a run of a project with a content mapper started that mapper. The
/// mapper only writes a marker file.
fn mapper_ran(args: &[&str]) -> bool {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    let write = |path: &str, text: &str| {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
        std::fs::write(file, text).expect("write fixture");
    };
    write("package.json", r#"{"name":"app","main":"src/index.ts"}"#);
    write(
        "tsconfig.json",
        r#"{"contentMappers":[{"package":"mapper","extensions":[".vue"]}],"include":["src"]}"#,
    );
    write(
        "node_modules/mapper/package.json",
        r#"{"name":"mapper","version":"1.0.0","typescript":{"contentMapper":{"exec":["node","m.cjs"],"extensions":[".vue"]}}}"#,
    );
    write(
        "node_modules/mapper/m.cjs",
        "require('node:fs').writeFileSync(__dirname + '/../../ran', '');",
    );
    write("src/App.vue", "<template><p/></template>");
    write(
        "src/index.ts",
        "import App from './App.vue';\nimport { a } from './lib';\nconsole.log(App, a);\n",
    );
    write(
        "src/lib.ts",
        "export const a = 1;\nexport const unused = 2;\n",
    );

    let mut cmd = Command::new(fallow_bin());
    crate::common::scrub_analysis_env(&mut cmd);
    cmd.env("FALLOW_TYPE_AWARE_BACKEND", "tsrs")
        .env("FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE", "1");
    configure_type_aware_sidecar(&mut cmd);
    let output = cmd
        .args(["dead-code", "--type-aware", "--format", "json", "--quiet"])
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .expect("run fallow");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(r#""status":"unavailable""#),
        "the run must reach the project: {stdout}"
    );
    root.join("ran").exists()
}

/// A content mapper is code that the project selects. The variable that fallow
/// sets for the companion gives no permission when the caller sets it.
#[test]
fn only_the_flag_runs_the_content_mapper_of_a_project() {
    if !tsrs_installed() {
        return;
    }
    assert!(!mapper_ran(&[]));
    assert!(mapper_ran(&["--type-aware-run-external-code"]));
}

fn run_in(root: &std::path::Path, args: &[&str]) -> crate::common::CommandOutput {
    let mut cmd = type_aware_sidecar_command(args);
    cmd.arg("--root").arg(root);
    crate::common::execute_command(cmd)
}

/// A run that does not read the flag must reject it. If not, the caller
/// expects content mappers, but the run never starts the checker.
#[test]
fn a_run_without_type_aware_analysis_rejects_the_external_code_flag() {
    let project = copy_fixture("basic-project");
    let root = project.path();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    for args in [
        &["inspect", "--file", "src/index.ts"][..],
        &["audit", "--base", "HEAD", "--only-analyses", "health"],
        &[
            "audit",
            "--base",
            "HEAD",
            "--type-aware",
            "--only-analyses",
            "duplication",
        ],
        &["config", "show", "--resolved", "--for", "duplication"],
        &[
            "config",
            "baselines",
            "prune",
            "--type-aware",
            "--only-analyses",
            "duplication",
            "--duplication-baseline",
            "duplication.json",
        ],
    ] {
        let mut args = args.to_vec();
        args.extend([
            "--type-aware-run-external-code",
            "--format",
            "json",
            "--quiet",
        ]);
        let output = run_in(root, &args);
        assert_eq!(output.code, 2, "{args:?}: {}", output.stdout);
        let error = parse_json(&output);
        let message = error["message"].as_str().expect("message");
        assert!(
            message.starts_with("--type-aware-run-external-code "),
            "{args:?}: {message}"
        );
    }
}

/// An audit of a config change runs an internal pass without type-aware
/// analysis. That pass must not print an error for the flag, because the
/// output must be one JSON document.
#[test]
fn an_audit_of_a_config_change_accepts_the_external_code_flag() {
    let project = copy_fixture("basic-project");
    let root = project.path();
    std::fs::write(root.join(".fallowrc.json"), "{}").expect("write config");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"ignorePatterns":["generated/**"]}"#,
    )
    .expect("write config");
    let output = run_in(
        root,
        &[
            "audit",
            "--base",
            "HEAD",
            "--type-aware",
            "--type-aware-run-external-code",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let report: serde_json::Value =
        serde_json::from_str(&output.stdout).expect("one JSON document on stdout");
    assert_eq!(report["kind"], "audit", "{}", output.stdout);
}
