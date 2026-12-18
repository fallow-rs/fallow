//! Verify 3.59 notices, migration rewrites, and runtime equivalence for
//! audit mode options (#6900) and duplication/health baseline flags (#6901).

use serde_json::json;

use super::fixture::{Fixture, write};
use super::{Migration, canonical, classify, migrate};

fn write_minimal_mutation_report(root: &std::path::Path) {
    let report = json!({
        "kind": "mutation",
        "protocol_version": 1,
        "schema_version": 1,
        "mutants": []
    });
    write(root, "mutation.json", report.to_string());
}

#[test]
fn audit_brief_modes_warn_and_migrate_ignored_selectors_and_weakening_flags() {
    let fixture = Fixture::new();
    let root = fixture.project.path();
    write_minimal_mutation_report(root);

    let cases: &[(&str, &str, &str)] = &[
        ("--only dupes", "--only", "--only"),
        (
            "--only-analyses duplication",
            "--only-analyses",
            "--only-analyses",
        ),
        ("--only=duplication", "--only", "--only"),
        ("--skip health", "--skip", "--skip"),
        (
            "--skip-analyses health",
            "--skip-analyses",
            "--skip-analyses",
        ),
        ("--skip=health", "--skip", "--skip"),
        (
            "--fail-on-weakening",
            "--fail-on-weakening",
            "--fail-on-weakening",
        ),
        (
            "--fail-on-weakening=test-weakened",
            "--fail-on-weakening",
            "--fail-on-weakening",
        ),
        (
            "--no-fail-on-weakening",
            "--no-fail-on-weakening",
            "--no-fail-on-weakening",
        ),
    ];

    for (mode, expected_mode) in [
        ("audit --brief", "audit --brief"),
        ("audit --walkthrough", "audit --walkthrough"),
        ("audit --walkthrough-guide", "audit --walkthrough-guide"),
        (
            "audit --walkthrough-file walkthrough.json",
            "audit --walkthrough-file",
        ),
        ("review", "audit --brief"),
    ] {
        let migrated_mode = if mode == "review" {
            "audit --brief"
        } else {
            mode
        };
        for &(arg, expected_flag, classify_flag) in cases {
            let before = format!("fallow {mode} --base main {arg} --format json");
            let after = format!("fallow {migrated_mode} --base main --format json");
            fixture.prepare(mode, &before);
            // Configure audit.failOnWeakening to verify --no-fail-on-weakening is still inert on brief.
            if arg == "--no-fail-on-weakening" {
                let mut cfg: serde_json::Value = serde_json::from_str(
                    &std::fs::read_to_string(root.join(".fallowrc.json")).unwrap(),
                )
                .unwrap();
                cfg["audit"] = json!({"failOnWeakening": true});
                write(root, ".fallowrc.json", cfg.to_string());
            }
            let words = before.split_ascii_whitespace().collect::<Vec<_>>();
            let cmd = if mode == "review" { "review" } else { "audit" };
            assert_eq!(
                classify(cmd, &words, canonical(classify_flag)),
                Some(Migration::Remove),
                "{before}"
            );
            let scripts = tempfile::tempdir().unwrap();
            let result = migrate(scripts.path(), [before.as_str()]);
            assert_eq!(result["scripts"]["0"], after, "{before}");
            let second = migrate(scripts.path(), [after.as_str()]);
            assert_eq!(second["scripts"]["0"], after, "idempotent {after}");

            let stderr = fixture.assert_equivalent(mode, &before, &after);
            let expected_warning = format!(
                "warning: {expected_flag} has no effect on fallow {expected_mode}. Version 4 rejects it."
            );
            assert_eq!(
                stderr
                    .lines()
                    .filter(|&line| line == expected_warning)
                    .count(),
                1,
                "{before}: {stderr}"
            );
        }
    }
}

