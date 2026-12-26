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

    let errors = conformance_errors(root, kind, value);
    assert!(
        errors.is_empty(),
        "'{kind}' stdout document does not conform to docs/output-schema.json:\n{}",
        errors.join("\n"),
    );
}

/// The errors of `value` against the `FallowOutput` branch of `kind`.
fn conformance_errors(root: &Value, kind: &str, value: &Value) -> Vec<String> {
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

    validator
        .iter_errors(value)
        .map(|err| format!("  at {} : {err}", err.instance_path()))
        .collect()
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
    assert_exit_code_matches(&value, output.status);
    VALIDATED_KINDS.with(|kinds| kinds.borrow_mut().insert(expected_kind.to_string()));
    value
}

/// The `exit_code` of a document is the exit status of the process.
fn assert_exit_code_matches(value: &Value, status: std::process::ExitStatus) {
    assert_eq!(
        value["exit_code"].as_i64(),
        status.code().map(i64::from),
        "`exit_code` must be the exit status of the process: {value}"
    );
}

/// A review envelope states the exit code of its run. A render of a saved
/// report gives the same envelope, so it keeps the code of the saved run.
#[test]
fn review_envelopes_state_the_exit_code_of_the_run() {
    let fixture = git_fixture();
    let root = fixture.path();
    let library = root.join("src/lib.ts");
    let mut source = std::fs::read_to_string(&library).unwrap();
    source.push_str("export const added = () => 2;\n");
    std::fs::write(&library, source).unwrap();
    let saved = root.join("saved.json");
    let run = |args: &[&str], format: &str| {
        let output = Command::new(fallow_bin())
            .env("RUST_LOG", "")
            .args(args)
            .args(["--format", format, "--quiet", "--root"])
            .arg(root)
            .output()
            .expect("run fallow binary");
        let document: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?} {format}: {error}: {output:?}"));
        (document, output)
    };

    for (args, code) in [
        (&["dead-code"][..], 1),
        (&["dead-code", "--report-only"], 0),
        (&["dead-code", "--base", "missing-ref"], 2),
        (&[], 1),
        (&["audit", "--base", "HEAD"], 1),
    ] {
        let (report, output) = run(args, "json");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {report}");
        std::fs::write(&saved, &output.stdout).unwrap();
        for format in ["review-github", "review-gitlab"] {
            let (review, output) = run(args, format);
            assert_eq!(output.status.code(), Some(code), "{args:?} {format}");
            assert_exit_code_matches(&review, output.status);

            let from = ["report", "--from", saved.to_str().unwrap()];
            let (render, output) = run(&from, format);
            assert!(output.status.success(), "{args:?} {format}: {output:?}");
            assert_eq!(render["exit_code"], code, "saved {args:?} {format}");
        }
    }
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

