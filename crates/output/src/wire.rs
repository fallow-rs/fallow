//! The public JSON boundary. Live renderers use the same analysis model as
//! saved reports. Apply the projection after attribution and path rewriting.

use std::collections::BTreeMap;
use std::collections::hash_map::Entry;
use std::hash::BuildHasher;

use crate::exit_code::EXIT_OK;
use fallow_types::finding_meta::result_finding_metas;
use fallow_types::identity::fnv1a64_parts;
use fallow_types::rules::Rule;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub use fallow_report_protocol::REPORT_PROTOCOL_VERSION;

// Separate schema names let each envelope evolve independently.
macro_rules! report_version {
    ($name:ident) => {
        #[doc = "Integer schema version of this report."]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        #[serde(try_from = "u32", into = "u32")]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        pub enum $name {
            /// The first schema of the unified report protocol.
            V1,
        }
        impl From<$name> for u32 {
            fn from(version: $name) -> Self {
                match version {
                    $name::V1 => 1,
                }
            }
        }
        impl TryFrom<u32> for $name {
            type Error = &'static str;

            fn try_from(value: u32) -> Result<Self, Self::Error> {
                match value {
                    1 => Ok(Self::V1),
                    _ => Err("unsupported schema version"),
                }
            }
        }
    };
}
pub(crate) use report_version;

type Object = Map<String, Value>;
pub(crate) type Counts = BTreeMap<String, usize>;

/// A source anchor. A project-wide finding can name the project root.
#[derive(Serialize, Deserialize)]
struct Location {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    col: Option<u64>,
}

/// The rule identifies the type of the details object. Audit classification
/// stays in details, separate from optional change attribution.
#[derive(Serialize, Deserialize)]
struct ReportRow {
    rule: String,
    finding_id: String,
    severity: String,
    location: Location,
    actions: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attribution: Option<Object>,
    details: Object,
}

pub(crate) const SITE_ARRAY_KEYS: &[&str] = &[
    "instances",
    "locations",
    "edges",
    "import_sites",
    "declarations",
    "imported_from",
    "used_in",
    "hops",
];

pub(crate) const PATH_KEYS: &[&str] = &[
    "path",
    "file",
    "package_json",
    "package_json_path",
    "source",
    "from",
    "manifest",
    "from_path",
];

pub(crate) const NAME_KEYS: &[&str] = &[
    "name",
    "symbol",
    "value",
    "export_name",
    "dependency",
    "prop",
    "prop_name",
];

fn anchor(row: &Value) -> Location {
    let site = SITE_ARRAY_KEYS
        .iter()
        .find_map(|key| row.get(*key)?.get(0))
        .or_else(|| row.get("chain")?.get("hops")?.get(0))
        .unwrap_or(row);
    let path = PATH_KEYS
        .iter()
        .find_map(|key| {
            site.get(*key)
                .and_then(Value::as_str)
                .or_else(|| row.get(*key).and_then(Value::as_str))
        })
        .or_else(|| row.get("files")?.get(0)?.as_str())
        .or_else(|| site.as_str())
        .unwrap_or(".");
    Location {
        path: path.to_owned(),
        line: site
            .get("line")
            .and_then(Value::as_u64)
            .or_else(|| site.get("start_line").and_then(Value::as_u64)),
        col: site
            .get("col")
            .and_then(Value::as_u64)
            .or_else(|| site.get("start_col").and_then(Value::as_u64)),
    }
}

fn format_u64_stack(mut value: u64, buf: &mut [u8; 20]) -> &str {
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    std::str::from_utf8(&buf[pos..]).unwrap_or("0")
}

pub(crate) fn resolve_wire_severity<'a>(
    kind: &str,
    rule: &str,
    effective_severity: Option<&'a str>,
    severity: Option<&'a str>,
) -> &'a str {
    [effective_severity, severity]
        .into_iter()
        .flatten()
        .find(|level| !is_check(kind) || matches!(*level, "error" | "warn"))
        .unwrap_or_else(|| {
            if is_check(kind)
                && Rule::from_code(rule).is_some_and(|rule| {
                    fallow_config::default_severity_for_kind(rule) == fallow_config::Severity::Error
                })
            {
                "error"
            } else {
                "warn"
            }
        })
}

#[derive(Clone, Copy)]
pub(crate) enum ExplicitFindingId<'a> {
    Absent,
    Blank,
    Present(&'a str),
}

#[expect(
    clippy::too_many_arguments,
    reason = "single source of truth for wire finding_id computation across Value and streaming paths"
)]
pub(crate) fn write_wire_finding_id(
    out: &mut String,
    rule: &str,
    path: &str,
    name: &str,
    line: Option<u64>,
    col: Option<u64>,
    explicit_id: ExplicitFindingId<'_>,
    fingerprint: Option<&str>,
    problem: Option<&str>,
    token: Option<&str>,
) {
    out.clear();
    match explicit_id {
        ExplicitFindingId::Present(id) if !id.is_empty() => {
            out.push_str(id);
            return;
        }
        ExplicitFindingId::Present(_) | ExplicitFindingId::Blank => {}
        ExplicitFindingId::Absent => {
            if let Some(fp) = fingerprint.filter(|s| !s.is_empty()) {
                out.push_str(fp);
                return;
            }
        }
    }
    let marker;
    let effective_name = if matches!(
        rule,
        "invalid-suppression-marker" | "invalid-threshold-override"
    ) {
        marker = format!(
            "{}:{}",
            problem.unwrap_or_default(),
            token.unwrap_or_default()
        );
        marker.as_str()
    } else {
        name
    };
    let mut line_buf = [0_u8; 20];
    let mut col_buf = [0_u8; 20];
    let line_str = format_u64_stack(line.unwrap_or_default(), &mut line_buf);
    let col_str = format_u64_stack(col.unwrap_or_default(), &mut col_buf);
    let hash = fnv1a64_parts(&[rule, path, effective_name, line_str, col_str]);
    out.push_str("f1:");
    out.push_str(rule);
    out.push(':');
    out.push_str(&hash);
}

