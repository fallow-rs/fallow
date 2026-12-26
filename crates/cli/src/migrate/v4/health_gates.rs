//! Migration rules for v4 unified `fallow health` gates.
//!
//! In v3, a `fallow health` run without a gate flag or `--complexity` that
//! requested a view section or `--format badge`, or a run that passed
//! `--min-score` without `--min-severity`, exited 0 on blocking complexity
//! findings. In v4, displayed sections, output formats, and `--min-score`
//! never scope or disable `health-findings`: every `fallow health` run judges
//! blocking findings unless `--min-severity` replaces it, `--no-findings-gate`
//! (`findings-gate: false` / `FALLOW_FINDINGS_GATE: "false"`) stands down the
//! default findings gate, or `--report-only` makes every gate advisory.
//!
//! Under default migration mode, affected invocations receive a note pointing
//! to `--no-findings-gate` / `findings-gate: false` /
//! `FALLOW_FINDINGS_GATE: "false"`. Under `--preserve-v3-defaults`, affected
//! invocations are rewritten to add that switch while keeping explicit and
//! config-armed gates active. Invocations where adding the switch would weaken
//! an existing styling gate (`--css` without `--complexity`), contradict a
//! warning-promotion flag (`--min-score` with `--fail-on-findings` / `--ci`),
//! collide with an explicit `findings-gate: true` or `report-only`, or depend
//! on dynamic values receive a note only.
//!
//! Gating GitHub Action (`command: health`) and GitLab CI
//! (`FALLOW_COMMAND: health`) steps also receive a note when v4 changes their
//! failure condition from counting every function above a complexity threshold
//! (including `warn`) to failing only on blocking (`error`) findings (or
//! blocking findings at or above `min-severity`).

use serde_json::Value;

pub(super) const COMPLEXITY_RULE_KEYS: &[&str] = &[
    "high-cyclomatic-complexity",
    "high-cognitive-complexity",
    "high-crap-score",
    "long-file",
];

/// Whether the migrated effective config sets all four complexity rules to
/// `"error"` with no override lowering any of them (so v3 Action/GitLab
/// threshold counts already match v4 blocking complexity findings).
fn all_complexity_rules_are_error(merged: &Value) -> bool {
    let Some(rules) = merged.get("rules").and_then(Value::as_object) else {
        return false;
    };
    let group_severity = rules.get("complexity").and_then(Value::as_str);
    let top_all_error = COMPLEXITY_RULE_KEYS
        .iter()
        .all(|key| rules.get(*key).and_then(Value::as_str).or(group_severity) == Some("error"));
    if !top_all_error {
        return false;
    }
    let has_lowering_override = merged
        .get("overrides")
        .and_then(Value::as_array)
        .is_some_and(|overrides| {
            overrides.iter().any(|entry| {
                entry
                    .get("rules")
                    .and_then(Value::as_object)
                    .is_some_and(|ov_rules| {
                        COMPLEXITY_RULE_KEYS
                            .iter()
                            .chain(std::iter::once(&"complexity"))
                            .any(|key| {
                                ov_rules
                                    .get(*key)
                                    .and_then(Value::as_str)
                                    .is_some_and(|sev| sev != "error")
                            })
                    })
            })
        });
    !has_lowering_override
}

/// How the config settles the matches that a `fallow security` gate reads.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum SecurityScope {
    /// `security.candidates` selects the matches.
    #[default]
    Selected,
    /// V4 leaves out the matches without source evidence.
    SourceBacked,
    /// The same scope, and a rule at `error` makes each run a gate.
    ErrorRules,
}

impl SecurityScope {
    pub(super) fn from_config(config: &Value) -> Self {
        if super::gates::selects_security(config) {
            Self::Selected
        } else if super::gates::has_security_error(config) {
            Self::ErrorRules
        } else {
            Self::SourceBacked
        }
    }

    pub(super) fn needs_option(self) -> bool {
        self != Self::Selected
    }
}

/// Migration options passed to invocation rewriters for the gates of v4.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct HealthGateOptions {
    pub preserve: bool,
    all_complexity_rules_error: bool,
    pub duplication: super::config::DuplicationFiles,
    pub security: SecurityScope,
}

