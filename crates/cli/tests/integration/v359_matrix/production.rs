//! Migration notices for production settings ignored by version 3.
use super::fixture::{Fixture, command};
use crate::common::execute_command;

#[test]
fn production_variable_warns_only_when_it_would_change_the_mode() {
    let fixture = Fixture::new();
    for (mode, args) in [
        ("trace", "packages/core/src/helpers.ts:internalUsed"),
        ("trace error", "stack.txt"),
        ("trace-error", "stack.txt"),
        ("plugin-check", ""),
        ("config plugins", ""),
        ("mutation", "--plan --all"),
        ("mutation test-run", "--all -- node plan.cjs"),
        ("rule-pack test", "team-policy.jsonc"),
        ("config rule-pack test", "team-policy.jsonc"),
        (
            "trace --path",
            "packages/core/src/index.ts packages/core/src/helpers.ts",
        ),
        #[cfg(feature = "coverage")]
        ("coverage analyze", "--cloud --repo acme/web"),
        #[cfg(feature = "coverage")]
        (
            "coverage upload-inventory",
            "--dry-run --project-id sample/app --allow-dirty",
        ),
        #[cfg(feature = "coverage")]
        (
            "coverage upload-static-findings",
            "--dry-run --project-id sample/app --allow-dirty",
        ),
    ] {
        check_env(&fixture, mode, args);
    }
}

#[test]
fn mutation_variable_warns_on_run_and_verification() {
    let fixture = Fixture::node_project();
    check_env(&fixture, "mutation", "--all --allow-dirty");
    check_env(&fixture, "mutation verify-tests", "--base HEAD");
}

#[test]
fn explicit_production_flags_override_the_environment_after_upgrade() {
    let fixture = Fixture::new();
    for (mode, flag, requested) in [
        ("plugin-check", "--no-production", "1"),
        (
            "trace packages/core/src/helpers.ts:internalUsed",
            "--production",
            "0",
        ),
        #[cfg(feature = "coverage")]
        (
            "coverage upload-inventory --dry-run --project-id sample/app --allow-dirty",
            "--production",
            "0",
        ),
        #[cfg(feature = "coverage")]
        (
            "coverage upload-static-findings --dry-run --project-id sample/app --allow-dirty",
            "--no-production",
            "1",
        ),
    ] {
        fixture.prepare(
            mode,
            if requested == "0" {
                "--no-production"
            } else {
                ""
            },
        );
        let mut cmd = command(
            fixture.project.path(),
            fixture.home.path(),
            &format!("fallow {mode} {flag} --format json"),
        );
        cmd.env("FALLOW_PRODUCTION", requested);
        let output = execute_command(cmd);
        assert!(
            matches!(output.code, 0 | 1),
            "{mode}: {} {}",
            output.stdout,
            output.stderr
        );
        assert!(
            !output.stderr.contains("warning: FALLOW_PRODUCTION"),
            "{mode}: {}",
            output.stderr
        );
    }
}

fn check_env(fixture: &Fixture, mode: &str, args: &str) {
    let root = fixture.project.path();
    for variable in ["FALLOW_PRODUCTION", "FALLOW_PRODUCTION_DEAD_CODE"] {
        let expected =
            format!("warning: {variable} has no effect on fallow {mode}. Version 4 applies it.");
        for (configured, requested, quiet) in [
            (true, "0", false),
            (true, "1", false),
            (false, "1", false),
            (false, "0", false),
            (true, "0", true),
        ] {
            fixture.prepare(mode, if configured { "--no-production" } else { "" });
            let mut cmd = command(
                root,
                fixture.home.path(),
                &format!("fallow --format json {mode} {args}"),
            );
            if variable == "FALLOW_PRODUCTION_DEAD_CODE" {
                cmd.env(
                    "FALLOW_PRODUCTION",
                    if requested == "1" { "0" } else { "1" },
                );
            }
            cmd.env(variable, requested);
            if quiet {
                cmd.env("FALLOW_QUIET", "1");
            }
            #[cfg(feature = "coverage")]
            let server = (mode == "coverage analyze").then(|| {
                let (endpoint, _, server) = crate::inspect_cloud_tests::serve(vec![(
                    200,
                    crate::coverage_analyze_tests::cloud_body().to_owned(),
                )]);
                cmd.env("FALLOW_API_KEY", "fallow_live_test")
                    .args(["--api-endpoint", &endpoint]);
                server
            });
            let output = execute_command(cmd);
            assert_eq!(
                output.code,
                i32::from(mode == "mutation verify-tests" && !configured),
                "{mode}: {} {}",
                output.stdout,
                output.stderr
            );
            #[cfg(feature = "coverage")]
            if let Some(server) = server {
                server.join().unwrap();
            }
            let warns = !quiet && (requested == "1") != configured;
            assert_eq!(
                output.stderr.contains(&expected),
                warns,
                "{mode}: {}",
                output.stderr
            );
            assert_eq!(
                output
                    .stderr
                    .lines()
                    .filter(|line| line.starts_with("warning: FALLOW_PRODUCTION"))
                    .count(),
                usize::from(warns),
                "{mode} config={configured} requested={requested} quiet={quiet}: {}",
                output.stderr
            );
        }
    }
}