fn finding(kind: &str, rule: &str, row: Value) -> Value {
    let location = anchor(&row);
    let Value::Object(mut details) = row else {
        return row;
    };
    let severity = resolve_wire_severity(
        kind,
        rule,
        details.get("effective_severity").and_then(Value::as_str),
        details.get("severity").and_then(Value::as_str),
    )
    .to_owned();
    let actions = match details.shift_remove("actions") {
        Some(Value::Array(actions)) => actions,
        _ => Vec::new(),
    };
    let explicit_id = details.shift_remove("finding_id");
    let explicit_id_state = match explicit_id.as_ref() {
        None => ExplicitFindingId::Absent,
        Some(value) => match value.as_str() {
            Some(id) if !id.is_empty() => ExplicitFindingId::Present(id),
            _ => ExplicitFindingId::Blank,
        },
    };
    let name = NAME_KEYS
        .iter()
        .find_map(|key| details.get(*key)?.as_str())
        .unwrap_or_default();
    let mut finding_id = String::new();
    write_wire_finding_id(
        &mut finding_id,
        rule,
        &location.path,
        name,
        location.line,
        location.col,
        explicit_id_state,
        details.get("fingerprint").and_then(Value::as_str),
        details.get("problem").and_then(Value::as_str),
        details.get("token").and_then(Value::as_str),
    );
    let mut loc_map = Object::with_capacity(3);
    loc_map.insert("path".into(), Value::String(location.path));
    if let Some(line) = location.line {
        loc_map.insert("line".into(), Value::from(line));
    }
    if let Some(col) = location.col {
        loc_map.insert("col".into(), Value::from(col));
    }
    let mut out = Object::with_capacity(6);
    out.insert("rule".into(), Value::String(rule.to_owned()));
    out.insert("finding_id".into(), Value::String(finding_id));
    out.insert("severity".into(), Value::String(severity));
    out.insert("location".into(), Value::Object(loc_map));
    out.insert("actions".into(), Value::Array(actions));
    out.insert("details".into(), Value::Object(details));
    Value::Object(out)
}

/// Resolve a security candidate to a registered category.
#[must_use]
pub fn security_rule(row: &Value) -> Option<Rule> {
    if row["category"].is_null() && row["kind"] == "client-server-leak" {
        return Some(Rule::ClientServerLeak);
    }
    Rule::from_code(row["category"].as_str()?).filter(|rule| {
        rule.descriptor().surface() == Some(fallow_types::rules::RuleSurface::Security)
    })
}

/// Map a health complexity `exceeded` discriminator to its report rule code.
pub(crate) fn complexity_rule_code(exceeded: &str) -> Option<&'static str> {
    match exceeded {
        "cyclomatic" | "both" => Some("high-cyclomatic-complexity"),
        "cognitive" => Some("high-cognitive-complexity"),
        "crap" | "cyclomatic_crap" | "cognitive_crap" | "all" => Some("high-crap-score"),
        "file_lines" => Some("long-file"),
        _ => None,
    }
}

/// Validate a styling finding `code` as a registered CSS rule code.
pub(crate) fn styling_rule_code(code: &str) -> Option<&str> {
    (code.starts_with("css-") && Rule::from_code(code).is_some()).then_some(code)
}

/// The discriminator of a typed finding in the render model.
fn report_code<'a>(key: &str, code: &'a str, row: &'a Value) -> Option<&'a str> {
    match key {
        "security_findings" => security_rule(row).map(|rule| rule.descriptor().code),
        "styling_findings" => row["code"].as_str().and_then(styling_rule_code),
        "stale_suppressions" if row["missing_reason"] == true => Some("missing-suppression-reason"),
        "findings" => row["exceeded"].as_str().and_then(complexity_rule_code),
        _ => Some(code),
    }
}

/// Project one raw finding JSON object into its wire `ReportRow` and tally its rule count.
/// Shared by both the `Value` path and the streaming wire writer so every rule has one implementation.
pub(crate) fn project_finding(
    kind: &str,
    key: &str,
    default: &str,
    row: Value,
    counts: &mut Counts,
) -> Value {
    let rule = report_code(key, default, &row)
        .unwrap_or(default)
        .to_owned();
    *counts.entry(rule.clone()).or_default() += 1;
    finding(kind, &rule, row)
}

const COVERAGE: &[(&str, &str)] = &[("files", "untested-file"), ("exports", "untested-export")];

const HEALTH: &[(&str, &str)] = &[
    ("findings", "complexity"),
    ("threshold_findings", "invalid-threshold-override"),
    ("styling_findings", "styling"),
    ("prop_drilling_chains", "prop-drilling"),
];
const DUPLICATION: &[(&str, &str)] = &[
    ("clone_groups", "code-duplication"),
    ("range_marker_problems", "invalid-suppression-marker"),
    ("stale_suppressions", "stale-suppression"),
];
const SECURITY: &[(&str, &str)] = &[("security_findings", "security")];

fn is_check(kind: &str) -> bool {
    matches!(
        kind,
        "dead-code" | "architecture" | "dead-code-grouped" | "architecture-grouped"
    )
}

fn families(kind: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let extra = match kind {
        "health" => HEALTH,
        "duplication" => DUPLICATION,
        "security" => SECURITY,
        _ => &[],
    };
    let check = is_check(kind);
    result_finding_metas()
        .filter(move |_| check)
        .map(|meta| (meta.result_key, meta.code))
        .chain(extra.iter().copied())
}

fn rename(map: &mut Object, from: &str, to: &str) {
    if let Some(value) = map.shift_remove(from) {
        map.insert(to.to_owned(), value);
    }
}

fn move_abstention(body: &mut Object) {
    if let Some(value) = body.shift_remove("unused_load_data_keys_global_abstain") {
        body.entry("_meta").or_insert_with(|| json!({}))["unused_load_data_keys_global_abstain"] =
            value;
    }
}

