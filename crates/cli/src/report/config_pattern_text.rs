//! The text of the config entries that had no effect outside JSON and SARIF:
//! the unmatched patterns (`ignoreFindings`, `ignoreDependencies`,
//! `circularDependencies.allow`, `ignoreExports`, `duplication.ignore`,
//! `health.ignore`, `entry`, `supportEntry`, `dynamicallyLoaded`), the
//! redundant entries (`entry`, `ignoreDependencies`, `ignorePatterns`), the
//! `overrides` rules that cannot change a result, the `overrides[].files`
//! globs that matched no file, the requested checks that did not run
//! because their rule is off, and the workspace packages that look published
//! but that `publicPackages` does not list.
//!
//! Every output reads the same `workspace_diagnostics[]` entries, and each
//! format carries them in exactly one place:
//!
//! - JSON has the entries, SARIF has configuration notifications.
//! - Markdown, the job summary, the PR comment and the review summary body
//!   have a Markdown section.
//! - Every other format has a stderr note, so its stdout stays unchanged.
//!
//! The `fallow duplication` and `fallow health` runs state only their own
//! `ignore` globs. JSON, the PR comment, the review summary body and the job
//! summary carry them. Their SARIF and Markdown documents have no config
//! section, so those formats get a stderr note, see
//! [`print_section_stderr_notes`].
//!
//! A live run and `fallow report --from` use the same place for one format,
//! so a re-render of a saved envelope states what the live run stated.
//!
//! A config value is untrusted: a pull request can change the config, and
//! `fallow report --from` reads the values from a saved file. Each config value
//! goes through [`single_line`] for a stderr note and through [`markdown_value`]
//! for a Markdown section. These helpers do not change a normal glob.

use fallow_config::{OutputFormat, WorkspaceDiagnostic};
use fallow_output::markdown_code_span;
use fallow_types::workspace::short_rule_names;

/// Replace each run of control characters and line separators with one space,
/// so a config value stays on its line and cannot send a terminal escape code.
fn single_line(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_run = false;
    for ch in value.chars() {
        let separator = ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}');
        if !separator {
            out.push(ch);
        } else if !in_run {
            out.push(' ');
        }
        in_run = separator;
    }
    out
}

/// A config value as one Markdown code span on one line. A backtick in the
/// value cannot close the span, and a line break cannot start a new block.
fn markdown_value(value: &str) -> String {
    markdown_code_span(&single_line(value))
}

/// Whether `format` carries the entries in the document on stdout. A format
/// that does not gets a stderr note from [`print_stderr_notes`].
#[must_use]
pub const fn document_carries(format: OutputFormat) -> bool {
    matches!(
        format,
        OutputFormat::Json
            | OutputFormat::Sarif
            | OutputFormat::Markdown
            | OutputFormat::GithubSummary
            | OutputFormat::PrCommentGithub
            | OutputFormat::PrCommentGitlab
            | OutputFormat::ReviewGithub
            | OutputFormat::ReviewGitlab
    )
}

/// Print one stderr note per setting with unmatched patterns, unless `format`
/// carries the entries in its document or `quiet` is set.
pub fn print_stderr_notes(diagnostics: &[WorkspaceDiagnostic], format: OutputFormat, quiet: bool) {
    if quiet || document_carries(format) {
        return;
    }
    for note in stderr_notes(diagnostics) {
        errln!("{note}");
    }
}

/// Whether `format` carries section-only config notes in its stdout document.
#[must_use]
pub const fn section_document_carries(format: OutputFormat) -> bool {
    matches!(
        format,
        OutputFormat::Json
            | OutputFormat::GithubSummary
            | OutputFormat::PrCommentGithub
            | OutputFormat::PrCommentGitlab
            | OutputFormat::ReviewGithub
            | OutputFormat::ReviewGitlab
    )
}

/// Print the stderr notes of a duplication or health run, unless `format`
/// carries the entries in its document or `quiet` is set. The SARIF and
/// Markdown documents of these runs have no config section, so they get a
/// note.
pub fn print_section_stderr_notes(
    diagnostics: &[WorkspaceDiagnostic],
    format: OutputFormat,
    quiet: bool,
) {
    if quiet || section_document_carries(format) {
        return;
    }
    for note in stderr_notes(diagnostics) {
        errln!("{note}");
    }
}

