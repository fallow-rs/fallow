//! Rule severities that a change of the Fallow config made less strict.
//!
//! The detector compares the `rules` table and the `overrides` list that the
//! base and head config chains resolve to (see the `config_chain` module). A
//! side without a config file uses the default severities. A key that an
//! opaque source can set on either side does not compare.
//!
//! The base revision can have a v3 config. Its rule names, its one boundary
//! severity and its `security.categories` read with their v4 meaning, so a
//! migration that keeps each severity is not a weakening.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::LazyLock;

use fallow_config::{
    FallowConfig, PartialRulesConfig, RulesConfig, Severity, replacement_rule_code,
};
use fallow_types::rules::{RULE_GROUPS, Rule, RuleSurface};
use fallow_types::security_rules::is_security_sink_code;
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::config_chain::{ConfigChain, Lookup};
use super::config_change::{LineMatch, Weakening, nested};
use fallow_output::WeakenedTestKind;

/// The `weakened-test` severity of the base chain, or `None` when an opaque
/// source can set it.
#[must_use]
pub(crate) fn weakened_tests_severity(chain: &ConfigChain) -> Option<Severity> {
    match Base::new(chain).rule("weakened-test").0 {
        Resolved::Known(severity, _) => Some(severity),
        Resolved::Unknown => None,
    }
}

/// Rule severities of the head chain that are less strict than in the base
/// chain.
#[must_use]
pub(crate) fn rule_weakenings(base: &ConfigChain, head: &ConfigChain) -> Vec<Weakening> {
    let base = Base::new(base);
    let mut changes = top_level_changes(&base, head);
    changes.extend(override_changes(&base, head));
    changes
}

/// A rule severity after the chain resolves it.
enum Resolved {
    /// The severity and the file that sets it, `None` for the default.
    Known(Severity, Option<PathBuf>),
    Unknown,
}

impl Resolved {
    const fn default(severity: Severity) -> Self {
        Self::Known(severity, None)
    }

    /// The severity that a file sets, `None` for a default.
    const fn authored(&self) -> Option<Severity> {
        match self {
            Self::Known(severity, Some(_)) => Some(*severity),
            Self::Known(_, None) | Self::Unknown => None,
        }
    }
}

/// The value that one source gives a rule, with the group name that gives it.
/// The loader expands the groups of each source before it merges the sources.
/// So a rule name wins only from a group in the same source.
fn source_rule<'a>(
    rules: &'a Map<String, Value>,
    key: &str,
    v3: bool,
) -> Option<(&'a Value, Option<&'static str>)> {
    let named = |want: &str| {
        rules
            .iter()
            .find(|(name, _)| want == if v3 { v4_name(name) } else { name.as_str() })
            .map(|(_, level)| level)
    };
    let own = named(key).or_else(|| {
        (v3 && V3_BOUNDARY_PARTS.contains(&key))
            .then(|| named("boundary-violation"))
            .flatten()
    });
    if let Some(level) = own {
        return Some((level, None));
    }
    let rule = Rule::from_code(key)?;
    RULE_GROUPS
        .iter()
        .filter(|(_, members)| members.contains(rule))
        .find_map(|(group, _)| Some((named(group)?, Some(*group))))
        // The loader does not turn these rules on through a group.
        .filter(|(level, _)| !rule.requires_explicit_enable() || *level == "off")
}

/// The severity of a rule in a chain, with the group name that sets it.
fn rule_lookup(chain: &ConfigChain, key: &str, v3: bool) -> (Resolved, Option<&'static str>) {
    let group = Cell::new(None);
    let lookup = chain.lookup(|map| {
        let (level, name) = source_rule(map.get("rules")?.as_object()?, key, v3)?;
        group.set(name);
        Some(level)
    });
    let resolved = match lookup {
        Lookup::Unknown => Resolved::Unknown,
        Lookup::Unset if v3 && key == OFF_IN_V3 => Resolved::default(Severity::Off),
        Lookup::Unset => default_severity(key).map_or(Resolved::Unknown, Resolved::default),
        Lookup::Set { value, abs } => Deserialize::deserialize(value)
            .map_or(Resolved::Unknown, |severity| {
                Resolved::Known(severity, Some(abs.to_path_buf()))
            }),
    };
    (resolved, group.get())
}

/// The boundary rules that v3 did not have. The v3 `boundary-violation`
/// severity applied to these findings too.
const V3_BOUNDARY_PARTS: [&str; 2] = ["boundary-coverage", "boundary-call-violation"];

