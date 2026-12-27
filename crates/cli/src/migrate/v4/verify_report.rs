//! Read the findings of a v3.59 or a v4 JSON report into one set of keys.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use super::support;
use super::verify::FindingKey;

/// An analysis with its own section in a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Analysis {
    DeadCode,
    Architecture,
    Duplication,
    Health,
    Security,
    Flags,
}

/// The findings and the sections of one report.
pub(super) struct Report<'r> {
    pub kind: &'r str,
    pub sections: BTreeMap<Analysis, &'r Value>,
    /// Each finding under its key. Equal keys keep one row for each finding.
    pub findings: BTreeMap<FindingKey, Vec<&'r Value>>,
    /// Problems that v3 lists outside its findings and that v4 reports as findings.
    pub notes: BTreeMap<FindingKey, usize>,
}

const COMBINED_V3: &[(&str, Analysis)] = &[
    ("check", Analysis::DeadCode),
    ("dupes", Analysis::Duplication),
    ("health", Analysis::Health),
];
const AUDIT_V3: &[(&str, Analysis)] = &[
    ("dead_code", Analysis::DeadCode),
    ("duplication", Analysis::Duplication),
    ("complexity", Analysis::Health),
];
const SECTIONS_V4: &[(&str, Analysis)] = &[
    ("dead_code", Analysis::DeadCode),
    ("architecture", Analysis::Architecture),
    ("duplication", Analysis::Duplication),
    ("health", Analysis::Health),
];

impl<'r> Report<'r> {
    pub(super) fn read_v3(root: &Path, report: &'r Value) -> Result<Self, String> {
        let kind = report_kind(report)?;
        if report.get("protocol_version").is_some() {
            return Err("this is a v4 report".to_owned());
        }
        let sections = match kind {
            "combined" => sections(report, COMBINED_V3),
            "audit" => sections(report, AUDIT_V3),
            _ => single_section(kind, report)?,
        };
        require_complete(report, &sections)?;
        let mut read = Self::new(kind, sections);
        for (&analysis, &section) in &read.sections.clone() {
            read.read_v3_section(root, analysis, section)?;
        }
        read.read_diff_risk(root, report)?;
        Ok(read)
    }

    pub(super) fn read_v4(root: &Path, report: &'r Value) -> Result<Self, String> {
        let kind = report_kind(report)?;
        if report.get("protocol_version").is_none() {
            return Err("this is not a v4 report".to_owned());
        }
        let sections = match kind {
            "combined" | "audit" => sections(report, SECTIONS_V4),
            _ => single_section(kind, report)?,
        };
        require_complete(report, &sections)?;
        let mut read = Self::new(kind, sections);
        for (&analysis, &section) in &read.sections.clone() {
            if analysis == Analysis::Flags {
                read.read_flags(root, section)?;
                continue;
            }
            for finding in required_rows(section, "findings")? {
                let rule = finding["rule"].as_str().ok_or("a finding has no rule")?;
                read.add(root, rule, &finding["details"]);
            }
        }
        read.read_diff_risk(root, report)?;
        Ok(read)
    }

    fn new(kind: &'r str, sections: BTreeMap<Analysis, &'r Value>) -> Self {
        Self {
            kind,
            sections,
            findings: BTreeMap::new(),
            notes: BTreeMap::new(),
        }
    }