/// One note line per config setting with unmatched patterns, in the order
/// `ignoreFindings`, `ignoreDependencies`, `circularDependencies.allow`, then one note line per config
/// setting with redundant entries, in the order `entry`,
/// `ignoreDependencies`, `ignorePatterns`, then the notes of the `entry`,
/// `supportEntry` and `dynamicallyLoaded` patterns that matched no file, then
/// one note line per `overrides`
/// rule that had no effect, then one note line per `overrides[].files` glob
/// that matched no file, then one note line per requested rule that is off,
/// then one note line for the packages that look published.
#[must_use]
pub fn stderr_notes(diagnostics: &[WorkspaceDiagnostic]) -> Vec<String> {
    let patterns_of = |kind: &str| -> Vec<String> {
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind.id() == kind)
            .filter_map(|diagnostic| diagnostic.kind.unmatched_config_pattern())
            .map(|(_, pattern)| single_line(pattern))
            .collect()
    };
    let notes = [
        (
            "ignore-findings-pattern-unmatched",
            ("ignoreFindings pattern", "ignoreFindings patterns"),
            "matched no finding this run",
            "patterns are project-root-relative globs; check for typos",
        ),
        (
            "ignore-dependencies-glob-unmatched",
            ("ignoreDependencies glob", "ignoreDependencies globs"),
            "matched no declared dependency this run",
            "globs match package names such as @scope/*; check for typos",
        ),
        (
            "circular-dependencies-allow-unmatched",
            (
                "circularDependencies.allow entry",
                "circularDependencies.allow entries",
            ),
            "matched no cycle this run",
            "an entry lists the files of one cycle in import order; check the paths",
        ),
        (
            "ignore-exports-file-unmatched",
            ("ignoreExports file glob", "ignoreExports file globs"),
            "matched no file this run",
            "globs are project-root-relative; fix the glob or remove the rule",
        ),
        (
            "ignore-exports-name-unmatched",
            ("ignoreExports name", "ignoreExports names"),
            "is not an export of its files this run",
            "remove the name, or fix it if the export was renamed",
        ),
        (
            "duplication-ignore-unmatched",
            ("duplication.ignore glob", "duplication.ignore globs"),
            "matched no file this run",
            "globs are project-root-relative; check for typos",
        ),
        (
            "health-ignore-unmatched",
            ("health.ignore glob", "health.ignore globs"),
            "matched no file this run",
            "globs are project-root-relative; check for typos",
        ),
        (
            "entry-pattern-redundant",
            ("entry pattern", "entry patterns"),
            "matched only files that are entry points anyway",
            "remove from the config",
        ),
        (
            "ignore-dependencies-entry-redundant",
            ("ignoreDependencies entry", "ignoreDependencies entries"),
            "hid no dependency finding this run",
            "remove from the config",
        ),
        (
            "ignore-patterns-entry-redundant",
            ("ignorePatterns entry", "ignorePatterns entries"),
            "excluded no file that fallow would otherwise analyze this run",
            "remove from the config; a glob for build output has an effect only after a build",
        ),
    ];
    let override_notes = diagnostics.iter().filter_map(|diagnostic| {
        let (rule, files, _) = diagnostic.kind.ineffective_override()?;
        let hint = diagnostic.kind.ineffective_override_hint()?;
        let rule = single_line(rule);
        let globs = files
            .iter()
            .map(|glob| single_line(glob))
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "Note: override rule had no effect: {rule} for [{globs}] ({hint})."
        ))
    });
    let override_glob_notes =
        override_glob_groups(diagnostics)
            .into_iter()
            .map(|(hint, patterns)| {
                let noun = if patterns.len() == 1 { "glob" } else { "globs" };
                let patterns = patterns
                    .iter()
                    .map(|pattern| single_line(pattern))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "Note: overrides[].files {noun} matched no file this run: {patterns} ({hint})."
                )
            });
    let threshold_notes = diagnostics
        .iter()
        .filter(|note| {
            matches!(
                note.kind,
                fallow_config::WorkspaceDiagnosticKind::DuplicationThresholdSkipped
            )
        })
        .map(|note| format!("Note: {}", single_line(&note.message)));
    let requested_notes = diagnostics.iter().filter_map(|diagnostic| {
        let (rule, flag, rules) = diagnostic.kind.requested_rule_off()?;
        let flag = single_line(flag);
        if rules.is_empty() {
            return Some(format!(
                "Note: {} is off in config, so {flag} did not check it. Set the rule to \"error\" \
                 or \"warn\" to run this check.",
                single_line(rule),
            ));
        }
        Some(format!(
            "Note: each rule that {flag} can report is off in config ({}), so {flag} did not \
             check them. Set a rule to \"error\" or \"warn\" to run its check.",
            single_line(&short_rule_names(rules).join(", ")),
        ))
    });
    let candidates: Vec<String> = diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let (package, findings) = diagnostic.kind.public_package_candidate()?;
            let noun = if findings == 1 { "finding" } else { "findings" };
            Some(format!(
                "{} ({findings} {noun} on the exports or members of its entry)",
                single_line(package)
            ))
        })
        .collect();
    let candidate_note = (!candidates.is_empty()).then(|| {
        format!(
            "Note: these workspace packages look published, but publicPackages does not list \
             them: {}. If a package is published, add it to publicPackages, so fallow treats its \
             entry exports as public API.",
            candidates.join(", ")
        )
    });
    notes
        .into_iter()
        .filter_map(|(kind, (singular, plural), outcome, hint)| {
            let patterns = patterns_of(kind);
            if patterns.is_empty() {
                return None;
            }
            let noun = if patterns.len() == 1 {
                singular
            } else {
                plural
            };
            Some(format!(
                "Note: {noun} {outcome}: {} ({hint}).",
                patterns.join(", ")
            ))
        })
        .chain(unmatched_entry_notes(diagnostics))
        .chain(override_notes)
        .chain(override_glob_notes)
        .chain(threshold_notes)
        .chain(requested_notes)
        .chain(candidate_note)
        .collect()
}