/// The schema accepts a report with one section of the shared analysis only when
/// `skipped` names the absent section and no present section.
#[test]
fn the_schema_ties_the_sections_to_the_skipped_list() {
    let schema = load_schema_root();
    let project = git_fixture();
    let root = project.path();
    // An audit without a changed file has no section.
    std::fs::write(root.join("src/added.ts"), "export const added = 1;\n").unwrap();
    for (kind, command) in [
        ("combined", &[][..]),
        ("audit", &["audit", "--base", "HEAD"]),
    ] {
        for (selector, present, absent) in [
            ("--only-analyses", "architecture", "dead_code"),
            ("--skip-analyses", "dead_code", "architecture"),
        ] {
            for summary in [&[][..], &["--summary"]] {
                let args = [command, &[selector, "architecture"], summary].concat();
                let report = run_and_validate(&schema, root, &args, kind);
                assert!(report.get(present).is_some(), "{args:?}: {report}");
                assert!(report.get(absent).is_none(), "{args:?}: {report}");
                let mut unnamed = report.clone();
                unnamed.as_object_mut().unwrap().remove("skipped");
                let mut named = report;
                named["skipped"]
                    .as_array_mut()
                    .unwrap()
                    .push(serde_json::json!({
                        "analysis": present.replace('_', "-"),
                        "reason": "not-requested"
                    }));
                for document in [unnamed, named] {
                    assert!(
                        !conformance_errors(&schema, kind, &document).is_empty(),
                        "{args:?}: the schema accepts sections that disagree with `skipped`: {document}"
                    );
                }
            }
        }
    }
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
         @@ -0,0 +1,1 @@\n\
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

    assert_exit_code_matches(&value, output.status);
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
        assert_exit_code_matches(&value, output.status);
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

/// `fallow config show --resolved` prints the `resolved-run` envelope. Validate
/// a document of three commands against the definition, because each command
/// fills another part of the settings.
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
        assert_exit_code_matches(&value, output.status);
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

/// The root kinds that no test of this file validates against a live document,
/// each with the reason. `CONFORMANCE_EXEMPT_KINDS` holds the command kinds.
#[cfg(feature = "connect")]
const KINDS_WITHOUT_A_LIVE_DOCUMENT: &[(&str, &str)] = &[
    (
        "coverage-analyze",
        "needs the runtime coverage companion; the coverage analyze tests drive it",
    ),
    (
        "review-reconcile",
        "needs the review comments of a provider; the ci reconcile tests drive it",
    ),
    (
        "review-walkthrough-validation",
        "needs the judgment document of an agent for the same graph snapshot; the walkthrough tests drive it",
    ),
    (
        "security-survivors",
        "needs a candidate document and a verdict document; the security survivor tests drive it",
    ),
    (
        "similar-code-inspect",
        "needs a candidate of the local similar-code companion",
    ),
    (
        "similar-code-review",
        "needs a candidate document of the local similar-code companion",
    ),
    (
        "similar-code-status",
        "needs the local similar-code companion",
    ),
    (
        "similar-code-cache-clear",
        "needs the vector cache of the local similar-code companion",
    ),
    (
        "mutation-plan",
        "needs an installed Vitest project; the mutation tests drive it",
    ),
    ("mutation-inspect", "needs a saved mutation report"),
    ("mutation-tasks", "needs a saved mutation report"),
    ("mutation-claims", "runs the tests of an installed project"),
    ("mutation-laws", "runs the tests of an installed project"),
    (
        "mutation-verify-tests",
        "runs the tests of an installed project",
    ),
    (
        "license-activate",
        "needs a license that the private key signed; it prints the `license-status` definition",
    ),
    (
        "license-refresh",
        "needs a license that the private key signed; it prints the `license-status` definition",
    ),
    (
        "cloud-login",
        "with JSON output the command needs a terminal, because a person approves the code",
    ),
];

/// The root kinds that another test of this file validates.
#[cfg(feature = "connect")]
const KINDS_OF_OTHER_TESTS: &[(&str, &str)] = &[
    (
        "trace-error",
        "trace_error_documents_conform_to_output_schema",
    ),
    ("impact", "impact_mutation_json_conforms_to_output_schema"),
    ("combined", "cli_json_documents_conform_to_output_schema"),
    ("audit-brief", "cli_json_documents_conform_to_output_schema"),
    ("trace", "cli_json_documents_conform_to_output_schema"),
    (
        "project-info",
        "cli_json_documents_conform_to_output_schema",
    ),
    (
        "decision-surface",
        "cli_json_documents_conform_to_output_schema",
    ),
    (
        "suppression-inventory",
        "cli_json_documents_conform_to_output_schema",
    ),
    ("doctor", "cli_json_documents_conform_to_output_schema"),
    (
        "type-aware-status",
        "cli_json_documents_conform_to_output_schema",
    ),
];

/// A git project with an external plugin, a rule pack, a boundary, a stale
/// baseline and a config, so that each setup and maintenance report has rows.
#[cfg(feature = "connect")]
fn maintenance_fixture() -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let write = |path: &str, content: &str| {
        let file = tmp.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    };
    write(
        "package.json",
        r#"{"name":"cli-maintenance","main":"src/index.ts","dependencies":{"react":"1.0.0"}}"#,
    );
    write("tsconfig.json", "{}");
    write(
        "src/index.ts",
        "import { a } from './domain/a';\nconsole.log(a);\n",
    );
    write(
        "src/domain/a.ts",
        "export const a = 1;\nexport const dead = 2;\n",
    );
    write("feature/manifest.json", r#"{"entry":"src/index.ts"}"#);
    write(
        "packs/team.json",
        r#"{"version":1,"name":"team","description":"Team rules","rules":[
            {"id":"no-console","kind":"banned-call","callees":["console.*"],"message":"Use the logger"},
            {"id":"no-moment","kind":"banned-import","specifiers":["moment"],"allowNames":["Moment"]},
            {"id":"proofs","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}
        ]}"#,
    );
    write(
        "plugins/active.json",
        r#"{"name":"active","enablers":["react"],"manifestEntries":[
            {"manifests":"**/manifest.json","entries":[{"path":"${entry}"},{"path":"${typo}"}]},
            {"manifests":"none.json","entries":[{"path":"x.ts"}]}
        ]}"#,
    );
    write(
        "plugins/inactive.json",
        r#"{"name":"inactive","enablers":["not-installed"]}"#,
    );
    write(
        ".fallowrc.json",
        r#"{"rulePacks":["packs/team.json"],
            "plugins":["plugins/active.json","plugins/inactive.json"],
            "boundaries":{"zones":[{"name":"domain","patterns":["src/domain/**"]}],
                          "rules":[{"from":"domain","allow":[]}]}}"#,
    );
    write(
        "stale.json",
        r#"{"baselines":{"deadCode":"dead-code-baseline.json"}}"#,
    );
    git(tmp.path(), &["init", "-b", "main"]);
    git(tmp.path(), &["add", "."]);
    git(
        tmp.path(),
        &["-c", "commit.gpgsign=false", "commit", "-m", "base"],
    );
    tmp
}

