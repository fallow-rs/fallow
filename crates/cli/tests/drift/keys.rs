//! Finding identity keys and one normalizer per envelope shape.
//!
//! Every surface reduces its output to a [`KeySet`], so the invariants compare
//! identity and never presentation (actions, columns, prose, timings).

use std::collections::BTreeSet;
use std::fmt;

use serde_json::Value;

/// Identity of one finding: (issue kind, root-relative path, symbol or package, line).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FindingKey {
    pub kind: String,
    pub path: String,
    pub symbol: String,
    pub line: u64,
}

impl fmt::Display for FindingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}:{}", self.kind, self.path, self.line)?;
        if !self.symbol.is_empty() {
            write!(f, " {}", self.symbol)?;
        }
        Ok(())
    }
}

pub type KeySet = BTreeSet<FindingKey>;

/// Top-level arrays of a dead-code envelope that do not hold findings.
const DEAD_CODE_NON_FINDING_ARRAYS: &[&str] =
    &["workspace_diagnostics", "next_steps", "package_baselines"];

/// Fields tried in order for the symbol of a dead-code finding.
const SYMBOL_FIELDS: &[&str] = &[
    "export_name",
    "package_name",
    "member_name",
    "name",
    "specifier",
    "entry_name",
    "catalog_name",
    "parameter_name",
    "callee",
    "rule_id",
];

/// The issue kind the harness uses for every clone group.
pub const DUPLICATION_KIND: &str = "code-duplication";
/// The issue kind the harness uses for every health finding.
pub const COMPLEXITY_KIND: &str = "complexity";

/// Keys of every finding in a dead-code envelope (CLI `dead-code`, the typed
/// programmatic result, MCP `analyze` and `check_changed`, and the `check`
/// section of a combined report).
pub fn dead_code_keys(envelope: &Value) -> KeySet {
    dead_code_findings(envelope)
        .map(|(kind, item)| dead_code_key(kind, item))
        .collect()
}

/// Every finding object of a dead-code envelope, with its issue kind.
fn dead_code_findings(envelope: &Value) -> impl Iterator<Item = (&str, &Value)> {
    envelope
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(kind, _)| !DEAD_CODE_NON_FINDING_ARRAYS.contains(&kind.as_str()))
        .filter_map(|(kind, value)| Some((kind.as_str(), value.as_array()?)))
        .flat_map(|(kind, items)| {
            items
                .iter()
                .filter(|item| item.is_object())
                .map(move |item| (kind, item))
        })
}

/// One dead-code finding with its `finding_id`, `None` when the finding
/// carries no id.
pub type IdentifiedFinding = (FindingKey, Option<String>);

/// Every dead-code finding of an envelope with its `finding_id`, sorted. A
/// list and not a set, so two findings with one key and one id stay two
/// entries and invariant I10 sees the duplicate id.
pub fn dead_code_finding_ids(envelope: &Value) -> Vec<IdentifiedFinding> {
    let mut findings: Vec<IdentifiedFinding> = dead_code_findings(envelope)
        .map(|(kind, item)| {
            (
                dead_code_key(kind, item),
                item["finding_id"].as_str().map(str::to_string),
            )
        })
        .collect();
    findings.sort();
    findings
}

/// Every security finding of an envelope with its `finding_id`, sorted. The
/// key is the rule (the category, or the kind without one), the path, the line
/// and the column: the parts of the security id.
pub fn security_finding_ids(envelope: &Value) -> Vec<IdentifiedFinding> {
    let mut findings: Vec<IdentifiedFinding> = envelope["security_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let rule = item["category"]
                .as_str()
                .or_else(|| item["kind"].as_str())
                .unwrap_or_default();
            (
                FindingKey {
                    kind: format!("security/{rule}"),
                    path: item["path"].as_str().unwrap_or_default().to_string(),
                    symbol: format!("col {}", item["col"].as_u64().unwrap_or(0)),
                    line: item["line"].as_u64().unwrap_or(0),
                },
                item["finding_id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_string),
            )
        })
        .collect();
    findings.sort();
    findings
}

