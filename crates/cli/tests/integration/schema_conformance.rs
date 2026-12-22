//! Process-level instance conformance: real `fallow ... --format json` stdout
//! documents validated against the published `docs/output-schema.json`
//! (draft-07).
//!
//! The engine test (`crates/engine/tests/integration/schema_conformance.rs`) validates
//! the serializers in-process. This test drives the actual binary, so it also
//! covers the process-boundary work the api layer never sees: root-envelope
//! injection, telemetry `_meta`, `next_steps`, and post-pass path stripping. It
//! is the faithful home for the git-/pipeline-dependent envelopes (`audit`,
//! `audit-brief`, `decision-surface`), which are assembled from a full audit
//! run rather than a single serializer call.
//!
//! The schema is read from disk per invocation so the test tracks the committed
//! `docs/output-schema.json` without a rebuild.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests use unwrap/expect/panic to keep fixture setup and schema lookups concise"
)]

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::{configure_type_aware_sidecar, fallow_bin, git};
use serde_json::Value;
use tempfile::TempDir;

/// Path to the committed schema, resolved from this crate's manifest dir.
fn schema_path() -> PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../../docs/output-schema.json")
}

fn load_schema_root() -> Value {
    let text = std::fs::read_to_string(schema_path()).expect("read output-schema.json");
    serde_json::from_str(&text).expect("parse output-schema.json")
}

/// Build a self-contained draft-07 validator for the `FallowOutput` oneOf
/// branch pinned to `kind`, then assert `value` conforms and that its own
/// `kind` matches (so a document cannot pass against the wrong branch).
fn assert_conforms(root: &Value, kind: &str, value: &Value) {
    assert_eq!(
        value.get("kind").and_then(Value::as_str),
        Some(kind),
        "document kind must be {kind:?}, got {:?}\ndocument:\n{value}",
        value.get("kind"),
    );

    let definitions = root
        .get("definitions")
        .expect("schema has a definitions object");
    let branches = definitions
        .get("FallowOutput")
        .and_then(|f| f.get("oneOf"))
        .and_then(Value::as_array)
        .expect("FallowOutput.oneOf is an array");
    let branch = branches
        .iter()
        .find(|branch| {
            branch
                .get("allOf")
                .and_then(Value::as_array)
                .is_some_and(|parts| {
                    parts.iter().any(|part| {
                        part.get("properties")
                            .and_then(|p| p.get("kind"))
                            .and_then(|k| k.get("const"))
                            .and_then(Value::as_str)
                            == Some(kind)
                    })
                })
        })
        .unwrap_or_else(|| panic!("no FallowOutput oneOf branch declares kind {kind:?}"));

    let branch_schema = serde_json::json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "allOf": branch.get("allOf").expect("branch has an allOf"),
        "definitions": definitions,
    });
    let validator = jsonschema::draft7::new(&branch_schema)
        .unwrap_or_else(|err| panic!("compile draft-07 branch for {kind:?}: {err}"));

    let errors: Vec<String> = validator
        .iter_errors(value)
        .map(|err| format!("  at {} : {err}", err.instance_path()))
        .collect();
    assert!(
        errors.is_empty(),
        "'{kind}' stdout document does not conform to docs/output-schema.json:\n{}",
        errors.join("\n"),
    );
}

/// A small git-backed project: one entry, a dead export, a suppression marker,
/// and a feature-flag reference. Committed so `audit`/`decision-surface` have a
/// base ref; the working tree matches HEAD so those envelopes serialize their
/// empty-but-valid shape.
fn git_fixture() -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("package.json"),
        r#"{"name":"cli-conformance","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("tsconfig.json"),
        r#"{"compilerOptions":{"strict":true},"include":["src/**/*.ts"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("src/index.ts"),
        "import { used } from './lib';\n\
         if (process.env.FEATURE_ALPHA) {\n  used();\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ts"),
        "export const used = () => 42;\n\
         // fallow-ignore-next-line unused-export\n\
         export const suppressed = () => 0;\n\
         export const dead = () => 1;\n",
    )
    .unwrap();

    git(dir, &["init", "-b", "main"]);
    git(dir, &["add", "."]);
    git(dir, &["-c", "commit.gpgsign=false", "commit", "-m", "base"]);
    tmp
}