/// One note line per setting and hint for the `entry`, `supportEntry` and
/// `dynamicallyLoaded` patterns that matched no file, in the order of the
/// first pattern of each line.
fn unmatched_entry_notes(diagnostics: &[WorkspaceDiagnostic]) -> Vec<String> {
    let mut groups: Vec<((&str, &str), Vec<String>)> = Vec::new();
    for diagnostic in diagnostics {
        let Some((setting, pattern)) = diagnostic.kind.unmatched_entry_pattern() else {
            continue;
        };
        let Some(hint) = diagnostic.kind.unmatched_entry_pattern_hint() else {
            continue;
        };
        let pattern = single_line(pattern);
        match groups.iter_mut().find(|(key, _)| *key == (setting, hint)) {
            Some((_, patterns)) => patterns.push(pattern),
            None => groups.push(((setting, hint), vec![pattern])),
        }
    }
    groups
        .into_iter()
        .map(|((setting, hint), patterns)| {
            let noun = if patterns.len() == 1 {
                "pattern"
            } else {
                "patterns"
            };
            format!(
                "Note: {setting} {noun} matched no file this run: {} ({hint}).",
                patterns.join(", ")
            )
        })
        .collect()
}

/// The `overrides[].files` globs that matched no file, grouped by their hint
/// in the order of the first glob of each group.
fn override_glob_groups(diagnostics: &[WorkspaceDiagnostic]) -> Vec<(&'static str, Vec<&str>)> {
    let mut groups: Vec<(&'static str, Vec<&str>)> = Vec::new();
    for diagnostic in diagnostics {
        let Some((pattern, _, _, _)) = diagnostic.kind.unmatched_override_glob() else {
            continue;
        };
        let Some(hint) = diagnostic.kind.unmatched_override_glob_hint() else {
            continue;
        };
        match groups.iter_mut().find(|(known, _)| *known == hint) {
            Some((_, patterns)) => {
                if !patterns.contains(&pattern) {
                    patterns.push(pattern);
                }
            }
            None => groups.push((hint, vec![pattern])),
        }
    }
    groups
}

/// The Markdown sections that list the unmatched patterns, the redundant
/// entries, the requested checks that did not run and the `overrides` rules
/// with no effect, or `None` when there are none. The text starts with a blank
/// line, so a caller appends it directly after the findings.
#[must_use]
pub fn markdown_section(diagnostics: &[WorkspaceDiagnostic]) -> Option<String> {
    let lines = |redundant: bool, outcome: &str| -> Vec<String> {
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind.is_redundant_config_entry() == redundant)
            .filter_map(|diagnostic| {
                let (setting, pattern) = diagnostic.kind.unmatched_config_pattern()?;
                let pattern = markdown_value(pattern);
                Some(format!("- `{setting}`: {pattern} {outcome}"))
            })
            .collect()
    };
    let unmatched = lines(false, "matched nothing in this run");
    let redundant = lines(true, "had no effect in this run");
    let mut sections = Vec::new();
    if !unmatched.is_empty() {
        sections.push(format!(
            "\n## Unmatched config patterns\n\nThese entries had no effect. Fix a typo, or \
             remove the entry from the config.\n\n{}",
            unmatched.join("\n")
        ));
    }
    if !redundant.is_empty() {
        sections.push(format!(
            "\n## Redundant config entries\n\nThese entries matched, but fallow does the same \
             without them. Remove the entry from the config.\n\n{}",
            redundant.join("\n")
        ));
    }
    for note in diagnostics {
        if matches!(
            note.kind,
            fallow_config::WorkspaceDiagnosticKind::DuplicationThresholdSkipped
        ) {
            sections.push(format!(
                "\n## Duplication threshold\n\n{}",
                markdown_value(&note.message)
            ));
        }
    }
    sections.extend(requested_section(diagnostics));
    let overrides: Vec<String> = diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let (rule, files, _) = diagnostic.kind.ineffective_override()?;
            let hint = diagnostic.kind.ineffective_override_hint()?;
            let rule = markdown_value(rule);
            let globs = files
                .iter()
                .map(|glob| markdown_value(glob))
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("- {rule} for {globs}: {hint}"))
        })
        .collect();
    if !overrides.is_empty() {
        sections.push(format!(
            "\n## Override rules with no effect\n\nFallow ignored these `overrides` rules. Each \
             line names the mechanism that works.\n\n{}",
            overrides.join("\n")
        ));
    }
    let override_globs: Vec<String> = diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let (pattern, _, _, _) = diagnostic.kind.unmatched_override_glob()?;
            let hint = diagnostic.kind.unmatched_override_glob_hint()?;
            Some(format!("- {}: {hint}", markdown_value(pattern)))
        })
        .collect();
    if !override_globs.is_empty() {
        sections.push(format!(
            "\n## Override globs that match no file\n\nThese `overrides[].files` globs \
             matched no project file, so their override has no effect for them.\n\n{}",
            override_globs.join("\n")
        ));
    }
    sections.extend(candidate_section(diagnostics));
    (!sections.is_empty()).then(|| sections.join("\n"))
}

