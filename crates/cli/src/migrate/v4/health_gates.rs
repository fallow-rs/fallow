//! Migration rules for v4 unified `fallow health` gates.
//!
//! In v3, a `fallow health` run without a gate flag or `--complexity` that
//! requested a view section or `--format badge`, or a run that passed
//! `--min-score` without `--min-severity`, exited 0 on blocking complexity
//! findings. In v4, displayed sections, output formats, and `--min-score`
//! never scope or disable `health-findings`: every `fallow health` run judges
//! blocking findings unless `--min-severity` replaces it or `--report-only`
//! makes gates advisory.
//!
//! Under default migration mode, affected invocations receive a note. Under
//! `--preserve-v3-defaults`, gate-free view-only and badge invocations are
//! rewritten; invocations that already configure another gate (including
//! `--min-score`) or `--css` without `--complexity` receive a note only so
//! migration never weakens an existing gate.

/// Migration action for one CLI `fallow health` invocation.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CliHealthAction {
    /// No migration action needed (not an affected health run, or already
    /// preserves its v3 exit behavior).
    None,
    /// Append ` --report-only` at `insert_at` (`--preserve-v3-defaults` on a
    /// gate-free view-only/badge health invocation).
    AddReportOnly { insert_at: usize },
    /// Leave unchanged and report this migration note.
    Note(String),
}

/// Migration action for a GitHub Action `with:` block or GitLab `variables:` block.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CiHealthAction {
    /// Append `line_body` on a new line after `after_index` with matching
    /// indentation (`--preserve-v3-defaults` on a gate-free view-only/badge step).
    InsertLine {
        after_index: usize,
        line_body: &'static str,
    },
    /// Leave unchanged and report `(1-based line, note)`.
    Note(usize, &'static str),
}

const CLI_DEFAULT_NOTE: &str = "In v4, `fallow health` gates on blocking findings for every \
    section and format. Add `--report-only` (or run `fallow migrate v4 --preserve-v3-defaults`) \
    to keep advisory exit 0.";

const CLI_CSS_NOTE: &str = "In v4, `fallow health` with `--css` and a view or badge also gates \
    on blocking complexity findings (v3 gated on styling findings only). Review this command by \
    hand so the styling gate is not disabled.";

const CLI_OTHER_GATE_NOTE: &str = "In v4, `fallow health` gates on blocking findings for every \
    section and format (including `--min-score`). Review this command by hand because \
    `--report-only` would also disable its other gate flags.";

const CLI_VARIABLE_NOTE: &str = "In v4, `fallow health` gates on blocking findings for every \
    section and format. Check the expanded arguments and add `--report-only` if this command \
    should stay advisory.";

const ACTION_DEFAULT_NOTE: &str = "In v4, `command: health` gates on blocking findings for every \
    section and format. Add `report-only: true` (or run \
    `fallow migrate v4 --preserve-v3-defaults`) to keep advisory exit 0";

const ACTION_CSS_NOTE: &str = "In v4, `command: health` with `--css` and a view or badge also \
    gates on blocking complexity findings (v3 gated on styling findings only). Review this step \
    by hand so the styling gate is not disabled";

const ACTION_OTHER_GATE_NOTE: &str = "In v4, `command: health` gates on blocking findings for \
    every section and format (including `min-score`). Review this step by hand because \
    `report-only: true` would also disable its other gates";

const ACTION_REPORT_ONLY_SET_NOTE: &str = "In v4, `command: health` gates on blocking findings for \
    every section and format. Review this step by hand because `report-only` is already set";

const ACTION_BLOCKING_ONLY_NOTE: &str = "In v4, `command: health` fails only on blocking \
    (`error`) findings (v3 counted every function above a complexity threshold, including \
    `warn`). Set complexity rules to `error` or pass `--fail-on-findings` in `args` if warnings \
    should still fail this step";

const GITLAB_DEFAULT_NOTE: &str = "In v4, `FALLOW_COMMAND: health` gates on blocking findings for \
    every section and format. Add `FALLOW_REPORT_ONLY: \"true\"` (or run \
    `fallow migrate v4 --preserve-v3-defaults`) to keep advisory exit 0";