/// Give the command its own home, so that no test reads or changes the agent
/// setup, the license, the credentials or the telemetry setting of the user.
/// `FALLOW_TELEMETRY=inspect` prints each event to stderr and sends nothing.
#[cfg(feature = "connect")]
fn isolate_home(cmd: &mut Command, home: &Path) {
    for name in [
        "CI",
        "CLAUDECODE",
        "CLAUDE_CODE_CHILD_SESSION",
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "COPILOT_HOME",
        "DO_NOT_TRACK",
        "FALLOW_API_KEY",
        "FALLOW_LICENSE",
        "FALLOW_LICENSE_PATH",
        "FALLOW_TELEMETRY_DISABLED",
        "GROK_HOME",
    ] {
        cmd.env_remove(name);
    }
    cmd.env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("APPDATA", home.join("AppData"))
        .env("FALLOW_CREDENTIAL_STORE", "file")
        .env("FALLOW_TELEMETRY", "inspect");
}

/// Run a command and validate its document against the branch of a kind.
#[cfg(feature = "connect")]
type RunReport<'a> = dyn Fn(&[&str], &str) -> Value + 'a;

#[cfg(feature = "connect")]
fn validate_read_only_reports(run: &RunReport<'_>) {
    run(&["explain", "unused-export"], "explain");
    run(&["inspect", "--file", "src/domain/a.ts"], "inspect-target");
    run(&["project", "boundaries"], "list-boundaries");
    run(&["project", "workspaces"], "list-workspaces");
    run(&["project", "impact", "--all"], "impact-cross-repo");
    run(&["security", "blind-spots"], "security-blind-spots");
    run(
        &["audit", "--walkthrough-guide", "--base", "HEAD"],
        "review-walkthrough-guide",
    );

    run(&["coverage", "setup"], "coverage-setup");
}

#[cfg(feature = "connect")]
fn validate_config_reports(run: &RunReport<'_>) {
    let guard = run(&["guard", "src/domain/a.ts", "src/new.ts"], "guard");
    assert_eq!(guard["files"].as_array().map(Vec::len), Some(2), "{guard}");
    run(&["config", "show", "--resolved"], "resolved-run");
    let plugins = run(&["config", "plugins"], "plugin-check");
    assert!(
        plugins["plugins"][0]["manifest_rules"][0]["matched"][0]["seeded"][0].is_object()
            && plugins["plugins"][0]["manifest_rules"][0]["warnings"][0].is_object()
            && plugins["plugins"][1]["activation_requirement"].is_string(),
        "the case must hold an active and an inactive plugin: {plugins}"
    );
    let packs = run(&["config", "rule-pack", "list"], "rule-pack-list");
    assert_eq!(
        packs["packs"][0]["rules"].as_array().map(Vec::len),
        Some(3),
        "{packs}"
    );
    let tested = run(&["config", "rule-pack", "test"], "rule-pack-test");
    assert!(tested["findings"][0].is_object(), "{tested}");
    run(
        &["config", "rule-pack", "init", "fresh", "--no-config"],
        "rule-pack-init",
    );
    let migrated = run(&["migrate", "v4"], "migrate-v4");
    assert_eq!(migrated["dry_run"], true, "{migrated}");
    let recommended = run(&["setup", "recommend"], "recommendation");
    assert!(recommended["decisions"][0].is_object(), "{recommended}");
}