/// The Markdown section that lists the requested checks that did not run, or
/// `None` when there are none.
fn requested_section(diagnostics: &[WorkspaceDiagnostic]) -> Option<String> {
    let requested: Vec<String> = diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let (rule, flag, rules) = diagnostic.kind.requested_rule_off()?;
            let flag = markdown_value(flag);
            if rules.is_empty() {
                return Some(format!(
                    "- {} is off in config, so {flag} did not check it.",
                    markdown_value(rule),
                ));
            }
            let rules: Vec<String> = short_rule_names(rules)
                .iter()
                .map(|rule| markdown_value(rule))
                .collect();
            Some(format!(
                "- Each rule that {flag} can report is off in config ({}), so {flag} did not \
                 check them.",
                rules.join(", "),
            ))
        })
        .collect();
    (!requested.is_empty()).then(|| {
        format!(
            "\n## Requested checks that did not run\n\n{}\n\nSet each rule to \"error\" or \
             \"warn\" to run the check.",
            requested.join("\n")
        )
    })
}

/// The Markdown section that lists the workspace packages that look
/// published, or `None` when there are none.
fn candidate_section(diagnostics: &[WorkspaceDiagnostic]) -> Option<String> {
    let candidates: Vec<String> = diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let (package, findings) = diagnostic.kind.public_package_candidate()?;
            let noun = if findings == 1 { "finding" } else { "findings" };
            Some(format!(
                "- {}: {findings} {noun} on the exports or members of its entry",
                markdown_value(package)
            ))
        })
        .collect();
    (!candidates.is_empty()).then(|| {
        format!(
            "\n## Packages that look published\n\nThese workspace packages are not private and \
             have an entry field, but `publicPackages` does not list them. If a package is \
             published, add it to `publicPackages`, so fallow treats its entry exports as public \
             API.\n\n{}",
            candidates.join("\n")
        )
    })
}