const GITLAB_CSS_NOTE: &str = "In v4, `FALLOW_COMMAND: health` with `--css` and a view or badge \
    also gates on blocking complexity findings (v3 gated on styling findings only). Review these \
    variables by hand so the styling gate is not disabled";

const GITLAB_OTHER_GATE_NOTE: &str = "In v4, `FALLOW_COMMAND: health` gates on blocking findings \
    for every section and format (including `FALLOW_MIN_SCORE`). Review these variables by hand \
    because `FALLOW_REPORT_ONLY: \"true\"` would also disable its other gates";

const GITLAB_REPORT_ONLY_SET_NOTE: &str = "In v4, `FALLOW_COMMAND: health` gates on blocking \
    findings for every section and format. Review these variables by hand because \
    `FALLOW_REPORT_ONLY` is already set";

const GITLAB_BLOCKING_ONLY_NOTE: &str = "In v4, `FALLOW_COMMAND: health` fails only on blocking \
    (`error`) findings (v3 counted every function above a complexity threshold, including \
    `warn`). Set complexity rules to `error` or pass `--fail-on-findings` in `FALLOW_ARGS` if \
    warnings should still fail this job";

/// Health section flags that omit complexity findings in v3 unless paired with
/// `--complexity`. `--save-snapshot` is intentionally omitted: it keeps the
/// default complexity section and already gated in v3.
const VIEW_FLAGS: &[&str] = &[
    "--score",
    "--trend",
    "--trend-from",
    "--file-scores",
    "--hotspots",
    "--ownership",
    "--ownership-emails",
    "--targets",
    "--effort",
    "--coverage-gaps",
    "--shallow-directories",
    "--type-coupling",
];

/// Flags whose presence means v3 (since 3.59 / #6712) and v4 already agree on
/// the `health-findings` / `health-min-severity` exit contract.
const UNCHANGED_FLAGS: &[&str] = &[
    "--report-only",
    "--min-severity",
    "--fail-on-findings",
    "--fail-on-issues",
    "--ci",
];

/// Explicit gates other than findings/severity where blindly adding
/// `--report-only` would silence an existing failing gate.
const OTHER_GATE_FLAGS: &[&str] = &[
    "--min-score",
    "--fail-on-stale-baseline",
    "--fail-on-baseline-growth",
    "--fail-on-stale-threshold-override",
    "--fail-on-unmatched-coverage",
    "--fail-on-regression",
    "--fail-on-parse-error",
    "--runtime-coverage",
    "--type-aware-require",
];

#[derive(Default, Clone, Copy)]
struct HealthFlagSet(u16);

impl HealthFlagSet {
    const BADGE: u16 = 1 << 0;
    const VIEW: u16 = 1 << 1;
    const MIN_SCORE: u16 = 1 << 2;
    const COMPLEXITY: u16 = 1 << 3;
    const CSS: u16 = 1 << 4;
    const UNCHANGED_GATE: u16 = 1 << 5;
    const OTHER_GATE: u16 = 1 << 6;
    const DYNAMIC: u16 = 1 << 7;
    const REPORT_ONLY_EXPLICIT: u16 = 1 << 8;
    const ADVISORY_OR_PROMOTES_WARN: u16 = 1 << 9;

    const fn set(&mut self, bit: u16) {
        self.0 |= bit;
    }

    const fn merge(&mut self, other: Self) {
        self.0 |= other.0;
    }

    const fn has(self, bit: u16) -> bool {
        (self.0 & bit) != 0
    }

    /// In v3 (#6712), `--min-score` without `--min-severity` skipped
    /// `health-findings` (even with `--complexity` or `--css`), and `--format
    /// badge` set `score = true` so both section views and badge runs omitted
    /// complexity findings unless `--complexity` was also requested.
    const fn is_v3_complexity_ungated(self) -> bool {
        self.has(Self::MIN_SCORE)
            || ((self.has(Self::BADGE) || self.has(Self::VIEW)) && !self.has(Self::COMPLEXITY))
    }
}

fn flag_name(word: &str) -> &str {
    word.split('=').next().unwrap_or(word)
}

