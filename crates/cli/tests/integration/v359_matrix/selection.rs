//! Type-aware options are inert only when none of the selected analyses reads them.
use super::{Fixture, Migration, classify, migrate};

fn assert_selector_rewrite(command: &str, option: &str, before: &str, after: &str) {
    let words = before.split_ascii_whitespace().collect::<Vec<_>>();
    assert_eq!(
        classify(command, &words, option),
        Some(Migration::Remove),
        "{before}"
    );
    let scripts = tempfile::tempdir().unwrap();
    let result = migrate(scripts.path(), [before]);
    assert_eq!(result["scripts"]["0"], after, "{before}");
}

#[test]
fn selectors_without_a_type_aware_reader() {
    let fixture = Fixture::new();
    for mode in [
        "--only-analyses duplication",
        "--skip-analyses dead-code,health,architecture",
        "--skip-analyses dead-code,health",
        "--skip-analyses check --skip-analyses health",
        "audit --only-analyses duplication --base main",
        "audit --only-analyses health --base main",
        "audit --only-analyses health,duplication --base main",
        "audit --skip-analyses dead-code --base main",
        "audit --skip-analyses dead-code,architecture --base main",
    ] {
        for argument in TYPE_AWARE_ARGS {
            let before = format!("fallow {mode} {argument} --format json");
            let migrated = match mode {
                "--skip-analyses dead-code,health" => {
                    "--skip-analyses dead-code,health,architecture"
                }
                "--skip-analyses check --skip-analyses health" => {
                    "--skip-analyses dead-code,architecture --skip-analyses health"
                }
                _ => mode,
            };
            let after = format!("fallow {migrated} --format json");
            fixture.prepare(mode, &before);
            if mode.starts_with("--") && argument.starts_with("--type-aware-project") {
                let output = fixture.invoke(&before, None);
                assert!(
                    !output.stderr.contains("has no effect, because"),
                    "{}",
                    output.stderr
                );
                assert_eq!(output.code, 2, "{before}: {}", output.stdout);
                assert!(
                    output
                        .stdout
                        .contains("does not include the dead-code or the health analysis"),
                    "{}",
                    output.stdout
                );
            } else {
                let stderr = fixture.assert_equivalent(mode, &before, &after);
                let option = argument.split([' ', '=']).next().unwrap();
                let command = if mode.starts_with("audit") {
                    "audit"
                } else {
                    "fallow"
                };
                assert_selector_rewrite(command, option, &before, &after);
                let reason = if mode.starts_with("audit") {
                    "this audit skips the dead-code analysis"
                } else {
                    "this run skips the dead-code and health analyses"
                };
                let expected = format!(
                    "warning: {option} has no effect, because {reason}. Version 4 rejects it. Remove the option."
                );
                assert_eq!(
                    stderr.lines().filter(|&line| line == expected).count(),
                    1,
                    "{before}: {stderr}"
                );
            }
        }
    }
}

#[test]
fn notices_follow_the_resolved_plan_and_only_explicit_options() {
    use super::fixture::{command, write};
    use crate::common::{configure_type_aware_sidecar, execute_command};
    let fixture = Fixture::new();
    let root = fixture.project.path();
    write(
        root,
        ".fallowrc.json",
        r#"{"typeAware":{"enabled":true},"audit":{"deadCode":false}}"#,
    );
    for (args, count) in [
        (
            "audit --base main --type-aware --type-aware-require complete --type-aware-project tsconfig.json --type-aware-project tsconfig.json",
            3,
        ),
        ("audit --base main", 0),
        (
            "audit --base main --only-analyses architecture --no-type-aware",
            0,
        ),
        (
            "audit --base main --brief --only-analyses duplication --no-type-aware",
            0,
        ),
        ("--only-analyses health --no-type-aware", 0),
        ("--only-analyses duplication", 0),
        ("--only-analyses duplication --type-aware --quiet", 0),
        ("audit --base main --no-type-aware --quiet", 0),
    ] {
        let line = format!("fallow --format json {args}");
        let mut cmd = command(root, fixture.home.path(), &line);
        configure_type_aware_sidecar(&mut cmd);
        cmd.env("FALLOW_TYPE_AWARE", "1");
        let output = execute_command(cmd);
        assert!(
            matches!(output.code, 0 | 1),
            "{args}: {} {}",
            output.stdout,
            output.stderr
        );
        assert_eq!(
            output.stderr.matches("has no effect, because").count(),
            count,
            "{args}: {}",
            output.stderr
        );
    }
}

const TYPE_AWARE_ARGS: [&str; 6] = [
    "--type-aware",
    "--no-type-aware",
    "--type-aware-require complete",
    "--type-aware-require=complete",
    "--type-aware-project tsconfig.json",
    "--type-aware-project=tsconfig.json",
];

#[test]
fn duplication_prune_omits_inert_options_from_the_suggested_command() {
    let fixture = Fixture::new();
    let root = fixture.project.path();
    let mode = "baselines prune --check --only-analyses duplication";
    fixture.accepted(
        "dupes",
        "fallow dupes --save-baseline dup.json --format json",
        None,
    );
    let after = format!("fallow {mode} --format json");
    fixture.prepare(mode, &after);
    for stale in [false, true] {
        if stale {
            std::fs::remove_file(root.join("packages/core/src/clones.ts")).unwrap();
        }
        let output = fixture.accepted(mode, &after, None);
        assert_eq!(output.code, i32::from(stale), "{}", output.stdout);
        if stale {
            let report = crate::common::parse_json(&output);
            assert_eq!(
                report["actions"][0]["command"],
                "fallow baselines prune --only dupes"
            );
        }
        for arg in TYPE_AWARE_ARGS {
            let before = format!("fallow {mode} {arg} --format json");
            fixture.prepare(mode, &before);
            let stderr = fixture.assert_equivalent(mode, &before, &after);
            let option = arg.split([' ', '=']).next().unwrap();
            let migrated = after.replace("baselines prune", "config baselines prune");
            assert_selector_rewrite("baselines prune", option, &before, &migrated);
            let expected = format!(
                "warning: {option} has no effect, because this prune runs only the duplication analysis. Version 4 rejects it. Remove the option."
            );
            assert_eq!(
                stderr.lines().filter(|&line| line == expected).count(),
                1,
                "{before}: {stderr}"
            );
        }
    }
}

#[test]
fn positional_roots_and_the_review_alias_preserve_the_selected_readers() {
    let fixture = Fixture::new();
    for (before, after, notices) in [
        (
            "fallow . --skip-analyses dead-code,health --no-type-aware",
            "fallow . --skip-analyses dead-code,health,architecture",
            1,
        ),
        (
            "fallow review --base main --only-analyses duplication --no-type-aware",
            "fallow audit --brief --base main --only-analyses duplication --no-type-aware",
            0,
        ),
        (
            "fallow --no-type-aware review --skip-analyses dead-code --base main",
            "fallow --no-type-aware audit --brief --skip-analyses dead-code --base main",
            0,
        ),
    ] {
        let before = format!("{before} --format json");
        let after = format!("{after} --format json");
        let scripts = tempfile::tempdir().unwrap();
        let package = migrate(scripts.path(), [before.as_str()]);
        assert_eq!(package["scripts"]["0"], after, "{before}");
        fixture.prepare(&before, &before);
        let stderr = fixture.assert_equivalent("fallow", &before, &after);
        assert_eq!(
            stderr
                .matches("--no-type-aware has no effect, because")
                .count(),
            notices,
            "{before}: {stderr}"
        );
    }
}