/// Whether the change only splits the boundary rule of the base into the three
/// v4 rules with an equal severity, as `fallow migrate v4` does.
///
/// `boundary-violation` is a name in v3 and in v4. A base with no other v3 name
/// does not show its version, so the comparison reads this exact split as a
/// migration. The caller checks that the base names no v4 boundary rule. `base` and `head` give the severity that a config sets.
fn is_boundary_split(
    key: &str,
    base: impl Fn(&str) -> Option<Severity>,
    head: impl Fn(&str) -> Option<Severity>,
) -> bool {
    V3_BOUNDARY_PARTS.contains(&key)
        && base("boundary-violation").is_some_and(|level| {
            head("boundary-violation") == Some(level)
                && V3_BOUNDARY_PARTS
                    .iter()
                    .all(|part| base(part).is_none() && head(part) == Some(level))
        })
}

/// The rule that v3 left off and v4 reports. The other v3 defaults are equal
/// or stricter, and the upgrade itself lowers them, not the config change.
const OFF_IN_V3: &str = "deprecated-export-in-use";

/// Whether a source of the chain has a key or a rule name that only v3 reads.
pub(super) fn is_v3(chain: &ConfigChain) -> bool {
    chain
        .local_sources()
        .any(|(_, map)| FallowConfig::value_needs_v4_upgrade(&Value::Object(map.clone())))
}

/// Whether a source of the chain sets a boundary rule that v3 did not have, by
/// its name or by a group, at the top level or in an override. Such a config
/// does not have one severity for all boundary rules.
fn names_boundary_part(chain: &ConfigChain) -> bool {
    let sets_part = |name: &str| {
        V3_BOUNDARY_PARTS.iter().any(|part| {
            name == *part
                || Rule::from_code(part).is_some_and(|rule| {
                    RULE_GROUPS
                        .iter()
                        .any(|(group, members)| name == *group && members.contains(rule))
                })
        })
    };
    let names = |rules: Option<&Value>| {
        rules
            .and_then(Value::as_object)
            .is_some_and(|rules| rules.keys().any(|name| sets_part(name)))
    };
    chain.local_sources().any(|(_, map)| {
        names(map.get("rules"))
            || map
                .get("overrides")
                .and_then(Value::as_array)
                .is_some_and(|entries| entries.iter().any(|entry| names(entry.get("rules"))))
    })
}

/// The rules of the base side.
struct Base<'a> {
    chain: &'a ConfigChain,
    v3: bool,
    /// The config can be a v3 config with one severity for all boundary rules.
    one_boundary_rule: bool,
}

impl<'a> Base<'a> {
    fn new(chain: &'a ConfigChain) -> Self {
        Self {
            chain,
            v3: is_v3(chain),
            one_boundary_rule: !names_boundary_part(chain),
        }
    }

    fn rule(&self, key: &str) -> (Resolved, Option<&'static str>) {
        if self.v3 && self.excludes_sink(key) {
            return (Resolved::default(Severity::Off), None);
        }
        rule_lookup(self.chain, key, self.v3)
    }

    /// Whether the v3 `security.categories` lists keep this sink off.
    fn excludes_sink(&self, key: &str) -> bool {
        let lists = |list: &str| match self
            .chain
            .lookup(|map| nested(map, &["security", "categories", list]))
        {
            Lookup::Set {
                value: Value::Array(names),
                ..
            } => Some(names.iter().any(|name| name == key)),
            _ => None,
        };
        is_security_sink_code(key)
            && (lists("exclude") == Some(true) || lists("include") == Some(false))
    }

    /// The severity that an `overrides` entry gives the rule.
    fn override_severity(&self, entry: &OverrideRules, key: &str) -> Option<Severity> {
        let severity = entry.severity(key)?;
        Some(if self.v3 && self.excludes_sink(key) {
            Severity::Off
        } else {
            severity
        })
    }
}

/// The v4 spelling of a rule or group name.
fn v4_name(name: &str) -> &str {
    replacement_rule_code(name).unwrap_or(name)
}

/// The rules table of a v3 `overrides` entry with v4 names.
fn v4_rules(rules: &Value) -> Value {
    let Some(rules) = rules.as_object() else {
        return rules.clone();
    };
    let mut renamed: Map<String, Value> = rules
        .iter()
        .map(|(name, level)| (v4_name(name).to_owned(), level.clone()))
        .collect();
    if let Some(level) = renamed.get("boundary-violation").cloned() {
        for part in V3_BOUNDARY_PARTS {
            renamed.entry(part).or_insert_with(|| level.clone());
        }
    }
    Value::Object(renamed)
}

/// The default severity of each rule, by canonical name.
/// The default config has no security levels, because an unset level differs
/// from `off` there. An unset security rule warns, unless it is opt-in.
static DEFAULT_SEVERITIES: LazyLock<FxHashMap<String, Severity>> = LazyLock::new(|| {
    let mut defaults = severities(&RulesConfig::default());
    for rule in RuleSurface::Security.rules().iter() {
        let level = if rule.requires_explicit_enable() {
            Severity::Off
        } else {
            Severity::Warn
        };
        defaults
            .entry(rule.descriptor().code.to_owned())
            .or_insert(level);
    }
    defaults
});

fn default_severity(key: &str) -> Option<Severity> {
    DEFAULT_SEVERITIES.get(key).copied()
}

