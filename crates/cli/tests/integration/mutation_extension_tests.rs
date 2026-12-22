//! Exercise both CLI builds on the same project and options.
use std::fs;
use std::path::Path;
use std::process::Command;

use ed25519_dalek::{Signer, SigningKey};
use fallow_process::extension::{ExtensionManifest, PROTOCOL_VERSION, digest_hex};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::common::{
    CommandOutput, copy_fixture, execute_command, fallow_bin, parse_json, scrub_analysis_env,
};

const OPERATOR: &str = "arithmetic-operator";

fn plan(cli: &Path, root: &Path, operator: &str, expected_exit: i32) -> Value {
    let mut command = Command::new(cli);
    scrub_analysis_env(&mut command);
    command.arg("mutation").arg("--root").arg(root).args([
        "--plan",
        "--all",
        "--operators",
        operator,
        "--no-cache",
        "--format",
        "json",
        "--quiet",
    ]);
    let output = execute_command(command);
    assert_eq!(
        output.code, expected_exit,
        "{} {}",
        output.stdout, output.stderr
    );
    let mut document = parse_json(&output);
    if expected_exit == 0 {
        assert!(document["elapsed_ms"].is_number(), "{document}");
        document["elapsed_ms"] = 0.into();
    } else {
        assert_eq!(document["error"], true, "{document}");
        assert_eq!(document["exit_code"], expected_exit);
    }
    document
}

/// The skipped section of the human output of `--plan --skipped`.
fn skipped_section(cli: &Path, root: &Path) -> String {
    let mut command = Command::new(cli);
    scrub_analysis_env(&mut command);
    command.arg("mutation").arg("--root").arg(root).args([
        "--plan",
        "--skipped",
        "--all",
        "--no-cache",
        "--quiet",
    ]);
    let output = execute_command(command);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    let start = output
        .stdout
        .find("Skipped as equivalent")
        .unwrap_or_else(|| panic!("no skipped section in {}", output.stdout));
    output.stdout[start..].to_owned()
}

/// The SARIF of a real run. The project has a `node:test` suite that kills
/// the mutant of `add` and not the mutant of `scale`.
fn run_sarif(cli: &Path, root: &Path) -> Value {
    let mut command = Command::new(cli);
    scrub_analysis_env(&mut command);
    command.arg("mutation").arg("--root").arg(root).args([
        "--all",
        "--operators",
        OPERATOR,
        "--no-cache",
        "--allow-dirty",
        "--format",
        "sarif",
        "--quiet",
    ]);
    let output = execute_command(command);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    parse_json(&output)
}

fn node_test_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    for (path, text) in [
        (
            "package.json",
            r#"{"name":"p","type":"module","main":"src/math.ts","scripts":{"test":"node --test"}}"#,
        ),
        (
            "src/math.ts",
            "export const add = (a: number, b: number) => a + b;\nexport const scale = (a: number) => a * 2;\n",
        ),
        (
            "test/math.test.ts",
            "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { add, scale } from \"../src/math.ts\";\n\ntest(\"add\", () => {\n  assert.equal(add(1, 2), 3);\n  assert.equal(scale(0), 0);\n});\n",
        ),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    project
}

fn reach_run(cli: &Path, root: &Path, args: &[&str]) -> CommandOutput {
    let mut command = Command::new(cli);
    scrub_analysis_env(&mut command);
    command.arg("mutation").arg("--root").arg(root).args(args);
    command.args(["--allow-dirty", "--quiet"]);
    execute_command(command)
}

/// Makes a reach record that is wrong, then runs `--reach-selection check`
/// with SARIF. A child process reads `pick.txt`, so the record does not know
/// that the file decides which function the test calls. The run exits 2 and
/// must leave an earlier SARIF file as it is.
fn assert_a_wrong_drop_writes_no_sarif(cli: &Path) {
    let project = node_test_project();
    let root = project.path();
    let test = r#"import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { add } from "../src/math.ts";
import { scale } from "../src/scale.ts";

test("pick", () => {
  const read = "process.stdout.write(require('node:fs').readFileSync('pick.txt', 'utf8'))";
  const pick = execFileSync(process.execPath, ["-e", read], { encoding: "utf8" });
  assert.equal(pick === "add" ? add(1, 2) : scale(0), pick === "add" ? 3 : 0);
});
"#;
    fs::write(root.join("test/math.test.ts"), test).unwrap();
    fs::write(
        root.join("src/scale.ts"),
        "export const scale = (a: number) => a * 2;\n",
    )
    .unwrap();
    fs::write(root.join("pick.txt"), "add").unwrap();
    let record = reach_run(
        cli,
        root,
        &["--all", "--reach-selection", "on", "--format", "json"],
    );
    assert_eq!(record.code, 0, "{} {}", record.stdout, record.stderr);

    fs::write(root.join("pick.txt"), "scale").unwrap();
    let sarif = root.join("mutation.sarif");
    fs::write(&sarif, "earlier").unwrap();
    let check = reach_run(
        cli,
        root,
        &[
            "src/scale.ts",
            "--reach-selection",
            "check",
            "--format",
            "sarif",
            "--output-file",
            sarif.to_str().unwrap(),
        ],
    );
    assert_eq!(check.code, 2, "{} {}", check.stdout, check.stderr);
    assert!(
        check.stderr.contains("--reach-selection check"),
        "{}",
        check.stderr
    );
    assert_eq!(check.stdout, "");
    assert_eq!(fs::read_to_string(&sarif).unwrap(), "earlier");
}