    /// The analyses that ran. Dead code and architecture are one analysis in
    /// v3, so both have one name here.
    pub(super) fn analyses(&self) -> Vec<&'static str> {
        let mut names: Vec<_> = self
            .sections
            .keys()
            .map(|analysis| match analysis {
                Analysis::DeadCode | Analysis::Architecture => "dead-code",
                Analysis::Duplication => "duplication",
                Analysis::Health => "health",
                Analysis::Security => "security",
                Analysis::Flags => "flags",
            })
            .collect();
        names.dedup();
        names
    }

    fn add(&mut self, root: &Path, rule: &str, row: &'r Value) {
        let key = finding_key(root, rule, row);
        self.findings.entry(key).or_default().push(row);
    }

    fn read_v3_section(
        &mut self,
        root: &Path,
        analysis: Analysis,
        section: &'r Value,
    ) -> Result<(), String> {
        match analysis {
            Analysis::DeadCode | Analysis::Architecture => {
                required_rows(section, "unused_files")?;
                for (key, code) in support::result_rules() {
                    for row in optional_rows(section, key) {
                        let no_reason =
                            key == "stale_suppressions" && row["missing_reason"] == true;
                        let rule = if no_reason {
                            "missing-suppression-reason"
                        } else {
                            code
                        };
                        self.add(root, rule, row);
                    }
                }
            }
            Analysis::Duplication => {
                for row in required_rows(section, "clone_groups")? {
                    self.add(root, "code-duplication", row);
                }
                for row in optional_rows(section, "stale_suppressions") {
                    self.add(root, "stale-suppression", row);
                }
                for row in optional_rows(section, "range_marker_problems") {
                    let key = finding_key(root, "invalid-suppression-marker", row);
                    *self.notes.entry(key).or_default() += 1;
                }
            }
            Analysis::Health => self.read_v3_health(root, section)?,
            Analysis::Security => {
                for row in required_rows(section, "security_findings")? {
                    let rule = support::security_rule_code(row)
                        .ok_or_else(|| format!("unknown security category {}", row["category"]))?;
                    self.add(root, rule, row);
                }
            }
            Analysis::Flags => self.read_flags(root, section)?,
        }
        Ok(())
    }

    fn read_v3_health(&mut self, root: &Path, section: &'r Value) -> Result<(), String> {
        for row in required_rows(section, "findings")? {
            for rule in complexity_rules(&row["exceeded"])? {
                self.add(root, rule, row);
            }
        }
        for row in optional_rows(section, "styling_findings") {
            let rule = row["code"]
                .as_str()
                .ok_or("a styling finding has no code")?;
            self.add(root, rule, row);
        }
        // V3 lists a chain also in the dead-code section. V4 lists it one time.
        let listed: Vec<_> = self
            .sections
            .get(&Analysis::DeadCode)
            .map_or(&[][..], |section| {
                optional_rows(section, "prop_drilling_chains")
            })
            .iter()
            .map(|row| &row["finding_id"])
            .collect();
        for row in optional_rows(section, "prop_drilling_chains") {
            if !listed.contains(&&row["finding_id"]) {
                self.add(root, "prop-drilling", row);
            }
        }
        for row in optional_rows(section, "inline_threshold_override_problems") {
            let key = finding_key(root, "invalid-threshold-override", row);
            *self.notes.entry(key).or_default() += 1;
        }
        for (key, rule) in [("files", "untested-file"), ("exports", "untested-export")] {
            for row in optional_rows(&section["coverage_gaps"], key) {
                self.add(root, rule, row);
            }
        }
        Ok(())
    }

    fn read_flags(&mut self, root: &Path, section: &'r Value) -> Result<(), String> {
        for row in required_rows(section, "feature_flags")? {
            self.add(root, "feature-flag", row);
        }
        Ok(())
    }

    /// The findings about the diff have the same form in both versions.
    fn read_diff_risk(&mut self, root: &Path, report: &'r Value) -> Result<(), String> {
        for row in optional_rows(&report["diff_risk"], "findings") {
            let rule = row["rule"]
                .as_str()
                .ok_or("a diff-risk finding has no rule")?;
            // These findings name their subject only in the evidence.
            let parts = [&row["kind"], &row["evidence"]];
            let key = FindingKey {
                rule: v4_rule(rule).to_owned(),
                path: finding_path(root, row),
                symbol: parts
                    .map(|part| part.as_str().unwrap_or_default())
                    .join(":"),
            };
            self.findings.entry(key).or_default().push(row);
        }
        Ok(())
    }
}

fn report_kind(report: &Value) -> Result<&str, String> {
    if report["error"] == true {
        let message = report["message"].as_str().unwrap_or("no message");
        return Err(format!("the run failed: {message}"));
    }
    report["kind"]
        .as_str()
        .ok_or_else(|| "the report has no kind".to_owned())
}

fn sections<'r>(report: &'r Value, names: &[(&str, Analysis)]) -> BTreeMap<Analysis, &'r Value> {
    names
        .iter()
        .filter_map(|(name, analysis)| Some((*analysis, report.get(*name)?)))
        .collect()
}