#[cfg(feature = "connect")]
fn validate_baseline_and_cache_reports(run: &RunReport<'_>, root: &Path) {
    // A save, then a fix: the baseline keeps an entry that matches nothing.
    run(
        &["dead-code", "--save-baseline", "dead-code-baseline.json"],
        "dead-code",
    );
    std::fs::write(root.join("src/domain/a.ts"), "export const a = 1;\n").unwrap();
    let baselines = run(
        &[
            "config",
            "baselines",
            "prune",
            "--check",
            "--config",
            "stale.json",
        ],
        "baselines-prune",
    );
    assert!(
        baselines["files"][0]["removed"][0].is_object() && baselines["actions"][0].is_object(),
        "the case must hold a stale entry: {baselines}"
    );

    run(&["config", "cache", "status"], "cache-status");
    run(
        &["config", "cache", "prune", "--dry-run"],
        "audit-cache-prune",
    );
    run(
        &["config", "cache", "clear", "--dry-run"],
        "audit-cache-remove",
    );
}

#[cfg(feature = "connect")]
fn validate_setup_reports(run: &RunReport<'_>) {
    let installed = run(
        &[
            "setup",
            "agent",
            "install",
            "--harness",
            "claude",
            "--harness",
            "codex",
        ],
        "agent-install",
    );
    assert!(installed["steps"][0].is_object(), "{installed}");
    let status = run(&["setup", "agent", "status"], "agent-status");
    assert!(status["surfaces"][0].is_object(), "{status}");
    run(&["setup", "agent", "uninstall"], "agent-uninstall");
    for target in ["git", "agent"] {
        run(
            &["setup", "hooks", "install", "--target", target],
            "hooks-install",
        );
        run(&["setup", "hooks", "status"], "hooks-status");
        run(
            &["setup", "hooks", "uninstall", "--target", target],
            "hooks-uninstall",
        );
    }
}

#[cfg(feature = "connect")]
fn validate_account_reports(run: &RunReport<'_>) {
    run(&["license", "status"], "license-status");
    run(&["license", "deactivate"], "license-deactivate");
    run(&["cloud", "logout"], "cloud-logout");
    let feedback = run(&["feedback", "The report is clear"], "feedback");
    assert_eq!(
        feedback["feedback"]["status"], "preview",
        "the test must not file an issue: {feedback}"
    );
    run(&["telemetry", "status"], "telemetry-status");
    run(&["telemetry", "enable"], "telemetry-enable");
    run(&["telemetry", "disable"], "telemetry-disable");
    run(&["telemetry", "inspect"], "telemetry-inspect");
    run(
        &["telemetry", "inspect", "--example"],
        "telemetry-inspect-example",
    );
}

/// `--format review-github` prints JSON without `--format json`. The envelope
/// gives `exit_code` 0 also when a gate fails (issue #7191), so this function
/// does not compare it with the exit status.
#[cfg(feature = "connect")]
fn validate_review_envelope(schema: &Value, root: &Path, home: &Path) {
    let mut review = Command::new(fallow_bin());
    isolate_home(&mut review, home);
    let output = review
        .args(["dead-code", "--format", "review-github", "--quiet"])
        .arg("--root")
        .arg(root)
        .env("RUST_LOG", "")
        .output()
        .expect("run fallow binary");
    let review: Value = serde_json::from_slice(&output.stdout).expect("review envelope is JSON");
    assert_conforms(schema, "review-envelope", &review);
    assert_exit_code_matches(&review, output.status);
    VALIDATED_KINDS.with(|kinds| kinds.borrow_mut().insert("review-envelope".to_string()));
}

/// Every root kind of the schema has a live document in this file, or an
/// entry with the reason that it has none. The setup, config, license, cloud
/// and telemetry reports have no analysis payload, so this is the only test
/// that compares their output with the schema.
#[cfg(feature = "connect")]
#[test]
fn every_schema_kind_has_a_live_document_or_a_reason() {
    let schema = load_schema_root();
    let fixture = maintenance_fixture();
    let root = fixture.path();
    let home = TempDir::new().expect("home temp dir");
    let run = |args: &[&str], kind: &str| {
        run_and_validate_with(&schema, root, args, kind, |cmd| {
            isolate_home(cmd, home.path());
            cmd.current_dir(root);
        })
    };

    validate_read_only_reports(&run);
    validate_review_envelope(&schema, root, home.path());
    validate_config_reports(&run);
    validate_baseline_and_cache_reports(&run, root);
    validate_setup_reports(&run);
    validate_account_reports(&run);

    VALIDATED_KINDS
        .with(|kinds| assert_every_schema_kind_is_accounted_for(&schema, &kinds.borrow()));
}