fn top_level_changes(base: &Base<'_>, head: &ConfigChain) -> Vec<Weakening> {
    let mut keys: Vec<&String> = DEFAULT_SEVERITIES.keys().collect();
    keys.sort();
    let mut changes: Vec<Weakening> = Vec::new();
    for key in keys {
        let (base_rule, base_group) = base.rule(key);
        let (head_rule, head_group) = rule_lookup(head, key, false);
        let (Resolved::Known(base_severity, base_file), Resolved::Known(head_severity, head_file)) =
            (base_rule, head_rule)
        else {
            continue;
        };
        let split = || {
            base.one_boundary_rule
                && is_boundary_split(
                    key,
                    |rule| base.rule(rule).0.authored(),
                    |rule| rule_lookup(head, rule, false).0.authored(),
                )
        };
        if strictness(head_severity) >= strictness(base_severity) || split() {
            continue;
        }
        // One group setting can change many rules. It gives one finding.
        let removed_group = base_group.filter(|_| head_file.is_none());
        let group = head_group.or(removed_group);
        let name = group.unwrap_or(key);
        let evidence = format!("{name}: {base_severity} -> {head_severity}");
        if group.is_some() && changes.iter().any(|change| change.evidence == evidence) {
            continue;
        }
        changes.push(Weakening {
            kind: WeakenedTestKind::RuleSeverity,
            message: rule_message(&evidence),
            evidence,
            head_file,
            base_file,
            line_match: LineMatch::Rule {
                key: name.to_owned(),
                head: head_severity,
            },
        });
    }
    changes
}

/// The `overrides` list of a chain, `None` when an opaque source can set it.
fn overrides_lookup(
    chain: &ConfigChain,
    v3: bool,
) -> Option<(Vec<OverrideRules>, Option<PathBuf>)> {
    match chain.lookup(|map| map.get("overrides")) {
        Lookup::Unknown => None,
        Lookup::Unset => Some((Vec::new(), None)),
        Lookup::Set { value, abs } => Some((
            value.as_array().map_or_default(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| override_rules(entry, v3))
                    .collect()
            }),
            Some(abs.to_path_buf()),
        )),
    }
}

/// Whether every glob in `needle` is matched or covered by `haystack`.
fn files_covered_by(needle: &[String], haystack: &[String]) -> bool {
    if needle == haystack {
        return true;
    }
    if needle.is_empty() || haystack.is_empty() {
        return false;
    }
    let refs: Vec<&str> = haystack.iter().map(String::as_str).collect();
    let matchers = super::config_change::compile_matchers(&refs);
    needle.iter().all(|glob| {
        haystack.contains(glob) || super::config_change::glob_is_covered(glob, &matchers)
    })
}

/// Effective severity of `key` for `target_files` from the last covering entry.
fn effective_override_severity(
    overrides: &[OverrideRules],
    target_files: &[String],
    key: &str,
    lookup: impl Fn(&OverrideRules, &str) -> Option<Severity>,
) -> Option<Severity> {
    overrides
        .iter()
        .rev()
        .filter(|entry| files_covered_by(target_files, &entry.files))
        .find_map(|entry| lookup(entry, key))
}

/// Whether a later override in `later` covers `glob` and sets `key`.
fn is_override_glob_shadowed(
    later: &[OverrideRules],
    glob: &String,
    key: &str,
    lookup: impl Fn(&OverrideRules, &str) -> Option<Severity>,
) -> bool {
    let single = std::slice::from_ref(glob);
    later
        .iter()
        .any(|entry| files_covered_by(single, &entry.files) && lookup(entry, key).is_some())
}

/// Compare `overrides` in both directions per glob: weaker effective head globs
/// against their covering base override (or base top level), and removed or
/// narrowed stricter base globs against head overrides and head top level.
fn override_changes(base: &Base<'_>, head: &ConfigChain) -> Vec<Weakening> {
    let (Some((base_overrides, base_file)), Some((head_overrides, head_file))) = (
        overrides_lookup(base.chain, base.v3),
        overrides_lookup(head, false),
    ) else {
        return Vec::new();
    };
    let mut changes = Vec::new();
    let mut forward_reported: Vec<(String, String)> = Vec::new();
    append_forward_override_weakenings(
        base,
        (&base_overrides, base_file.as_ref()),
        (&head_overrides, head_file.as_ref()),
        &mut forward_reported,
        &mut changes,
    );
    append_removed_override_weakenings(
        base,
        head,
        (&base_overrides, base_file.as_ref()),
        (&head_overrides, head_file.as_ref()),
        &forward_reported,
        &mut changes,
    );
    changes
}