fn project_rows(body: &mut Object, kind: &str, counts: &mut Counts) {
    let mut findings = Vec::new();
    for (key, default) in families(kind) {
        if let Some(Value::Array(rows)) = body.shift_remove(key) {
            for row in rows {
                findings.push(project_finding(kind, key, default, row, counts));
            }
        }
    }
    if kind == "health"
        && let Some(gaps) = body.get_mut("coverage_gaps").and_then(Value::as_object_mut)
    {
        for &(key, rule) in COVERAGE {
            if let Some(Value::Array(rows)) = gaps.shift_remove(key) {
                for row in rows {
                    findings.push(project_finding(kind, key, rule, row, counts));
                }
            }
        }
    }
    move_abstention(body);
    body.insert("findings".into(), Value::Array(findings));
}

fn write_counts(body: &mut Object, counts: &Counts) {
    let summary = body.entry("summary").or_insert_with(|| json!({}));
    summary["by_rule"] = json!(counts);
    summary["total_findings"] = json!(counts.values().sum::<usize>());
}

/// Keep only the counts of the rules that the command `kind` owns. A count of
/// zero for the rule of another command reads as a check that found nothing.
pub(crate) fn retain_owned_counts(summary: &mut Object, kind: &str) {
    let architecture = match kind {
        "dead-code" => false,
        "architecture" => true,
        _ => return,
    };
    summary.retain(|key, _| {
        matches!(key.as_str(), "total_findings" | "by_rule")
            || crate::ARCHITECTURE_RESULT_KEYS.contains(&key.as_str()) == architecture
    });
}

pub(crate) fn project_groups(groups: &mut [Value], kind: &str) {
    for group in groups.iter_mut().filter_map(Value::as_object_mut) {
        let mut local = Counts::new();
        project_rows(group, kind, &mut local);
    }
}

fn project_section(body: &mut Object, kind: &str) -> Counts {
    let mut counts = Counts::new();
    let grouped = kind.ends_with("-grouped");
    if grouped {
        move_abstention(body);
    } else {
        project_rows(body, kind, &mut counts);
    }
    if let Some(Value::Array(groups)) = body.get_mut("groups") {
        for group in groups.iter_mut().filter_map(Value::as_object_mut) {
            let mut local = Counts::new();
            project_rows(group, kind, &mut local);
            if grouped {
                for (rule, n) in local {
                    *counts.entry(rule).or_default() += n;
                }
            }
        }
    }
    if kind == "health"
        && let Some(summary) = body.get_mut("summary").and_then(Value::as_object_mut)
        && let Some(value) = summary.shift_remove("baseline_staleness")
    {
        body.insert("baseline_staleness".into(), value);
    }
    if let Some(summary) = body.get_mut("summary").and_then(Value::as_object_mut) {
        retain_owned_counts(summary, kind);
    }
    write_counts(body, &counts);
    counts
}

/// Canonical section-key order for hoisted `baseline_staleness` entries.
pub(crate) const BASELINE_STALENESS_SECTION_ORDER: &[&str] =
    &["dead_code", "architecture", "duplication", "health"];

const SECTIONS: &[(&str, &str)] = &[
    ("dead_code", "dead-code"),
    ("architecture", "architecture"),
    ("duplication", "duplication"),
    ("health", "health"),
];

/// The reports that a combined run writes from the shared dead-code analysis.
///
/// `skipped` names each report that the run leaves out. A section with zero
/// counts for such a report reads as a check that found nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SharedReports {
    /// `dead_code` and `architecture`.
    Both,
    /// Only `dead_code`.
    DeadCode,
    /// Only `architecture`. This section also holds the data of the analysis,
    /// such as the baseline match and the regression result.
    Architecture,
}

impl SharedReports {
    pub(crate) fn from_skipped(skipped: &[crate::SkippedAnalysis]) -> Self {
        let has = |name| skipped.iter().any(|entry| entry.analysis == name);
        Self::new(
            has(crate::SkippedAnalysisName::DeadCode),
            has(crate::SkippedAnalysisName::Architecture),
        )
    }

    fn from_report(root: &Object) -> Self {
        let has = |name: &str| {
            root.get("skipped")
                .and_then(Value::as_array)
                .is_some_and(|rows| rows.iter().any(|row| row["analysis"] == name))
        };
        Self::new(has("dead-code"), has("architecture"))
    }

    const fn new(skips_dead_code: bool, skips_architecture: bool) -> Self {
        match (skips_dead_code, skips_architecture) {
            (true, false) => Self::Architecture,
            (false, true) => Self::DeadCode,
            _ => Self::Both,
        }
    }
}

/// The `_meta` block of the `architecture` section. It takes the rules of the
/// report out of the block of the shared analysis.
pub(crate) fn take_architecture_meta(shared: &mut Value) -> Option<Value> {
    let rules = shared.get_mut("rules").and_then(Value::as_object_mut)?;
    let mut architecture = crate::architecture_meta();
    architecture
        .rules
        .retain(|rule, _| rules.shift_remove(rule).is_some());
    Some(json!(architecture))
}

/// Move the `_meta` block of the shared analysis to the `architecture` key,
/// with the documentation of that report.
pub(crate) fn move_architecture_meta(meta: &mut Object) {
    let Some(mut shared) = meta.shift_remove("dead_code") else {
        return;
    };
    if shared.get("docs").is_some() {
        let mut architecture = take_architecture_meta(&mut shared).unwrap_or_else(|| {
            let mut empty = crate::architecture_meta();
            empty.rules.clear();
            json!(empty)
        });
        if let Some(type_aware) = shared.get("type_aware") {
            architecture["type_aware"] = type_aware.clone();
        }
        shared = architecture;
    }
    meta.insert("architecture".into(), shared);
}