impl HealthGateOptions {
    pub(super) fn from_config(
        preserve: bool,
        merged: &Value,
        live: super::config::V3TestPatterns,
    ) -> Self {
        Self {
            preserve,
            all_complexity_rules_error: all_complexity_rules_are_error(merged),
            duplication: super::config::DuplicationFiles::from_config(merged, live),
            security: SecurityScope::from_config(merged),
        }
    }
}

/// Migration action for one CLI `fallow health` invocation.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CliHealthAction {
    /// No migration action needed (not an affected health run, or already
    /// preserves its v3 exit behavior).
    None,
    /// Append ` --no-findings-gate` at `insert_at` (`--preserve-v3-defaults`
    /// on an affected view, badge, or `--min-score` health invocation).
    AddNoFindingsGate { insert_at: usize },
    /// Leave unchanged and report this migration note.
    Note(String),
}

/// Migration action for a GitHub Action `with:` block or GitLab `variables:` block.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CiHealthAction {
    /// Append `line_body` on a new line after `after_index` with matching
    /// indentation (`--preserve-v3-defaults` on an affected health step).
    InsertLine {
        after_index: usize,
        line_body: &'static str,
    },
    /// Leave unchanged and report `(1-based line, note)`.
    Note(usize, &'static str),
}

const CLI_DEFAULT_NOTE: &str = "In v4, `fallow health` gates on blocking findings for every \
    section, format, and `--min-score` run. Add `--no-findings-gate` (or run \
    `fallow migrate v4 --preserve-v3-defaults`) to keep v3 behavior while leaving explicit gates \
    active.";

const CLI_CSS_NOTE: &str = "In v4, `fallow health` with `--css` and a view or badge also gates \
    on blocking complexity findings (v3 gated on styling findings only). Review this command by \
    hand so the styling gate is not disabled.";

const CLI_MIN_SCORE_PROMOTE_NOTE: &str = "In v4, `fallow health --min-score` also enforces \
    findings, so combining it with `--fail-on-findings` or `--ci` now fails on findings (v3 \
    skipped findings under `--min-score`). Remove `--fail-on-findings` / `--ci` and add \
    `--no-findings-gate` if this command should gate on the score only.";

const CLI_VARIABLE_NOTE: &str = "In v4, `fallow health` gates on blocking findings for every \
    section, format, and `--min-score` run. Check the expanded arguments and add \
    `--no-findings-gate` if this command should keep v3 behavior.";

const ACTION_DEFAULT_NOTE: &str = "In v4, `command: health` gates on blocking findings for every \
    section, format, and `min-score` run. Add `findings-gate: false` (or run \
    `fallow migrate v4 --preserve-v3-defaults`) to keep v3 behavior while leaving explicit gates \
    active";

const ACTION_CSS_NOTE: &str = "In v4, `command: health` with `--css` and a view or badge also \
    gates on blocking complexity findings (v3 gated on styling findings only). Review this step \
    by hand so the styling gate is not disabled";

const ACTION_MIN_SCORE_PROMOTE_NOTE: &str = "In v4, `command: health` with `min-score` also \
    enforces findings, so combining it with `fail-on-findings: true` or `--fail-on-findings` / \
    `--ci` now fails on findings (v3 skipped findings under `min-score`). Remove warning \
    promotion and set `findings-gate: false` if this step should gate on the score only";

const ACTION_FINDINGS_GATE_TRUE_NOTE: &str = "In v4, `command: health` honors \
    `findings-gate: true` on every section, format, and `min-score` run. Change it to \
    `findings-gate: false` if this step should keep v3 behavior";

const ACTION_REPORT_ONLY_SET_NOTE: &str = "In v4, `command: health` gates on blocking findings for \
    every section, format, and `min-score` run. Review this step by hand because `report-only` \
    is already set";

const ACTION_DYNAMIC_NOTE: &str = "In v4, `command: health` gates on blocking findings for every \
    section, format, and `min-score` run. Check the dynamic inputs and set `findings-gate: false` \
    if this step should keep v3 behavior";

const ACTION_BLOCKING_ONLY_NOTE: &str = "In v4, `command: health` fails only on blocking \
    (`error`) findings (v3 counted every function above a complexity threshold, including \
    `warn`). Set complexity rules to `error` or set `fail-on-findings: true` if warnings should \
    still fail this step";