fn dead_code_key(kind: &str, item: &Value) -> FindingKey {
    if let Some(key) = package_cycle_key(kind, item) {
        return key;
    }
    if let Some(key) = boundary_violation_key(kind, item) {
        return key;
    }
    if let Some(key) = boundary_call_violation_key(kind, item) {
        return key;
    }
    if let Some(key) = duplicate_export_key(kind, item) {
        return key;
    }
    if let Some(key) = policy_violation_key(kind, item) {
        return key;
    }
    let path = item["path"]
        .as_str()
        .map_or_else(|| joined_strings(&item["files"]), str::to_string);
    let symbol = SYMBOL_FIELDS
        .iter()
        .find_map(|field| item[*field].as_str())
        .map(|symbol| match item["parent_name"].as_str() {
            Some(parent) => format!("{parent}.{symbol}"),
            None => symbol.to_string(),
        })
        .or_else(|| suppression_symbol(item))
        .unwrap_or_default();
    FindingKey {
        kind: kind.to_string(),
        path,
        symbol,
        line: item["line"].as_u64().unwrap_or(0),
    }
}

/// The key of a boundary violation, `None` for other findings. A boundary
/// violation carries `from_path`, `to_path` and `import_specifier` instead of
/// `path` and `specifier`.
fn boundary_violation_key(kind: &str, item: &Value) -> Option<FindingKey> {
    let from = item["from_path"].as_str()?;
    let to = item["to_path"].as_str()?;
    let specifier = item["import_specifier"].as_str().unwrap_or_default();
    let from_zone = item["from_zone"].as_str().unwrap_or_default();
    let to_zone = item["to_zone"].as_str().unwrap_or_default();
    Some(FindingKey {
        kind: kind.to_string(),
        path: format!("{from} -> {to}"),
        symbol: format!("{from_zone} -> {to_zone} {specifier}"),
        line: item["line"].as_u64().unwrap_or(0),
    })
}

/// The key of a boundary call violation, `None` for other findings. Includes
/// both the written callee and the matched forbidden pattern so pattern drift
/// across surfaces cannot pass undetected.
fn boundary_call_violation_key(kind: &str, item: &Value) -> Option<FindingKey> {
    if kind != "boundary_call_violations" {
        return None;
    }
    let callee = item["callee"].as_str()?;
    let pattern = item["pattern"].as_str().unwrap_or_default();
    Some(FindingKey {
        kind: kind.to_string(),
        path: item["path"].as_str().unwrap_or_default().to_string(),
        symbol: format!("{callee} ({pattern})"),
        line: item["line"].as_u64().unwrap_or(0),
    })
}

/// The key of a duplicate export, `None` for other findings. A duplicate
/// export carries `locations` instead of `path` and `line`.
fn duplicate_export_key(kind: &str, item: &Value) -> Option<FindingKey> {
    if kind != "duplicate_exports" {
        return None;
    }
    let locations = item["locations"].as_array()?;
    let mut files: Vec<&str> = locations
        .iter()
        .filter_map(|loc| loc["path"].as_str())
        .collect();
    files.sort_unstable();
    files.dedup();
    let line = locations
        .iter()
        .filter_map(|loc| loc["line"].as_u64())
        .min()
        .unwrap_or(0);
    Some(FindingKey {
        kind: kind.to_string(),
        path: files.join(" -> "),
        symbol: item["export_name"].as_str().unwrap_or_default().to_string(),
        line,
    })
}