// A combined run selects both families in one analysis. Keep the aggregate
// gate and baseline on that run, and separate its rows for consumers.
fn split_architecture(root: &mut Object) {
    if root.contains_key("architecture") {
        return;
    }
    match SharedReports::from_report(root) {
        SharedReports::Both => {}
        SharedReports::DeadCode => return,
        SharedReports::Architecture => {
            rename(root, "dead_code", "architecture");
            if let Some(meta) = root.get_mut("_meta").and_then(Value::as_object_mut) {
                move_architecture_meta(meta);
            }
            return;
        }
    }
    let Some(check) = root.get_mut("dead_code").and_then(Value::as_object_mut) else {
        return;
    };
    let mut section = Object::new();
    let mut summary = Object::new();
    let mut total = 0;
    for &key in crate::ARCHITECTURE_RESULT_KEYS {
        if let Some(rows) = check.shift_remove(key) {
            total += rows.as_array().map_or(0, Vec::len);
            section.insert(key.into(), rows);
        }
        if let Some(count) = check
            .get_mut("summary")
            .and_then(|s| s.as_object_mut())
            .and_then(|s| s.shift_remove(key))
        {
            summary.insert(key.into(), count);
        }
    }
    if let Some(count) = check.get_mut("total_findings") {
        *count = json!(
            count
                .as_u64()
                .unwrap_or_default()
                .saturating_sub(total as u64)
        );
        section.insert("total_findings".into(), json!(total));
        summary.insert("total_findings".into(), json!(total));
        let remaining = count.clone();
        if let Some(summary) = check.get_mut("summary") {
            summary["total_findings"] = remaining;
        }
    }
    section.insert("summary".into(), Value::Object(summary));
    if let Some(meta) = root.get_mut("_meta").and_then(Value::as_object_mut)
        && let Some(architecture) = meta.get_mut("dead_code").and_then(take_architecture_meta)
    {
        meta.insert("architecture".into(), architecture);
    }
    root.insert("architecture".into(), Value::Object(section));
}

/// The hashes of the entries in a list of diagnostics, with the position of
/// the first entry of each hash. A project can have thousands of entries, so
/// a scan of the list for each new entry is too slow.
struct DiagnosticIndex(FxHashMap<u64, usize>);

impl DiagnosticIndex {
    fn new(all: &[Value]) -> Self {
        let mut index = FxHashMap::default();
        for (position, entry) in all.iter().enumerate() {
            index
                .entry(FxBuildHasher.hash_one(entry))
                .or_insert(position);
        }
        Self(index)
    }

    /// Add each entry that the list does not have, in order.
    fn extend(&mut self, all: &mut Vec<Value>, entries: Vec<Value>) {
        for entry in entries {
            match self.0.entry(FxBuildHasher.hash_one(&entry)) {
                Entry::Vacant(slot) => {
                    slot.insert(all.len());
                }
                // Two different entries can have the same hash.
                Entry::Occupied(slot) if all[*slot.get()] == entry || all.contains(&entry) => {
                    continue;
                }
                Entry::Occupied(_) => {}
            }
            all.push(entry);
        }
    }
}

/// Drop each prop-drilling chain of `health` that `dead_code` also reports.
/// Both sections read the same analysis, and `dead_code` owns the gate. A chain
/// that only `health` reports stays.
fn drop_shared_prop_drilling(root: &mut Object) {
    let Some(shared) = root
        .get("dead_code")
        .and_then(|check| check.get("prop_drilling_chains"))
        .and_then(Value::as_array)
        .filter(|rows| !rows.is_empty())
    else {
        return;
    };
    let ids: FxHashSet<String> = shared
        .iter()
        .filter_map(|row| row["finding_id"].as_str().map(str::to_owned))
        .collect();
    if let Some(rows) = root
        .get_mut("health")
        .and_then(|health| health.get_mut("prop_drilling_chains"))
        .and_then(Value::as_array_mut)
    {
        rows.retain(|row| {
            row["finding_id"]
                .as_str()
                .is_none_or(|id| !ids.contains(id))
        });
    }
}

fn project_sections(root: &mut Object) {
    rename(root, "check", "dead_code");
    rename(root, "complexity", "health");
    if let Some(meta) = root.get_mut("_meta").and_then(Value::as_object_mut) {
        rename(meta, "check", "dead_code");
    }
    split_architecture(root);
    drop_shared_prop_drilling(root);
    let mut totals = Counts::new();
    let mut seen = None;
    for &(key, kind) in SECTIONS {
        let Some(section) = root.get_mut(key).and_then(Value::as_object_mut) else {
            continue;
        };
        section.shift_insert(0, "schema_version".into(), json!(1));
        for (rule, count) in project_section(section, kind) {
            *totals.entry(rule).or_default() += count;
        }
        let baseline = section.shift_remove("baseline_staleness");
        let diagnostics = section.shift_remove("workspace_diagnostics");
        if let Some(value) = baseline {
            root.entry("baseline_staleness")
                .or_insert_with(|| json!({}))[key] = value;
        }
        if let Some(Value::Array(entries)) = diagnostics
            && let Value::Array(all) = root
                .entry("workspace_diagnostics")
                .or_insert_with(|| json!([]))
        {
            seen.get_or_insert_with(|| DiagnosticIndex::new(all))
                .extend(all, entries);
        }
    }
    write_counts(root, &totals);
}

pub(crate) fn report_exit_code(root: &Object) -> u8 {
    let Some(gates) = root.get("gate_outcomes") else {
        return EXIT_OK;
    };
    crate::GateName::ALL
        .into_iter()
        .filter(|name| {
            let gate = &gates[name.as_str()];
            gate["enforced"] == true && gate["status"] == "fail"
        })
        .map(crate::GateName::failure_code)
        .max()
        .unwrap_or(EXIT_OK)
}