const ACTION_MIN_SEVERITY_NOTE: &str = "In v4, `command: health` with `min-severity` fails only \
    on blocking (`error`) findings at or above the configured severity floor (v3 also counted \
    every function above a complexity threshold, including `warn` and lower severities). Set \
    complexity rules to `error` or set `fail-on-findings: true` if warnings at or above the floor \
    should fail this step";

const GITLAB_DEFAULT_NOTE: &str = "In v4, `FALLOW_COMMAND: health` gates on blocking findings for \
    every section, format, and `FALLOW_MIN_SCORE` run. Add `FALLOW_FINDINGS_GATE: \"false\"` (or \
    run `fallow migrate v4 --preserve-v3-defaults`) to keep v3 behavior while leaving explicit \
    gates active";

const GITLAB_CSS_NOTE: &str = "In v4, `FALLOW_COMMAND: health` with `--css` and a view or badge \
    also gates on blocking complexity findings (v3 gated on styling findings only). Review these \
    variables by hand so the styling gate is not disabled";

const GITLAB_MIN_SCORE_PROMOTE_NOTE: &str = "In v4, `FALLOW_COMMAND: health` with \
    `FALLOW_MIN_SCORE` also enforces findings, so combining it with \
    `FALLOW_FAIL_ON_FINDINGS: \"true\"` or `--fail-on-findings` / `--ci` now fails on findings \
    (v3 skipped findings under `FALLOW_MIN_SCORE`). Remove warning promotion and set \
    `FALLOW_FINDINGS_GATE: \"false\"` if this job should gate on the score only";

const GITLAB_FINDINGS_GATE_TRUE_NOTE: &str = "In v4, `FALLOW_COMMAND: health` honors \
    `FALLOW_FINDINGS_GATE: \"true\"` on every section, format, and `FALLOW_MIN_SCORE` run. Change \
    it to `FALLOW_FINDINGS_GATE: \"false\"` if this job should keep v3 behavior";

const GITLAB_REPORT_ONLY_SET_NOTE: &str = "In v4, `FALLOW_COMMAND: health` gates on blocking \
    findings for every section, format, and `FALLOW_MIN_SCORE` run. Review these variables by \
    hand because `FALLOW_REPORT_ONLY` is already set";

const GITLAB_DYNAMIC_NOTE: &str = "In v4, `FALLOW_COMMAND: health` gates on blocking findings for \
    every section, format, and `FALLOW_MIN_SCORE` run. Check the dynamic variables and set \
    `FALLOW_FINDINGS_GATE: \"false\"` if this job should keep v3 behavior";

const GITLAB_BLOCKING_ONLY_NOTE: &str = "In v4, `FALLOW_COMMAND: health` fails only on blocking \
    (`error`) findings (v3 counted every function above a complexity threshold, including \
    `warn`). Set complexity rules to `error` or set `FALLOW_FAIL_ON_FINDINGS: \"true\"` if \
    warnings should still fail this job";

const GITLAB_MIN_SEVERITY_NOTE: &str = "In v4, `FALLOW_COMMAND: health` with \
    `FALLOW_MIN_SEVERITY` fails only on blocking (`error`) findings at or above the configured \
    severity floor (v3 also counted every function above a complexity threshold, including `warn` \
    and lower severities). Set complexity rules to `error` or set \
    `FALLOW_FAIL_ON_FINDINGS: \"true\"` if warnings at or above the floor should fail this job";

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

#[derive(Default, Clone, Copy)]
struct HealthFlagSet(u16);

impl HealthFlagSet {
    const BADGE: u16 = 1 << 0;
    const VIEW: u16 = 1 << 1;
    const MIN_SCORE: u16 = 1 << 2;
    const MIN_SEVERITY: u16 = 1 << 3;
    const COMPLEXITY: u16 = 1 << 4;
    const CSS: u16 = 1 << 5;
    const ADVISORY: u16 = 1 << 6;
    const PROMOTES_WARNINGS: u16 = 1 << 7;
    const FINDINGS_GATE_TRUE: u16 = 1 << 8;
    const REPORT_ONLY_EXPLICIT: u16 = 1 << 9;
    const DYNAMIC: u16 = 1 << 10;