/// The key of a policy violation, `None` for other findings. A policy
/// violation is identified by its pack, rule id and matched token.
fn policy_violation_key(kind: &str, item: &Value) -> Option<FindingKey> {
    if kind != "policy_violations" {
        return None;
    }
    let pack = item["pack"].as_str()?;
    let rule_id = item["rule_id"].as_str()?;
    let matched = item["matched"].as_str().unwrap_or_default();
    Some(FindingKey {
        kind: kind.to_string(),
        path: item["path"].as_str().unwrap_or_default().to_string(),
        symbol: format!("{pack}/{rule_id}:{matched}"),
        line: item["line"].as_u64().unwrap_or(0),
    })
}

/// The key of a package cycle, `None` for every other finding. A package
/// cycle has no `path`, `files` or name field. Its path joins the files of
/// its example imports, sorted and without duplicates, so a scope check sees
/// real files. Its symbol joins the packages of the cycle in report order.
fn package_cycle_key(kind: &str, item: &Value) -> Option<FindingKey> {
    let packages = item["packages"].as_array()?;
    let mut files: Vec<&str> = item["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|edge| edge["path"].as_str())
        .collect();
    files.sort_unstable();
    files.dedup();
    Some(FindingKey {
        kind: kind.to_string(),
        path: files.join(" -> "),
        symbol: packages
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" -> "),
        line: 0,
    })
}

/// The symbol of a stale suppression: the directive and what it suppresses,
/// as in its audit key. Without it, two stale suppressions in one file would
/// share an identity.
fn suppression_symbol(item: &Value) -> Option<String> {
    let origin = item["origin"].as_object()?;
    let target = origin
        .get("issue_kind")
        .or_else(|| origin.get("export_name"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let scope = if origin.get("is_file_level").and_then(Value::as_bool) == Some(true) {
        "file"
    } else {
        "line"
    };
    let missing_reason = item["missing_reason"].as_bool() == Some(true);
    Some(format!(
        "{}:{scope}:{target}{}",
        origin
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        if missing_reason {
            ":missing-reason"
        } else {
            ""
        }
    ))
}

fn joined_strings(value: &Value) -> String {
    value.as_array().map_or_else(String::new, |items| {
        items
            .iter()
            .filter_map(|item| item.as_str().or_else(|| item["path"].as_str()))
            .collect::<Vec<_>>()
            .join(" -> ")
    })
}

/// Keys of every clone group in a duplication envelope. One key per group: the path
/// joins the instance files with ` -> ` (as for a circular dependency) and the
/// symbol lists each instance as `path:start-end@start_col-end_col`, so a
/// surface that drops a single instance changes the key. A clone can start or
/// end inside a line, and the columns tell which part of the line it holds.
pub fn duplication_keys(envelope: &Value) -> KeySet {
    let mut keys = KeySet::new();
    for group in envelope["clone_groups"].as_array().into_iter().flatten() {
        let mut instances: Vec<(String, u64, u64, u64, u64)> = group["instances"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|instance| {
                let number = |field: &str| instance[field].as_u64().unwrap_or(0);
                (
                    instance["file"].as_str().unwrap_or_default().to_string(),
                    number("start_line"),
                    number("end_line"),
                    number("start_col"),
                    number("end_col"),
                )
            })
            .collect();
        instances.sort();
        let Some(first) = instances.first() else {
            continue;
        };
        let mut files: Vec<&str> = instances.iter().map(|(file, ..)| file.as_str()).collect();
        files.dedup();
        keys.insert(FindingKey {
            kind: DUPLICATION_KIND.to_string(),
            path: files.join(" -> "),
            symbol: instances
                .iter()
                .map(|(file, start, end, start_col, end_col)| {
                    format!("{file}:{start}-{end}@{start_col}-{end_col}")
                })
                .collect::<Vec<_>>()
                .join(" | "),
            line: first.1,
        });
    }
    keys
}

/// One instance of a clone-group symbol (`path:start-end@start_col-end_col`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloneInstance<'a> {
    pub path: &'a str,
    pub start_line: u64,
    pub end_line: u64,
    pub start_col: u64,
    pub end_col: u64,
}

/// The instances of a clone-group symbol. An instance that does not parse is
/// `None`.
pub fn clone_instances(symbol: &str) -> impl Iterator<Item = Option<CloneInstance<'_>>> {
    symbol.split(" | ").map(|instance| {
        let (location, columns) = instance.rsplit_once('@')?;
        let (path, lines) = location.rsplit_once(':')?;
        let (start_line, end_line) = lines.split_once('-')?;
        let (start_col, end_col) = columns.split_once('-')?;
        Some(CloneInstance {
            path,
            start_line: start_line.parse().ok()?,
            end_line: end_line.parse().ok()?,
            start_col: start_col.parse().ok()?,
            end_col: end_col.parse().ok()?,
        })
    })
}