fn strip_quotes(value: &str) -> &str {
    value.trim_matches(['\'', '"'])
}

/// Whether `word` begins a shell redirection (`>`, `>>`, `<`, `1>`, `2>`, `&>`).
fn is_redirection(word: &str) -> bool {
    let rest = word.trim_start_matches(|ch: char| ch.is_ascii_digit());
    rest.starts_with('>') || rest.starts_with('<') || word.starts_with("&>")
}

fn scan_cli_words<'a>(words: impl IntoIterator<Item = &'a str>) -> HealthFlagSet {
    let mut flags = HealthFlagSet::default();
    let mut expect_format = false;
    for raw in words {
        if expect_format {
            expect_format = false;
            if strip_quotes(raw) == "badge" {
                flags.set(HealthFlagSet::BADGE);
            }
            continue;
        }
        if matches!(raw, "--format" | "-f") {
            expect_format = true;
            continue;
        }
        if let Some(value) = raw
            .strip_prefix("--format=")
            .or_else(|| raw.strip_prefix("-f="))
            .or_else(|| raw.strip_prefix("-f"))
            && strip_quotes(value) == "badge"
        {
            flags.set(HealthFlagSet::BADGE);
            continue;
        }
        let name = flag_name(raw);
        if name == "--complexity" {
            flags.set(HealthFlagSet::COMPLEXITY);
        }
        if name == "--css" {
            flags.set(HealthFlagSet::CSS);
        }
        if name == "--min-score" {
            flags.set(HealthFlagSet::MIN_SCORE);
        }
        if VIEW_FLAGS.contains(&name) {
            flags.set(HealthFlagSet::VIEW);
        }
        if UNCHANGED_FLAGS.contains(&name) {
            flags.set(HealthFlagSet::UNCHANGED_GATE);
        }
        if matches!(
            name,
            "--report-only" | "--fail-on-findings" | "--fail-on-issues" | "--ci"
        ) {
            flags.set(HealthFlagSet::ADVISORY_OR_PROMOTES_WARN);
        }
        if OTHER_GATE_FLAGS.contains(&name) {
            flags.set(HealthFlagSet::OTHER_GATE);
        }
    }
    flags
}

/// Classify a CLI `fallow ...` invocation (`words` are `(text, end_offset)`
/// after the `fallow` word and before any `--` separator).
pub(super) fn classify_cli_words(
    words: &[(&str, usize)],
    subcommand_index: usize,
    has_variable: bool,
    preserve: bool,
) -> CliHealthAction {
    if words.get(subcommand_index).map(|(text, _)| *text) != Some("health") {
        return CliHealthAction::None;
    }
    if subcommand_index > 0 && words[subcommand_index - 1].0 == "help" {
        return CliHealthAction::None;
    }
    let flags = scan_cli_words(
        words[..subcommand_index]
            .iter()
            .chain(words[subcommand_index + 1..].iter())
            .map(|(text, _)| *text),
    );
    if !flags.is_v3_complexity_ungated() || flags.has(HealthFlagSet::UNCHANGED_GATE) {
        return CliHealthAction::None;
    }
    if flags.has(HealthFlagSet::CSS) && !flags.has(HealthFlagSet::MIN_SCORE) {
        return CliHealthAction::Note(CLI_CSS_NOTE.to_owned());
    }
    if flags.has(HealthFlagSet::OTHER_GATE) {
        return CliHealthAction::Note(CLI_OTHER_GATE_NOTE.to_owned());
    }
    if has_variable {
        return CliHealthAction::Note(CLI_VARIABLE_NOTE.to_owned());
    }
    if preserve {
        let insert_index = words[subcommand_index + 1..]
            .iter()
            .position(|(text, _)| is_redirection(text))
            .map_or(words.len() - 1, |pos| subcommand_index + pos);
        return CliHealthAction::AddReportOnly {
            insert_at: words[insert_index].1,
        };
    }
    CliHealthAction::Note(CLI_DEFAULT_NOTE.to_owned())
}

fn is_true(value: &str) -> bool {
    value.eq_ignore_ascii_case("true")
}