    const fn set(&mut self, bit: u16) {
        self.0 |= bit;
    }

    const fn merge(&mut self, other: Self) {
        self.0 |= other.0;
    }

    const fn has(self, bit: u16) -> bool {
        (self.0 & bit) != 0
    }

    /// Whether a non-`--min-score` run omitted complexity findings in v3.
    const fn is_v3_view_or_badge(self) -> bool {
        (self.has(Self::BADGE) || self.has(Self::VIEW)) && !self.has(Self::COMPLEXITY)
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
        if name == "--min-severity" {
            flags.set(HealthFlagSet::MIN_SEVERITY);
        }
        if VIEW_FLAGS.contains(&name) {
            flags.set(HealthFlagSet::VIEW);
        }
        if matches!(name, "--report-only" | "--no-findings-gate") {
            flags.set(HealthFlagSet::ADVISORY);
        }
        if matches!(name, "--fail-on-findings" | "--fail-on-issues" | "--ci") {
            flags.set(HealthFlagSet::PROMOTES_WARNINGS);
        }
    }
    flags
}

/// Whether a v3 `fallow health` run with these options failed on a complexity
/// finding of the severity `error`.
pub(super) fn fails_on_complexity<'a>(words: impl IntoIterator<Item = &'a str>) -> bool {
    let flags = scan_cli_words(words);
    flags.has(HealthFlagSet::MIN_SEVERITY)
        || !(flags.has(HealthFlagSet::MIN_SCORE) || flags.is_v3_view_or_badge())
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
    if flags.has(HealthFlagSet::ADVISORY) || flags.has(HealthFlagSet::MIN_SEVERITY) {
        return CliHealthAction::None;
    }
    if flags.has(HealthFlagSet::MIN_SCORE) {
        if flags.has(HealthFlagSet::PROMOTES_WARNINGS) {
            return CliHealthAction::Note(CLI_MIN_SCORE_PROMOTE_NOTE.to_owned());
        }
    } else {
        if !flags.is_v3_view_or_badge() || flags.has(HealthFlagSet::PROMOTES_WARNINGS) {
            return CliHealthAction::None;
        }
        if flags.has(HealthFlagSet::CSS) {
            return CliHealthAction::Note(CLI_CSS_NOTE.to_owned());
        }
    }
    if has_variable {
        return CliHealthAction::Note(CLI_VARIABLE_NOTE.to_owned());
    }
    if preserve {
        let insert_index = words[subcommand_index + 1..]
            .iter()
            .position(|(text, _)| is_redirection(text))
            .map_or(words.len() - 1, |pos| subcommand_index + pos);
        return CliHealthAction::AddNoFindingsGate {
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
    min_severity: &'static str,
    report_only: &'static str,
    fail_on_findings: &'static str,
    findings_gate: &'static [&'static str],
    bool_views: &'static [&'static str],
    insert_line: &'static str,
    default_note: &'static str,
    css_note: &'static str,
    min_score_promote_note: &'static str,
    findings_gate_true_note: &'static str,
    report_only_set_note: &'static str,
    dynamic_note: &'static str,
    blocking_only_note: &'static str,
    min_severity_note: &'static str,
}

const ACTION_SPEC: CiMappingSpec = CiMappingSpec {
    command: "command",
    format: "format",
    args: "args",
    complexity: "complexity",
    min_score: "min-score",
    min_severity: "min-severity",
    report_only: "report-only",
    fail_on_findings: "fail-on-findings",
    findings_gate: &["findings-gate", "fail-on-issues"],
    bool_views: &["score", "trend", "file-scores", "hotspots", "targets"],
    insert_line: "findings-gate: false",
    default_note: ACTION_DEFAULT_NOTE,
    css_note: ACTION_CSS_NOTE,
    min_score_promote_note: ACTION_MIN_SCORE_PROMOTE_NOTE,
    findings_gate_true_note: ACTION_FINDINGS_GATE_TRUE_NOTE,
    report_only_set_note: ACTION_REPORT_ONLY_SET_NOTE,
    dynamic_note: ACTION_DYNAMIC_NOTE,
    blocking_only_note: ACTION_BLOCKING_ONLY_NOTE,
    min_severity_note: ACTION_MIN_SEVERITY_NOTE,
};

