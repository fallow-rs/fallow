use super::*;
use fallow_types::rules::{RuleSurface, legacy_rule_name, resolve_rule_names};

#[test]
fn each_v3_flag_migrates_to_the_matching_v4_rules() {
    for entry in DEAD_CODE_FLAGS.iter().chain(ARCHITECTURE_FLAGS) {
        let flag = format!("--{}", entry.flag);
        let replacement = legacy_rule_name(&flag).expect("a retired CLI option");
        let surface = if entry.architecture {
            RuleSurface::Architecture
        } else {
            RuleSurface::DeadCode
        };
        // The v3 unused-deps flag also reported dependency placement.
        let mut names = vec![replacement];
        if entry.flag == "unused-deps" {
            names.push("misplaced-deps");
        }
        assert_eq!(entry.names, names, "{flag}");
        resolve_rule_names(entry.names.iter().copied(), surface).expect(&flag);
    }
}

#[test]
fn upgrade_commands_and_options_only_before_the_path_separator() {
    for (line, expected) in [
        (
            "fallow dupes --fail-on-issues",
            "fallow duplication --fail-on-findings",
        ),
        (
            "fallow audit --only dupes,health",
            "fallow audit --only-analyses duplication,health",
        ),
        (
            "fallow baselines prune --only=dupes",
            "fallow baselines prune --only-analyses=duplication",
        ),
        (
            "fallow config --resolved --only health",
            "fallow config --resolved --only-analyses health",
        ),
        (
            "fallow dead-code --unused-files -- --unused-exports",
            "fallow dead-code --only-rules unused-file -- --unused-exports",
        ),
    ] {
        assert_eq!(
            rewrite_command(line).text.as_deref(),
            Some(expected),
            "{line}"
        );
        assert_eq!(rewrite_command(expected), Rewrite::default(), "{expected}");
    }
}
