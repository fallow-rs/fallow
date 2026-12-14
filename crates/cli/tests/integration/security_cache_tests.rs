use crate::common::{copy_fixture, run_fallow_in_root};

/// The security candidates of a run, without the fields that change from run
/// to run.
fn security_candidates(root: &std::path::Path, args: &[&str]) -> serde_json::Value {
    let mut full_args = vec!["--candidates", "--format", "json", "--quiet"];
    full_args.extend_from_slice(args);
    let output = run_fallow_in_root("security", root, &full_args);
    assert!(
        output.code == 0 || output.code == 1,
        "security exit {}: {}",
        output.code,
        output.stderr
    );
    let json = crate::common::parse_analysis(&output);
    serde_json::json!({
        "security_findings": json["security_findings"],
        "unresolved_callee_sites": json["unresolved_callee_sites"],
    })
}

/// A `dead-code` run reads no security facts and stores cache entries
/// without them. A `security` run on that cache must parse those files again
/// and give the findings of a cold run.
#[test]
fn security_after_dead_code_on_one_cache_matches_a_cold_run() {
    for fixture in [
        "security-dangerous-html",
        "security-template-xss-sinks",
        "security-command-injection",
    ] {
        let project = copy_fixture(fixture);
        let root = project.path();
        let cold = security_candidates(root, &["--no-cache"]);
        assert!(
            cold["security_findings"]
                .as_array()
                .is_some_and(|findings| !findings.is_empty()),
            "{fixture}: the cold run reports candidates"
        );

        let dead_code = run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
        assert!(
            dead_code.code == 0 || dead_code.code == 1,
            "{fixture}: dead-code exit {}: {}",
            dead_code.code,
            dead_code.stderr
        );
        assert!(
            root.join(".fallow").exists(),
            "{fixture}: dead-code writes the cache"
        );

        let after_dead_code = security_candidates(root, &[]);
        assert_eq!(after_dead_code, cold, "{fixture}: security after dead-code");
        let warm = security_candidates(root, &[]);
        assert_eq!(warm, cold, "{fixture}: warm security");

        let dead_code_again =
            run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
        assert_eq!(
            dead_code_again.code, dead_code.code,
            "{fixture}: dead-code exit"
        );
        let after_second_dead_code = security_candidates(root, &[]);
        assert_eq!(
            after_second_dead_code, cold,
            "{fixture}: a dead-code run keeps the stored security facts"
        );
    }
}