/// Run `fallow <args> --root <root> --format json --quiet`, parse stdout, and
/// validate it against the schema branch for `expected_kind`. Analysis
/// envelopes additionally receive `--no-cache`.
fn run_and_validate(schema: &Value, root: &Path, args: &[&str], expected_kind: &str) -> Value {
    run_and_validate_with(schema, root, args, expected_kind, |_| {})
}

fn run_and_validate_with(
    schema: &Value,
    root: &Path,
    args: &[&str],
    expected_kind: &str,
    configure: impl FnOnce(&mut Command),
) -> Value {
    let mut cmd = Command::new(fallow_bin());
    cmd.env("RUST_LOG", "").env("NO_COLOR", "1");
    configure(&mut cmd);
    for arg in args {
        cmd.arg(arg);
    }
    cmd.arg("--root")
        .arg(root)
        .arg("--format")
        .arg("json")
        .arg("--quiet");
    if expected_kind != "doctor" {
        cmd.arg("--no-cache");
    }
    let output = cmd.output().expect("run fallow binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!(
            "{expected_kind}: stdout is not JSON: {err}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr),
        )
    });
    assert_conforms(schema, expected_kind, &value);
    VALIDATED_KINDS.with(|kinds| kinds.borrow_mut().insert(expected_kind.to_string()));
    value
}

/// Command kinds that this suite cannot produce, with the reason.
const CONFORMANCE_EXEMPT_KINDS: &[(&str, &str)] = &[
    (
        "similar-code",
        "needs the local similar-code companion and model; the typed output is pinned by the schema drift tests",
    ),
    (
        "mutation",
        "needs an installed Vitest project to run the tests; the typed output is pinned by the schema drift tests",
    ),
];

thread_local! {
    /// The `kind` of every document that `run_and_validate_with` validated on
    /// this thread.
    static VALIDATED_KINDS: std::cell::RefCell<std::collections::BTreeSet<String>> =
        const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
}

/// Every kind and grouped kind of `COMMAND_ENVELOPES` must be in `validated`,
/// unless `CONFORMANCE_EXEMPT_KINDS` names it with a reason.
fn assert_every_command_kind_was_validated(validated: &std::collections::BTreeSet<String>) {
    for row in fallow_types::command_surfaces::COMMAND_ENVELOPES {
        for kind in std::iter::once(row.kind).chain(row.grouped_kind) {
            if CONFORMANCE_EXEMPT_KINDS
                .iter()
                .any(|(exempt, reason)| *exempt == kind && !reason.is_empty())
            {
                continue;
            }
            assert!(
                validated.contains(kind),
                "`fallow {}` writes `{kind}`, but no live document of that kind was validated; add a case to cli_json_documents_conform_to_output_schema",
                row.command
            );
        }
    }
}

