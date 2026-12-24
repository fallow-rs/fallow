//! Version 3 treats architecture as part of dead code on a bare run.
//! Audit keeps that grouping in both versions.
use super::support::{PlannedAnalysis, RunCommand, RunRequest};

pub(super) fn selector(flag: &str) -> Option<&'static str> {
    match flag {
        "--only" | "--only-analyses" => Some("--only-analyses"),
        "--skip" | "--skip-analyses" => Some("--skip-analyses"),
        _ => None,
    }
}

/// A literal list can be split across several occurrences of the same flag.
#[derive(Default)]
pub(super) struct Selection<'a> {
    dead_code: Option<(&'a str, &'a str)>,
    only: Vec<PlannedAnalysis>,
    skip: Vec<PlannedAnalysis>,
    architecture: bool,
}

impl<'a> Selection<'a> {
    pub(super) fn parse(words: &[&'a str]) -> Option<Self> {
        let mut selection = Self::default();
        let mut args = words.iter().copied();
        while let Some(word) = args.next() {
            if word == "--" {
                break;
            }
            let (flag, value) = word
                .split_once('=')
                .map_or((word, None), |(f, v)| (f, Some(v)));
            let names = match selector(flag) {
                Some("--only-analyses") => &mut selection.only,
                Some(_) => &mut selection.skip,
                None => continue,
            };
            let value = value.or_else(|| args.next())?.trim_matches(['\'', '"']);
            for name in value.split(',') {
                match name.trim() {
                    "dead-code" | "check" => {
                        selection
                            .dead_code
                            .get_or_insert_with(|| (flag, name.trim()));
                        names.push(PlannedAnalysis::DeadCode);
                    }
                    "health" => names.push(PlannedAnalysis::Health),
                    "dupes" | "duplication" => names.push(PlannedAnalysis::Duplication),
                    "architecture" => selection.architecture = true,
                    _ => return None,
                }
            }
        }
        Some(selection)
    }

    pub(super) fn architecture_change(&self) -> Option<(&'a str, &'a str)> {
        self.dead_code.filter(|_| !self.architecture)
    }

    pub(super) fn reads_type_aware(mut self, command: RunCommand) -> bool {
        // An architecture-only selection runs the graph. Skipping architecture
        // alone keeps the graph for the other dead-code findings.
        if self.architecture && self.skip.is_empty() {
            self.only.push(PlannedAnalysis::DeadCode);
        }
        let plan = RunRequest::from_lists(command, &self.only, &self.skip);
        command.reads_type_aware(
            plan.requested(PlannedAnalysis::DeadCode),
            plan.requested(PlannedAnalysis::Health),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        invocations::rewrite_command,
        unread::{Migration, Target, architecture_change},
    };

    #[test]
    fn migrate_the_whole_selection_once_before_removing_unread_options() {
        for (old, expected) in [
            ("--only dead-code", "--only-analyses dead-code,architecture"),
            (
                "--only=check,health",
                "--only-analyses=dead-code,health,architecture",
            ),
            (
                "--skip-analyses dead-code",
                "--skip-analyses dead-code,architecture",
            ),
            (
                "--skip dead-code,health --type-aware",
                "--skip-analyses dead-code,health,architecture",
            ),
            (
                "--skip-analyses=check --skip-analyses health --no-type-aware",
                "--skip-analyses=dead-code,architecture --skip-analyses health",
            ),
            (
                "--only 'dead-code,dupes'",
                "--only-analyses 'dead-code,duplication,architecture'",
            ),
            (
                "--skip dead-code,dupes",
                "--skip-analyses dead-code,duplication,architecture",
            ),
            (
                "--skip dead-code,health,dupes",
                "--skip-analyses dead-code,health,duplication,architecture",
            ),
            ("audit --only dead-code", "audit --only-analyses dead-code"),
        ] {
            let result = rewrite_command(&format!("fallow {old}"));
            let new = format!("fallow {expected}");
            assert_eq!(result.text.as_ref(), Some(&new), "{old}");
            assert_eq!(rewrite_command(&new).text, None, "{new}");
        }
        assert_eq!(
            architecture_change(&["--skip=check", "--skip", "health"]),
            Some(("--skip", "check"))
        );
        for line in [
            "fallow --only-analyses dead-code --only-analyses architecture",
            "fallow audit --skip-analyses dead-code,architecture",
            "fallow --skip-analyses dead-code,architecture --type-aware",
            "fallow audit --brief --type-aware-require complete",
        ] {
            let result = rewrite_command(line);
            assert!(result.text.is_none() && result.notices.is_empty(), "{line}");
        }
        let brief_selector = rewrite_command(
            "fallow audit --brief --only-analyses duplication --type-aware-require complete",
        );
        assert_eq!(
            brief_selector.text.as_deref(),
            Some("fallow audit --brief --type-aware-require complete")
        );
        assert_eq!(brief_selector.notices.len(), 1);
        let dynamic = rewrite_command("fallow --only-analyses $LIST --type-aware");
        assert!(dynamic.text.is_none() && !dynamic.skipped.is_empty());
    }

    #[test]
    fn migration_matches_the_semantic_passes_of_the_migrated_command() {
        for (command, args, reader) in [
            ("fallow", "--only-analyses duplication", false),
            ("fallow", "--skip check --skip health", false),
            ("fallow", "--only health", true),
            ("audit", "--only-analyses architecture", true),
            ("audit", "--skip-analyses architecture", true),
            ("audit", "--skip-analyses dead-code", false),
            ("audit", "--only health,dupes", false),
            ("audit", "--brief --only duplication", true),
            ("audit", "--walkthrough-file=a --skip dead-code", true),
            ("baselines prune", "--only=dupes", false),
            (
                "config baselines prune",
                "--only-analyses health,duplication",
                true,
            ),
            (
                "config baselines prune",
                "--duplication-baseline dup.json",
                true,
            ),
        ] {
            let words = args.split_whitespace().collect::<Vec<_>>();
            let target = Target::from_command(command, |f| words.contains(&f))
                .unwrap()
                .with_selection(command, &words);
            for flag in [
                "--type-aware",
                "--no-type-aware",
                "--type-aware-project",
                "--type-aware-require",
                "--type-aware-run-external-code",
            ] {
                let already_invalid = command == "fallow" && flag == "--type-aware-project";
                assert_eq!(
                    target.classify(flag, false),
                    (!reader && !already_invalid).then_some(Migration::Remove),
                    "{command} {args} {flag}"
                );
            }
        }
    }
}