/// Convert a complete render model into a Fallow JSON report.
#[must_use]
pub fn into_report(mut value: Value) -> Value {
    let Some(root) = value.as_object_mut() else {
        return value;
    };
    if !root.contains_key("exit_code") {
        let code = report_exit_code(root);
        root.insert("exit_code".into(), json!(code));
    }
    if root.contains_key("protocol_version") {
        return value;
    }
    let offset = usize::from(root.contains_key("kind"));
    root.shift_insert(
        offset,
        "protocol_version".into(),
        json!(REPORT_PROTOCOL_VERSION),
    );
    let kind = root
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    root.shift_insert(
        offset + 1,
        "schema_version".into(),
        json!(envelope_version(&kind)),
    );
    match kind.as_str() {
        "combined" | "audit" | "audit-brief" => project_sections(root),
        "security" if !root.contains_key("security_findings") => {}
        "dead-code"
        | "architecture"
        | "dead-code-grouped"
        | "architecture-grouped"
        | "health"
        | "duplication"
        | "security" => {
            project_section(root, &kind);
        }
        // Fix plans contain edits. No rule finding is part of the plan.
        "fix" => write_counts(root, &Counts::new()),
        _ => {}
    }
    let meta = root.get("_meta");
    let semantic = meta
        .and_then(|m| {
            [
                "/type_aware",
                "/dead_code/type_aware",
                "/architecture/type_aware",
                "/health/type_aware",
            ]
            .into_iter()
            .find_map(|p| m.pointer(p))
        })
        .or_else(|| {
            root.get("evidence")?
                .pointer("/dead_code/data/_meta/type_aware")
        })
        .filter(|v| v.is_object());
    let version = semantic.and_then(|s| {
        s.get("backend_version")
            .or_else(|| s.get("sidecar_version"))
    });
    let status = json!({"enabled":semantic.is_some(),"version":version});
    root.entry("type_aware").or_insert(status);
    value
}

/// Fields of a counts-only report. Keep the decision and the scope of the
/// analysis. A new detail table must opt in before a summary can expose it.
pub const SUMMARY_FIELDS: &[&str] = &[
    "kind",
    "protocol_version",
    "schema_version",
    "version",
    "elapsed_ms",
    "type_aware",
    "exit_code",
    "gate_outcomes",
    "request_outcomes",
    "workspace_diagnostics",
    "command",
    "verdict",
    "changed_files_count",
    "attribution",
    "base_snapshot_skipped",
    "skipped",
    "entry_points",
    "production",
    "cascade_hidden",
    "misplaced_dependencies_hidden",
    "baseline_deltas",
    "regression",
    "large_functions_omitted",
    "base_ref",
    "head_sha",
    "grouped_by",
    "group_filter",
    "groups",
    "key",
    "owners",
    "files_analyzed",
    "functions_above_threshold",
    "severity_critical_count",
    "severity_high_count",
    "severity_moderate_count",
    "hotspot_count",
    "coverage_source_consistency",
    "trend",
    "trend_status",
    "total_findings",
    "total_flags",
    "summary",
    "health_score",
    "health_trend",
    "vital_signs",
    "hotspot_summary",
    "coverage_gaps",
    "runtime_coverage",
    "retirement",
    "dead_code",
    "architecture",
    "duplication",
    "health",
    "diff_risk",
    "stats",
    "clone_groups_shown",
    "clone_groups_omitted",
    "clone_families_shown",
    "clone_families_omitted",
    "_meta",
];

/// Aggregate measurements available in a health summary.
pub const SUMMARY_VITAL_SIGNS: &[&str] = &[
    "dead_file_pct",
    "dead_export_pct",
    "avg_cyclomatic",
    "critical_complexity_pct",
    "p90_cyclomatic",
    "cyclomatic_population",
    "duplication_pct",
    "hotspot_count",
    "hotspot_top_pct_count",
    "maintainability_avg",
    "maintainability_low_pct",
    "unused_dep_count",
    "unused_deps_per_k_files",
    "circular_dep_count",
    "circular_deps_per_k_files",
    "counts",
    "unit_size_profile",
    "functions_over_60_loc_per_k",
    "unit_interfacing_profile",
    "p95_fan_in",
    "coupling_high_pct",
    "prop_drilling_chain_count",
    "prop_drilling_max_depth",
    "p95_render_fan_in",
    "render_fan_in_high_pct",
    "max_render_fan_in",
    "total_loc",
];

/// Reduce a finished wire report after the gates and counts have been computed.
/// Security has its own typed summary with severity and reachability counts.
pub fn retain_summary(report: &mut Value) {
    if report.get("error").is_some()
        || !matches!(
            report["kind"].as_str(),
            Some(
                "combined"
                    | "dead-code"
                    | "architecture"
                    | "dead-code-grouped"
                    | "architecture-grouped"
                    | "duplication"
                    | "health"
                    | "feature-flags"
                    | "audit"
                    | "audit-brief"
            )
        )
    {
        return;
    }
    retain_counts(report);
}

fn retain_counts(report: &mut Value) {
    let Some(fields) = report.as_object_mut() else {
        return;
    };
    fields.retain(|name, _| SUMMARY_FIELDS.contains(&name.as_str()));
    for (name, section) in fields.iter_mut() {
        match name.as_str() {
            "dead_code" | "architecture" | "duplication" | "health" => retain_counts(section),
            "groups" => {
                if let Some(groups) = section.as_array_mut() {
                    for group in groups {
                        retain_counts(group);
                    }
                }
            }
            "coverage_gaps" | "runtime_coverage" | "retirement" => {
                if let Some(block) = section.as_object_mut() {
                    block.retain(|key, _| key == "summary");
                }
            }
            "vital_signs" => {
                if let Some(metrics) = section.as_object_mut() {
                    metrics.retain(|key, _| SUMMARY_VITAL_SIGNS.contains(&key.as_str()));
                }
            }
            "diff_risk" => retain_diff_risk_count(section),
            _ => {}
        }
    }
    if let Some(meta) = fields.get_mut("_meta").and_then(Value::as_object_mut) {
        meta.retain(|key, _| key == "telemetry");
        if meta.is_empty() {
            fields.remove("_meta");
        }
    }
}

fn retain_diff_risk_count(section: &mut Value) {
    let Some(risk) = section.as_object_mut() else {
        return;
    };
    if let Some(rows) = risk.get("findings").and_then(Value::as_array) {
        risk.insert("total_findings".into(), json!(rows.len()));
    }
    risk.retain(|key, _| key == "total_findings");
}