fn is_false(value: &str) -> bool {
    value.eq_ignore_ascii_case("false")
}

fn dynamic_value(value: &str) -> bool {
    value.contains('$') || value.starts_with(['&', '*', '|', '>', '[', '{'])
}

/// Key/value pairs parsed from a YAML mapping (`with:` or `variables:`).
pub(super) struct MappingEntry<'a> {
    pub index: usize,
    pub key: &'a str,
    pub value: &'a str,
}

fn scan_args_string(args: &str) -> HealthFlagSet {
    let words: Vec<&str> = args.split_whitespace().collect();
    scan_cli_words(words)
}

struct CiMappingSpec {
    command: &'static str,
    format: &'static str,
    args: &'static str,
    complexity: &'static str,
    min_score: &'static str,
    report_only: &'static str,
    bool_views: &'static [&'static str],
    fail_on_findings: &'static [&'static str],
    unchanged_non_empty: &'static [&'static str],
    other_bool_gates: &'static [&'static str],
    other_non_empty_gates: &'static [&'static str],
    insert_line: &'static str,
    default_note: &'static str,
    css_note: &'static str,
    other_gate_note: &'static str,
    report_only_set_note: &'static str,
    blocking_only_note: &'static str,
}

const ACTION_SPEC: CiMappingSpec = CiMappingSpec {
    command: "command",
    format: "format",
    args: "args",
    complexity: "complexity",
    min_score: "min-score",
    report_only: "report-only",
    bool_views: &["score", "trend", "file-scores", "hotspots", "targets"],
    fail_on_findings: &["fail-on-findings", "fail-on-issues"],
    unchanged_non_empty: &["min-severity"],
    other_bool_gates: &[
        "fail-on-stale-baseline",
        "fail-on-empty-analysis",
        "fail-on-regression",
        "mutation",
    ],
    other_non_empty_gates: &["min-score", "runtime-coverage", "type-aware-require"],
    insert_line: "report-only: true",
    default_note: ACTION_DEFAULT_NOTE,
    css_note: ACTION_CSS_NOTE,
    other_gate_note: ACTION_OTHER_GATE_NOTE,
    report_only_set_note: ACTION_REPORT_ONLY_SET_NOTE,
    blocking_only_note: ACTION_BLOCKING_ONLY_NOTE,
};

/// GitLab CI `variables:` keys after stripping their `"FALLOW_"` prefix.
const GITLAB_SPEC: CiMappingSpec = CiMappingSpec {
    command: "COMMAND",
    format: "FORMAT",
    args: "ARGS",
    complexity: "COMPLEXITY",
    min_score: "MIN_SCORE",
    report_only: "REPORT_ONLY",
    bool_views: &["SCORE", "TREND", "FILE_SCORES", "HOTSPOTS", "TARGETS"],
    fail_on_findings: &["FAIL_ON_FINDINGS", "FAIL_ON_ISSUES"],
    unchanged_non_empty: &["MIN_SEVERITY"],
    other_bool_gates: &[
        "FAIL_ON_STALE_BASELINE",
        "FAIL_ON_EMPTY_ANALYSIS",
        "FAIL_ON_REGRESSION",
        "MUTATION",
    ],
    other_non_empty_gates: &["MIN_SCORE", "PRODUCTION_COVERAGE", "TYPE_AWARE_REQUIRE"],
    insert_line: "FALLOW_REPORT_ONLY: \"true\"",
    default_note: GITLAB_DEFAULT_NOTE,
    css_note: GITLAB_CSS_NOTE,
    other_gate_note: GITLAB_OTHER_GATE_NOTE,
    report_only_set_note: GITLAB_REPORT_ONLY_SET_NOTE,
    blocking_only_note: GITLAB_BLOCKING_ONLY_NOTE,
};

impl CiMappingSpec {
    fn is_relevant(&self, key: &str) -> bool {
        key == self.format
            || key == self.args
            || key == self.complexity
            || key == self.min_score
            || key == self.report_only
            || self.bool_views.contains(&key)
            || self.fail_on_findings.contains(&key)
            || self.unchanged_non_empty.contains(&key)
            || self.other_bool_gates.contains(&key)
            || self.other_non_empty_gates.contains(&key)
    }