#[test]
fn audit_ordinary_warns_on_mutation_report_and_inverses_stay_clean() {
    let fixture = Fixture::new();
    let root = fixture.project.path();
    write_minimal_mutation_report(root);

    // Ordinary audit warns on --mutation-report and removes it in migration.
    for arg in [
        "--mutation-report mutation.json",
        "--mutation-report=mutation.json",
    ] {
        let before = format!("fallow audit --base main {arg} --format json");
        let after = "fallow audit --base main --format json";
        fixture.prepare("audit", &before);
        let scripts = tempfile::tempdir().unwrap();
        let result = migrate(scripts.path(), [before.as_str()]);
        assert_eq!(result["scripts"]["0"], after, "{before}");
        let stderr = fixture.assert_equivalent("audit", &before, after);
        let expected_warning =
            "warning: --mutation-report has no effect on fallow audit. Version 4 rejects it.";
        assert_eq!(
            stderr
                .lines()
                .filter(|&line| line == expected_warning)
                .count(),
            1,
            "{before}: {stderr}"
        );
    }

    // Valid inverse cases emit no v4 rejection warning.
    for valid in [
        "fallow audit --base main --only-analyses duplication --fail-on-weakening --format json",
        "fallow audit --base main --skip-analyses health --no-fail-on-weakening --format json",
        "fallow audit --brief --base main --mutation-report mutation.json --format json",
    ] {
        fixture.prepare("audit", valid);
        let output = fixture.invoke(valid, None);
        assert!(
            matches!(output.code, 0 | 1),
            "{valid}: {} {}",
            output.stdout,
            output.stderr
        );
        assert!(
            !output.stderr.contains("Version 4 rejects it"),
            "{valid}: {}",
            output.stderr
        );
    }

    // Quiet mode suppresses the 3.59 notices.
    let quiet_line =
        "fallow audit --brief --base main --no-fail-on-weakening --format json --quiet";
    fixture.prepare("audit --brief", quiet_line);
    let quiet_out = fixture.invoke(quiet_line, None);
    assert_eq!(quiet_out.code, 0, "{}", quiet_out.stderr);
    assert!(
        !quiet_out.stderr.contains("Version 4 rejects it"),
        "{}",
        quiet_out.stderr
    );
}

#[test]
fn duplication_baseline_bridge_composes_with_type_aware_prune_on_clean_and_stale_baselines() {
    let fixture = Fixture::new();
    let root = fixture.project.path();

    // Save fresh duplication and health baselines.
    fixture.accepted(
        "dupes",
        "fallow dupes --save-baseline dup.json --format json",
        None,
    );
    fixture.accepted(
        "health",
        "fallow health --save-baseline health.json --format json",
        None,
    );

    // Composition test from #6901: duplication-only prune with --dupes-baseline and --type-aware.
    let before = "fallow baselines prune --check --only-analyses duplication --dupes-baseline dup.json --type-aware --format json";
    let after = "fallow config baselines prune --check --only-analyses duplication --duplication-baseline dup.json --format json";
    let scripts = tempfile::tempdir().unwrap();
    let migrated = migrate(scripts.path(), [before]);
    assert_eq!(migrated["scripts"]["0"], after);
    let repeated = migrate(scripts.path(), [after]);
    assert_eq!(repeated["scripts"]["0"], after);

    for stale in [false, true] {
        if stale {
            std::fs::remove_file(root.join("packages/core/src/clones.ts")).unwrap();
        }
        let before_out = fixture.invoke(before, None);
        let after_out = fixture.invoke(after, None);
        assert_eq!(before_out.code, i32::from(stale), "{}", before_out.stdout);
        assert_eq!(after_out.code, i32::from(stale), "{}", after_out.stdout);
        assert!(
            before_out
                .stderr
                .contains("warning: --dupes-baseline is deprecated. Use --duplication-baseline."),
            "{}",
            before_out.stderr
        );
        assert!(
            before_out
                .stderr
                .contains("warning: --type-aware has no effect, because this prune runs only the duplication analysis. Version 4 rejects it."),
            "{}",
            before_out.stderr
        );
        assert!(
            !after_out.stderr.contains("--dupes-baseline is deprecated"),
            "{}",
            after_out.stderr
        );
        assert!(
            !after_out.stderr.contains("Version 4 rejects it"),
            "{}",
            after_out.stderr
        );
    }

    // Audit accepts both forms of --duplication-baseline without deprecation warning.
    for audit_line in [
        "fallow audit --base main --only-analyses duplication --duplication-baseline dup.json --format json",
        "fallow audit --base main --only-analyses duplication --duplication-baseline=dup.json --format json",
    ] {
        let out = fixture.invoke(audit_line, None);
        assert!(matches!(out.code, 0 | 1), "{audit_line}: {}", out.stdout);
        assert!(
            !out.stderr.contains("--dupes-baseline is deprecated"),
            "{audit_line}: {}",
            out.stderr
        );
    }

    // Bare fallow emits the updated deprecation warnings pointing to baselines.* config keys.
    for (line, expected_key) in [
        (
            "fallow --only-analyses duplication --dupes-baseline dup.json --format json",
            "baselines.duplication",
        ),
        (
            "fallow --only-analyses health --health-baseline health.json --format json",
            "baselines.health",
        ),
    ] {
        let out = fixture.invoke(line, None);
        assert!(matches!(out.code, 0 | 1), "{line}: {}", out.stdout);
        assert!(out.stderr.contains(expected_key), "{line}: {}", out.stderr);
    }
}
