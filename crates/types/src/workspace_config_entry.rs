//! The config entries that had no effect in a run: the accessors and the
//! message text of these kinds (issues #3824 and #4065).

use super::WorkspaceDiagnosticKind;

/// The `override-rule-ineffective` reason of a rule that reads only the
/// top-level severity.
pub const OVERRIDE_REASON_PROJECT_LEVEL: &str = "project-level";
/// The `override-rule-ineffective` reason of a rule whose detector does not
/// run, because the top-level rule is off.
pub const OVERRIDE_REASON_BASE_RULE_OFF: &str = "base-rule-off";

/// The project-level rules for which a run confirms that `ignoreDependencies`
/// clears the finding. It does not clear `type-only-dependency` in a normal
/// run, nor `unused-catalog-entry` in any run.
const IGNORE_DEPENDENCIES_RULES: [&str; 6] = [
    "unused-dependency",
    "unused-dev-dependency",
    "unused-optional-dependency",
    "unlisted-dependency",
    "test-only-dependency",
    "dev-dependency-in-production",
];

impl WorkspaceDiagnosticKind {
    /// The config setting and the entry of a config entry that had no effect
    /// in the run: an unmatched pattern (`ignoreDependencies`,
    /// `ignoreFindings`, `circularDependencies.allow`, `ignoreExports`,
    /// `duplication.ignore`, `health.ignore`, `entry`, `supportEntry`,
    /// `dynamicallyLoaded`) or a redundant entry (`entry`,
    /// `ignoreDependencies`, `ignorePatterns`). `None` for every other kind.
    ///
    /// The human note, the SARIF configuration notifications, the Markdown
    /// section and the editor all read these entries through this one
    /// accessor.
    #[must_use]
    pub fn unmatched_config_pattern(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::IgnoreDependenciesGlobUnmatched { pattern }
            | Self::IgnoreDependenciesEntryRedundant { pattern } => {
                Some(("ignoreDependencies", pattern.as_str()))
            }
            Self::IgnoreFindingsPatternUnmatched { pattern } => {
                Some(("ignoreFindings", pattern.as_str()))
            }
            Self::EntryPatternRedundant { pattern } => Some(("entry", pattern.as_str())),
            Self::EntryPatternUnmatched { .. }
            | Self::SupportEntryPatternUnmatched { .. }
            | Self::DynamicallyLoadedPatternUnmatched { .. } => self.unmatched_entry_pattern(),
            Self::IgnorePatternsEntryRedundant { pattern } => {
                Some(("ignorePatterns", pattern.as_str()))
            }
            Self::CircularDependenciesAllowUnmatched { pattern, .. } => {
                Some(("circularDependencies.allow", pattern.as_str()))
            }
            Self::IgnoreExportsFileUnmatched { pattern }
            | Self::IgnoreExportsNameUnmatched { pattern, .. } => {
                Some(("ignoreExports", pattern.as_str()))
            }
            Self::DuplicationIgnoreUnmatched { pattern } => {
                Some(("duplication.ignore", pattern.as_str()))
            }
            Self::HealthIgnoreUnmatched { pattern } => Some(("health.ignore", pattern.as_str())),
            _ => None,
        }
    }

    /// The config setting and the pattern of an `entry`, `supportEntry` or
    /// `dynamicallyLoaded` pattern that matched no file. `None` for every
    /// other kind.
    #[must_use]
    pub fn unmatched_entry_pattern(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::EntryPatternUnmatched { pattern } => Some(("entry", pattern.as_str())),
            Self::SupportEntryPatternUnmatched { pattern } => {
                Some(("supportEntry", pattern.as_str()))
            }
            Self::DynamicallyLoadedPatternUnmatched { pattern } => {
                Some(("dynamicallyLoaded", pattern.as_str()))
            }
            _ => None,
        }
    }

    /// The next step for an [`Self::unmatched_entry_pattern`], as one clause
    /// for a one-line note. `None` for every other kind.
    #[must_use]
    pub fn unmatched_entry_pattern_hint(&self) -> Option<&'static str> {
        let (_, pattern) = self.unmatched_entry_pattern()?;
        Some(if pattern.starts_with('!') {
            "a ! prefix does not exclude files in this list; remove the entry"
        } else {
            "patterns are project-root-relative file globs, and fallow skips files in .gitignore; \
             check for typos"
        })
    }

    /// The rule, the `files` globs and the reason of an
    /// `override-rule-ineffective` entry. `None` for every other kind.
    ///
    /// This kind has no single pattern, so
    /// [`Self::unmatched_config_pattern`] does not return it. Each surface
    /// reads both accessors.
    #[must_use]
    pub fn ineffective_override(&self) -> Option<(&str, &[String], &str)> {
        match self {
            Self::OverrideRuleIneffective {
                rule,
                files,
                reason,
            } => Some((rule.as_str(), files.as_slice(), reason.as_str())),
            _ => None,
        }
    }

    /// The next step of an `override-rule-ineffective` entry, as one clause
    /// for a one-line note. `None` for every other kind.
    #[must_use]
    pub fn ineffective_override_hint(&self) -> Option<&'static str> {
        let (rule, _, reason) = self.ineffective_override()?;
        if reason == OVERRIDE_REASON_BASE_RULE_OFF {
            return Some(
                "the top-level rule is off, so the detector does not run; set the top-level rule \
                 on, then use an override to set off for the other files",
            );
        }
        Some(match rule {
            "type-only-dependency" => {
                "project-level rule; move the package to devDependencies, or set the top-level \
                 rule"
            }
            "unused-catalog-entry" => {
                "project-level rule; add `# fallow-ignore-next-line unused-catalog-entry` in \
                 pnpm-workspace.yaml, or set the top-level rule"
            }
            "unconsumed-workspace-export" => {
                "project-level rule; add the package to publicPackages, or set the top-level rule"
            }
            "unused-package-import" => {
                "project-level rule; remove the unused #imports key from package.json, or set the \
                 top-level rule"
            }
            "missing-package-target" => {
                "project-level rule; fix or remove the missing target in package.json, or set the \
                 top-level rule"
            }
            "duplicate-export" => {
                "project-level rule; add the file and export names to ignoreExports"
            }
            "unlisted-binary" => {
                "project-level rule; add the binary to ignoreBinaries, or set the top-level rule"
            }
            "re-export-cycle" => {
                "project-level rule; add `// fallow-ignore-file re-export-cycle` to one file in \
                 the cycle, or set the top-level rule"
            }
            _ if IGNORE_DEPENDENCIES_RULES.contains(&rule) => {
                "project-level rule; add the package to ignoreDependencies, or set the top-level \
                 rule"
            }
            _ => "project-level rule; set the top-level rule",
        })
    }

    /// The rule, the selector and the family members of a
    /// `requested-rule-off` entry. `None` for every other kind.
    #[must_use]
    pub fn requested_rule_off(&self) -> Option<(&str, &str, &[String])> {
        match self {
            Self::RequestedRuleOff { rule, flag, rules } => {
                Some((rule.as_str(), flag.as_str(), rules.as_slice()))
            }
            _ => None,
        }
    }

    /// The package name and the finding count of a `public-package-candidate`
    /// entry. `None` for every other kind.
    #[must_use]
    pub fn public_package_candidate(&self) -> Option<(&str, u32)> {
        match self {
            Self::PublicPackageCandidate { package, findings } => {
                Some((package.as_str(), *findings))
            }
            _ => None,
        }
    }

    /// Whether this is a config entry that matched something but changed
    /// nothing, as opposed to one that matched nothing (issue #3824).
    #[must_use]
    pub const fn is_redundant_config_entry(&self) -> bool {
        matches!(
            self,
            Self::EntryPatternRedundant { .. }
                | Self::IgnoreDependenciesEntryRedundant { .. }
                | Self::IgnorePatternsEntryRedundant { .. }
        )
    }
}