#[test]
fn cli_json_documents_conform_to_output_schema() {
    let fixture = git_fixture();
    let root = fixture.path();
    let schema = load_schema_root();

    run_and_validate(&schema, root, &["project", "info"], "project-info");
    run_and_validate(&schema, root, &["fix", "--dry-run"], "fix");
    run_and_validate(
        &schema,
        root,
        &["project", "suppressions"],
        "suppression-inventory",
    );
    run_and_validate(&schema, root, &["doctor"], "doctor");
    for (kind, args) in [
        ("combined", vec![]),
        ("dead-code", vec!["dead-code"]),
        (
            "dead-code-grouped",
            vec!["dead-code", "--group-by", "directory"],
        ),
        ("architecture", vec!["architecture"]),
        (
            "architecture-grouped",
            vec!["architecture", "--group-by", "directory"],
        ),
        ("health", vec!["health"]),
        ("health", vec!["health", "--group-by", "directory"]),
        ("duplication", vec!["duplication"]),
        (
            "duplication",
            vec!["duplication", "--group-by", "directory"],
        ),
        (
            "feature-flags",
            vec!["flags", "--retirement", "--flag-age", "off"],
        ),
        ("feature-flags", vec!["flags"]),
        ("security", vec!["security"]),
        ("audit", vec!["audit", "--base", "HEAD"]),
        ("audit-brief", vec!["audit", "--brief", "--base", "HEAD"]),
    ] {
        run_and_validate(&schema, root, &args, kind);
        run_and_validate(
            &schema,
            root,
            &[args.as_slice(), &["--summary"]].concat(),
            kind,
        );
    }

    // Git-/pipeline-dependent envelopes assembled from a full audit run.
    run_and_validate(
        &schema,
        root,
        &["audit", "--decisions", "--base", "HEAD"],
        "decision-surface",
    );

    run_and_validate(
        &schema,
        root,
        &["trace", "src/lib.ts:used", "--callers"],
        "trace",
    );
    // The `--path` form is the same published envelope with its own payload
    // shape; validate the unreachable direction too, because that answer has
    // the emptiest body and is the one a schema regression would let through.
    run_and_validate(
        &schema,
        root,
        &["trace", "--path", "src/index.ts", "src/lib.ts"],
        "trace",
    );
    run_and_validate(
        &schema,
        root,
        &["trace", "--path", "src/lib.ts", "src/index.ts"],
        "trace",
    );
    run_and_validate_with(
        &schema,
        root,
        &["dead-code", "--trace", "src/lib.ts:used", "--type-aware"],
        "trace",
        configure_type_aware_sidecar,
    );
    run_and_validate(
        &schema,
        root,
        &["setup", "type-aware", "status"],
        "type-aware-status",
    );

    VALIDATED_KINDS.with(|kinds| assert_every_command_kind_was_validated(&kinds.borrow()));
}

/// The facts a run publishes about itself: `request_outcomes` and the
/// health-stage `workspace_diagnostics` kinds. Neither appears in any document
/// the case above produces, so without this their schema branches are pinned by
/// the type-derived drift gate alone and never validated against real emitted
/// output. Each case asserts the member is present, so neither can pass
/// vacuously.
#[test]
fn run_fact_documents_conform_to_output_schema() {
    let fixture = git_fixture();
    let root = fixture.path();
    let schema = load_schema_root();

    // An envelope carrying `request_outcomes`: the object is absent from every
    // document above, so without this case its schema branches are pinned only
    // by the type-derived drift gate and never validated against real emitted
    // output. Both an unapplied entry (reason and message present) and an
    // applied one (both absent) travel in this run.
    let diff = root.join("scoped.diff");
    std::fs::write(
        &diff,
        "diff --git a/src/lib.ts b/src/lib.ts\n\
         --- a/src/lib.ts\n\
         +++ b/src/lib.ts\n\
         @@ -1,1 +1,1 @@\n\
         +export const used = () => 42;\n",
    )
    .unwrap();
    let scoped = run_and_validate(
        &schema,
        root,
        &[
            "dead-code",
            "--changed-since",
            "refs/heads/does-not-exist",
            "--diff-file",
            diff.to_str().unwrap(),
        ],
        "dead-code",
    );
    assert_eq!(
        scoped["request_outcomes"]["changed-since"]["status"], "not-applied",
        "the case must carry the member it validates: {scoped}"
    );
    assert_eq!(
        scoped["request_outcomes"]["diff-filter"]["status"], "applied",
        "and both entry shapes: {scoped}"
    );

    // And one carrying the health-stage `workspace_diagnostics` kinds, which
    // are in the same position: `hotspots-skipped` needs no git repository, so
    // it is driven from a fixture that is not one.
    let non_repo = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(non_repo.path().join("src")).unwrap();
    std::fs::write(
        non_repo.path().join("package.json"),
        r#"{"name":"health-diagnostics","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        non_repo.path().join("src/index.ts"),
        "export const entry = () => 1;\n",
    )
    .unwrap();
    let degraded = run_and_validate(
        &schema,
        non_repo.path(),
        &["health", "--hotspots"],
        "health",
    );
    assert!(
        degraded["workspace_diagnostics"]
            .as_array()
            .is_some_and(|entries| entries
                .iter()
                .any(|entry| entry["kind"] == "hotspots-skipped")),
        "the case must carry the kind it validates: {degraded}"
    );
}