/// The current schema version of a report envelope. Version 1 is the first
/// version of protocol 1.
fn envelope_version(kind: &str) -> u32 {
    match kind {
        "audit-brief" | "review-walkthrough-guide" | "review-walkthrough-validation" => {
            crate::REVIEW_BRIEF_SCHEMA_VERSION
        }
        _ => 1,
    }
}

/// The last schema versions that used the render model directly.
#[must_use]
pub fn render_version(kind: &str) -> u32 {
    match kind {
        "dead-code" | "dead-code-grouped" => 13,
        "architecture" | "architecture-grouped" => 4,
        "duplication" => 10,
        "health" => 14,
        "combined" => 16,
        "audit" => 15,
        "security" => 8,
        _ => envelope_version(kind),
    }
}

fn prepare_render_arrays(body: &mut Object, kind: &str) -> Result<(), String> {
    for (key, _) in families(kind) {
        if body.contains_key(key) {
            return Err(format!("unexpected legacy array {key}"));
        }
        body.insert(key.into(), json!([]));
    }
    if kind == "health"
        && let Some(gaps) = body.get_mut("coverage_gaps").and_then(Value::as_object_mut)
    {
        for &(key, _) in COVERAGE {
            if gaps.insert(key.to_owned(), json!([])).is_some() {
                return Err(format!("unexpected legacy coverage array {key}"));
            }
        }
    }
    Ok(())
}

fn restore_rows(body: &mut Object, kind: &str) -> Result<Counts, String> {
    let Some(Value::Array(rows)) = body.shift_remove("findings") else {
        return Err(format!("saved {kind} report requires a findings array"));
    };
    let mut counts = Counts::new();
    prepare_render_arrays(body, kind)?;
    for value in rows {
        let ReportRow {
            rule,
            finding_id,
            severity,
            location,
            actions,
            mut details,
            ..
        } = serde_json::from_value(value).map_err(|e| format!("invalid {kind} finding: {e}"))?;
        if finding_id.is_empty() || severity.is_empty() || location.path.is_empty() {
            return Err(format!("incomplete finding for {rule}"));
        }
        if kind == "health"
            && let Some(&(key, _)) = COVERAGE.iter().find(|(_, code)| *code == rule)
        {
            let gaps = body
                .get_mut("coverage_gaps")
                .and_then(Value::as_object_mut)
                .ok_or("coverage finding requires coverage_gaps summary")?;
            details.insert("actions".into(), Value::Array(actions));
            gaps.entry(key)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or("invalid coverage rows")?
                .push(Value::Object(details));
            *counts.entry(rule).or_default() += 1;
            continue;
        }
        let row = Value::Object(details);
        let Some((key, _)) =
            families(kind).find(|(key, code)| report_code(key, code, &row) == Some(rule.as_str()))
        else {
            let field = match kind {
                "security" => "category",
                "health" if row.get("code").is_some() => "code",
                "health" => "exceeded",
                _ => "rule",
            };
            let value = if field == "rule" {
                json!(rule)
            } else {
                row[field].clone()
            };
            return Err(format!(
                "unsupported {kind} rule {rule} with `{field}` value {value}. Use the Fallow version that wrote the report."
            ));
        };
        let Value::Object(fields) = row else {
            return Err("invalid finding details".into());
        };
        details = fields;
        // The analysis sets the id of a prop-drilling chain, also in a health
        // report. The other ids of these two reports come from the row.
        if !matches!(kind, "duplication" | "health") || key == "prop_drilling_chains" {
            details.insert("finding_id".into(), Value::String(finding_id));
        }
        details.insert("actions".into(), Value::Array(actions));
        if let Some(Value::Array(items)) = body.get_mut(key) {
            items.push(Value::Object(details));
        }
        *counts.entry(rule).or_default() += 1;
    }
    Ok(counts)
}

fn restore_abstention(body: &mut Object) {
    if let Some(meta) = body.get_mut("_meta").and_then(Value::as_object_mut)
        && let Some(flag) = meta.remove("unused_load_data_keys_global_abstain")
    {
        body.insert("unused_load_data_keys_global_abstain".into(), flag);
    }
}

fn restore_section(body: &mut Object, kind: &str) -> Result<Counts, String> {
    if body.get("schema_version") != Some(&json!(1)) {
        return Err(format!(
            "unsupported {kind} schema version. Use the Fallow version that wrote the report."
        ));
    }
    let version = render_version(kind);
    body.insert(
        "schema_version".into(),
        if kind == "security" {
            json!(version.to_string())
        } else {
            json!(version)
        },
    );
    let grouped = kind.ends_with("-grouped");
    let mut counts = if grouped {
        Counts::new()
    } else {
        restore_rows(body, kind)?
    };
    if let Some(Value::Array(groups)) = body.get_mut("groups") {
        for group in groups {
            let group = group.as_object_mut().ok_or("invalid report group")?;
            let group_counts = restore_rows(group, kind)?;
            restore_abstention(group);
            if grouped {
                for (rule, n) in group_counts {
                    *counts.entry(rule).or_default() += n;
                }
            }
        }
    }
    restore_abstention(body);
    let total = body.get("total_findings").cloned();
    let summary = body
        .get_mut("summary")
        .and_then(Value::as_object_mut)
        .ok_or("missing summary")?;
    if summary
        .remove("total_findings")
        .is_some_and(|n| n != counts.values().sum::<usize>())
    {
        return Err("saved summary.total_findings does not match the report".into());
    }
    if let Some(total) = total {
        summary.insert("total_findings".into(), total);
    }
    if summary.remove("by_rule") != Some(json!(counts)) {
        return Err(format!(
            "saved {kind} summary.by_rule does not match the findings"
        ));
    }
    if kind == "health"
        && let Some(value) = body.remove("baseline_staleness")
    {
        body.entry("summary").or_insert_with(|| json!({}))["baseline_staleness"] = value;
    }
    Ok(counts)
}

