//! `fallow health --css` gates on error-level CSS findings (#6606).
//!
//! Styling rules default to `warn` (advisory). When a `css-*` rule or a
//! matching `overrides[].rules` entry resolves to `error`, `health-findings`
//! counts the finding and fails the run with exit code 1.

use std::path::Path;

use serde_json::{Value, json};

use crate::common::{parse_json, run_fallow_in_root};

const BROKEN_CSS: &str = ".spinner { animation: missing 1s; }\n";
const FIXED_CSS: &str =
    "@keyframes missing { to { opacity: 0; } }\n.spinner { animation: missing 1s; }\n";

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, contents).expect("write fixture file");
}

fn css_repro_project(config: &Value, css: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"fallow-reproduction","private":true,"type":"module"}"#,
    );
    write(root, ".fallowrc.json", &config.to_string());
    write(root, "index.ts", "import \"./app.css\";\n");
    write(root, "app.css", css);
    dir
}

#[test]
fn error_level_undefined_keyframe_fails_health_gate() {
    let config = json!({
        "entry": ["index.ts"],
        "rules": { "css-broken-reference": "error" },
    });
    let dir = css_repro_project(&config, BROKEN_CSS);

    for extra_args in [
        &[
            "--css",
            "--fail-on-findings",
            "--format",
            "json",
            "--no-cache",
        ][..],
        &["--css", "--format", "json", "--no-cache"][..],
    ] {
        let output = run_fallow_in_root("health", dir.path(), extra_args);
        let json = parse_json(&output);
        assert_eq!(
            output.code, 1,
            "error-level css-broken-reference must exit 1 ({extra_args:?}): {json}"
        );
        let findings = json["findings"].as_array().expect("findings array");
        assert_eq!(findings.len(), 1, "{json}");
        assert_eq!(findings[0]["rule"], "css-broken-reference");
        assert_eq!(findings[0]["details"]["sub_kind"], "undefined-keyframes");
        assert_eq!(findings[0]["severity"], "error");
        assert_eq!(
            json["gate_outcomes"]["health-findings"],
            json!({
                "status": "fail",
                "enforced": true,
                "observed": 1.0,
                "threshold_label": "error",
            }),
            "{json}"
        );
    }

    let report_only = run_fallow_in_root(
        "health",
        dir.path(),
        &["--css", "--report-only", "--format", "json", "--no-cache"],
    );
    let report_only_json = parse_json(&report_only);
    assert_eq!(report_only.code, 0, "{report_only_json}");
    assert_eq!(
        report_only_json["gate_outcomes"]["health-findings"],
        json!({
            "status": "fail",
            "enforced": false,
            "observed": 1.0,
            "threshold_label": "error",
        }),
        "{report_only_json}"
    );

    let fixed = css_repro_project(&config, FIXED_CSS);
    let fixed_output = run_fallow_in_root(
        "health",
        fixed.path(),
        &[
            "--css",
            "--fail-on-findings",
            "--format",
            "json",
            "--no-cache",
        ],
    );
    let fixed_json = parse_json(&fixed_output);
    assert_eq!(fixed_output.code, 0, "{fixed_json}");
    assert!(
        fixed_json["findings"].as_array().is_none_or(Vec::is_empty),
        "{fixed_json}"
    );
    assert_eq!(
        fixed_json["gate_outcomes"]["health-findings"],
        json!({
            "status": "pass",
            "enforced": true,
            "observed": 0.0,
            "threshold_label": "error",
        }),
        "{fixed_json}"
    );
}

#[test]
fn warn_level_css_finding_stays_advisory() {
    let config = json!({
        "entry": ["index.ts"],
        "rules": { "css-broken-reference": "warn" },
    });
    let dir = css_repro_project(&config, BROKEN_CSS);

    for extra_args in [
        &[
            "--css",
            "--fail-on-findings",
            "--format",
            "json",
            "--no-cache",
        ][..],
        &["--css", "--format", "json", "--no-cache"][..],
    ] {
        let output = run_fallow_in_root("health", dir.path(), extra_args);
        let json = parse_json(&output);
        assert_eq!(
            output.code, 0,
            "warn-level css-broken-reference must stay advisory ({extra_args:?}): {json}"
        );
        let findings = json["findings"].as_array().expect("findings array");
        assert_eq!(findings.len(), 1, "{json}");
        assert_eq!(findings[0]["severity"], "warn");
        assert_eq!(
            json["gate_outcomes"]["health-findings"],
            json!({
                "status": "pass",
                "enforced": true,
                "observed": 0.0,
                "threshold_label": "error",
            }),
            "{json}"
        );
    }
}