/// `fallow trace error` is its own published root kind. Both extremes are
/// validated: a trace that resolves something, and a trace nothing in it is
/// recognised from, which has the emptiest body and is the one a schema
/// regression would let through.
#[test]
fn trace_error_documents_conform_to_output_schema() {
    let fixture = git_fixture();
    let root = fixture.path();
    let schema = load_schema_root();

    std::fs::write(
        root.join("resolving.txt"),
        "TypeError: used is not a function\n\
         \x20   at used (src/lib.ts:1:14)\n\
         \x20   at Object.<anonymous> (src/index.ts:3:3)\n\
         \x20   at Module._compile (node:internal/modules/cjs/loader:1105:14)\n",
    )
    .unwrap();
    std::fs::write(
        root.join("unrecognised.txt"),
        "something went wrong\nsee the logs\n",
    )
    .unwrap();
    std::fs::write(root.join("empty.txt"), "").unwrap();

    for trace in ["resolving.txt", "unrecognised.txt", "empty.txt"] {
        run_and_validate(&schema, root, &["trace", "error", trace], "trace-error");
    }
}

/// The structured error envelope (`--format json` failure path) has no `kind`,
/// so it is a document-root branch (`ErrorOutput`) rather than a `FallowOutput`
/// variant. Validate a real emitted error document against the whole schema so
/// the root `oneOf` selects the error branch, and confirm a success document
/// still validates (the new branch did not break the union).
#[test]
fn error_envelope_conforms_to_output_schema() {
    let schema = load_schema_root();
    let validator = jsonschema::draft7::new(&schema).expect("compile output schema root");

    // A non-existent root is a validation error (exit 2), emitted as the JSON
    // error envelope on stdout.
    let output = Command::new(fallow_bin())
        .args(["dead-code", "--root", "/nonexistent-fallow-path-xyz"])
        .args(["--format", "json", "--quiet", "--no-cache"])
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .output()
        .expect("run fallow binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|err| panic!("error stdout is not JSON: {err}\nstdout:\n{stdout}"));

    assert_eq!(value.get("error").and_then(Value::as_bool), Some(true));
    assert!(
        value.get("kind").is_none(),
        "error envelope carries no kind"
    );
    let errors: Vec<String> = validator
        .iter_errors(&value)
        .map(|err| format!("  at {} : {err}", err.instance_path()))
        .collect();
    assert!(
        errors.is_empty(),
        "error envelope does not conform to docs/output-schema.json:\n{}",
        errors.join("\n"),
    );
}

/// The `--help` and `--version` documents are a document-root branch
/// (`InfoOutput`). Validate real documents against the whole schema.
#[test]
fn help_and_version_documents_conform_to_output_schema() {
    let schema = load_schema_root();
    let validator = jsonschema::draft7::new(&schema).expect("compile output schema root");
    for (flag, kind) in [("--help", "help"), ("--version", "version")] {
        let output = Command::new(fallow_bin())
            .args([flag, "--format", "json"])
            .env("RUST_LOG", "")
            .output()
            .expect("run fallow binary");
        let mut value: Value = serde_json::from_slice(&output.stdout).expect("stdout is JSON");
        assert_eq!(value["kind"], kind);
        let errors: Vec<String> = validator
            .iter_errors(&value)
            .map(|err| format!("  at {} : {err}", err.instance_path()))
            .collect();
        assert!(
            errors.is_empty(),
            "`{flag}` does not conform to docs/output-schema.json:\n{}",
            errors.join("\n"),
        );
        value["exit_code"] = 2.into();
        assert!(
            !validator.is_valid(&value),
            "`{flag}` is a success document, so the schema pins `exit_code` to 0",
        );
    }
}

/// `fallow config show --resolved` prints its own versioned envelope, outside the
/// `FallowOutput` union. Validate a real document against its definition, so
/// the schema cannot omit the envelope or drift from it.
#[test]
fn resolved_run_view_conforms_to_output_schema() {
    let fixture = git_fixture();
    let schema = load_schema_root();
    let definitions = schema
        .get("definitions")
        .expect("schema has a definitions object");
    let view_schema = serde_json::json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "allOf": [{ "$ref": "#/definitions/ResolvedRunView" }],
        "definitions": definitions,
    });
    assert!(
        definitions.get("ResolvedRunView").is_some(),
        "docs/output-schema.json has no ResolvedRunView definition"
    );
    let validator = jsonschema::draft7::new(&view_schema).expect("compile ResolvedRunView");

    for for_command in ["combined", "audit", "duplication"] {
        let output = Command::new(fallow_bin())
            .args([
                "config",
                "show",
                "--resolved",
                "--for",
                for_command,
                "--root",
            ])
            .arg(fixture.path())
            .args(["--format", "json", "--quiet"])
            .env("RUST_LOG", "")
            .env("NO_COLOR", "1")
            .output()
            .expect("run fallow binary");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let value: Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|err| panic!("stdout is not JSON: {err}\nstdout:\n{stdout}"));
        assert_eq!(value["kind"], "resolved-run", "{value}");
        let errors: Vec<String> = validator
            .iter_errors(&value)
            .map(|err| format!("  at {} : {err}", err.instance_path()))
            .collect();
        assert!(
            errors.is_empty(),
            "the resolved run view does not conform to docs/output-schema.json:\n{}",
            errors.join("\n"),
        );
    }
}