fn single_section<'r>(
    kind: &str,
    report: &'r Value,
) -> Result<BTreeMap<Analysis, &'r Value>, String> {
    let analysis = match kind {
        "dead-code" => Analysis::DeadCode,
        "architecture" => Analysis::Architecture,
        "dupes" | "duplication" => Analysis::Duplication,
        "health" => Analysis::Health,
        "security" => Analysis::Security,
        "feature-flags" => Analysis::Flags,
        _ => return Err(format!("no comparison is available for the kind `{kind}`")),
    };
    Ok(BTreeMap::from([(analysis, report)]))
}

/// A grouped or shortened report does not list each finding, so two of them can
/// look equal while the runs differ.
fn require_complete(report: &Value, sections: &BTreeMap<Analysis, &Value>) -> Result<(), String> {
    if report["grouped_by"].is_string() {
        return Err("the report has groups. Run the command without `--group-by`".to_owned());
    }
    for (analysis, section) in sections {
        if *analysis == Analysis::Health
            && !optional_rows(section, "sections").contains(&Value::from("complexity"))
        {
            return Err("the report does not list the complexity findings".to_owned());
        }
        if section["clone_groups_omitted"]
            .as_u64()
            .is_some_and(|omitted| omitted > 0)
        {
            return Err("the report does not list each clone group".to_owned());
        }
    }
    Ok(())
}

fn optional_rows<'r>(section: &'r Value, key: &str) -> &'r [Value] {
    section[key].as_array().map_or(&[], Vec::as_slice)
}

/// A summary report has counts and no list. Without this check it looks like a
/// report without findings.
fn required_rows<'r>(section: &'r Value, key: &str) -> Result<&'r [Value], String> {
    section[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("the report has no `{key}` list"))
}

fn v4_rule(name: &str) -> &str {
    support::replacement_rule_code(name).unwrap_or(name)
}

/// V3 has one row for each function, and v4 has one for each exceeded limit.
fn complexity_rules(exceeded: &Value) -> Result<&'static [&'static str], String> {
    const CYCLOMATIC: &str = "high-cyclomatic-complexity";
    const COGNITIVE: &str = "high-cognitive-complexity";
    const CRAP: &str = "high-crap-score";
    Ok(match exceeded.as_str() {
        Some("cyclomatic") => &[CYCLOMATIC],
        Some("cognitive") => &[COGNITIVE],
        Some("both") => &[CYCLOMATIC, COGNITIVE],
        Some("crap") => &[CRAP],
        Some("cyclomatic_crap") => &[CYCLOMATIC, CRAP],
        Some("cognitive_crap") => &[COGNITIVE, CRAP],
        Some("all") => &[CYCLOMATIC, COGNITIVE, CRAP],
        Some("file_lines") => &["long-file"],
        _ => return Err(format!("unknown complexity limit {exceeded}")),
    })
}

fn finding_key(root: &Path, rule: &str, row: &Value) -> FindingKey {
    FindingKey {
        rule: rule.to_owned(),
        path: finding_path(root, row),
        symbol: symbol(root, row),
    }
}

fn finding_path(root: &Path, row: &Value) -> String {
    let own = ["path", "file", "from_path"]
        .iter()
        .find_map(|key| row[*key].as_str())
        .map(|path| root_relative(root, path));
    // The order of the sites is not part of the identity of a finding.
    own.or_else(|| site_paths(root, row).into_iter().next())
        .unwrap_or_else(|| ".".to_owned())
}

/// The sorted paths of a finding that has more than one site.
pub(super) fn site_paths(root: &Path, row: &Value) -> Vec<String> {
    let mut paths: Vec<_> = [
        "instances",
        "locations",
        "hops",
        "files",
        "package_roots",
        "imported_from",
        "used_in",
    ]
    .iter()
    .flat_map(|key| optional_rows(row, key))
    .filter_map(|site| {
        site.as_str()
            .or_else(|| site["path"].as_str())
            .or_else(|| site["file"].as_str())
    })
    .map(|path| root_relative(root, path))
    .collect();
    paths.sort_unstable();
    paths
}