/// Keys of every function finding in a health envelope.
pub fn health_keys(envelope: &Value) -> KeySet {
    envelope["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|finding| FindingKey {
            kind: COMPLEXITY_KIND.to_string(),
            path: finding["path"].as_str().unwrap_or_default().to_string(),
            symbol: finding["name"].as_str().unwrap_or_default().to_string(),
            line: finding["line"].as_u64().unwrap_or(0),
        })
        .collect()
}

/// Keys of the three sections of a combined (bare `fallow`) report.
pub fn combined_keys(envelope: &Value) -> SectionKeys {
    SectionKeys {
        dead_code: dead_code_keys(&envelope["check"]),
        duplication: duplication_keys(&envelope["duplication"]),
        health: health_keys(&envelope["health"]),
    }
}

/// Per-domain key sets of a report that carries several analyses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SectionKeys {
    pub dead_code: KeySet,
    pub duplication: KeySet,
    pub health: KeySet,
}

impl SectionKeys {
    /// The union of all domains.
    pub fn all(&self) -> KeySet {
        self.dead_code
            .iter()
            .chain(&self.duplication)
            .chain(&self.health)
            .cloned()
            .collect()
    }
}

/// Keys of an audit report, split by attribution.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditKeys {
    pub introduced: KeySet,
    pub inherited: KeySet,
    pub verdict: String,
}

/// A function that reduces one envelope shape to keys.
type Normalizer = fn(&Value) -> KeySet;

/// Keys of an audit report (CLI `audit`, MCP `audit`, `fallow_engine::programmatic::run_audit`).
pub fn audit_keys(envelope: &Value) -> AuditKeys {
    let mut keys = AuditKeys {
        verdict: envelope["verdict"].as_str().unwrap_or_default().to_string(),
        ..AuditKeys::default()
    };
    let sections: [(&str, Normalizer); 3] = [
        ("dead_code", dead_code_keys),
        ("duplication", duplication_keys),
        ("complexity", health_keys),
    ];
    for (section, normalize) in sections {
        let Some(map) = envelope[section].as_object() else {
            continue;
        };
        for (field, value) in map {
            let Some(items) = value.as_array() else {
                continue;
            };
            for item in items {
                let mut single = serde_json::Map::new();
                single.insert(field.clone(), Value::Array(vec![item.clone()]));
                let target = if item["introduced"].as_bool() == Some(false) {
                    &mut keys.inherited
                } else {
                    &mut keys.introduced
                };
                target.extend(normalize(&Value::Object(single)));
            }
        }
    }
    keys
}

/// Keys of any machine envelope, dispatched on its `kind` member.
///
/// # Panics
///
/// Panics on an envelope kind the harness has no normalizer for, so a new
/// shape cannot pass as an empty key set.
pub fn envelope_keys(envelope: &Value) -> KeySet {
    match envelope["kind"].as_str() {
        Some("dead-code" | "architecture") => dead_code_keys(envelope),
        Some("duplication") => duplication_keys(envelope),
        Some("health") => health_keys(envelope),
        Some("combined") => combined_keys(envelope).all(),
        Some("audit") => {
            let keys = audit_keys(envelope);
            keys.introduced.union(&keys.inherited).cloned().collect()
        }
        other => panic!("no normalizer for envelope kind {other:?}: {envelope}"),
    }
}