/// The message of a config entry kind that had no effect, or an empty string
/// for any other kind.
pub(super) fn config_entry_message(kind: &WorkspaceDiagnosticKind) -> String {
    match kind {
        WorkspaceDiagnosticKind::IgnoreDependenciesGlobUnmatched { pattern } => format!(
            "ignoreDependencies glob '{pattern}' matched no declared dependency in this run, so \
             it has no effect. A glob matches package names, such as @scope/*. Fix the glob, or \
             remove it from the config."
        ),
        WorkspaceDiagnosticKind::IgnoreFindingsPatternUnmatched { pattern } => format!(
            "ignoreFindings pattern '{pattern}' matched no finding in this run, so it has no \
             effect. A pattern is a glob relative to the project root. Fix the pattern, or \
             remove it from the config."
        ),
        WorkspaceDiagnosticKind::EntryPatternRedundant { pattern } => format!(
            "entry pattern '{pattern}' matched only files that fallow already detects as entry \
             points in this run, so it has no effect. Remove it from the config."
        ),
        WorkspaceDiagnosticKind::EntryPatternUnmatched { .. }
        | WorkspaceDiagnosticKind::SupportEntryPatternUnmatched { .. }
        | WorkspaceDiagnosticKind::DynamicallyLoadedPatternUnmatched { .. } => {
            unmatched_entry_message(kind)
        }
        WorkspaceDiagnosticKind::IgnoreDependenciesEntryRedundant { pattern } => format!(
            "ignoreDependencies entry '{pattern}' hid no dependency finding in this run, so it \
             has no effect. Remove it from the config."
        ),
        WorkspaceDiagnosticKind::IgnorePatternsEntryRedundant { pattern } => format!(
            "ignorePatterns entry '{pattern}' excluded no file that fallow would otherwise \
             analyze in this run, so it has no effect. Remove it from the config, unless it is \
             for files that exist only after a build."
        ),
        WorkspaceDiagnosticKind::CircularDependenciesAllowUnmatched { pattern, .. } => format!(
            "circularDependencies.allow entry {pattern} matched no cycle in this run, so it has \
             no effect. An entry lists the files of one cycle in import order, relative to the \
             project root. Fix the entry, or remove it from the config."
        ),
        WorkspaceDiagnosticKind::IgnoreExportsFileUnmatched { pattern } => format!(
            "ignoreExports file glob '{pattern}' matched no file in this run, so the rule has \
             no effect. A glob is relative to the project root. Fix the glob, or remove it from \
             the config."
        ),
        WorkspaceDiagnosticKind::IgnoreExportsNameUnmatched { pattern, .. } => format!(
            "ignoreExports entry '{pattern}' names no export of a file that the glob matches \
             in this run, so it has no effect. Fix the name if the export was renamed, or \
             remove it from the config."
        ),
        WorkspaceDiagnosticKind::DuplicationIgnoreUnmatched { pattern } => format!(
            "duplication.ignore glob '{pattern}' matched no file in this run, so it has no \
             effect. A glob is relative to the project root. Fix the glob, or remove it from \
             the config."
        ),
        WorkspaceDiagnosticKind::HealthIgnoreUnmatched { pattern } => format!(
            "health.ignore glob '{pattern}' matched no file in this run, so it has no effect. \
             A glob is relative to the project root. Fix the glob, or remove it from the \
             config."
        ),
        WorkspaceDiagnosticKind::OverrideRuleIneffective {
            rule,
            files,
            reason,
        } => ineffective_override_message(rule, files, reason),
        WorkspaceDiagnosticKind::OverrideFilesUnmatched {
            pattern,
            files,
            rules,
            reason,
        } => super::override_glob_text::override_glob_message(pattern, files, rules, reason),
        WorkspaceDiagnosticKind::DuplicationThresholdSkipped => {
            "Fallow did not check the duplication threshold because rules.code-duplication is off."
                .to_owned()
        }
        WorkspaceDiagnosticKind::RequestedRuleOff { rule, flag, rules } if rules.is_empty() => {
            format!(
                "{rule} is off in config, so {flag} did not check it. Set the rule to \"error\" or \
                 \"warn\" to run this check."
            )
        }
        WorkspaceDiagnosticKind::RequestedRuleOff { flag, rules, .. } => format!(
            "Each rule that {flag} can report is off in config ({}), so {flag} did not check them. \
             Set a rule to \"error\" or \"warn\" to run its check.",
            short_rule_names(rules).join(", ")
        ),
        _ => String::new(),
    }
}

