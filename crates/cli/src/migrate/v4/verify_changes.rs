//! The documented v4 changes that can account for a different finding.
//!
//! Each check needs evidence from the two reports. A change that only could
//! have an effect explains nothing, because a wrong explanation hides a
//! migration that lost a setting.

use std::path::Path;

use serde_json::Value;

use super::support;
use super::verify::{FindingKey, has_option};
use super::verify_report::{Analysis, Report, clone_id, site_paths};

/// The heading anchors in `docs/backwards-compatibility.md`.
pub(super) const ARCHITECTURE_REPORTS: &str = "architecture-reports-in-v4";
pub(super) const ANALYSIS_SELECTION: &str = "analysis-selection-in-v4";
pub(super) const COMPLEXITY_VALUES: &str = "complexity-values-and-function-names-in-v4-2026-12-23";
const RULE_REGISTRY: &str = "rule-registry-in-v4-2026-12-16";
/// The section about the default test files of the duplication analysis.
pub(super) const DUPLICATION_FILES: &str = "migration-to-v4";
/// The section about the security evidence filter and the new defaults of
/// `deprecated-export-in-use` and `low-signal-test`.
pub(super) const V3_DEFAULTS: &str = "gates-that-depend-on-a-v3-default";
/// The section about the Angular entry points.
const CHANGES_WITHIN_V4: &str = "notable-behavior-changes-within-v4";

#[cfg(test)]
pub(super) const ALL: [&str; 7] = [
    ARCHITECTURE_REPORTS,
    ANALYSIS_SELECTION,
    COMPLEXITY_VALUES,
    RULE_REGISTRY,
    DUPLICATION_FILES,
    V3_DEFAULTS,
    CHANGES_WITHIN_V4,
];

/// The findings with one key that only one version has.
pub(super) struct Excess<'a> {
    pub key: &'a FindingKey,
    /// Every finding of that version with this key.
    pub rows: &'a [&'a Value],
    /// How many of them the other version does not have.
    pub count: usize,
}

/// The data that can explain a difference.
pub(super) struct Evidence<'a> {
    pub v3: &'a Report<'a>,
    pub v4: &'a Report<'a>,
    pub root: &'a Path,
    pub v3_args: &'a [&'a str],
    pub v4_args: &'a [&'a str],
    pub only_v3: &'a [Excess<'a>],
    pub only_v4: &'a [Excess<'a>],
}