    fn record(&self, flags: &mut HealthFlagSet, key: &str, value: &str) {
        if !self.is_relevant(key) {
            return;
        }
        if dynamic_value(value) {
            flags.set(HealthFlagSet::DYNAMIC);
            if self.bool_views.contains(&key) {
                flags.set(HealthFlagSet::VIEW);
            } else if key == self.min_score {
                flags.set(HealthFlagSet::MIN_SCORE);
            }
            return;
        }
        if key == self.args {
            flags.merge(scan_args_string(value));
            return;
        }
        self.record_view_or_section(flags, key, value);
        self.record_gate(flags, key, value);
    }

    fn record_view_or_section(&self, flags: &mut HealthFlagSet, key: &str, value: &str) {
        if key == self.format && value == "badge" {
            flags.set(HealthFlagSet::BADGE);
        } else if self.bool_views.contains(&key) && is_true(value) {
            flags.set(HealthFlagSet::VIEW);
        } else if key == self.complexity && is_true(value) {
            flags.set(HealthFlagSet::COMPLEXITY);
        } else if key == self.min_score && !value.is_empty() {
            flags.set(HealthFlagSet::MIN_SCORE);
        }
    }

    fn record_gate(&self, flags: &mut HealthFlagSet, key: &str, value: &str) {
        if key == self.report_only {
            if is_true(value) {
                flags.set(HealthFlagSet::UNCHANGED_GATE);
                flags.set(HealthFlagSet::ADVISORY_OR_PROMOTES_WARN);
            } else {
                flags.set(HealthFlagSet::REPORT_ONLY_EXPLICIT);
            }
            return;
        }
        if self.fail_on_findings.contains(&key) {
            if is_false(value) {
                flags.set(HealthFlagSet::UNCHANGED_GATE);
                flags.set(HealthFlagSet::ADVISORY_OR_PROMOTES_WARN);
            } else if is_true(value) {
                flags.set(HealthFlagSet::OTHER_GATE);
            }
            return;
        }
        if self.unchanged_non_empty.contains(&key) && !value.is_empty() {
            flags.set(HealthFlagSet::UNCHANGED_GATE);
        } else if (self.other_bool_gates.contains(&key) && is_true(value))
            || (self.other_non_empty_gates.contains(&key) && !value.is_empty())
        {
            flags.set(HealthFlagSet::OTHER_GATE);
        }
    }
}