/// GitLab CI `variables:` keys after stripping their `"FALLOW_"` prefix.
const GITLAB_SPEC: CiMappingSpec = CiMappingSpec {
    command: "COMMAND",
    format: "FORMAT",
    args: "ARGS",
    complexity: "COMPLEXITY",
    min_score: "MIN_SCORE",
    min_severity: "MIN_SEVERITY",
    report_only: "REPORT_ONLY",
    fail_on_findings: "FAIL_ON_FINDINGS",
    findings_gate: &["FINDINGS_GATE", "FAIL_ON_ISSUES"],
    bool_views: &["SCORE", "TREND", "FILE_SCORES", "HOTSPOTS", "TARGETS"],
    insert_line: "FALLOW_FINDINGS_GATE: \"false\"",
    default_note: GITLAB_DEFAULT_NOTE,
    css_note: GITLAB_CSS_NOTE,
    min_score_promote_note: GITLAB_MIN_SCORE_PROMOTE_NOTE,
    findings_gate_true_note: GITLAB_FINDINGS_GATE_TRUE_NOTE,
    report_only_set_note: GITLAB_REPORT_ONLY_SET_NOTE,
    dynamic_note: GITLAB_DYNAMIC_NOTE,
    blocking_only_note: GITLAB_BLOCKING_ONLY_NOTE,
    min_severity_note: GITLAB_MIN_SEVERITY_NOTE,
};

impl CiMappingSpec {
    fn is_relevant(&self, key: &str) -> bool {
        key == self.format
            || key == self.args
            || key == self.complexity
            || key == self.min_score
            || key == self.min_severity
            || key == self.report_only
            || key == self.fail_on_findings
            || self.findings_gate.contains(&key)
            || self.bool_views.contains(&key)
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
        } else if key == self.min_severity && !value.is_empty() {
            flags.set(HealthFlagSet::MIN_SEVERITY);
        }
    }

    fn record_gate(&self, flags: &mut HealthFlagSet, key: &str, value: &str) {
        if key == self.report_only {
            if is_true(value) {
                flags.set(HealthFlagSet::ADVISORY);
            } else {
                flags.set(HealthFlagSet::REPORT_ONLY_EXPLICIT);
            }
            return;
        }
        if self.findings_gate.contains(&key) {
            if is_false(value) {
                flags.set(HealthFlagSet::ADVISORY);
            } else if is_true(value) {
                flags.set(HealthFlagSet::FINDINGS_GATE_TRUE);
            }
            return;
        }
        if key == self.fail_on_findings && is_true(value) {
            flags.set(HealthFlagSet::PROMOTES_WARNINGS);
        }
    }
}