#[test]
fn a_wrong_reach_drop_writes_no_sarif() {
    assert_a_wrong_drop_writes_no_sarif(&fallow_bin());
}

fn assert_both_hosts_write_the_same_sarif(builtin: &Path, host: &Path) {
    let project = node_test_project();
    let expected = run_sarif(builtin, project.path());
    let results = expected["runs"][0]["results"].as_array().unwrap();
    assert!(!results.is_empty(), "{expected}");
    assert!(
        results
            .iter()
            .all(|result| result["locations"][0]["physicalLocation"]["region"]["startLine"] == 2),
        "{expected}"
    );
    assert_eq!(run_sarif(host, project.path()), expected);
}

fn install_binary(source: &Path, destination: &Path) {
    fs::copy(source, destination)
        .unwrap_or_else(|error| panic!("copy {}: {error}", source.display()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(destination, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[test]
#[ignore = "requires the no-default-features mutation-extension-host example and fallow-mutation"]
fn signed_mutation_extension_matches_builtin_plan() {
    let project = copy_fixture("mutation-plan");
    let builtin = fallow_bin();
    let profile = builtin.parent().unwrap();
    let installation = tempfile::tempdir().unwrap();
    let bin = installation.path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(bin, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let host = bin.join("fallow.exe");
    let suffix = std::env::consts::EXE_SUFFIX;
    install_binary(
        &profile.join(format!("examples/mutation-extension-host{suffix}")),
        &host,
    );
    let missing = plan(&host, project.path(), OPERATOR, 2);
    assert_eq!(missing["code"], "FALLOW_MUTATION_EXTENSION", "{missing}");
    assert!(
        missing["message"]
            .as_str()
            .unwrap()
            .contains("No signed fallow-mutation"),
        "{missing}"
    );

    let executable = bin.join("fallow-mutation.exe");
    install_binary(
        &profile.join(format!("fallow-mutation{suffix}")),
        &executable,
    );
    let mut manifest = ExtensionManifest {
        schema_version: 1,
        extension_name: "fallow-mutation".into(),
        reserved_commands: vec!["mutation".into()],
        binary_rel_path: "fallow-mutation.exe".into(),
        binary_sha256: digest_hex(Sha256::new().chain_update(fs::read(executable).unwrap())),
        protocol_version: PROTOCOL_VERSION,
        signature: String::new(),
    };
    let payload = manifest.canonical_payload().unwrap();
    let file = tempfile::Builder::new()
        .suffix(".fallow-extension.json")
        .tempfile_in(bin)
        .unwrap();
    let mut sign = |seed| {
        let key = SigningKey::from_bytes(&[seed; 32]);
        manifest.signature = format!("{:x}", key.sign(&payload));
        fs::write(file.path(), serde_json::to_vec(&manifest).unwrap()).unwrap();
    };
    sign(9);
    let invalid = plan(&host, project.path(), OPERATOR, 2);
    assert_eq!(invalid["code"], "FALLOW_MUTATION_EXTENSION", "{invalid}");
    assert!(
        invalid["message"]
            .as_str()
            .unwrap()
            .contains("Invalid extension signature"),
        "{invalid}"
    );

    sign(7);
    let rejected = plan(&host, project.path(), "unknown-operator", 2);
    assert_eq!(
        rejected["code"], "FALLOW_INVALID_MUTATION_REQUEST",
        "{rejected}"
    );

    let expected = plan(&builtin, project.path(), OPERATOR, 0);
    assert_eq!(expected["kind"], "mutation-plan");
    assert!(
        expected["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|mutant| mutant["function"] == "add"
                && mutant["operator"] == OPERATOR
                && mutant["disposition"] == "planned"),
        "{expected}"
    );
    assert_eq!(plan(&host, project.path(), OPERATOR, 0), expected);

    fs::write(
        project.path().join("src/equivalent.ts"),
        "export const same = (x: number) => x * 1;\n",
    )
    .unwrap();
    let section = skipped_section(&builtin, project.path());
    assert!(
        section.contains("  identity-operand       1\n"),
        "{section}"
    );
    assert!(section.contains("src/equivalent.ts:1:38"), "{section}");
    assert_eq!(skipped_section(&host, project.path()), section);

    assert_both_hosts_write_the_same_sarif(&builtin, &host);
    assert_a_wrong_drop_writes_no_sarif(&host);
}