fn append_forward_override_weakenings(
    base: &Base<'_>,
    (base_overrides, base_file): (&[OverrideRules], Option<&PathBuf>),
    (head_overrides, head_file): (&[OverrideRules], Option<&PathBuf>),
    forward_reported: &mut Vec<(String, String)>,
    changes: &mut Vec<Weakening>,
) {
    for (head_idx, entry) in head_overrides.iter().enumerate() {
        let later_head = &head_overrides[head_idx + 1..];
        for (key, head_severity) in &entry.rules {
            let weakened_groups = forward_weakened_globs(
                base,
                base_overrides,
                base_file,
                entry,
                later_head,
                key,
                *head_severity,
                forward_reported,
            );
            for (base_severity, from, globs) in weakened_groups {
                let evidence = format!(
                    "{key}: {base_severity} -> {head_severity} for {}",
                    globs.join(", ")
                );
                changes.push(Weakening {
                    kind: WeakenedTestKind::RuleSeverity,
                    message: rule_message(&evidence),
                    evidence,
                    head_file: head_file.cloned(),
                    base_file: from,
                    line_match: LineMatch::Rule {
                        key: key.clone(),
                        head: *head_severity,
                    },
                });
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Per-glob forward override check needs both sides and the report tracker."
)]
fn forward_weakened_globs(
    base: &Base<'_>,
    base_overrides: &[OverrideRules],
    base_file: Option<&PathBuf>,
    entry: &OverrideRules,
    later_head: &[OverrideRules],
    key: &str,
    head_severity: Severity,
    forward_reported: &mut Vec<(String, String)>,
) -> Vec<(Severity, Option<PathBuf>, Vec<String>)> {
    let mut grouped: Vec<(Severity, Option<PathBuf>, Vec<String>)> = Vec::new();
    for glob in &entry.files {
        if is_override_glob_shadowed(later_head, glob, key, OverrideRules::severity) {
            continue;
        }
        let single = std::slice::from_ref(glob);
        let base_severity_of = |rule: &str| {
            effective_override_severity(base_overrides, single, rule, |base_entry, r| {
                base.override_severity(base_entry, r)
            })
        };
        if base.one_boundary_rule
            && is_boundary_split(key, base_severity_of, |rule| entry.severity(rule))
        {
            continue;
        }
        let (base_severity, from) = match base_severity_of(key) {
            Some(severity) => (severity, base_file.cloned()),
            None => match base.rule(key).0 {
                Resolved::Known(severity, file) => (severity, file),
                Resolved::Unknown => continue,
            },
        };
        if strictness(head_severity) >= strictness(base_severity) {
            continue;
        }
        forward_reported.push((key.to_owned(), glob.clone()));
        if let Some((_, _, globs)) = grouped
            .iter_mut()
            .find(|(sev, file, _)| *sev == base_severity && *file == from)
        {
            globs.push(glob.clone());
        } else {
            grouped.push((base_severity, from, vec![glob.clone()]));
        }
    }
    grouped
}

#[expect(
    clippy::too_many_arguments,
    reason = "Per-glob reverse override check needs base context, head overrides, and forward tracker."
)]
fn uncovered_override_globs(
    base: &Base<'_>,
    base_files: &[String],
    later_base: &[OverrideRules],
    base_sev: Severity,
    key: &str,
    head_top: Severity,
    head_overrides: &[OverrideRules],
    forward_reported: &[(String, String)],
) -> Vec<(Severity, Vec<String>)> {
    let mut uncovered_by_sev: Vec<(Severity, Vec<String>)> = Vec::new();
    for glob in base_files {
        if is_override_glob_shadowed(later_base, glob, key, |entry, r| {
            base.override_severity(entry, r)
        }) {
            continue;
        }
        let single = std::slice::from_ref(glob);
        let head_sev =
            effective_override_severity(head_overrides, single, key, OverrideRules::severity)
                .unwrap_or(head_top);
        if strictness(head_sev) >= strictness(base_sev) {
            continue;
        }
        let already_reported = forward_reported
            .iter()
            .any(|(reported_key, reported_glob)| {
                reported_key == key && files_covered_by(single, std::slice::from_ref(reported_glob))
            });
        if already_reported {
            continue;
        }
        if let Some((_, globs)) = uncovered_by_sev
            .iter_mut()
            .find(|(sev, _)| *sev == head_sev)
        {
            globs.push(glob.clone());
        } else {
            uncovered_by_sev.push((head_sev, vec![glob.clone()]));
        }
    }
    uncovered_by_sev
}