/// A `--kill-matrix-for` target is always `complete` or `incomplete`. The
/// schema must not offer the run-level `unavailable` state for a target.
#[test]
fn kill_matrix_target_status_allows_complete_and_incomplete_only() {
    let schema = load_schema_root();
    let definitions = &schema["definitions"];
    let reference = definitions["MutationKillMatrixTarget"]["properties"]["status"]["$ref"]
        .as_str()
        .expect("target status is a definition reference");
    let name = reference
        .strip_prefix("#/definitions/")
        .expect("local definition reference");
    let values: Vec<&str> = definitions[name]["oneOf"]
        .as_array()
        .expect("target status is a oneOf of constants")
        .iter()
        .filter_map(|branch| branch["const"].as_str())
        .collect();
    assert_eq!(values, ["complete", "incomplete"]);
}

#[test]
fn impact_mutation_json_conforms_to_output_schema() {
    let schema = load_schema_root();
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::tempdir().expect("project tempdir");
    let root = project.path().to_str().expect("utf8 root");
    let home_str = home.path().to_str().expect("utf8 home");
    let xdg = home.path().join(".config");
    let appdata = home.path().join("AppData");

    for args in [
        &["project", "impact", "enable", "--root", root, "-qfjson"][..],
        &["project", "impact", "disable", "--root", root, "-qfjson"],
        &[
            "project", "impact", "default", "on", "--root", root, "-qfjson",
        ],
        &["project", "impact", "reset", "--root", root, "-qfjson"],
    ] {
        let output = Command::new(fallow_bin())
            .args(args)
            .env("RUST_LOG", "")
            .env("NO_COLOR", "1")
            .env("HOME", home_str)
            .env("USERPROFILE", home_str)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("APPDATA", &appdata)
            .output()
            .expect("run fallow binary");
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let value: Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|err| panic!("{args:?} stdout is not JSON: {err}\nstdout:\n{stdout}"));
        assert_conforms(&schema, "impact", &value);
    }
}
