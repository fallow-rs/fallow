#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! An experimental type-aware backend can refine findings, but its evidence
//! must not make a fix eligible. The corpus evidence for guarded fixes comes
//! from the default backend only.

use std::path::PathBuf;
use std::process::Command;

use crate::common::{configure_type_aware_sidecar, fallow_bin, fixture_path};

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

#[cfg(unix)]
#[test]
fn run_external_code_is_off_by_default_and_forwarded_only_by_cli_or_env() {
    use std::os::unix::fs::PermissionsExt;

    let project = tempfile::tempdir().expect("temp project");
    std::fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"ext-code-test","private":true,"main":"src/index.ts"}"#,
    )
    .expect("package.json");
    std::fs::write(
        project.path().join("tsconfig.json"),
        r#"{"include":["src"]}"#,
    )
    .expect("tsconfig");
    std::fs::write(
        project.path().join("src/index.ts"),
        "import { used } from './lib';\nconsole.log(used);\n",
    )
    .expect("src/index.ts");
    std::fs::write(
        project.path().join("src/lib.ts"),
        "export const used = 1;\nexport const unused = 2;\n",
    )
    .expect("src/lib.ts");

    let sidecar_dir = tempfile::tempdir().expect("sidecar dir");
    let capture_path = sidecar_dir.path().join("captured-env.txt");
    let sidecar = sidecar_dir.path().join("capture-sidecar.sh");
    std::fs::write(
        &sidecar,
        format!(
            "#!/bin/sh\nprintf '%s' \"${{FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE:-UNSET}}\" > '{}'\necho 'capture stub exit' >&2\nexit 1\n",
            capture_path.display()
        ),
    )
    .expect("write stub");
    let mut perms = std::fs::metadata(&sidecar).expect("meta").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&sidecar, perms).expect("chmod");

    let run = |extra_args: &[&str], env_value: Option<&str>| {
        let _ = std::fs::remove_file(&capture_path);
        let mut cmd = Command::new(fallow_bin());
        cmd.env("RUST_LOG", "")
            .env("NO_COLOR", "1")
            .env("FALLOW_TYPE_AWARE_BIN", &sidecar)
            .env_remove("FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE");
        if let Some(val) = env_value {
            cmd.env("FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE", val);
        }
        let output = cmd
            .args(["dead-code", "--root"])
            .arg(project.path())
            .args(["--type-aware", "--format", "json", "--quiet"])
            .args(extra_args)
            .output()
            .expect("run fallow");
        let captured = std::fs::read_to_string(&capture_path).ok();
        (output, captured)
    };

    // 1. Default off: sidecar never sees FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE.
    let (_, captured_default) = run(&[], None);
    assert_eq!(captured_default.as_deref(), Some("UNSET"));

    // 2. CLI flag opt-in: sidecar sees FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE=1.
    let (_, captured_flag) = run(&["--type-aware-run-external-code"], None);
    assert_eq!(captured_flag.as_deref(), Some("1"));

    // 3. Env var opt-in: sidecar sees FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE=1.
    let (_, captured_env) = run(&[], Some("true"));
    assert_eq!(captured_env.as_deref(), Some("1"));

    // 4. Invalid env var value exits with code 2 before starting sidecar.
    let (invalid_output, captured_invalid) = run(&[], Some("maybe"));
    assert_eq!(invalid_output.status.code(), Some(2));
    assert!(captured_invalid.is_none());
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&invalid_output.stdout),
        String::from_utf8_lossy(&invalid_output.stderr)
    );
    assert!(
        combined.contains("FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE"),
        "expected env var name in error: {combined}"
    );
}

#[test]
fn config_file_cannot_enable_type_aware_run_external_code() {
    let project = tempfile::tempdir().expect("temp project");
    std::fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    std::fs::write(project.path().join("src/index.ts"), "export const a = 1;\n")
        .expect("src/index.ts");
    std::fs::write(
        project.path().join(".fallowrc.json"),
        r#"{"typeAware":{"enabled":true,"runExternalCode":true}}"#,
    )
    .expect("write config");

    let output = Command::new(fallow_bin())
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .env_remove("FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE")
        .args(["dead-code", "--root"])
        .arg(project.path())
        .args(["--format", "json", "--quiet"])
        .output()
        .expect("run fallow");

    assert_eq!(
        output.status.code(),
        Some(2),
        "config file must reject runExternalCode as an unknown field"
    );
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("runExternalCode") || combined.contains("unknown field"),
        "expected unknown field rejection, got: {combined}"
    );
}