fn append_removed_override_weakenings(
    base: &Base<'_>,
    head: &ConfigChain,
    (base_overrides, base_file): (&[OverrideRules], Option<&PathBuf>),
    (head_overrides, head_file): (&[OverrideRules], Option<&PathBuf>),
    forward_reported: &[(String, String)],
    changes: &mut Vec<Weakening>,
) {
    for (base_idx, base_entry) in base_overrides.iter().enumerate() {
        let later_base = &base_overrides[base_idx + 1..];
        for (key, _) in &base_entry.rules {
            let Some(base_sev) = base.override_severity(base_entry, key) else {
                continue;
            };
            let (Resolved::Known(head_top, head_top_file), _) = rule_lookup(head, key, false)
            else {
                continue;
            };
            for (head_sev, globs) in uncovered_override_globs(
                base,
                &base_entry.files,
                later_base,
                base_sev,
                key,
                head_top,
                head_overrides,
                forward_reported,
            ) {
                let evidence = format!("{key}: {base_sev} -> {head_sev} for {}", globs.join(", "));
                changes.push(Weakening {
                    kind: WeakenedTestKind::RuleSeverity,
                    message: rule_message(&evidence),
                    evidence,
                    head_file: head_file.cloned().or_else(|| head_top_file.clone()),
                    base_file: base_file.cloned(),
                    line_match: LineMatch::None,
                });
            }
        }
    }
}

fn rule_message(evidence: &str) -> String {
    format!("The change makes a rule less strict ({evidence})")
}

/// The rule part of one `overrides` entry.
struct OverrideRules {
    /// The `files` globs, sorted, so an entry that only reorders them matches.
    files: Vec<String>,
    /// Canonical rule names and the severities that the entry sets.
    rules: Vec<(String, Severity)>,
}

impl OverrideRules {
    fn severity(&self, key: &str) -> Option<Severity> {
        self.rules
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, severity)| *severity)
    }
}

fn override_rules(entry: &Value, v3: bool) -> Option<OverrideRules> {
    let mut files: Vec<String> = entry
        .get("files")?
        .as_array()?
        .iter()
        .filter_map(|glob| glob.as_str().map(str::to_owned))
        .collect();
    files.sort();
    let rules = entry.get("rules")?;
    let rules = if v3 {
        partial_severities(&v4_rules(rules))?
    } else {
        partial_severities(rules)?
    };
    Some(OverrideRules { files, rules })
}

/// The rules that a partial rules table sets, by canonical name. An alias
/// key reads as its canonical name.
fn partial_severities(rules: &Value) -> Option<Vec<(String, Severity)>> {
    let partial = PartialRulesConfig::deserialize(rules).ok()?;
    let Value::Object(set) = serde_json::to_value(partial).ok()? else {
        return None;
    };
    Some(severity_pairs(set))
}

/// Every rule of a full rules table, by canonical name.
fn severities(rules: &RulesConfig) -> FxHashMap<String, Severity> {
    let Ok(Value::Object(map)) = serde_json::to_value(rules) else {
        return FxHashMap::default();
    };
    severity_pairs(map).into_iter().collect()
}

fn severity_pairs(map: Map<String, Value>) -> Vec<(String, Severity)> {
    let mut pairs: Vec<(String, Severity)> = map
        .into_iter()
        .filter_map(|(key, value)| {
            let severity = Deserialize::deserialize(&value).ok()?;
            Some((key, severity))
        })
        .collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs
}

/// A higher value is a stricter severity.
pub(super) const fn strictness(severity: Severity) -> u8 {
    match severity {
        Severity::Off => 0,
        Severity::Warn => 1,
        Severity::Error => 2,
    }
}

