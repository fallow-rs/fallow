//! Migration errors for removed rule and analysis options.

use crate::common::{parse_json, run_fallow_raw};

#[test]
fn removed_architecture_flags_name_the_replacement() {
    for (flag, replacement) in [
        ("--circular-deps", "--only-rules circular-dependency"),
        ("--re-export-cycles", "--only-rules re-export-cycle"),
        ("--package-cycles", "--only-rules package-cycle"),
        ("--boundary-violations", "--only-rules boundaries"),
        ("--policy-violations", "--only-rules policy-violation"),
    ] {
        let expected = format!("fallow architecture {replacement}");
        let human = run_fallow_raw(&["dead-code", flag]);
        assert_eq!(human.code, 2);
        assert!(human.stderr.contains(&expected), "{}", human.stderr);
        let machine = run_fallow_raw(&["--format", "json", "dead-code", "--quiet", flag]);
        assert_eq!(machine.code, 2);
        let error = parse_json(&machine);
        assert_eq!(error["exit_code"], 2);
        assert!(
            error["message"].as_str().unwrap().contains(&expected),
            "{error}"
        );
    }
}

const REMOVED_RULE_FLAGS: &[(&str, &str, &str)] = &[
    ("dead-code", "--unused-files", "unused-file"),
    ("dead-code", "--unused-exports", "unused-export"),
    ("dead-code", "--unused-deps", "unused-deps"),
    ("dead-code", "--misplaced-deps", "misplaced-deps"),
    ("dead-code", "--unused-types", "unused-type"),
    ("dead-code", "--private-type-leaks", "private-type-leak"),
    (
        "dead-code",
        "--deprecated-exports-in-use",
        "deprecated-export-in-use",
    ),
    ("dead-code", "--unused-enum-members", "unused-enum-member"),
    ("dead-code", "--unused-class-members", "unused-class-member"),
    ("dead-code", "--unused-store-members", "unused-store-member"),
    (
        "dead-code",
        "--unused-namespace-members",
        "unused-namespace-member",
    ),
    (
        "dead-code",
        "--unused-protected-class-members",
        "unused-protected-class-member",
    ),
    ("dead-code", "--namespace-escapes", "namespace-escape"),
    ("dead-code", "--test-only-exports", "test-only-export"),
    ("dead-code", "--low-signal-tests", "low-signal-test"),
    ("dead-code", "--unprovided-injects", "unprovided-inject"),
    (
        "dead-code",
        "--unrendered-components",
        "unrendered-component",
    ),
    (
        "dead-code",
        "--unused-component-props",
        "unused-component-prop",
    ),
    (
        "dead-code",
        "--absent-component-props",
        "absent-component-prop",
    ),
    ("dead-code", "--constant-parameters", "constant-parameter"),
    (
        "dead-code",
        "--unused-component-emits",
        "unused-component-emit",
    ),
    (
        "dead-code",
        "--unused-component-inputs",
        "unused-component-input",
    ),
    (
        "dead-code",
        "--unused-component-outputs",
        "unused-component-output",
    ),
    ("dead-code", "--unused-svelte-events", "unused-svelte-event"),
    ("dead-code", "--unused-effect-layers", "unused-effect-layer"),
    ("dead-code", "--unused-tagged-errors", "unused-tagged-error"),
    (
        "dead-code",
        "--unproduced-catch-tags",
        "unproduced-catch-tag",
    ),
    (
        "dead-code",
        "--unused-server-actions",
        "unused-server-action",
    ),
    (
        "dead-code",
        "--unused-load-data-keys",
        "unused-load-data-key",
    ),
    ("dead-code", "--unresolved-imports", "unresolved-import"),
    ("dead-code", "--unlisted-deps", "unlisted-dependency"),
    ("dead-code", "--unlisted-binaries", "unlisted-binary"),
    ("dead-code", "--duplicate-exports", "duplicate-export"),
    (
        "dead-code",
        "--duplicate-export-aliases",
        "duplicate-export-alias",
    ),
    ("architecture", "--circular-deps", "circular-dependency"),
    ("architecture", "--re-export-cycles", "re-export-cycle"),
    ("architecture", "--package-cycles", "package-cycle"),
    ("architecture", "--boundary-violations", "boundaries"),
    ("architecture", "--policy-violations", "policy-violation"),
    ("dead-code", "--stale-suppressions", "suppressions"),
    (
        "dead-code",
        "--unused-catalog-entries",
        "unused-catalog-entry",
    ),
    ("dead-code", "--empty-catalog-groups", "empty-catalog-group"),
    (
        "dead-code",
        "--unresolved-catalog-references",
        "unresolved-catalog-reference",
    ),
    (
        "dead-code",
        "--unused-dependency-overrides",
        "unused-dependency-override",
    ),
    (
        "dead-code",
        "--misconfigured-dependency-overrides",
        "misconfigured-dependency-override",
    ),
    ("architecture", "--cycles", "cycles"),
    ("architecture", "--policy", "policy-violation"),
    ("architecture", "--boundaries", "boundaries"),
];

#[test]
fn removed_rule_flags_report_the_exact_replacement() {
    for &(command, flag, name) in REMOVED_RULE_FLAGS {
        let output = run_fallow_raw(&["--format", "json", command, flag]);
        assert_eq!(output.code, 2, "{command} {flag}");
        let report = parse_json(&output);
        assert_eq!(report["code"], "FALLOW_INVALID_CLI_ARGUMENTS");
        assert_eq!(
            report["message"],
            format!(
                "Removed `{flag}`. Use `--only-rules {name}`. {}",
                fallow_types::MIGRATE_V4_HINT
            )
        );
    }
}

#[test]
fn removed_options_preserve_the_selection_dimension() {
    for (args, replacement) in [
        (&["--only", "health"][..], "--only-analyses"),
        (&["dead-code", "--select", "unused-export"], "--only-rules"),
        (&["architecture", "--deselect", "cycles"], "--skip-rules"),
        (&["audit", "--skip=dead-code"], "--skip-analyses"),
        (
            &["config", "show", "--resolved", "--skip", "architecture"],
            "--skip-analyses",
        ),
        (
            &["config", "baselines", "prune", "--only", "health"],
            "--only-analyses",
        ),
        (
            &["dead-code", "--unused-exports", "--unused-types"],
            "--only-rules unused-export,unused-type",
        ),
        (
            &["architecture", "--cycles", "--policy", "--", "--boundaries"],
            "--only-rules cycles,policy-violation",
        ),
    ] {
        let output = run_fallow_raw(&[&["--format", "json"][..], args].concat());
        assert_eq!(output.code, 2, "{args:?}");
        let report = parse_json(&output);
        assert_eq!(report["code"], "FALLOW_INVALID_CLI_ARGUMENTS");
        assert!(
            report["message"]
                .as_str()
                .unwrap()
                .contains(&format!("Use `{replacement}`.")),
            "{args:?} {report}"
        );
    }
}