/// The config entries with no effect of a saved JSON envelope.
///
/// The dead-code and combined envelopes keep the dead-code diagnostics in the
/// top-level `workspace_diagnostics[]`, the audit envelope keeps them in
/// `dead_code.workspace_diagnostics[]`. An entry this build cannot read (a
/// kind from a newer release) is skipped, not fatal. A pattern that shows at
/// two places is returned once.
#[must_use]
pub fn envelope_diagnostics(envelope: &serde_json::Value) -> Vec<WorkspaceDiagnostic> {
    let mut diagnostics: Vec<WorkspaceDiagnostic> = Vec::new();
    for pointer in ["/workspace_diagnostics", "/dead_code/workspace_diagnostics"] {
        let entries = envelope
            .pointer(pointer)
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                <WorkspaceDiagnostic as serde::Deserialize>::deserialize(entry).ok()
            })
            .filter(|diagnostic| {
                diagnostic.kind.unmatched_config_pattern().is_some()
                    || diagnostic.kind.ineffective_override().is_some()
                    || diagnostic.kind.unmatched_override_glob().is_some()
                    || diagnostic.kind.requested_rule_off().is_some()
                    || diagnostic.kind.public_package_candidate().is_some()
            });
        for diagnostic in entries {
            if !diagnostics
                .iter()
                .any(|known| known.kind == diagnostic.kind)
            {
                diagnostics.push(diagnostic);
            }
        }
    }
    diagnostics
}

#[cfg(test)]
mod tests {
    use fallow_config::{OutputFormat, WorkspaceDiagnostic, WorkspaceDiagnosticKind};

    use super::{document_carries, envelope_diagnostics, markdown_section, stderr_notes};

    fn diagnostic(kind: WorkspaceDiagnosticKind) -> WorkspaceDiagnostic {
        let root = std::path::Path::new("/project");
        WorkspaceDiagnostic::new(root, root.to_path_buf(), kind)
    }

    fn glob(pattern: &str) -> WorkspaceDiagnostic {
        diagnostic(WorkspaceDiagnosticKind::IgnoreDependenciesGlobUnmatched {
            pattern: pattern.to_owned(),
        })
    }

    fn finding_pattern(pattern: &str) -> WorkspaceDiagnostic {
        diagnostic(WorkspaceDiagnosticKind::IgnoreFindingsPatternUnmatched {
            pattern: pattern.to_owned(),
        })
    }

    #[test]
    fn stderr_notes_group_patterns_per_setting() {
        let notes = stderr_notes(&[
            glob("@a/*"),
            diagnostic(WorkspaceDiagnosticKind::NodeModulesMissing),
            glob("@b/*"),
            finding_pattern("src/legcy/**"),
        ]);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(
            notes[0].starts_with(
                "Note: ignoreFindings pattern matched no finding this run: src/legcy/**"
            ),
            "{notes:?}"
        );
        assert!(
            notes[1].starts_with(
                "Note: ignoreDependencies globs matched no declared dependency this run: @a/*, @b/*"
            ),
            "{notes:?}"
        );
        assert!(stderr_notes(&[]).is_empty());
    }

    fn redundant_entries() -> Vec<WorkspaceDiagnostic> {
        vec![
            diagnostic(WorkspaceDiagnosticKind::IgnorePatternsEntryRedundant {
                pattern: "dist/**".to_owned(),
            }),
            diagnostic(WorkspaceDiagnosticKind::EntryPatternRedundant {
                pattern: "src/index.ts".to_owned(),
            }),
            diagnostic(WorkspaceDiagnosticKind::IgnoreDependenciesEntryRedundant {
                pattern: "left-pad".to_owned(),
            }),
            diagnostic(WorkspaceDiagnosticKind::IgnoreDependenciesEntryRedundant {
                pattern: "lodash".to_owned(),
            }),
        ]
    }

    #[test]
    fn stderr_notes_keep_unmatched_and_redundant_dependency_entries_apart() {
        let mut diagnostics = redundant_entries();
        diagnostics.push(glob("@typo/*"));
        let notes = stderr_notes(&diagnostics);
        assert_eq!(
            notes,
            vec![
                "Note: ignoreDependencies glob matched no declared dependency this run: @typo/* \
                 (globs match package names such as @scope/*; check for typos)."
                    .to_owned(),
                "Note: entry pattern matched only files that are entry points anyway: \
                 src/index.ts (remove from the config)."
                    .to_owned(),
                "Note: ignoreDependencies entries hid no dependency finding this run: left-pad, \
                 lodash (remove from the config)."
                    .to_owned(),
                "Note: ignorePatterns entry excluded no file that fallow would otherwise analyze \
                 this run: dist/** (remove from the config; a glob for build output has an \
                 effect only after a build)."
                    .to_owned(),
            ]
        );
    }