fn classify_ci_mapping(
    entries: &[MappingEntry<'_>],
    spec: &CiMappingSpec,
    opts: HealthGateOptions,
) -> Option<CiHealthAction> {
    let command = entries.iter().find(|entry| entry.key == spec.command)?;
    if command.value != "health" {
        return None;
    }
    let mut flags = HealthFlagSet::default();
    for entry in entries {
        spec.record(&mut flags, entry.key, entry.value);
    }
    let line = command.index + 1;
    if flags.has(HealthFlagSet::ADVISORY) {
        return None;
    }
    if flags.has(HealthFlagSet::MIN_SEVERITY) {
        return (!flags.has(HealthFlagSet::PROMOTES_WARNINGS))
            .then_some(CiHealthAction::Note(line, spec.min_severity_note));
    }
    if flags.has(HealthFlagSet::MIN_SCORE) {
        if flags.has(HealthFlagSet::PROMOTES_WARNINGS) {
            return Some(CiHealthAction::Note(line, spec.min_score_promote_note));
        }
    } else if flags.is_v3_view_or_badge() {
        if flags.has(HealthFlagSet::PROMOTES_WARNINGS) {
            return None;
        }
        if flags.has(HealthFlagSet::CSS) {
            return Some(CiHealthAction::Note(line, spec.css_note));
        }
    } else {
        // Gating Action/GitLab `health` step: v3 counted every function above
        // a complexity threshold (`warn` included); v4 fails only on blocking
        // (`error`) findings unless warnings are promoted or all four rules
        // are already configured at `error` with no lowering override.
        return (!flags.has(HealthFlagSet::PROMOTES_WARNINGS) && !opts.all_complexity_rules_error)
            .then_some(CiHealthAction::Note(line, spec.blocking_only_note));
    }
    if flags.has(HealthFlagSet::FINDINGS_GATE_TRUE) {
        return Some(CiHealthAction::Note(line, spec.findings_gate_true_note));
    }
    if flags.has(HealthFlagSet::REPORT_ONLY_EXPLICIT) {
        return Some(CiHealthAction::Note(line, spec.report_only_set_note));
    }
    if flags.has(HealthFlagSet::DYNAMIC) {
        return Some(CiHealthAction::Note(line, spec.dynamic_note));
    }
    if opts.preserve {
        // Insert immediately after `command.index`, which is guaranteed to be a
        // single-line mapping entry, so a multiline sibling block scalar is
        // never split.
        return Some(CiHealthAction::InsertLine {
            after_index: command.index,
            line_body: spec.insert_line,
        });
    }
    Some(CiHealthAction::Note(line, spec.default_note))
}

/// Classify a GitHub Action `with:` block for v4 health gate migration.
pub(super) fn classify_action_step(
    entries: &[MappingEntry<'_>],
    opts: HealthGateOptions,
) -> Option<CiHealthAction> {
    classify_ci_mapping(entries, &ACTION_SPEC, opts)
}

/// Classify a GitLab CI `variables:` block for v4 health gate migration.
pub(super) fn classify_gitlab_variables(
    entries: &[MappingEntry<'_>],
    opts: HealthGateOptions,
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
    classify_ci_mapping(&stripped, &GITLAB_SPEC, opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrate::v4::invocations::{Rewrite, rewrite_command};
    use serde_json::json;

    const DEFAULT_OPTS: HealthGateOptions = HealthGateOptions {
        preserve: false,
        all_complexity_rules_error: false,
        duplication: crate::migrate::v4::config::DuplicationFiles {
            settled: false,
            sets_symlinks: false,
            test_files: crate::migrate::v4::config::TestFileState::NeedsTestsFalseAndPatterns,
            v3_patterns: crate::migrate::v4::config::V3TestPatterns::all(),
        },
        security: SecurityScope::Selected,
    };
    const PRESERVE_OPTS: HealthGateOptions = HealthGateOptions {
        preserve: true,
        all_complexity_rules_error: false,
        duplication: crate::migrate::v4::config::DuplicationFiles {
            settled: false,
            sets_symlinks: false,
            test_files: crate::migrate::v4::config::TestFileState::NeedsTestsFalseAndPatterns,
            v3_patterns: crate::migrate::v4::config::V3TestPatterns::all(),
        },
        security: SecurityScope::Selected,
    };

    fn rewrite_with(line: &str, preserve: bool) -> Rewrite {
        let gates = if preserve {
            PRESERVE_OPTS
        } else {
            DEFAULT_OPTS
        };
        crate::migrate::v4::invocations::rewrite_command_for_migration(line, gates)
    }

    const fn entry(index: usize, key: &'static str, value: &'static str) -> MappingEntry<'static> {
        MappingEntry { index, key, value }
    }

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
            "fallow health --min-score 70",
            "fallow health --score --min-score 70",
            "fallow health --complexity --min-score 70",
            "fallow health --score --fail-on-stale-baseline",
            "fallow health --type-coupling --type-aware --type-aware-require complete",
            "fallow health --format badge --runtime-coverage cov.json",
        ] {
            // `rewrite_command` (used by `doctor`) does not flag valid v4 health views.
            let plain = rewrite_command(line);
            assert!(plain.text.is_none() && plain.skipped.is_empty(), "{line}");

            let default = rewrite_with(line, false);
            assert_eq!(default.text, None, "{line}");
            assert_eq!(default.skipped.len(), 1, "{line}");
            assert!(default.skipped[0].contains("--no-findings-gate"), "{line}");

            let preserve = rewrite_with(line, true);
            assert_eq!(
                preserve.text.as_deref(),
                Some(format!("{line} --no-findings-gate").as_str()),
                "{line}"
            );
            assert!(preserve.skipped.is_empty(), "{line}");
        }
    }

    #[test]
    fn cli_health_redirections_and_separator_keep_flag_before_tail() {
        assert_eq!(
            rewrite_with("fallow health --format badge > badge.svg", true)
                .text
                .as_deref(),
            Some("fallow health --format badge --no-findings-gate > badge.svg")
        );
        assert_eq!(
            rewrite_with("fallow health --score 2>/dev/null", true)
                .text
                .as_deref(),
            Some("fallow health --score --no-findings-gate 2>/dev/null")
        );
        assert_eq!(
            rewrite_with("fallow health --score -- src/a.ts", true)
                .text
                .as_deref(),
            Some("fallow health --score --no-findings-gate -- src/a.ts")
        );
    }

    #[test]
    fn cli_health_unchanged_and_note_only_cases() {
        // Already preserves v3 behavior: no rewrite and no note in either mode.
        for line in [
            "fallow health",
            "fallow health --save-snapshot",
            "fallow health --css",
            "fallow health --score --complexity",
            "fallow health --format badge --complexity",
            "fallow health --format badge --complexity --css",
            "fallow health --score --report-only",
            "fallow health --score --no-findings-gate",
            "fallow health --score --min-score 70 --min-severity high",
            "fallow health --score --min-score 70 --report-only",
            "fallow health --score --min-score 70 --no-findings-gate",
            "fallow health --score --min-severity high",
            "fallow health --score --fail-on-findings",
            "fallow health --score --ci",
            "fallow health --format badge --report-only",
            "fallow help health --score",
        ] {
            for preserve in [false, true] {
                let res = rewrite_with(line, preserve);
                assert_eq!(res.text, None, "{line} preserve={preserve}");
                assert!(res.skipped.is_empty(), "{line} preserve={preserve}");
            }
        }

        // View or badge with `--css` and without `--complexity`: note only in
        // both modes so `--no-findings-gate` never silences the styling gate.
        for line in [
            "fallow health --score --css",
            "fallow health --format badge --css",
        ] {
            for preserve in [false, true] {
                let res = rewrite_with(line, preserve);
                assert_eq!(res.text, None, "{line} preserve={preserve}");
                assert_eq!(res.skipped.len(), 1, "{line} preserve={preserve}");
                assert!(
                    res.skipped[0].contains("styling gate"),
                    "{line}: {:?}",
                    res.skipped
                );
            }
        }

        // `--min-score` paired with warning promotion (`--fail-on-findings`,
        // `--fail-on-issues`, or `--ci`) without `--min-severity`: v3 skipped
        // findings, v4 enforces them, and `--no-findings-gate` would conflict.
        for line in [
            "fallow health --min-score 70 --fail-on-findings",
            "fallow health --min-score 70 --ci",
            "fallow health --score --min-score 70 --fail-on-findings",
        ] {
            for preserve in [false, true] {
                let res = rewrite_with(line, preserve);
                assert_eq!(res.text, None, "{line} preserve={preserve}");
                assert_eq!(res.skipped.len(), 1, "{line} preserve={preserve}");
                assert!(
                    res.skipped[0].contains("skipped findings under `--min-score`"),
                    "{line}: {:?}",
                    res.skipped
                );
            }
        }
    }

    #[test]
    fn action_health_views_and_preserve_rewrites() {
        for entries in [
            vec![entry(5, "command", "health"), entry(6, "score", "true")],
            vec![entry(5, "command", "health"), entry(6, "min-score", "70")],
            vec![
                entry(5, "command", "health"),
                entry(6, "score", "true"),
                entry(7, "fail-on-stale-baseline", "true"),
                entry(8, "type-aware-require", "complete"),
            ],
        ] {
            assert!(matches!(
                classify_action_step(&entries, DEFAULT_OPTS),
                Some(CiHealthAction::Note(6, note)) if note.contains("findings-gate: false")
            ));
            assert_eq!(
                classify_action_step(&entries, PRESERVE_OPTS),
                Some(CiHealthAction::InsertLine {
                    after_index: 5,
                    line_body: "findings-gate: false",
                })
            );
        }

        // Gating health steps get the blocking-only note unless all four rules
        // are configured at `error` or `fail-on-findings: true` is set.
        let badge_complexity = [
            entry(5, "command", "health"),
            entry(6, "format", "badge"),
            entry(7, "complexity", "true"),
        ];
        assert!(matches!(
            classify_action_step(&badge_complexity, DEFAULT_OPTS),
            Some(CiHealthAction::Note(6, note)) if note.contains("fail-on-findings: true")
        ));
        assert_eq!(
            classify_action_step(
                &badge_complexity,
                HealthGateOptions {
                    preserve: true,
                    all_complexity_rules_error: true,
                    ..PRESERVE_OPTS
                },
            ),
            None
        );

        let plain_advisory = [
            entry(5, "command", "health"),
            entry(6, "findings-gate", "false"),
            entry(7, "min-severity", "high"),
        ];
        assert_eq!(classify_action_step(&plain_advisory, DEFAULT_OPTS), None);
        assert_eq!(classify_action_step(&plain_advisory, PRESERVE_OPTS), None);
    }

    #[test]
    fn action_health_note_only_exceptions() {
        let cases: &[(&[MappingEntry<'_>], &str)] = &[
            (
                &[
                    entry(5, "command", "health"),
                    entry(6, "min-score", "70"),
                    entry(7, "fail-on-findings", "true"),
                ],
                "skipped findings under `min-score`",
            ),
            (
                &[
                    entry(5, "command", "health"),
                    entry(6, "min-severity", "high"),
                ],
                "severity floor",
            ),
            (
                &[
                    entry(5, "command", "health"),
                    entry(6, "score", "true"),
                    entry(7, "args", "--css"),
                ],
                "styling gate",
            ),
            (
                &[
                    entry(5, "command", "health"),
                    entry(6, "score", "true"),
                    entry(7, "findings-gate", "true"),
                ],
                "honors `findings-gate: true`",
            ),
            (
                &[
                    entry(5, "command", "health"),
                    entry(6, "score", "true"),
                    entry(7, "report-only", "false"),
                ],
                "`report-only` is already set",
            ),
        ];
        for (entries, expected) in cases {
            for opts in [DEFAULT_OPTS, PRESERVE_OPTS] {
                assert!(matches!(
                    classify_action_step(entries, opts),
                    Some(CiHealthAction::Note(6, note)) if note.contains(expected)
                ));
            }
        }
    }

    #[test]
    fn gitlab_health_views_and_config_complexity_check() {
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
        assert!(matches!(
            classify_gitlab_variables(&gitlab_min_score, DEFAULT_OPTS),
            Some(CiHealthAction::Note(3, note)) if note.contains("FALLOW_FINDINGS_GATE")
        ));
        assert_eq!(
            classify_gitlab_variables(&gitlab_min_score, PRESERVE_OPTS),
            Some(CiHealthAction::InsertLine {
                after_index: 2,
                line_body: "FALLOW_FINDINGS_GATE: \"false\"",
            })
        );

        let gitlab_min_score_promote = [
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
            MappingEntry {
                index: 4,
                key: "FALLOW_FAIL_ON_FINDINGS",
                value: "true",
            },
        ];
        for opts in [DEFAULT_OPTS, PRESERVE_OPTS] {
            assert!(matches!(
                classify_gitlab_variables(&gitlab_min_score_promote, opts),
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
                key: "FALLOW_FINDINGS_GATE",
                value: "false",
            },
        ];
        assert_eq!(
            classify_gitlab_variables(&gitlab_advisory, DEFAULT_OPTS),
            None
        );
        assert_eq!(
            classify_gitlab_variables(&gitlab_advisory, PRESERVE_OPTS),
            None
        );

        assert!(all_complexity_rules_are_error(&json!({
            "rules": {
                "high-cyclomatic-complexity": "error",
                "high-cognitive-complexity": "error",
                "high-crap-score": "error",
                "long-file": "error"
            }
        })));
        assert!(!all_complexity_rules_are_error(&json!({
            "rules": {
                "high-cyclomatic-complexity": "error",
                "high-cognitive-complexity": "error",
                "high-crap-score": "error",
                "long-file": "error"
            },
            "overrides": [{"files": ["src/**"], "rules": {"high-crap-score": "warn"}}]
        })));
        assert!(!all_complexity_rules_are_error(&json!({})));
    }
}