fn unmatched_entry_message(kind: &WorkspaceDiagnosticKind) -> String {
    let Some((setting, pattern)) = kind.unmatched_entry_pattern() else {
        return String::new();
    };
    if pattern.starts_with('!') {
        return format!(
            "{setting} pattern '{pattern}' matched no file in this run, so it has no effect. A ! \
             prefix does not exclude files in this list. Remove it from the config, and write the \
             other patterns so that they do not match these files."
        );
    }
    format!(
        "{setting} pattern '{pattern}' matched no file in this run, so it has no effect. A \
         pattern is a glob of files, not folders, relative to the project root. Fallow skips the \
         files that .gitignore excludes. Fix the pattern, or remove it from the config."
    )
}

fn ineffective_override_message(rule: &str, files: &[String], reason: &str) -> String {
    let globs = files.join(", ");
    let prefix = format!("overrides.rules.{rule} has no effect for files matching [{globs}]");
    if reason == OVERRIDE_REASON_BASE_RULE_OFF {
        return format!(
            "{prefix}: the top-level rule is off, by default or by config, so the detector does \
             not run. Set `rules.{rule}` to `warn` or `error`. Then add an override that sets \
             `off` for the other files."
        );
    }
    let remedy = match rule {
        "type-only-dependency" => {
            format!("Move the package to `devDependencies`, or set `rules.{rule}`.")
        }
        "unused-catalog-entry" => format!(
            "In `pnpm-workspace.yaml`, add `# fallow-ignore-next-line unused-catalog-entry` \
             above the entry, or set `rules.{rule}`."
        ),
        "duplicate-export" => "Add the file and export names to top-level `ignoreExports`. That \
             entry also exempts these exports from unused-export."
            .to_owned(),
        "re-export-cycle" => format!(
            "Add `// fallow-ignore-file re-export-cycle` to one file in the cycle, or set \
             `rules.{rule}`."
        ),
        _ if IGNORE_DEPENDENCIES_RULES.contains(&rule) => format!(
            "To hide one package, add it to `ignoreDependencies`. That entry applies to the \
             whole project. To change the rule for all packages, set `rules.{rule}`."
        ),
        _ => format!("Set `rules.{rule}`."),
    };
    format!(
        "{prefix}: {rule} is a project-level rule, so fallow reads only the top-level severity. \
         {remedy}"
    )
}

/// The most names that a note lists before it gives a count.
const MAX_LISTED_RULES: usize = 6;

/// The names of `rules` for a one-line note. A group stands for its rules when
/// the list has all of them. A long list ends with the count of the rest.
#[must_use]
pub fn short_rule_names(rules: &[String]) -> Vec<String> {
    let mut rest: Vec<&str> = rules.iter().map(String::as_str).collect();
    let mut names = Vec::new();
    for (group, members) in crate::rules::RULE_GROUPS {
        let is_member = |code: &str| {
            crate::rules::Rule::from_code(code).is_some_and(|rule| members.contains(rule))
        };
        let count = rest.iter().filter(|code| is_member(code)).count();
        if count > 1 && count == members.iter().count() {
            names.push(format!("all {group} rules"));
            rest.retain(|code| !is_member(code));
        }
    }
    names.extend(rest.into_iter().map(str::to_owned));
    if names.len() > MAX_LISTED_RULES {
        let more = names.split_off(MAX_LISTED_RULES - 1).len();
        names.push(format!("and {more} more"));
    }
    names
}