/// Whether a config line holds the rule `key` as a JSON key or a TOML key.
pub(super) fn names_key(line: &str, key: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.contains(&format!("\"{key}\""))
        || trimmed
            .strip_prefix(key)
            .is_some_and(|rest| rest.trim_start().starts_with('='))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff_risk::config_change::test_support::single_file_hits;

    fn evidence(base: &str, head: &str) -> Vec<(u32, String)> {
        single_file_hits(base, head)
    }

    #[test]
    fn a_lower_top_level_severity_reports_on_its_line() {
        let base = "{\n  \"rules\": {\n    \"weakened-test\": \"error\"\n  }\n}\n";
        let head = "{\n  \"rules\": {\n    \"weakened-test\": \"off\"\n  }\n}\n";
        assert_eq!(
            evidence(base, head),
            vec![(3, "weakened-test: error -> off".to_owned())]
        );
    }

    #[test]
    fn a_removed_rule_reports_when_its_default_is_weaker() {
        let base = r#"{"rules": {"weakened-test": "error", "unused-export": "error"}}"#;
        let head = r#"{"rules": {}}"#;
        assert_eq!(
            evidence(base, head),
            vec![(0, "weakened-test: error -> warn".to_owned())]
        );
    }

    #[test]
    fn a_stricter_or_equal_severity_does_not_report() {
        let base = r#"{"rules": {"unused-export": "warn"}}"#;
        let head = r#"{"rules": {"unused-export": "error", "weakened-test": "warn"}}"#;
        assert!(evidence(base, head).is_empty());
    }

    #[test]
    fn a_rule_can_be_disabled() {
        let base = r#"{"rules": {"unused-export": "error"}}"#;
        let head = r#"{"rules": {"unused-export": "off"}}"#;
        assert_eq!(
            evidence(base, head),
            vec![(1, "unused-export: error -> off".to_owned())]
        );
    }

    #[test]
    fn a_new_override_entry_compares_with_the_base_top_level() {
        let base = "{\"rules\": {\"weakened-test\": \"error\"}}\n";
        let head = "{\n\"rules\": {\"weakened-test\": \"error\"},\n\"overrides\": [{\"files\": [\"src/**\"], \"rules\": {\n\"weakened-test\": \"off\"\n}}]\n}\n";
        assert_eq!(
            evidence(base, head),
            vec![(4, "weakened-test: error -> off for src/**".to_owned())]
        );
    }

    #[test]
    fn an_unchanged_override_entry_does_not_report() {
        let config =
            r#"{"overrides": [{"files": ["b/**", "a/**"], "rules": {"unused-file": "off"}}]}"#;
        let reordered =
            r#"{"overrides": [{"files": ["a/**", "b/**"], "rules": {"unused-file": "off"}}]}"#;
        assert!(evidence(config, reordered).is_empty());
    }

    #[test]
    fn toml_configs_compare_too() {
        let base = "[rules]\nunused-export = \"error\"\n";
        let head = "[rules]\nunused-export = \"warn\"\n";
        assert_eq!(
            evidence(base, head),
            vec![(2, "unused-export: error -> warn".to_owned())]
        );
    }

    #[test]
    fn with_extends_only_rules_that_both_sides_set_compare() {
        let base = r#"{"extends": "./base.json", "rules": {"unused-export": "error", "unused-file": "error"}}"#;
        let head = r#"{"extends": "./base.json", "rules": {"unused-export": "off"}}"#;
        assert_eq!(
            evidence(base, head),
            vec![(1, "unused-export: error -> off".to_owned())]
        );
    }

    #[test]
    fn a_new_or_emptied_config_compares_with_the_defaults() {
        assert_eq!(
            evidence("", r#"{"rules": {"weakened-test": "off"}}"#),
            vec![(1, "weakened-test: warn -> off".to_owned())]
        );
        assert_eq!(
            evidence(
                r#"{"rules": {"unused-export": "error", "weakened-test": "error"}}"#,
                "// no rules\n"
            ),
            vec![(0, "weakened-test: error -> warn".to_owned())]
        );
        let chain = ConfigChain::from_text(
            std::path::Path::new("/r/.fallowrc.json"),
            "\u{feff}{\"rules\": {\"weakened-test\": \"error\"}}",
        )
        .expect("chain");
        assert_eq!(weakened_tests_severity(&chain), Some(Severity::Error));
    }

    #[test]
    fn a_renamed_config_parses_each_side_by_its_text() {
        let base = r#"{"rules": {"unused-export": "error"}}"#;
        let head = "[rules]\nunused-export = \"off\"\n";
        assert_eq!(
            evidence(base, head),
            vec![(2, "unused-export: error -> off".to_owned())]
        );
    }

    #[test]
    fn with_extends_an_override_compares_only_with_a_rule_the_base_sets() {
        let base = r#"{"extends": "./base.json"}"#;
        let head = r#"{"extends": "./base.json", "overrides": [{"files": ["src/**"], "rules": {"unused-file": "warn"}}]}"#;
        assert!(evidence(base, head).is_empty());
    }

    #[test]
    fn a_v3_config_and_its_migration_have_equal_severities() {
        for (base, head) in [
            (
                r#"{"rules": {"unused-exports": "off", "unused-files": "warn"}}"#,
                r#"{"rules": {"unused-export": "off", "unused-file": "warn"}}"#,
            ),
            (
                r#"{"duplicates": {}, "rules": {"boundary-violation": "off"}}"#,
                r#"{"rules": {"boundary-violation": "off", "boundary-coverage": "off", "boundary-call-violation": "off"}}"#,
            ),
            (
                r#"{"rules": {"boundary-violation": "off"}}"#,
                r#"{"rules": {"boundary-violation": "off", "boundary-coverage": "off", "boundary-call-violation": "off"}}"#,
            ),
            (
                r#"{"overrides": [{"files": ["a/**"], "rules": {"boundary-violation": "off"}}]}"#,
                r#"{"overrides": [{"files": ["a/**"], "rules": {"boundary-violation": "off", "boundary-coverage": "off", "boundary-call-violation": "off"}}]}"#,
            ),
            (
                r#"{"overrides": [{"files": ["a/**"], "rules": {"unused-exports": "off", "boundary-violations": "off"}}]}"#,
                r#"{"overrides": [{"files": ["a/**"], "rules": {"unused-export": "off", "boundary-violation": "off", "boundary-coverage": "off", "boundary-call-violation": "off"}}]}"#,
            ),
            (
                r#"{"rules": {"coverage-gap": "error", "unused-files": "error"}}"#,
                r#"{"rules": {"coverage-gaps": "error", "unused-file": "error"}}"#,
            ),
            (
                r#"{"security": {"categories": {"exclude": ["ssrf"]}}}"#,
                r#"{"rules": {"ssrf": "off"}}"#,
            ),
            (
                r#"{"rules": {"security-sink": "error"}, "security": {"categories": {"include": ["sql-injection"]}}, "overrides": [{"files": ["a/**"], "rules": {"security-sink": "error"}}]}"#,
                r#"{"rules": {"security-sinks": "off", "sql-injection": "error"}, "overrides": [{"files": ["a/**"], "rules": {"sql-injection": "error", "ssrf": "off"}}]}"#,
            ),
            (
                r#"{"rules": {"unused-files": "error"}}"#,
                r#"{"rules": {"unused-file": "error", "deprecated-export-in-use": "off", "unresolved-import": "warn"}}"#,
            ),
        ] {
            assert_eq!(evidence(base, head), [], "{base}");
        }
    }

    #[test]
    fn a_migration_that_lowers_a_v3_severity_reports() {
        for (base, head, want) in [
            (
                r#"{"rules": {"unused-exports": "error"}}"#,
                r#"{"rules": {"unused-export": "off"}}"#,
                "unused-export: error -> off",
            ),
            (
                r#"{"duplicates": {}, "rules": {"boundary-violation": "error"}}"#,
                r#"{"rules": {"boundary-violation": "error", "boundary-coverage": "off", "boundary-call-violation": "error"}}"#,
                "boundary-coverage: error -> off",
            ),
            (
                r#"{"rules": {"boundary-violation": "off"}}"#,
                r#"{"rules": {"boundary-violation": "off", "boundary-coverage": "off"}}"#,
                "boundary-coverage: error -> off",
            ),
            (
                r#"{"rules": {"boundary-violation": "off", "boundary-coverage": "error"}}"#,
                r#"{"rules": {"boundary-violation": "off", "boundary-coverage": "off", "boundary-call-violation": "error"}}"#,
                "boundary-coverage: error -> off",
            ),
            (
                r#"{"overrides": [{"files": ["a/**"], "rules": {"unused-exports": "error"}}]}"#,
                r#"{"overrides": [{"files": ["a/**"], "rules": {"unused-export": "warn"}}]}"#,
                "unused-export: error -> warn for a/**",
            ),
            (
                r#"{"rules": {"coverage-gap": "error"}}"#,
                r#"{"rules": {"untested-file": "off", "untested-export": "error"}}"#,
                "untested-file: error -> off",
            ),
        ] {
            assert_eq!(evidence(base, head), [(1, want.to_owned())], "{base}");
        }
    }

    #[test]
    fn a_boundary_split_reports_when_the_base_names_a_v4_boundary_rule() {
        let split = r#"{"boundary-violation": "off", "boundary-coverage": "off", "boundary-call-violation": "off"}"#;
        let only = r#"{"boundary-violation": "off"}"#;
        let part = r#"{"boundary-coverage": "error"}"#;
        let config = |rules: &str, files: &str, entry: &str| {
            format!(
                r#"{{"rules": {rules}, "overrides": [{{"files": ["b/**"], "rules": {part}}}, {{"files": ["{files}"], "rules": {entry}}}]}}"#
            )
        };
        let names = |base: &str, head: &str| -> Vec<String> {
            let mut names: Vec<String> =
                evidence(base, head).into_iter().map(|hit| hit.1).collect();
            names.sort();
            names
        };
        assert_eq!(
            names(&config(part, "a/**", only), &config(part, "a/**", split)),
            [
                "boundary-call-violation: error -> off for a/**",
                "boundary-coverage: error -> off for a/**"
            ]
        );
        let group = r#"{"boundaries": "error"}"#;
        let grouped = |entry: &str| {
            format!(
                r#"{{"rules": {group}, "overrides": [{{"files": ["a/**"], "rules": {entry}}}]}}"#
            )
        };
        assert_eq!(
            names(&grouped(only), &grouped(split)),
            [
                "boundary-call-violation: error -> off for a/**",
                "boundary-coverage: error -> off for a/**"
            ]
        );
        assert_eq!(
            names(&config(only, "a/**", "{}"), &config(split, "a/**", "{}")),
            [
                "boundary-call-violation: error -> off",
                "boundary-coverage: error -> off"
            ]
        );
    }

    #[test]
    fn a_weaker_group_gives_one_finding() {
        for (base, head, want) in [
            (
                r#"{"rules": {"security-sinks": "error"}}"#,
                r#"{"rules": {"security-sinks": "off"}}"#,
                (1, "security-sinks: error -> off"),
            ),
            (
                r#"{"rules": {"coverage-gaps": "error"}}"#,
                r#"{"rules": {"coverage-gaps": "off"}}"#,
                (1, "coverage-gaps: error -> off"),
            ),
            (
                r#"{"rules": {"coverage-gaps": "error"}}"#,
                r#"{"rules": {}}"#,
                (0, "coverage-gaps: error -> off"),
            ),
            (
                r#"{"rules": {}}"#,
                r#"{"rules": {"complexity": "off", "long-file": "warn"}}"#,
                (1, "complexity: warn -> off"),
            ),
        ] {
            assert_eq!(
                evidence(base, head),
                [(want.0, want.1.to_owned())],
                "{base}"
            );
        }
        assert_eq!(
            evidence(
                r#"{"rules": {"ssrf": "error"}}"#,
                r#"{"rules": {"ssrf": "off"}}"#
            ),
            [(1, "ssrf: error -> off".to_owned())]
        );
        let same = r#"{"rules": {"security-sinks": "error"}}"#;
        let split = r#"{"rules": {"security-sinks": "error", "hardcoded-secret": "off"}}"#;
        assert_eq!(evidence(same, split), []);
    }

    #[test]
    fn a_group_in_a_child_config_replaces_the_rule_of_its_parent() {
        let mut read = |path: &std::path::Path| {
            super::super::config_chain::ConfigRead::Content(
                if path.ends_with("base.json") {
                    r#"{"rules": {"ssrf": "error"}}"#
                } else {
                    r#"{"extends": "./base.json", "rules": {"security-sinks": "off"}}"#
                }
                .to_owned(),
            )
        };
        let chain = ConfigChain::resolve_file(std::path::Path::new("/r/.fallowrc.json"), &mut read)
            .expect("chain");
        assert!(matches!(
            rule_lookup(&chain, "ssrf", false),
            (
                Resolved::Known(Severity::Off, Some(_)),
                Some("security-sinks")
            )
        ));
    }

    #[test]
    fn a_v3_name_gives_the_base_severity_of_weakened_test() {
        let chain = ConfigChain::from_text(
            std::path::Path::new("/r/.fallowrc.json"),
            r#"{"rules": {"weakened-tests": "off"}}"#,
        )
        .expect("chain");
        assert_eq!(weakened_tests_severity(&chain), Some(Severity::Off));
    }

    #[test]
    fn a_config_that_does_not_parse_gives_no_hit() {
        assert!(evidence(r#"{"rules": {}}"#, "{ not json").is_empty());
    }

    #[test]
    fn deleting_or_narrowing_a_stricter_override_reports() {
        let base = r#"{"rules": {"unused-export": "warn"}, "overrides": [{"files": ["src/core/**"], "rules": {"unused-export": "error"}}]}"#;
        assert_eq!(
            evidence(base, r#"{"rules": {"unused-export": "warn"}}"#),
            vec![(0, "unused-export: error -> warn for src/core/**".to_owned())]
        );
        assert_eq!(
            evidence(
                base,
                r#"{"rules": {"unused-export": "warn"}, "overrides": [{"files": ["src/core/auth/**"], "rules": {"unused-export": "error"}}]}"#
            ),
            vec![(0, "unused-export: error -> warn for src/core/**".to_owned())]
        );
        assert!(
            evidence(
                base,
                r#"{"rules": {"unused-export": "warn"}, "overrides": [{"files": ["src/**"], "rules": {"unused-export": "error"}}]}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn a_weaker_sub_override_under_a_broader_base_override_reports() {
        let base = r#"{"rules": {"unused-export": "warn"}, "overrides": [{"files": ["src/**"], "rules": {"unused-export": "error"}}]}"#;
        let head = r#"{"rules": {"unused-export": "warn"}, "overrides": [{"files": ["src/**"], "rules": {"unused-export": "error"}}, {"files": ["src/legacy/**"], "rules": {"unused-export": "off"}}]}"#;
        assert_eq!(
            evidence(base, head),
            vec![(
                1,
                "unused-export: error -> off for src/legacy/**".to_owned()
            )]
        );
    }

    #[test]
    fn unchanged_shadowed_or_merged_overrides_do_not_report() {
        let multi = r#"{"rules": {"unused-export": "warn"}, "overrides": [{"files": ["src/**", "packages/**"], "rules": {"unused-export": "error"}}, {"files": ["packages/**"], "rules": {"unused-export": "warn"}}]}"#;
        assert!(evidence(multi, multi).is_empty());

        let shadowed = r#"{"rules": {"unused-export": "warn"}, "overrides": [{"files": ["src/gen/**"], "rules": {"unused-export": "off"}}, {"files": ["src/**"], "rules": {"unused-export": "error"}}]}"#;
        assert!(evidence(shadowed, shadowed).is_empty());

        let split = r#"{"rules": {"unused-export": "error"}, "overrides": [{"files": ["a/**"], "rules": {"unused-export": "off"}}, {"files": ["b/**"], "rules": {"unused-export": "off"}}]}"#;
        let merged = r#"{"rules": {"unused-export": "error"}, "overrides": [{"files": ["a/**", "b/**"], "rules": {"unused-export": "off"}}]}"#;
        assert!(evidence(split, merged).is_empty());
    }
}