    #[test]
    fn markdown_lists_redundant_entries_in_their_own_section() {
        let only_redundant = markdown_section(&redundant_entries()).expect("redundant entries");
        assert!(
            only_redundant.starts_with("\n## Redundant config entries\n"),
            "{only_redundant}"
        );
        assert!(!only_redundant.contains("Unmatched"), "{only_redundant}");
        assert!(
            only_redundant.contains("- `entry`: `src/index.ts` had no effect in this run"),
            "{only_redundant}"
        );

        let mut diagnostics = redundant_entries();
        diagnostics.push(glob("@typo/*"));
        let both = markdown_section(&diagnostics).expect("both sections");
        let unmatched = both
            .find("## Unmatched config patterns")
            .expect("unmatched section");
        let redundant = both
            .find("## Redundant config entries")
            .expect("redundant section");
        assert!(unmatched < redundant, "{both}");
        assert!(
            !both[unmatched..redundant].contains("left-pad"),
            "a redundant entry stays out of the unmatched section: {both}"
        );
    }

    #[test]
    fn markdown_section_lists_each_unmatched_pattern() {
        let diagnostics = [
            glob("@typo/*"),
            diagnostic(WorkspaceDiagnosticKind::NodeModulesMissing),
        ];
        let section = markdown_section(&diagnostics).expect("one unmatched pattern");
        assert!(
            section.contains("## Unmatched config patterns"),
            "{section}"
        );
        assert!(
            section.contains("- `ignoreDependencies`: `@typo/*` matched nothing"),
            "{section}"
        );
        assert!(!section.contains("node_modules"), "{section}");
        assert!(markdown_section(&diagnostics[1..]).is_none());
    }

    fn override_entry(rule: &str, files: &[&str], reason: &str) -> WorkspaceDiagnostic {
        diagnostic(WorkspaceDiagnosticKind::OverrideRuleIneffective {
            rule: rule.to_owned(),
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            reason: reason.to_owned(),
        })
    }

    #[test]
    fn override_rules_get_one_note_per_entry_after_the_other_notes() {
        let notes = stderr_notes(&[
            override_entry("duplicate-export", &["src/**", "lib/**"], "project-level"),
            override_entry("unused-file", &["gen/**"], "base-rule-off"),
            glob("@typo/*"),
        ]);
        assert_eq!(
            notes,
            vec![
                "Note: ignoreDependencies glob matched no declared dependency this run: @typo/* \
                 (globs match package names such as @scope/*; check for typos)."
                    .to_owned(),
                "Note: override rule had no effect: duplicate-export for [src/**, lib/**] \
                 (project-level rule; add the file and export names to ignoreExports)."
                    .to_owned(),
                "Note: override rule had no effect: unused-file for [gen/**] (the top-level \
                 rule is off, so the detector does not run; set the top-level rule on, then use \
                 an override to set off for the other files)."
                    .to_owned(),
            ]
        );
    }

    #[test]
    fn markdown_lists_override_rules_in_their_own_section() {
        let section = markdown_section(&[override_entry(
            "re-export-cycle",
            &["src/**", "lib/**"],
            "project-level",
        )])
        .expect("one override rule");
        assert!(
            section.starts_with("\n## Override rules with no effect\n"),
            "{section}"
        );
        assert!(
            section.contains(
                "- `re-export-cycle` for `src/**`, `lib/**`: project-level rule; add `// \
                 fallow-ignore-file re-export-cycle` to one file in the cycle, or set the \
                 top-level rule"
            ),
            "{section}"
        );
        assert!(!section.contains("Redundant"), "{section}");
        assert!(!section.contains("Unmatched"), "{section}");
    }

    #[test]
    fn envelope_diagnostics_read_override_rules() {
        let entry = override_entry("duplicate-export", &["src/**"], "project-level");
        let entries = serde_json::to_value([&entry, &entry]).expect("serialize diagnostics");
        let envelope = serde_json::json!({ "workspace_diagnostics": entries });
        let read = envelope_diagnostics(&envelope);
        assert_eq!(read.len(), 1, "an equal entry is read once");
        assert_eq!(read[0].kind, entry.kind);
        assert_eq!(read[0].message, entry.message);
    }