/// Parse the text content of an MCP `tools/call` result into its envelope.
///
/// # Panics
///
/// Panics when the result is an error or carries no JSON text.
pub fn mcp_result_envelope(result: &Value) -> Value {
    assert_ne!(result["isError"], true, "MCP tool call failed: {result}");
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("MCP result has no text content: {result}"));
    serde_json::from_str(text).map_or_else(
        |err| panic!("MCP result text is not JSON ({err}): {text}"),
        crate::common::analysis,
    )
}

/// Render a key set, one key per line, for a failure message.
pub fn render(keys: &KeySet) -> String {
    if keys.is_empty() {
        return "    (none)".to_string();
    }
    keys.iter()
        .map(|key| format!("    {key}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn dead_code_normalizer_skips_package_baselines_and_keys_architecture_and_duplicate_shapes() {
        let envelope = json!({
            "kind": "dead-code",
            "package_baselines": [
                { "workspace": "pkg-a", "git_ref": "HEAD~1", "changed_files": 1 }
            ],
            "boundary_violations": [
                {
                    "from_path": "src/domain/a.ts",
                    "to_path": "src/app/b.ts",
                    "from_zone": "domain",
                    "to_zone": "app",
                    "import_specifier": "src/app/b.ts",
                    "line": 2,
                    "finding_id": "dc1:boundary-violation:0000000000000001"
                }
            ],
            "boundary_call_violations": [
                {
                    "path": "src/domain/a.ts",
                    "line": 5,
                    "zone": "domain",
                    "callee": "cp.exec",
                    "pattern": "child_process.*",
                    "finding_id": "dc1:boundary-call-violation:0000000000000002"
                }
            ],
            "policy_violations": [
                {
                    "path": "package.json",
                    "line": 4,
                    "pack": "banned-dependencies",
                    "rule_id": "moment",
                    "matched": "moment",
                    "finding_id": "dc1:policy-violation:0000000000000003"
                }
            ],
            "duplicate_exports": [
                {
                    "export_name": "dup",
                    "locations": [
                        { "path": "src/b.ts", "line": 7 },
                        { "path": "src/a.ts", "line": 3 }
                    ],
                    "finding_id": "dc1:duplicate-export:0000000000000004"
                }
            ]
        });

        let keys = dead_code_keys(&envelope);
        assert_eq!(
            keys.len(),
            4,
            "package_baselines must not become a key: {keys:?}"
        );
        assert!(keys.contains(&FindingKey {
            kind: "boundary_violations".to_string(),
            path: "src/domain/a.ts -> src/app/b.ts".to_string(),
            symbol: "domain -> app src/app/b.ts".to_string(),
            line: 2,
        }));
        assert!(keys.contains(&FindingKey {
            kind: "boundary_call_violations".to_string(),
            path: "src/domain/a.ts".to_string(),
            symbol: "cp.exec (child_process.*)".to_string(),
            line: 5,
        }));
        let mut alt_pattern = envelope;
        alt_pattern["boundary_call_violations"][0]["pattern"] = Value::from("node:child_process.*");
        assert_ne!(
            dead_code_keys(&alt_pattern),
            keys,
            "changing only the matched pattern of a boundary call violation must change its key"
        );
        assert!(keys.contains(&FindingKey {
            kind: "policy_violations".to_string(),
            path: "package.json".to_string(),
            symbol: "banned-dependencies/moment:moment".to_string(),
            line: 4,
        }));
        assert!(keys.contains(&FindingKey {
            kind: "duplicate_exports".to_string(),
            path: "src/a.ts -> src/b.ts".to_string(),
            symbol: "dup".to_string(),
            line: 3,
        }));
    }
}