/// The schema tells a field that is `null` from a field that is absent. A
/// field that the command always prints is required, and a field that the
/// command can omit is never `null`.
#[cfg(feature = "connect")]
#[test]
fn the_schema_tells_a_null_field_from_an_absent_field() {
    let schema = load_schema_root();
    let fixture = maintenance_fixture();
    let home = TempDir::new().expect("home temp dir");
    let run = |args: &[&str], kind: &str| {
        run_and_validate_with(&schema, fixture.path(), args, kind, |cmd| {
            isolate_home(cmd, home.path());
        })
    };
    let license = run(&["license", "status"], "license-status");
    let removal = run(&["license", "deactivate"], "license-deactivate");
    let install = run(
        &["setup", "agent", "install", "--harness", "claude"],
        "agent-install",
    );
    let status = run(&["setup", "agent", "status"], "agent-status");
    let plugins = run(&["config", "plugins"], "plugin-check");

    for (document, kind, parent, fields) in [
        (
            &license,
            "license-status",
            "",
            &["tier", "seats", "days_until_expiry", "days_since_expiry"][..],
        ),
        (&install, "agent-install", "/steps/0", &["harness"]),
    ] {
        for field in fields {
            let mut changed = document.clone();
            let removed = object_at(&mut changed, parent).remove(*field);
            assert!(
                removed.is_some(),
                "`{kind}` must print `{field}`: {document}"
            );
            assert!(
                !conformance_errors(&schema, kind, &changed).is_empty(),
                "the schema must reject `{kind}` without `{parent}/{field}`"
            );
            let mut changed = document.clone();
            object_at(&mut changed, parent).insert((*field).to_string(), Value::Null);
            assert_conforms(&schema, kind, &changed);
        }
    }
    for (document, kind, parent, fields) in [
        (&removal, "license-deactivate", "", &["removed"][..]),
        (
            &install,
            "agent-install",
            "/steps/0",
            &["path", "reason", "detail"],
        ),
        (
            &status,
            "agent-status",
            "/surfaces/0",
            &["harness", "detail"],
        ),
        (
            &plugins,
            "plugin-check",
            "/plugins/0",
            &["activation_requirement", "active_in", "manifest_rules"],
        ),
    ] {
        for field in fields {
            let mut changed = document.clone();
            object_at(&mut changed, parent).remove(*field);
            assert_conforms(&schema, kind, &changed);
            object_at(&mut changed, parent).insert((*field).to_string(), Value::Null);
            assert!(
                !conformance_errors(&schema, kind, &changed).is_empty(),
                "the schema must reject `null` for `{kind}` at `{parent}/{field}`"
            );
        }
    }
}

#[cfg(feature = "connect")]
fn object_at<'a>(document: &'a mut Value, pointer: &str) -> &'a mut serde_json::Map<String, Value> {
    document
        .pointer_mut(pointer)
        .and_then(Value::as_object_mut)
        .unwrap_or_else(|| panic!("no object at `{pointer}`"))
}

#[cfg(feature = "connect")]
fn assert_every_schema_kind_is_accounted_for(
    schema: &Value,
    validated: &std::collections::BTreeSet<String>,
) {
    let commands: Vec<&str> = fallow_types::command_surfaces::COMMAND_ENVELOPES
        .iter()
        .flat_map(|row| std::iter::once(row.kind).chain(row.grouped_kind))
        .collect();
    let listed: Vec<&str> = KINDS_WITHOUT_A_LIVE_DOCUMENT
        .iter()
        .chain(KINDS_OF_OTHER_TESTS)
        .chain(CONFORMANCE_EXEMPT_KINDS)
        .map(|(kind, _)| *kind)
        .collect();
    let kinds: Vec<&str> = schema["definitions"]["FallowOutput"]["oneOf"]
        .as_array()
        .expect("FallowOutput.oneOf is an array")
        .iter()
        .map(|branch| {
            branch["allOf"][1]["properties"]["kind"]["const"]
                .as_str()
                .expect("each branch pins its kind")
        })
        .collect();
    let missing: Vec<&&str> = kinds
        .iter()
        .filter(|kind| {
            !validated.contains(**kind) && !commands.contains(kind) && !listed.contains(kind)
        })
        .collect();
    assert!(
        missing.is_empty(),
        "no live document of {missing:?} was validated; add a case or a reason"
    );
    for kind in listed {
        assert!(
            kinds.contains(&kind),
            "`{kind}` is not a kind of the schema"
        );
        assert!(
            !validated.contains(kind),
            "`{kind}` has a live document, so remove its entry"
        );
    }
}