fn restore_sections(root: &mut Object) -> Result<(), String> {
    let baselines = root.remove("baseline_staleness").unwrap_or_default();
    let mut totals = Counts::new();
    for &(key, kind) in SECTIONS {
        let Some(value) = root.get_mut(key).filter(|v| !v.is_null()) else {
            continue;
        };
        let section = value
            .as_object_mut()
            .ok_or_else(|| format!("invalid {key} section"))?;
        if let Some(baseline) = baselines.get(key) {
            section.insert("baseline_staleness".into(), baseline.clone());
        }
        for (rule, n) in restore_section(section, kind)? {
            *totals.entry(rule).or_default() += n;
        }
    }
    let summary = root
        .get_mut("summary")
        .and_then(Value::as_object_mut)
        .ok_or("missing summary")?;
    if summary
        .remove("total_findings")
        .is_some_and(|n| n != totals.values().sum::<usize>())
    {
        return Err("saved summary.total_findings does not match the report".into());
    }
    if summary.remove("by_rule") != Some(json!(totals)) {
        return Err("saved summary.by_rule does not match the sections".into());
    }
    if summary.is_empty() {
        root.remove("summary");
    }
    let reports = SharedReports::from_report(root);
    if let Some(Value::Object(architecture)) = root.remove("architecture") {
        if reports == SharedReports::Architecture
            && root.get("dead_code").is_none_or(Value::is_null)
        {
            return restore_shared_analysis(root, architecture);
        }
        let check = root
            .get_mut("dead_code")
            .and_then(Value::as_object_mut)
            .ok_or("architecture section without analysis")?;
        restore_architecture(check, architecture)?;
    }
    Ok(())
}

/// Use the `architecture` section as the shared analysis of the renderers. The
/// run left the `dead_code` section out, so a dead-code finding is an error.
fn restore_shared_analysis(root: &mut Object, mut architecture: Object) -> Result<(), String> {
    for meta in result_finding_metas() {
        if !crate::ARCHITECTURE_RESULT_KEYS.contains(&meta.result_key)
            && architecture
                .get(meta.result_key)
                .and_then(Value::as_array)
                .is_some_and(|rows| !rows.is_empty())
        {
            return Err(format!("unexpected architecture rule {}", meta.code));
        }
    }
    architecture.insert("schema_version".into(), json!(render_version("dead-code")));
    root.insert("dead_code".into(), Value::Object(architecture));
    if let Some(meta) = root.get_mut("_meta").and_then(Value::as_object_mut) {
        rename(meta, "architecture", "dead_code");
    }
    Ok(())
}

// Saved renderers validate the total of the shared analysis. Validate the
// architecture count first so errors in the two sections cannot cancel.
fn restore_architecture(check: &mut Object, mut architecture: Object) -> Result<(), String> {
    let mut actual = 0;
    for meta in result_finding_metas() {
        let key = meta.result_key;
        if !crate::ARCHITECTURE_RESULT_KEYS.contains(&key) {
            if architecture
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(|rows| !rows.is_empty())
            {
                return Err(format!("unexpected architecture rule {}", meta.code));
            }
            continue;
        }
        if check
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|rows| !rows.is_empty())
        {
            return Err(format!("unexpected dead-code rule {}", meta.code));
        }
        if let Some(Value::Array(rows)) = architecture.shift_remove(key) {
            actual += rows.len();
            check.insert(key.into(), Value::Array(rows));
        }
        if let Some(count) = architecture.get("summary").and_then(|s| s.get(key)) {
            check.entry("summary").or_insert_with(|| json!({}))[key] = count.clone();
        }
    }
    // Earlier v4 reports carry the aggregate total in dead_code.
    if let Some(total) = architecture.get("total_findings") {
        if total.as_u64() != Some(actual as u64) {
            return Err("saved architecture total_findings does not match the findings".into());
        }
        let combined = check
            .get("total_findings")
            .and_then(Value::as_u64)
            .and_then(|n| n.checked_add(actual as u64))
            .ok_or("invalid dead_code total_findings")?;
        check.insert("total_findings".into(), json!(combined));
        check.entry("summary").or_insert_with(|| json!({}))["total_findings"] = json!(combined);
    }
    Ok(())
}

fn has_report_rows(section: &Object) -> bool {
    section
        .get("summary")
        .is_some_and(|v| v.get("by_rule").is_some())
        || section
            .get("findings")
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                rows.iter()
                    .any(|row| row.get("rule").is_some() && row.get("details").is_some())
            })
}

/// Decode a saved candidate report for inspection or review.
///
/// # Errors
/// Reject malformed JSON, unsupported versions and other document kinds.
pub fn read_similar_code(bytes: &[u8]) -> Result<crate::SimilarCodeOutput, String> {
    let mut value: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("invalid similar-code candidate JSON: {error}"))?;
    if value.get("protocol_version").is_none() && value["schema_version"] == "1" {
        value["schema_version"] = Value::from(1);
    }
    read_report(&mut value)?;
    let object = value
        .as_object_mut()
        .ok_or("similar-code candidate document must be a JSON object")?;
    let kind = object
        .remove("kind")
        .ok_or("similar-code candidate document is missing kind")?;
    if kind != "similar-code" {
        return Err("candidate document kind must be `similar-code`".into());
    }
    crate::SimilarCodeOutput::deserialize(&value)
        .map_err(|error| format!("invalid similar-code candidate envelope: {error}"))
}

// Inspect report fields only. An arbitrary path, rule name or metadata
// key in the report can have the same spelling as a removed field.
fn read_finding_names(body: &mut Object, legacy: bool) -> Result<(), String> {
    let mut renames = Vec::new();
    for (key, value) in body.iter_mut() {
        let new = match (key.as_str(), value) {
            ("total_issues", _) => "total_findings",
            ("dead_code_issues", _) => "dead_code_findings",
            ("project_wide_issues", _) => "project_wide_findings",
            ("issue_kind", _) => "finding_kind",
            (
                "summary" | "dead_code" | "architecture" | "check" | "health" | "duplication"
                | "impact" | "surfacing" | "project" | "totals" | "blocked_counts" | "origin"
                | "details",
                Value::Object(section),
            ) => {
                read_finding_names(section, legacy)?;
                continue;
            }
            ("groups" | "stale_suppressions" | "containment" | "findings", Value::Array(rows)) => {
                for row in rows.iter_mut().filter_map(Value::as_object_mut) {
                    read_finding_names(row, legacy)?;
                }
                continue;
            }
            _ => continue,
        };
        if !legacy {
            return Err(format!("The report uses `{key}`. Use `{new}`."));
        }
        renames.push((key.clone(), new));
    }
    for (old, new) in renames {
        if let Some(value) = body.remove(&old)
            && body.insert(new.into(), value).is_some()
        {
            return Err(format!("The report uses `{old}`. Use `{new}`."));
        }
    }
    Ok(())
}