impl Evidence<'_> {
    pub(super) fn explain_only_v3(&self, item: &Excess<'_>) -> Option<&'static str> {
        let rule = item.key.rule.as_str();
        if support::is_architecture_rule(rule) {
            return self.architecture_left_out();
        }
        if support::is_security_rule(rule) {
            return self.needs_source_evidence(item).then_some(V3_DEFAULTS);
        }
        if rule == "code-duplication" {
            return (self.v4_ignores_test_files()
                && item.rows.iter().all(|row| self.lost_only_test_copies(row)))
            .then_some(DUPLICATION_FILES);
        }
        // Only the cognitive value can fall in v4.
        let fell = rule == "high-cognitive-complexity" && crossed_limit(item, self.v3, self.v4);
        (is_complexity(rule) && (fell || renamed(item, self.only_v4))).then_some(COMPLEXITY_VALUES)
    }

    pub(super) fn explain_only_v4(&self, item: &Excess<'_>) -> Option<&'static str> {
        let rule = item.key.rule.as_str();
        if is_complexity(rule) {
            return (crossed_limit(item, self.v4, self.v3) || renamed(item, self.only_v3))
                .then_some(COMPLEXITY_VALUES);
        }
        match rule {
            "code-duplication" => (self.v4_ignores_test_files()
                && item.rows.iter().all(|row| {
                    rows_of(self.only_v3, rule).any(|before| self.same_without_tests(before, row))
                }))
            .then_some(DUPLICATION_FILES),
            "deprecated-export-in-use" | "low-signal-test" => (!self.v3_selects_rules()
                && !self.v3.findings.keys().any(|key| key.rule == rule)
                && (rule != "low-signal-test" || item.rows.iter().all(|row| on_by_default(row))))
            .then_some(V3_DEFAULTS),
            "invalid-suppression-marker" | "invalid-threshold-override" => {
                let noted = self.v3.notes.get(item.key).copied().unwrap_or_default();
                (item.count <= noted).then_some(RULE_REGISTRY)
            }
            "unused-file" | "unused-export" | "unused-type" | "unused-class-member" => (!self
                .v3_selects_rules()
                && self.lost_plugin_entry_points()
                && is_angular_suffix_file(&item.key.path))
            .then_some(CHANGES_WITHIN_V4),
            _ => None,
        }
    }

    /// Whether the v3 command names rules. A lost selection is then a possible
    /// cause of the difference.
    fn v3_selects_rules(&self) -> bool {
        has_option(self.v3_args, "--only-rules")
            || has_option(self.v3_args, "--skip-rules")
            || self
                .v3_args
                .iter()
                .any(|arg| support::legacy_rule_name(arg).is_some())
    }

    /// V4 moves the architecture findings out of the dead-code report, and
    /// `--only dead-code` no longer includes them.
    fn architecture_left_out(&self) -> Option<&'static str> {
        let sections = &self.v4.sections;
        if sections.contains_key(&Analysis::Architecture)
            || !sections.contains_key(&Analysis::DeadCode)
        {
            return None;
        }
        match self.v4.kind {
            "dead-code" => (!self.v3_selects_rules()).then_some(ARCHITECTURE_REPORTS),
            "combined" => {
                let selected = option_values(self.v3_args, &["--only", "--only-analyses"]);
                (selected
                    .iter()
                    .any(|name| matches!(*name, "dead-code" | "check"))
                    && !selected.contains(&"architecture"))
                .then_some(ANALYSIS_SELECTION)
            }
            _ => None,
        }
    }

    /// By default v4 leaves out a security match without a source trace. A rule
    /// that is off, or a run with the v3 scope, has another cause.
    fn needs_source_evidence(&self, item: &Excess<'_>) -> bool {
        let rule = item.key.rule.as_str();
        let Some(config) = self
            .v4
            .sections
            .get(&Analysis::Security)
            .map(|section| &section["config"])
        else {
            return false;
        };
        let in_v3_scope = has_option(self.v4_args, "--candidates")
            || (rule == "client-server-leak" && has_option(self.v4_args, "--only-rules"))
            || config["candidates"].as_array().is_none_or(|names| {
                names.iter().filter_map(Value::as_str).any(|name| {
                    name == rule || support::group_member_codes(name).any(|code| code == rule)
                })
            });
        let enabled = config["rules"][rule]["effective"]
            .as_str()
            .is_some_and(|severity| severity != "off");
        enabled
            && !in_v3_scope
            && item
                .rows
                .iter()
                .all(|row| support::omitted_by_default(rule, row))
    }

    /// Whether the clones of v4 show that it left out the test files.
    fn v4_ignores_test_files(&self) -> bool {
        !self
            .v4
            .findings
            .iter()
            .filter(|(key, _)| key.rule == "code-duplication")
            .flat_map(|(_, rows)| rows)
            .any(|row| has_test_file(row))
    }

    /// Whether the group of v3 lost its copies in test files and nothing else.
    fn lost_only_test_copies(&self, group: &Value) -> bool {
        let copies = site_paths(self.root, group);
        let source_copies = copies.iter().filter(|path| !self.is_test(path)).count();
        // One copy that is left is not a duplicate.
        has_test_file(group)
            && (source_copies <= 1
                || rows_of(self.only_v4, "code-duplication")
                    .any(|after| self.same_without_tests(group, after)))
    }

    /// Whether `after` is the clone group `before` without the test files.
    fn same_without_tests(&self, before: &Value, after: &Value) -> bool {
        let mut copies = site_paths(self.root, before);
        copies.retain(|path| !self.is_test(path));
        has_test_file(before)
            && clone_id(before).is_some()
            && clone_id(before) == clone_id(after)
            && copies == site_paths(self.root, after)
    }

    fn is_test(&self, path: &str) -> bool {
        support::is_test_file(self.root, path)
    }

    /// Whether the plugins of v3 found more entry points than those of v4.
    fn lost_plugin_entry_points(&self) -> bool {
        let count = |report: &Report<'_>| {
            report
                .sections
                .get(&Analysis::DeadCode)
                .and_then(|section| section["entry_points"]["sources"]["plugin"].as_u64())
                .unwrap_or_default()
        };
        count(self.v3) > count(self.v4)
    }
}