/// The JSON documents that `docs/output-schema.json` does not describe: the
/// command as `docs/backwards-compatibility.md` lists it, and the arguments
/// that print the document. `None` marks a document that needs a provider or
/// the cloud.
#[cfg(feature = "connect")]
const DOCUMENTS_OUTSIDE_THE_SCHEMA: &[(&str, Option<&[&str]>)] = &[
    ("fallow config show", Some(&["config", "show"])),
    ("fallow migrate --dry-run", Some(&["migrate", "--dry-run"])),
    ("fallow schema", Some(&["schema"])),
    (
        "fallow schema --cli-reference",
        Some(&["schema", "--cli-reference"]),
    ),
    ("fallow schema config", Some(&["schema", "config"])),
    ("fallow schema plugin", Some(&["schema", "plugin"])),
    ("fallow schema rule-pack", Some(&["schema", "rule-pack"])),
    ("fallow schema rules", Some(&["schema", "rules"])),
    (
        "fallow ci plan-pr-comment",
        Some(&[
            "ci",
            "plan-pr-comment",
            "--body",
            "comment.md",
            "--marker-id",
            "conformance",
        ]),
    ),
    ("fallow ci post-pr-comment", None),
    ("fallow ci post-review", None),
    ("fallow ci post-check-run", None),
    ("fallow coverage review-packet", None),
    ("fallow coverage deployment-changes", None),
    ("fallow coverage test-cost-report", None),
    ("fallow coverage upload-test-intelligence", None),
];

/// A document outside the schema has no `kind`, so a consumer cannot mistake
/// it for a root envelope. The list in the compatibility contract is complete.
#[cfg(feature = "connect")]
#[test]
fn documents_outside_the_schema_have_no_kind_and_are_documented() {
    let contract =
        std::fs::read_to_string(schema_path().with_file_name("backwards-compatibility.md"))
            .expect("read backwards-compatibility.md");
    let section = contract
        .split_once("<!-- fallow-output-outside-schema:start -->")
        .and_then(|(_, rest)| rest.split_once("<!-- fallow-output-outside-schema:end -->"))
        .expect("the contract marks the list")
        .0;
    let documented: Vec<&str> = section
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|code| code.starts_with("fallow "))
        .collect();
    let expected: Vec<&str> = DOCUMENTS_OUTSIDE_THE_SCHEMA
        .iter()
        .map(|(command, _)| *command)
        .collect();
    assert_eq!(documented, expected);

    let project = TempDir::new().expect("temp dir");
    let home = TempDir::new().expect("home temp dir");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"outside-schema","knip":{"entry":["src/index.ts"]}}"#,
    )
    .unwrap();
    std::fs::write(project.path().join("comment.md"), "Review body").unwrap();
    for (command, args) in DOCUMENTS_OUTSIDE_THE_SCHEMA {
        let Some(args) = args else { continue };
        let mut cmd = Command::new(fallow_bin());
        isolate_home(&mut cmd, home.path());
        let output = cmd
            .args(*args)
            .args(["--format", "json", "--quiet"])
            .env("RUST_LOG", "")
            .env("NO_COLOR", "1")
            .current_dir(project.path())
            .output()
            .expect("run fallow binary");
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
            panic!(
                "`{command}` stdout is not JSON: {err}\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        assert!(value.is_object(), "`{command}`: {value}");
        assert!(value.get("error").is_none(), "`{command}` failed: {value}");
        assert!(
            value.get("kind").is_none(),
            "`{command}` prints a `kind`, so the schema must describe it: {value}"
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

/// A v4.0.1 `type-aware-status` document predates `require` and
/// `unresolved_types`, so schema version 1 must accept it without those keys.
#[test]
fn type_aware_status_schema_accepts_v4_0_1_payload() {
    let schema = load_schema_root();
    let v4_0_1_payload = serde_json::json!({
        "kind": "type-aware-status",
        "schema_version": 1,
        "version": "4.0.1",
        "available": true,
        "discovery_source": "installed-sibling",
        "companion_path": "node_modules/.bin/fallow-type-aware",
        "package_version": "4.0.1",
        "companion_protocol_version": 7,
        "backend_family": "typescript-go",
        "backend_version": "7.0.2",
        "remediation": null,
        "protocol_version": 1,
        "type_aware": {
            "enabled": true,
            "version": "4.0.1"
        },
        "exit_code": 0
    });
    assert_conforms(&schema, "type-aware-status", &v4_0_1_payload);
}