    fn requested(rule: &str, flag: &str) -> WorkspaceDiagnostic {
        diagnostic(WorkspaceDiagnosticKind::RequestedRuleOff {
            rule: rule.to_owned(),
            flag: flag.to_owned(),
            rules: Vec::new(),
        })
    }

    #[test]
    fn requested_rules_get_one_note_per_entry_after_the_other_notes() {
        let notes = stderr_notes(&[
            requested("unused-dependency", "--only-rules unused-dependency"),
            override_entry("unused-file", &["gen/**"], "base-rule-off"),
        ]);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].starts_with("Note: override rule"), "{notes:?}");
        assert_eq!(
            notes[1],
            "Note: unused-dependency is off in config, so --only-rules unused-dependency did not check it. Set \
             the rule to \"error\" or \"warn\" to run this check."
        );
    }

    #[test]
    fn markdown_lists_requested_rules_after_the_redundant_entries() {
        let mut diagnostics = redundant_entries();
        diagnostics.push(requested(
            "unused-dependency",
            "--only-rules unused-dependency",
        ));
        let section = markdown_section(&diagnostics).expect("two sections");
        let redundant = section
            .find("## Redundant config entries")
            .expect("redundant section");
        let wanted = section
            .find(
                "## Requested checks that did not run\n\n- `unused-dependency` is off in \
                 config, so `--only-rules unused-dependency` did not check it.\n\nSet each rule to \"error\" or \
                 \"warn\" to run the check.",
            )
            .expect("requested section");
        assert!(redundant < wanted, "{section}");
    }

    #[test]
    fn a_hostile_saved_value_of_a_requested_rule_stays_on_its_line() {
        let entry = requested(HOSTILE, HOSTILE);
        let section = markdown_section(std::slice::from_ref(&entry)).expect("one entry");
        assert!(
            !section.lines().any(|line| line.starts_with("# injected")),
            "{section}"
        );
        assert!(!section.contains('\u{1b}'), "{section}");
        let notes = stderr_notes(&[entry]);
        assert_eq!(notes.len(), 1);
        assert!(!notes[0].contains(['\n', '\u{1b}']), "{notes:?}");
    }

    const HOSTILE: &str = "src/a`b\n\n# injected\r\n<img src=x>\u{1b}[31m\t**";

    #[test]
    fn markdown_keeps_a_hostile_value_inside_one_code_span() {
        let section = markdown_section(&[
            glob(HOSTILE),
            diagnostic(WorkspaceDiagnosticKind::EntryPatternRedundant {
                pattern: HOSTILE.to_owned(),
            }),
            override_entry(HOSTILE, &[HOSTILE, "lib/**"], "project-level"),
        ])
        .expect("three entries");
        let span = "``src/a`b # injected <img src=x> [31m **``";
        for line in [
            format!("- `ignoreDependencies`: {span} matched nothing in this run"),
            format!("- `entry`: {span} had no effect in this run"),
            format!("- {span} for {span}, `lib/**`: project-level rule; set the top-level rule"),
        ] {
            assert!(
                section.lines().any(|candidate| candidate == line),
                "{line} is not a line of {section}"
            );
        }
        assert!(
            !section.lines().any(|line| line.starts_with("# injected")),
            "{section}"
        );
        assert!(!section.contains('\u{1b}'), "{section}");
    }

    #[test]
    fn stderr_notes_hold_no_control_character_of_a_value() {
        let notes = stderr_notes(&[
            glob(HOSTILE),
            glob("@b/*"),
            override_entry(HOSTILE, &[HOSTILE, "lib/**"], "project-level"),
        ]);
        let value = "src/a`b # injected <img src=x> [31m **";
        assert_eq!(
            notes,
            vec![
                format!(
                    "Note: ignoreDependencies globs matched no declared dependency this run: \
                     {value}, @b/* (globs match package names such as @scope/*; check for typos)."
                ),
                format!(
                    "Note: override rule had no effect: {value} for [{value}, lib/**] \
                     (project-level rule; set the top-level rule)."
                ),
            ]
        );
    }

    #[test]
    fn a_line_separator_in_a_value_does_not_reach_the_output() {
        let value = "a\u{2028}b\u{2029}c\u{85}d";
        let section = markdown_section(&[glob(value)]).expect("one entry");
        assert!(section.contains("`a b c d`"), "{section}");
        let notes = stderr_notes(&[glob(value)]);
        assert!(notes[0].contains(": a b c d ("), "{notes:?}");
    }

    #[test]
    fn each_format_has_one_carrier() {
        for format in [
            OutputFormat::Json,
            OutputFormat::Sarif,
            OutputFormat::Markdown,
            OutputFormat::GithubSummary,
            OutputFormat::PrCommentGithub,
            OutputFormat::PrCommentGitlab,
            OutputFormat::ReviewGithub,
            OutputFormat::ReviewGitlab,
        ] {
            assert!(document_carries(format), "{format:?}");
        }
        for format in [
            OutputFormat::Human,
            OutputFormat::Compact,
            OutputFormat::CodeClimate,
            OutputFormat::GithubAnnotations,
        ] {
            assert!(!document_carries(format), "{format:?}");
        }
    }

    #[test]
    fn envelope_diagnostics_read_every_envelope_shape_once() {
        let requested_entry = requested("unused-dependency", "--only-rules unused-dependency");
        let saved = serde_json::json!({
            "workspace_diagnostics": [serde_json::to_value(&requested_entry).expect("entry")]
        });
        assert_eq!(envelope_diagnostics(&saved)[0].kind, requested_entry.kind);

        let entries = serde_json::to_value([
            glob("@typo/*"),
            finding_pattern("src/legcy/**"),
            diagnostic(WorkspaceDiagnosticKind::NodeModulesMissing),
        ])
        .expect("serialize diagnostics");
        let unknown = serde_json::json!({"kind": "from-a-newer-release", "path": "."});
        for envelope in [
            serde_json::json!({ "workspace_diagnostics": entries }),
            serde_json::json!({ "dead_code": { "workspace_diagnostics": entries } }),
            serde_json::json!({
                "workspace_diagnostics": [unknown, entries[0]],
                "dead_code": { "workspace_diagnostics": entries },
            }),
        ] {
            let diagnostics = envelope_diagnostics(&envelope);
            let patterns = diagnostics
                .iter()
                .filter_map(|diagnostic| diagnostic.kind.unmatched_config_pattern())
                .collect::<Vec<_>>();
            assert_eq!(
                patterns,
                vec![
                    ("ignoreDependencies", "@typo/*"),
                    ("ignoreFindings", "src/legcy/**")
                ],
                "{envelope}"
            );
        }
        assert!(envelope_diagnostics(&serde_json::json!({})).is_empty());
    }

    fn candidate(package: &str, findings: u32) -> WorkspaceDiagnostic {
        diagnostic(WorkspaceDiagnosticKind::PublicPackageCandidate {
            package: package.to_owned(),
            findings,
        })
    }

    #[test]
    fn packages_that_look_published_share_one_note_and_one_section() {
        let entries = [candidate("@x/sdk", 227), candidate("@x/ui", 1)];
        let notes = stderr_notes(&entries);
        assert_eq!(
            notes,
            vec![
                "Note: these workspace packages look published, but publicPackages does not list \
                 them: @x/sdk (227 findings on the exports or members of its entry), @x/ui (1 \
                 finding on the exports or members of its entry). If a package is published, add it to publicPackages, so fallow treats \
                 its entry exports as public API."
                    .to_owned()
            ]
        );
        let section = markdown_section(&entries).expect("one section");
        assert!(
            section.contains(
                "## Packages that look published\n\nThese workspace packages are not private"
            ) && section.contains(
                "- `@x/sdk`: 227 findings on the exports or members of its entry\n- `@x/ui`: 1 \
                 finding on the exports or members of its entry"
            ),
            "{section}"
        );
    }

    #[test]
    fn a_saved_package_candidate_is_read_and_stays_on_its_line() {
        let entry = candidate(HOSTILE, 3);
        let envelope = serde_json::json!({ "dead_code": { "workspace_diagnostics": [&entry] } });
        let read = envelope_diagnostics(&envelope);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].kind, entry.kind);
        let notes = stderr_notes(&read);
        assert!(!notes[0].contains(['\n', '\u{1b}']), "{notes:?}");
        let section = markdown_section(&read).expect("one section");
        assert!(
            !section.lines().any(|line| line.starts_with("# injected")),
            "{section}"
        );
    }
}