/// Whether the value of each function is over the limit in `own` and within
/// the same limit in `other`. An equal value on both sides means that the
/// migration lost a limit or changed a rule.
fn crossed_limit(item: &Excess<'_>, own: &Report<'_>, other: &Report<'_>) -> bool {
    let limit = match item.key.rule.as_str() {
        "high-cyclomatic-complexity" => "max_cyclomatic_threshold",
        "high-cognitive-complexity" => "max_cognitive_threshold",
        _ => "max_crap_threshold",
    };
    let Some(limit) = summary(own, limit).and_then(Value::as_f64) else {
        return false;
    };
    let same_settings = [
        "max_cyclomatic_threshold",
        "max_cognitive_threshold",
        "max_crap_threshold",
        "coverage_model",
    ]
    .iter()
    .all(|field| summary(own, field) == summary(other, field));
    same_settings
        && !has_override(other, item.key)
        && item.rows.iter().all(|row| {
            row.get("effective_thresholds").is_none()
                && match item.key.rule.as_str() {
                    "high-cyclomatic-complexity" => {
                        value_in(item.key, row, "cyclomatic", own, other)
                            .is_some_and(|value| value <= limit)
                    }
                    "high-cognitive-complexity" => value_in(item.key, row, "cognitive", own, other)
                        .is_some_and(|value| value <= limit),
                    _ => crap_in(item.key, row, own, other).is_some_and(|value| value < limit),
                }
        })
}

/// Whether a `low-signal-test` finding has a category that runs in a project
/// that does not set the rule.
fn on_by_default(finding: &Value) -> bool {
    matches!(
        finding["category"].as_str(),
        Some("empty-test-body" | "discarded-test-result" | "duplicate-table-case")
    )
}

fn rows_of<'a>(items: &'a [Excess<'a>], rule: &str) -> impl Iterator<Item = &'a Value> {
    items
        .iter()
        .filter(move |item| item.key.rule == rule)
        .flat_map(|item| item.rows.iter().copied())
}

/// The comma-separated values of these options, as `--name value` or
/// `--name=value`.
fn option_values<'a>(args: &[&'a str], names: &[&str]) -> Vec<&'a str> {
    let mut values = Vec::new();
    for (index, arg) in args.iter().enumerate() {
        let (name, inline) = arg
            .split_once('=')
            .map_or((*arg, None), |(name, value)| (name, Some(value)));
        if names.contains(&name)
            && let Some(value) = inline.or_else(|| args.get(index + 1).copied())
        {
            values.extend(value.split(',').map(str::trim));
        }
    }
    values
}

fn summary<'a>(report: &Report<'a>, field: &str) -> Option<&'a Value> {
    report
        .sections
        .get(&Analysis::Health)?
        .get("summary")?
        .get(field)
}

