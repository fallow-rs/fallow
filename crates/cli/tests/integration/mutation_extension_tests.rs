//! Exercise both CLI builds on the same project and options.
use std::fs;
use std::path::Path;
use std::process::Command;

use ed25519_dalek::{Signer, SigningKey};
use fallow_process::extension::{ExtensionManifest, PROTOCOL_VERSION, digest_hex};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::common::{copy_fixture, execute_command, fallow_bin, parse_json, scrub_analysis_env};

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
            "export const add = (a: number, b: number) => a + b;\nexport const scale = (a: number) => a * 1;\n",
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

    let project = node_test_project();
    let expected = run_sarif(&builtin, project.path());
    let results = expected["runs"][0]["results"].as_array().unwrap();
    assert!(!results.is_empty(), "{expected}");
    assert!(
        results
            .iter()
            .all(|result| result["locations"][0]["physicalLocation"]["region"]["startLine"] == 2),
        "{expected}"
    );
    assert_eq!(run_sarif(&host, project.path()), expected);
}