/// The path from `root`, with forward slashes. A path outside the root stays
/// absolute.
pub(super) fn root_relative(root: &Path, path: &str) -> String {
    let path = portable(path);
    let root = portable(&root.to_string_lossy());
    let path = path
        .strip_prefix(root.trim_end_matches('/'))
        .filter(|_| !root.is_empty())
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(&path);
    let mut relative = path;
    while let Some(rest) = relative.strip_prefix("./") {
        relative = rest;
    }
    relative.to_owned()
}

/// Forward slashes, no `\\?\` prefix, and a drive letter in upper case.
fn portable(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut path = match path.strip_prefix("//?/UNC/") {
        Some(share) => format!("//{share}"),
        None => path.strip_prefix("//?/").unwrap_or(&path).to_owned(),
    };
    if path.as_bytes().get(1) == Some(&b':')
        && let Some(drive) = path.get_mut(..1)
    {
        drive.make_ascii_uppercase();
    }
    path
}

/// The fields that name the subject of a finding. The details of a v4 finding
/// keep the names of the v3 row.
const SYMBOL_FIELDS: &[&str] = &[
    "name",
    "export_name",
    "export_names",
    "type_name",
    "local_name",
    "module",
    "parent_name",
    "member_name",
    "component_name",
    "component",
    "child_component",
    "prop_name",
    "prop",
    "emit_name",
    "input_name",
    "output_name",
    "event_name",
    "function_name",
    "parameter_name",
    "option_key",
    "action_name",
    "key_name",
    "package_name",
    "packages",
    "binary_name",
    "specifier",
    "entry_name",
    "catalog_name",
    "raw_key",
    "source",
    "tag",
    "directive",
    "client_origin",
    "server_origin",
    "url",
    "position",
    "conflicting_segments",
    "pack",
    "rule_id",
    "callee",
    "matched",
    "category",
    "title_path",
    "flag_name",
    "sub_kind",
    "value",
    "problem",
    "token",
];

fn symbol(root: &Path, row: &Value) -> String {
    let mut parts: Vec<String> = SYMBOL_FIELDS
        .iter()
        .filter_map(|field| match &row[*field] {
            Value::String(text) => Some(text.clone()),
            Value::Array(items) => {
                // A title that is not a literal is `null`.
                let names: Vec<_> = items
                    .iter()
                    .map(|item| item.as_str().unwrap_or("?"))
                    .collect();
                Some(names.join(","))
            }
            _ => None,
        })
        .collect();
    if let Some(target) = row["to_path"].as_str() {
        parts.push(root_relative(root, target));
    }
    parts.extend(suppression_symbol(&row["origin"]));
    parts.extend(clone_id(row).map(str::to_owned));
    if let Some(id) = row["stable_finding_id"].as_str() {
        // `~2` marks the second candidate with this ID.
        parts.push(id.split('~').next().unwrap_or(id).to_owned());
    }
    // A package can have a new import site and still be the same finding.
    if row.get("imported_from").is_none() && row.get("used_in").is_none() {
        parts.extend(site_paths(root, row));
    }
    parts.retain(|part| !part.is_empty());
    if parts.is_empty() {
        parts.extend(row["kind"].as_str().map(str::to_owned));
    }
    parts.join(":")
}

/// The rule and the scope of a suppression. V4 renames `issue_kind`, and the
/// migration renames the rule in the comment.
fn suppression_symbol(origin: &Value) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(kind) = origin["issue_kind"]
        .as_str()
        .or_else(|| origin["finding_kind"].as_str())
    {
        parts.push(v4_rule(kind).to_owned());
    }
    if let Some(name) = origin["export_name"].as_str() {
        parts.push(name.to_owned());
    }
    if origin["is_file_level"] == true {
        parts.push("file".to_owned());
    }
    parts
}

/// The part of a clone fingerprint that both versions write. V3 has the last 8
/// digits of the v4 hash, and a `-` starts a suffix that makes an ID unique.
pub(super) fn clone_id(group: &Value) -> Option<&str> {
    let fingerprint = group["fingerprint"].as_str()?;
    let id = fingerprint.strip_prefix("dup:").unwrap_or(fingerprint);
    let hash = id.split('-').next()?;
    hash.get(hash.len().saturating_sub(8)..)
}