fn classify_ci_mapping(
    entries: &[MappingEntry<'_>],
    spec: &CiMappingSpec,
    preserve: bool,
) -> Option<CiHealthAction> {
    let command = entries.iter().find(|entry| entry.key == spec.command)?;
    if command.value != "health" {
        return None;
    }
    let mut flags = HealthFlagSet::default();
    for entry in entries {
        spec.record(&mut flags, entry.key, entry.value);
    }
    if !flags.is_v3_complexity_ungated() {
        // In v3, Action/GitLab `health` counted every function above a
        // complexity threshold (`warn` included); v4 fails only on blocking
        // (`error`) findings unless warnings are promoted.
        return (!flags.has(HealthFlagSet::ADVISORY_OR_PROMOTES_WARN)).then_some(
            CiHealthAction::Note(command.index + 1, spec.blocking_only_note),
        );
    }
    if flags.has(HealthFlagSet::UNCHANGED_GATE) {
        return (!flags.has(HealthFlagSet::ADVISORY_OR_PROMOTES_WARN)).then_some(
            CiHealthAction::Note(command.index + 1, spec.blocking_only_note),
        );
    }
    if flags.has(HealthFlagSet::CSS) && !flags.has(HealthFlagSet::MIN_SCORE) {
        return Some(CiHealthAction::Note(command.index + 1, spec.css_note));
    }
    if flags.has(HealthFlagSet::OTHER_GATE) || flags.has(HealthFlagSet::DYNAMIC) {
        return Some(CiHealthAction::Note(
            command.index + 1,
            spec.other_gate_note,
        ));
    }
    if flags.has(HealthFlagSet::REPORT_ONLY_EXPLICIT) {
        return Some(CiHealthAction::Note(
            command.index + 1,
            spec.report_only_set_note,
        ));
    }
    if preserve {
        // Insert immediately after `command.index`, which is guaranteed to be a
        // single-line mapping entry, so a multiline sibling block scalar is
        // never split.
        return Some(CiHealthAction::InsertLine {
            after_index: command.index,
            line_body: spec.insert_line,
        });
    }
    Some(CiHealthAction::Note(command.index + 1, spec.default_note))
}

/// Classify a GitHub Action `with:` block for v4 health gate migration.
pub(super) fn classify_action_step(
    entries: &[MappingEntry<'_>],
    preserve: bool,
) -> Option<CiHealthAction> {
    classify_ci_mapping(entries, &ACTION_SPEC, preserve)
}

/// Classify a GitLab CI `variables:` block for v4 health gate migration.
pub(super) fn classify_gitlab_variables(
    entries: &[MappingEntry<'_>],
    preserve: bool,
) -> Option<CiHealthAction> {
    let stripped: Vec<MappingEntry<'_>> = entries
        .iter()
        .filter_map(|entry| {
            entry.key.strip_prefix("FALLOW_").map(|key| MappingEntry {
                index: entry.index,
                key,
                value: entry.value,
            })
        })
        .collect();
    classify_ci_mapping(&stripped, &GITLAB_SPEC, preserve)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrate::v4::invocations::{rewrite_command, rewrite_command_for_migration};

    #[test]
    fn default_vs_preserve_cli_health_views() {
        for line in [
            "fallow health --score",
            "npx fallow health --hotspots --ownership",
            "fallow health --ownership-emails handle",
            "fallow health --effort high",
            "fallow health --format badge",
            "fallow --format=badge health",
            "fallow health -f badge",
            "fallow health -fbadge",
            "fallow health --trend",
            "fallow health --coverage-gaps",
            "fallow health --targets",
        ] {
            // `rewrite_command` (used by `doctor`) does not flag valid v4 health views.
            let plain = rewrite_command(line);
            assert!(plain.text.is_none() && plain.skipped.is_empty(), "{line}");

            let default = rewrite_command_for_migration(line, false);
            assert_eq!(default.text, None, "{line}");
            assert_eq!(default.skipped.len(), 1, "{line}");
            assert!(default.skipped[0].contains("--report-only"), "{line}");

            let preserve = rewrite_command_for_migration(line, true);
            assert_eq!(
                preserve.text.as_deref(),
                Some(format!("{line} --report-only").as_str()),
                "{line}"
            );
            assert!(preserve.skipped.is_empty(), "{line}");
        }
    }

    #[test]
    fn cli_health_redirections_and_separator_keep_flag_before_tail() {
        assert_eq!(
            rewrite_command_for_migration("fallow health --format badge > badge.svg", true)
                .text
                .as_deref(),
            Some("fallow health --format badge --report-only > badge.svg")
        );
        assert_eq!(
            rewrite_command_for_migration("fallow health --score 2>/dev/null", true)
                .text
                .as_deref(),
            Some("fallow health --score --report-only 2>/dev/null")
        );
        assert_eq!(
            rewrite_command_for_migration("fallow health --score -- src/a.ts", true)
                .text
                .as_deref(),
            Some("fallow health --score --report-only -- src/a.ts")
        );
    }

    #[test]
    fn cli_health_with_existing_or_other_gates() {
        // Already preserves v3 behavior: no rewrite and no note in either mode.
        for line in [
            "fallow health",
            "fallow health --save-snapshot",
            "fallow health --css",
            "fallow health --score --complexity",
            "fallow health --format badge --complexity",
            "fallow health --format badge --complexity --css",
            "fallow health --score --report-only",
            "fallow health --score --min-score 70 --min-severity high",
            "fallow health --score --min-severity high",
            "fallow health --score --fail-on-findings",
            "fallow health --score --ci",
            "fallow health --format badge --report-only",
            "fallow help health --score",
        ] {
            for preserve in [false, true] {
                let res = rewrite_command_for_migration(line, preserve);
                assert_eq!(res.text, None, "{line} preserve={preserve}");
                assert!(res.skipped.is_empty(), "{line} preserve={preserve}");
            }
        }

        // View or badge with `--css` and without `--complexity`: v3 gated on
        // styling findings only, v4 also gates on complexity. Note only in
        // both modes so the styling gate is never disabled.
        for line in [
            "fallow health --score --css",
            "fallow health --format badge --css",
        ] {
            for preserve in [false, true] {
                let res = rewrite_command_for_migration(line, preserve);
                assert_eq!(res.text, None, "{line} preserve={preserve}");
                assert_eq!(res.skipped.len(), 1, "{line} preserve={preserve}");
                assert!(
                    res.skipped[0].contains("styling gate"),
                    "{line}: {:?}",
                    res.skipped
                );
            }
        }

        // `--min-score` and other gate flags: affected in v4, note only so
        // `--report-only` never silences them.
        for line in [
            "fallow health --min-score 70",
            "fallow health --score --min-score 70",
            "fallow health --complexity --min-score 70",
            "fallow health --score --fail-on-stale-baseline",
            "fallow health --score --fail-on-baseline-growth",
            "fallow health --type-coupling --type-aware --type-aware-require complete",
            "fallow health --format badge --runtime-coverage cov.json",
            "fallow health --hotspots --fail-on-unmatched-coverage",
            "fallow health --score --fail-on-stale-threshold-override=error",
        ] {
            for preserve in [false, true] {
                let res = rewrite_command_for_migration(line, preserve);
                assert_eq!(res.text, None, "{line} preserve={preserve}");
                assert_eq!(res.skipped.len(), 1, "{line} preserve={preserve}");
                assert!(
                    res.skipped[0].contains("disable its other gate flags"),
                    "{line}: {:?}",
                    res.skipped
                );
            }
        }
    }

    #[test]
    fn action_health_views() {
        let action_gate_free = [
            MappingEntry {
                index: 5,
                key: "command",
                value: "health",
            },
            MappingEntry {
                index: 6,
                key: "score",
                value: "true",
            },
        ];
        assert!(matches!(
            classify_action_step(&action_gate_free, false),
            Some(CiHealthAction::Note(6, note)) if note.contains("report-only: true")
        ));
        assert_eq!(
            classify_action_step(&action_gate_free, true),
            Some(CiHealthAction::InsertLine {
                after_index: 5,
                line_body: "report-only: true",
            })
        );

        // `save-snapshot` alone keeps complexity findings and already gated in
        // v3; it receives the v4 blocking-only note (never a rewrite to advisory).
        let action_snapshot_only = [
            MappingEntry {
                index: 5,
                key: "command",
                value: "health",
            },
            MappingEntry {
                index: 6,
                key: "save-snapshot",
                value: "true",
            },
        ];
        assert!(matches!(
            classify_action_step(&action_snapshot_only, true),
            Some(CiHealthAction::Note(6, note)) if note.contains("blocking (`error`) findings")
        ));

        // Badge with `complexity: true` already gated in v3 (never rewritten to
        // advisory); it receives the v4 blocking-only note unless advisory or
        // warning promotion is already set.
        let action_badge_complexity = [
            MappingEntry {
                index: 5,
                key: "command",
                value: "health",
            },
            MappingEntry {
                index: 6,
                key: "format",
                value: "badge",
            },
            MappingEntry {
                index: 7,
                key: "complexity",
                value: "true",
            },
        ];
        for preserve in [false, true] {
            assert!(matches!(
                classify_action_step(&action_badge_complexity, preserve),
                Some(CiHealthAction::Note(6, note)) if note.contains("blocking (`error`) findings")
            ));
        }

        // Plain `command: health` with `report-only: true` or
        // `fail-on-findings: false` needs no note.
        let action_plain_advisory = [
            MappingEntry {
                index: 5,
                key: "command",
                value: "health",
            },
            MappingEntry {
                index: 6,
                key: "fail-on-findings",
                value: "false",
            },
        ];
        assert_eq!(classify_action_step(&action_plain_advisory, false), None);
        assert_eq!(classify_action_step(&action_plain_advisory, true), None);
    }

    #[test]
    fn action_health_gates_and_notes() {
        // `min-score` alone skipped findings in v3 and enforces them in v4.
        let action_min_score = [
            MappingEntry {
                index: 5,
                key: "command",
                value: "health",
            },
            MappingEntry {
                index: 6,
                key: "min-score",
                value: "70",
            },
        ];
        for preserve in [false, true] {
            assert!(matches!(
                classify_action_step(&action_min_score, preserve),
                Some(CiHealthAction::Note(6, note)) if note.contains("min-score")
            ));
        }

        // View with `--css` in `args:` without `--complexity`: note only.
        let action_css_view = [
            MappingEntry {
                index: 5,
                key: "command",
                value: "health",
            },
            MappingEntry {
                index: 6,
                key: "score",
                value: "true",
            },
            MappingEntry {
                index: 7,
                key: "args",
                value: "--css",
            },
        ];
        for preserve in [false, true] {
            assert!(matches!(
                classify_action_step(&action_css_view, preserve),
                Some(CiHealthAction::Note(6, note)) if note.contains("styling gate")
            ));
        }

        let action_with_other_gate = [
            MappingEntry {
                index: 5,
                key: "command",
                value: "health",
            },
            MappingEntry {
                index: 6,
                key: "score",
                value: "true",
            },
            MappingEntry {
                index: 7,
                key: "type-aware-require",
                value: "complete",
            },
        ];
        for preserve in [false, true] {
            assert!(matches!(
                classify_action_step(&action_with_other_gate, preserve),
                Some(CiHealthAction::Note(6, note)) if note.contains("disable its other gates")
            ));
        }

        let action_report_only_false = [
            MappingEntry {
                index: 5,
                key: "command",
                value: "health",
            },
            MappingEntry {
                index: 6,
                key: "score",
                value: "true",
            },
            MappingEntry {
                index: 7,
                key: "report-only",
                value: "false",
            },
        ];
        for preserve in [false, true] {
            assert!(matches!(
                classify_action_step(&action_report_only_false, preserve),
                Some(CiHealthAction::Note(6, note)) if note.contains("`report-only` is already set")
            ));
        }
    }

    #[test]
    fn gitlab_health_views() {
        let gitlab_gate_free = [
            MappingEntry {
                index: 2,
                key: "FALLOW_COMMAND",
                value: "health",
            },
            MappingEntry {
                index: 3,
                key: "FALLOW_FORMAT",
                value: "badge",
            },
        ];
        assert!(matches!(
            classify_gitlab_variables(&gitlab_gate_free, false),
            Some(CiHealthAction::Note(3, note)) if note.contains("FALLOW_REPORT_ONLY")
        ));
        assert_eq!(
            classify_gitlab_variables(&gitlab_gate_free, true),
            Some(CiHealthAction::InsertLine {
                after_index: 2,
                line_body: "FALLOW_REPORT_ONLY: \"true\"",
            })
        );

        let gitlab_min_score = [
            MappingEntry {
                index: 2,
                key: "FALLOW_COMMAND",
                value: "health",
            },
            MappingEntry {
                index: 3,
                key: "FALLOW_MIN_SCORE",
                value: "70",
            },
        ];
        for preserve in [false, true] {
            assert!(matches!(
                classify_gitlab_variables(&gitlab_min_score, preserve),
                Some(CiHealthAction::Note(3, note)) if note.contains("FALLOW_MIN_SCORE")
            ));
        }

        let gitlab_advisory = [
            MappingEntry {
                index: 2,
                key: "FALLOW_COMMAND",
                value: "health",
            },
            MappingEntry {
                index: 3,
                key: "FALLOW_SCORE",
                value: "true",
            },
            MappingEntry {
                index: 4,
                key: "FALLOW_FAIL_ON_FINDINGS",
                value: "false",
            },
        ];
        assert_eq!(classify_gitlab_variables(&gitlab_advisory, false), None);
        assert_eq!(classify_gitlab_variables(&gitlab_advisory, true), None);
    }
}