#[test]
fn css_override_controls_health_gate() {
    let lowered = css_repro_project(
        &json!({
            "entry": ["index.ts"],
            "rules": { "css-broken-reference": "error" },
            "overrides": [{ "files": ["app.css"], "rules": { "css-broken-reference": "warn" } }],
        }),
        BROKEN_CSS,
    );
    let lowered_out = run_fallow_in_root(
        "health",
        lowered.path(),
        &[
            "--css",
            "--fail-on-findings",
            "--format",
            "json",
            "--no-cache",
        ],
    );
    let lowered_json = parse_json(&lowered_out);
    assert_eq!(lowered_out.code, 0, "{lowered_json}");
    assert_eq!(
        lowered_json["gate_outcomes"]["health-findings"]["observed"],
        json!(0.0),
        "{lowered_json}"
    );

    let raised = css_repro_project(
        &json!({
            "entry": ["index.ts"],
            "rules": { "css-broken-reference": "warn" },
            "overrides": [{ "files": ["app.css"], "rules": { "css-broken-reference": "error" } }],
        }),
        BROKEN_CSS,
    );
    let raised_out = run_fallow_in_root(
        "health",
        raised.path(),
        &[
            "--css",
            "--fail-on-findings",
            "--format",
            "json",
            "--no-cache",
        ],
    );
    let raised_json = parse_json(&raised_out);
    assert_eq!(raised_out.code, 1, "{raised_json}");
    assert_eq!(
        raised_json["gate_outcomes"]["health-findings"]["observed"],
        json!(1.0),
        "{raised_json}"
    );
}

#[test]
fn min_score_still_enforces_health_findings_for_error_css() {
    let dir = css_repro_project(
        &json!({
            "entry": ["index.ts"],
            "rules": { "css-broken-reference": "error" },
        }),
        BROKEN_CSS,
    );
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--css",
            "--min-score",
            "0",
            "--format",
            "json",
            "--no-cache",
        ],
    );
    let json = parse_json(&output);
    assert_eq!(output.code, 1, "{json}");
    let findings = json["findings"].as_array().expect("findings array");
    assert_eq!(findings.len(), 1, "{json}");
    assert_eq!(findings[0]["severity"], "error");
    assert_eq!(
        json["gate_outcomes"]["health-findings"],
        json!({
            "status": "fail",
            "enforced": true,
            "observed": 1.0,
            "threshold_label": "error",
        }),
        "{json}"
    );
    assert_eq!(
        json["gate_outcomes"]["health-min-score"]["status"],
        json!("pass"),
        "{json}"
    );
    let human = run_fallow_in_root(
        "health",
        dir.path(),
        &["--css", "--min-score", "0", "--no-cache"],
    );
    assert_eq!(human.code, 1, "{}", human.stderr);
    assert!(
        !human.stderr.contains("Findings above are informational"),
        "{}",
        human.stderr
    );
}

#[test]
fn ci_mode_fails_on_error_css_and_clarifies_advisory_css_warn_hint() {
    let dir = css_repro_project(
        &json!({
            "entry": ["index.ts"],
            "rules": { "css-broken-reference": "error" },
        }),
        BROKEN_CSS,
    );
    let output = run_fallow_in_root("health", dir.path(), &["--css", "--ci", "--no-cache"]);
    assert_eq!(output.code, 1, "stderr: {}", output.stderr);
    assert!(
        output
            .stderr
            .contains("health-findings (1 at or above error)"),
        "stderr: {}",
        output.stderr
    );
    assert!(
        output.stderr.contains("except advisory css-*"),
        "exit hint must not claim css-* warnings fail under --ci: {}",
        output.stderr
    );
}

#[test]
fn min_severity_gates_complexity_bands_only() {
    let dir = css_repro_project(
        &json!({
            "entry": ["index.ts"],
            "rules": { "css-broken-reference": "error" },
        }),
        BROKEN_CSS,
    );
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--css",
            "--min-severity",
            "critical",
            "--format",
            "json",
            "--no-cache",
        ],
    );
    let json = parse_json(&output);
    assert_eq!(output.code, 0, "{json}");
    assert_eq!(json["findings"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        json["gate_outcomes"]["health-min-severity"],
        json!({
            "status": "pass",
            "enforced": true,
            "observed": 0.0,
            "threshold_label": "critical",
        }),
        "{json}"
    );
    assert!(
        json["gate_outcomes"].get("health-findings").is_none(),
        "{json}"
    );
}

#[test]
fn mixed_complexity_and_error_css_sum_in_health_findings_observed() {
    let dir = css_repro_project(
        &json!({
            "entry": ["index.ts"],
            "rules": { "css-broken-reference": "error", "high-cyclomatic-complexity": "error" },
        }),
        BROKEN_CSS,
    );
    write(
        dir.path(),
        "index.ts",
        "import \"./app.css\";\n\
         export function branchy(a: number): number {\n\
           if (a === 1) { return 1; }\n\
           if (a === 2) { return 2; }\n\
           if (a === 3) { return 3; }\n\
           return 0;\n\
         }\n",
    );
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--css",
            "--max-cyclomatic",
            "2",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--no-cache",
        ],
    );
    let json = parse_json(&output);
    assert_eq!(output.code, 1, "{json}");
    assert_eq!(json["findings"].as_array().map(Vec::len), Some(2), "{json}");
    assert_eq!(json["summary"]["by_rule"]["high-cyclomatic-complexity"], 1);
    assert_eq!(json["summary"]["by_rule"]["css-broken-reference"], 1);
    assert_eq!(
        json["gate_outcomes"]["health-findings"],
        json!({
            "status": "fail",
            "enforced": true,
            "observed": 2.0,
            "threshold_label": "error",
        }),
        "{json}"
    );
}