/// Whether the report has a limit of its own for this function or its file.
fn has_override(report: &Report<'_>, key: &FindingKey) -> bool {
    let Some(section) = report.sections.get(&Analysis::Health) else {
        return false;
    };
    ["threshold_overrides", "inline_threshold_overrides"]
        .iter()
        .filter_map(|field| section[field].as_array())
        .flatten()
        .any(|state| {
            state["path"] == key.path.as_str()
                && state["function"]
                    .as_str()
                    .is_none_or(|name| name == key.symbol)
        })
}

/// The row of the same function in another report, for another limit. Two
/// functions with one name in a file are ambiguous.
fn function_row<'a>(report: &Report<'a>, key: &FindingKey) -> Option<&'a Value> {
    let mut rows = report
        .findings
        .iter()
        .filter(|(other, _)| {
            other.path == key.path && other.symbol == key.symbol && is_complexity(&other.rule)
        })
        .flat_map(|(_, rows)| rows.iter().copied());
    let first = rows.next()?;
    rows.all(|row| row["line"] == first["line"])
        .then_some(first)
}

/// The value of `metric` for this function in `other`. A report has no row for a
/// function within the limits. The change of the file total then stands for the
/// change of the function, which is exact when no other function changed.
fn value_in(
    key: &FindingKey,
    row: &Value,
    metric: &str,
    own: &Report<'_>,
    other: &Report<'_>,
) -> Option<f64> {
    if let Some(found) = function_row(other, key) {
        return found[metric].as_f64();
    }
    let total = |report: &Report<'_>| {
        report
            .sections
            .get(&Analysis::Health)?
            .get("file_scores")?
            .as_array()?
            .iter()
            .find(|file| file["path"] == key.path.as_str())?[format!("total_{metric}")]
        .as_f64()
    };
    Some(row[metric].as_f64()? - (total(own)? - total(other)?))
}

/// The CRAP score of this function in `other`. The coverage is the same in both
/// runs, so the score follows from the cyclomatic value.
fn crap_in(key: &FindingKey, row: &Value, own: &Report<'_>, other: &Report<'_>) -> Option<f64> {
    if let Some(found) = function_row(other, key) {
        return found["crap"].as_f64();
    }
    let cyclomatic = row["cyclomatic"].as_f64()?;
    let uncovered = (row["crap"].as_f64()? - cyclomatic) / (cyclomatic * cyclomatic);
    let before = value_in(key, row, "cyclomatic", own, other)?;
    Some((uncovered * before).mul_add(before, before))
}

fn is_complexity(rule: &str) -> bool {
    matches!(
        rule,
        "high-cyclomatic-complexity" | "high-cognitive-complexity" | "high-crap-score"
    )
}

/// `mixed` and `test` groups have a copy in a test file.
fn has_test_file(group: &Value) -> bool {
    matches!(group["location"].as_str(), Some("mixed" | "test"))
}

/// Whether the other version has this finding on the same line, and one of the
/// two names is the placeholder of a function without a name.
fn renamed(item: &Excess<'_>, others: &[Excess<'_>]) -> bool {
    let placeholder = |name: &str| matches!(name, "<anonymous>" | "<arrow>");
    item.rows.iter().all(|row| {
        others.iter().any(|other| {
            other.key.rule == item.key.rule
                && other.key.path == item.key.path
                && (placeholder(&item.key.symbol) || placeholder(&other.key.symbol))
                && other
                    .rows
                    .iter()
                    .any(|other| row["line"].is_u64() && other["line"] == row["line"])
        })
    })
}

/// The files that the Angular plugin of v3 made entry points by their name.
fn is_angular_suffix_file(path: &str) -> bool {
    const SUFFIXES: [&str; 8] = [
        ".component.ts",
        ".module.ts",
        ".service.ts",
        ".guard.ts",
        ".pipe.ts",
        ".directive.ts",
        ".resolver.ts",
        ".interceptor.ts",
    ];
    (path.starts_with("src/app/") || path.contains("/src/app/"))
        && SUFFIXES.iter().any(|suffix| path.ends_with(suffix))
}