fn read_v3_report(root: &mut Object) -> Result<(), String> {
    if let Some(section) = root.remove("dupes")
        && root.insert("duplication".into(), section).is_some()
    {
        return Err("Conflicting dupes and duplication report sections".into());
    }
    if root.get("kind").and_then(Value::as_str) == Some("dupes") {
        root.insert("kind".into(), "duplication".into());
    }
    if root
        .get("type_aware")
        .is_some_and(|v| v.get("enabled").is_some())
        || has_report_rows(root)
        || SECTIONS.iter().any(|(key, _)| {
            root.get(*key)
                .and_then(Value::as_object)
                .is_some_and(has_report_rows)
        })
        || root
            .get("groups")
            .and_then(Value::as_array)
            .is_some_and(|groups| {
                groups
                    .iter()
                    .filter_map(Value::as_object)
                    .any(has_report_rows)
            })
    {
        return Err("missing report protocol_version".into());
    }
    Ok(())
}

/// Read a saved report into the model shared by the live renderers.
/// Only the v3 reader accepts the legacy duplication names.
///
/// # Errors
/// Reject unknown versions, incomplete findings and inconsistent counts.
pub fn read_report(value: &mut Value) -> Result<(), String> {
    let Some(root) = value.as_object_mut() else {
        return Ok(());
    };
    read_finding_names(root, !root.contains_key("protocol_version"))?;
    let Some(protocol) = root.remove("protocol_version") else {
        return read_v3_report(root);
    };
    if root.contains_key("dupes") || root.get("kind").and_then(Value::as_str) == Some("dupes") {
        return Err("The report uses `dupes`. Use `duplication`.".into());
    }
    let kind = root
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let is_known = root
        .get("schema_version")
        .and_then(Value::as_u64)
        .is_some_and(|version| (1..=u64::from(envelope_version(&kind))).contains(&version));
    if protocol != REPORT_PROTOCOL_VERSION || !is_known {
        return Err("unsupported report protocol or schema version. Use the Fallow version that wrote the report.".into());
    }
    if !root.contains_key("error") {
        root.remove("exit_code");
    }
    let semantic = root.remove("type_aware").ok_or("missing type_aware")?;
    if !semantic["enabled"].is_boolean()
        || !semantic
            .get("version")
            .is_some_and(|v| v.is_string() || v.is_null())
    {
        return Err("invalid type_aware status".into());
    }
    match kind.as_str() {
        "security" if !root.contains_key("findings") => {
            root.insert(
                "schema_version".into(),
                json!(render_version(&kind).to_string()),
            );
            crate::validate_saved_security_envelope(value)?;
        }
        "audit" | "audit-brief" | "combined" => {
            restore_sections(root)?;
            if kind == "combined" {
                rename(root, "dead_code", "check");
                if let Some(meta) = root.get_mut("_meta").and_then(Value::as_object_mut) {
                    rename(meta, "dead_code", "check");
                }
            } else {
                rename(root, "health", "complexity");
            }
            root.insert("schema_version".into(), json!(render_version(&kind)));
        }
        "dead-code"
        | "architecture"
        | "dead-code-grouped"
        | "architecture-grouped"
        | "duplication"
        | "health"
        | "security" => {
            restore_section(root, &kind)?;
        }
        _ => {}
    }
    Ok(())
}

/// Publish the view of a loaded duplication baseline at the root of a
/// `duplication` section, where the standalone `duplication` envelope carries the same
/// key. The section payload is the report alone, so the key is inserted into
/// the serialized value, as the CLI does.
///
/// # Errors
/// Returns an error if the baseline cannot serialize.
pub fn insert_baseline_staleness(
    section: &mut serde_json::Value,
    staleness: Option<&crate::BaselineStaleness>,
) -> Result<(), serde_json::Error> {
    let (Some(staleness), Some(object)) = (staleness, section.as_object_mut()) else {
        return Ok(());
    };
    object.insert(
        "baseline_staleness".into(),
        serde_json::to_value(staleness)?,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// The root list keeps its own entries, then takes each entry of the
    /// sections one time, in the order of the sections.
    #[test]
    fn section_diagnostics_move_to_the_root_one_time() {
        let entry = |path: &str| json!({ "path": path, "kind": "undeclared-workspace" });
        let report = super::into_report(json!({
            "kind": "combined",
            "workspace_diagnostics": [entry("a")],
            "dead_code": { "workspace_diagnostics": [entry("c"), entry("a"), entry("c")] },
            "health": { "workspace_diagnostics": [entry("b"), entry("c")] },
        }));

        assert_eq!(
            report["workspace_diagnostics"],
            json!([entry("a"), entry("c"), entry("b")])
        );
        for section in ["dead_code", "health"] {
            assert_eq!(report[section].get("workspace_diagnostics"), None);
        }
    }

    /// `0` and `0.0` have the same hash and are not equal. `0.0` and `-0.0`
    /// are equal.
    #[test]
    fn section_diagnostics_with_the_same_hash_stay_separate() {
        let report = super::into_report(json!({
            "kind": "combined",
            "workspace_diagnostics": [{ "n": 0 }],
            "dead_code": { "workspace_diagnostics": [{ "n": 0.0 }, { "n": -0.0 }] },
        }));

        assert_eq!(
            report["workspace_diagnostics"],
            json!([{ "n": 0 }, { "n": 0.0 }])
        );
    }
}
