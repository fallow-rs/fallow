//! Suppression inventory output contracts (`fallow project suppressions`).

use fallow_types::{cmp_paths, sort_rows};
use std::path::{Path, PathBuf};

use fallow_types::results::{ActiveSuppression, StaleSuppression, SuppressionOrigin};
use fallow_types::serde_path;
use fallow_types::suppress::{Rule, finding_kind_to_kebab};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

use crate::root_envelopes::{attach_telemetry_meta, serialize_named_json_output};

crate::wire::report_version!(SuppressionInventorySchemaVersion);

/// The `fallow project suppressions --format json` envelope. `FallowOutput`
/// discriminates it by the `kind: "suppression-inventory"` tag.
///
/// A read-only projection over the suppression markers present in analyzed
/// files this run: nothing here is a finding, and the command that emits it
/// always exits 0.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow project suppressions --format json")
)]
pub struct SuppressionInventoryOutput {
    /// Schema version of this envelope.
    pub schema_version: SuppressionInventorySchemaVersion,
    /// What the run was asked to narrow and whether it did. See
    /// [`crate::RequestOutcomes`] for the full contract.
    ///
    /// `fallow project suppressions` accepts `--changed-since`, and an unresolvable ref
    /// widens the inventory to the whole project rather than failing the run.
    /// Until this member existed the only account of that was a stderr line,
    /// which `--quiet` removes, so an inventory read as scoped to the change
    /// could silently be the whole project's (issue #2734).
    ///
    /// The command applies no diff filter, so the object carries the
    /// `changed-since` entry only. Omitted when the run was asked for nothing,
    /// which keeps an inventory that passed no narrowing flag byte-identical and
    /// leaves `schema_version` at `1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_outcomes: Option<crate::RequestOutcomes>,
    /// Project-level totals over the scoped inventory.
    pub summary: SuppressionInventorySummary,
    /// Per-file suppression listings, sorted by path then line.
    pub files: Vec<SuppressionInventoryFile>,
}

/// Project-level totals for the suppression inventory.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SuppressionInventorySummary {
    /// Total suppression markers in scope.
    pub total: usize,
    /// Number of files carrying at least one marker.
    pub files: usize,
    /// Markers without a human-authored `--` reason.
    pub without_reason: usize,
    /// Markers that also appear as stale-suppression findings in this run.
    /// Joins against the dead-code stale-suppression detector by marker
    /// identity (`path`, `line`, `kind`, `is_file_level`, `kind_known`),
    /// excluding malformed range markers. The dead-code stale check skips
    /// non-core marker kinds (such as `code-duplication`, `complexity`, or
    /// dependency kinds) and off-by-default security kinds, so this count
    /// leaves them out and `stale_unchecked_kinds` lists every present skipped
    /// kind. `fallow duplication` reports stale `code-duplication` markers.
    pub stale: usize,
    /// Suppression kinds whose staleness could not be fully checked in this
    /// run.
    ///
    /// Includes marker kinds present in scope that the dead-code stale check
    /// skips (such as `code-duplication`, `complexity`, or dependency kinds),
    /// plus core kinds where type-aware refinement degraded or hit query
    /// capacity for at least one suppressed group. A kind with a partial
    /// type-aware gap can contribute verified stale markers to `stale` and
    /// still appear here. Omitted when empty so runs where every marker in
    /// scope was checked stay byte-identical.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_unchecked_kinds: Vec<String>,
    /// Marker counts per suppressed kind, sorted by count (descending) then
    /// kind. `kind` is `null` for blanket markers, mirroring the per-entry
    /// contract.
    pub by_kind: Vec<SuppressionKindCount>,
}

/// One `by_kind` row in the suppression inventory summary.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SuppressionKindCount {
    /// The suppressed finding kind in kebab-case, or `null` for blanket markers
    /// (rendered as "blanket" in human output; machine consumers branch on
    /// `null`).
    pub kind: Option<String>,
    /// Number of markers targeting this kind.
    pub count: usize,
}

/// One file's suppression listing.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SuppressionInventoryFile {
    /// Project-root-relative path, forward-slash separated.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Markers in this file, sorted by line.
    pub suppressions: Vec<SuppressionInventoryEntry>,
}

/// One suppression marker in the inventory.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SuppressionInventoryEntry {
    /// 1-based line of the suppression comment itself; 0 only if unknown.
    pub line: u32,
    /// The suppressed finding kind in kebab-case (e.g. `"unused-export"`), or
    /// `null` for a blanket marker that suppresses every kind on its target.
    /// Human output renders the blanket case as the literal word "blanket";
    /// the JSON contract deliberately keeps `null` so machine consumers
    /// branch on `null` instead of a magic string.
    pub kind: Option<String>,
    /// Whether the marker is file-wide (`fallow-ignore-file`), line-scoped
    /// (`fallow-ignore-next-line`), or a range (`fallow-ignore-start` /
    /// `fallow-ignore-end`).
    pub level: SuppressionInventoryLevel,
    /// The `fallow-ignore-end` line of a range. Present only on a range
    /// marker pair that applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    /// What is wrong with a range marker. A marker with a problem has no
    /// effect. Present only on such a marker; `fallow duplication` reports it too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<fallow_types::suppress::RangeMarkerProblemKind>,
    /// How the suppression was authored. `"comment"` in v1; `"jsdoc_tag"` is
    /// reserved for a follow-up if `@expected-unused` entries enter the
    /// active inventory.
    pub origin: SuppressionInventoryOrigin,
    /// Human-authored reason after `--`; `null` when absent.
    pub reason: Option<String>,
    /// Whether a human-authored reason is present.
    pub reason_present: bool,
    /// Whether `kind` parses to a known rule, rule group, or policy target.
    /// Omitted when `true`; serialized as `false` for unknown tokens that have
    /// no effect on suppression matching.
    #[cfg_attr(feature = "schema", serde(default = "default_true"))]
    #[serde(skip_serializing_if = "is_true")]
    pub kind_known: bool,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if takes a reference by contract"
)]
const fn is_true(b: &bool) -> bool {
    *b
}

#[cfg(feature = "schema")]
const fn default_true() -> bool {
    true
}

/// Suppression marker scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SuppressionInventoryLevel {
    /// A `fallow-ignore-file` marker covering the whole file.
    File,
    /// A `fallow-ignore-next-line` marker covering one line.
    Line,
    /// A `fallow-ignore-start` / `fallow-ignore-end` marker covering a range
    /// of lines for `code-duplication`.
    Range,
}

/// How a suppression in the inventory was authored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SuppressionInventoryOrigin {
    /// A `// fallow-ignore-next-line` or `// fallow-ignore-file` comment.
    Comment,
}

/// Inputs for building `fallow project suppressions --format json`.
#[derive(Clone)]
pub struct SuppressionInventoryOutputInput<'a> {
    /// Scoped active suppressions (absolute paths).
    pub active: &'a [ActiveSuppression],
    /// This run's stale-suppression findings (absolute paths), used only for
    /// the `summary.stale` join.
    pub stale: &'a [StaleSuppression],
    /// Project root used to relativize paths.
    pub root: &'a Path,
    /// What became of the narrowing requests the run received, or `None` when
    /// it received none.
    pub request_outcomes: Option<crate::RequestOutcomes>,
    /// Suppression kinds whose staleness could not be fully checked this run.
    pub stale_unchecked_kinds: Vec<String>,
}

/// Build the typed suppression inventory envelope: sort by `(path, line)`,
/// group per file, and compute the summary (including the stale join).
#[must_use]
pub fn build_suppression_inventory_output(
    input: SuppressionInventoryOutputInput<'_>,
) -> SuppressionInventoryOutput {
    let mut sorted: Vec<&ActiveSuppression> = input.active.iter().collect();
    sort_rows(&mut sorted, |a, b| {
        cmp_paths(&a.path, &b.path)
            .then(a.comment_line.cmp(&b.comment_line))
            .then(a.kind.cmp(&b.kind))
            .then(a.is_file_level.cmp(&b.is_file_level))
            .then(a.kind_known.cmp(&b.kind_known))
    });

    let files = group_by_file(&sorted, input.root);
    let summary = build_summary(&sorted, &files, input.stale, input.stale_unchecked_kinds);

    SuppressionInventoryOutput {
        schema_version: SuppressionInventorySchemaVersion::V1,
        request_outcomes: input.request_outcomes,
        summary,
        files,
    }
}

/// Group sorted suppressions into per-file listings with root-relative paths.
fn group_by_file(sorted: &[&ActiveSuppression], root: &Path) -> Vec<SuppressionInventoryFile> {
    let mut files: Vec<SuppressionInventoryFile> = Vec::new();
    let mut current: Option<&Path> = None;
    for supp in sorted {
        if current != Some(supp.path.as_path()) {
            files.push(SuppressionInventoryFile {
                path: supp
                    .path
                    .strip_prefix(root)
                    .unwrap_or(&supp.path)
                    .to_path_buf(),
                suppressions: Vec::new(),
            });
            current = Some(supp.path.as_path());
        }
        if let Some(file) = files.last_mut() {
            file.suppressions.push(inventory_entry(supp));
        }
    }
    files
}

fn inventory_entry(supp: &ActiveSuppression) -> SuppressionInventoryEntry {
    SuppressionInventoryEntry {
        line: supp.comment_line,
        kind: supp.kind.clone(),
        level: if supp.is_file_level {
            SuppressionInventoryLevel::File
        } else if supp.range_end_line.is_some() || supp.range_problem.is_some() {
            SuppressionInventoryLevel::Range
        } else {
            SuppressionInventoryLevel::Line
        },
        end_line: supp.range_end_line,
        problem: supp.range_problem,
        origin: SuppressionInventoryOrigin::Comment,
        reason: supp.reason.clone(),
        reason_present: supp.reason.is_some(),
        kind_known: supp.kind_known,
    }
}

fn build_summary(
    sorted: &[&ActiveSuppression],
    files: &[SuppressionInventoryFile],
    stale: &[StaleSuppression],
    mut stale_unchecked_kinds: Vec<String>,
) -> SuppressionInventorySummary {
    let without_reason = sorted.iter().filter(|s| s.reason.is_none()).count();

    let mut kind_counts: FxHashMap<Option<&str>, usize> = FxHashMap::default();
    for supp in sorted {
        *kind_counts.entry(supp.kind.as_deref()).or_default() += 1;
    }
    let mut by_kind: Vec<SuppressionKindCount> = kind_counts
        .into_iter()
        .map(|(kind, count)| SuppressionKindCount {
            kind: kind.map(str::to_owned),
            count,
        })
        .collect();
    sort_rows(&mut by_kind, |a, b| {
        b.count.cmp(&a.count).then(a.kind.cmp(&b.kind))
    });
    extend_non_core_unchecked_kinds(sorted, &mut stale_unchecked_kinds);
    stale_unchecked_kinds.sort_unstable();
    stale_unchecked_kinds.dedup();

    SuppressionInventorySummary {
        total: sorted.len(),
        files: files.len(),
        without_reason,
        stale: stale_join_count(sorted, stale),
        stale_unchecked_kinds,
        by_kind,
    }
}

/// Append unique canonical kebab-case names of unchecked finding kinds present
/// among effective active suppressions in scope. Dead-code stale detection
/// skips `NON_CORE_KINDS` and off-by-default security rules; malformed range
/// markers (`range_problem.is_some()`) and unknown tokens (`!kind_known`) have
/// no effect.
fn extend_non_core_unchecked_kinds(
    sorted: &[&ActiveSuppression],
    stale_unchecked_kinds: &mut Vec<String>,
) {
    let mut seen: FxHashSet<&'static str> = FxHashSet::default();
    for supp in sorted {
        if supp.range_problem.is_some() || !supp.kind_known {
            continue;
        }
        let Some(token) = supp.kind.as_deref() else {
            continue;
        };
        if let Some(group) = fallow_types::suppress::RuleGroup::parse(token)
            && (supp.stale_unchecked || group.members().iter().all(Rule::is_non_core_stale_kind))
            && seen.insert(group.name())
        {
            stale_unchecked_kinds.push(group.name().to_owned());
        }
        if let Some(kind) = Rule::parse(token)
            && (supp.stale_unchecked || kind.is_non_core_stale_kind())
        {
            let canonical = finding_kind_to_kebab(kind);
            if seen.insert(canonical) {
                stale_unchecked_kinds.push(canonical.to_owned());
            }
        }
    }
}

/// Count this run's stale-suppression findings whose marker identity
/// `(path, line, kind, is_file_level, kind_known)` matches a scoped inventory
/// entry. A JOIN against the stale detector's existing output, never a new
/// detection: missing-reason findings and JSDoc-tag origins are excluded (the
/// former are counted by `without_reason`, the latter do not flow through the
/// active inventory in v1).
fn stale_join_count(sorted: &[&ActiveSuppression], stale: &[StaleSuppression]) -> usize {
    let active_keys: FxHashSet<(&Path, u32, Option<&str>, bool, bool)> = sorted
        .iter()
        .filter(|s| s.range_problem.is_none())
        .map(|s| {
            (
                s.path.as_path(),
                s.comment_line,
                s.kind.as_deref(),
                s.is_file_level,
                s.kind_known,
            )
        })
        .collect();

    stale
        .iter()
        .filter(|entry| !entry.missing_reason)
        .filter(|entry| match &entry.origin {
            SuppressionOrigin::Comment {
                finding_kind,
                is_file_level,
                kind_known,
                ..
            } => active_keys.contains(&(
                entry.path.as_path(),
                entry.line,
                finding_kind.as_deref(),
                *is_file_level,
                *kind_known,
            )),
            SuppressionOrigin::JsdocTag { .. } => false,
        })
        .count()
}

/// Serialize `fallow project suppressions --format json`.
///
/// # Errors
///
/// Returns a serde error when the suppression inventory output cannot be
/// converted to JSON.
pub fn serialize_suppression_inventory_json_output(
    output: SuppressionInventoryOutput,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serialize_named_json_output(output, "suppression-inventory")?;
    attach_telemetry_meta(&mut value, analysis_run_id);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::output::FindingAction;

    fn active(
        path: &str,
        line: u32,
        kind: Option<&str>,
        reason: Option<&str>,
        file_level: bool,
    ) -> ActiveSuppression {
        ActiveSuppression {
            path: PathBuf::from(path),
            kind: kind.map(str::to_owned),
            is_file_level: file_level,
            reason: reason.map(str::to_owned),
            comment_line: line,
            range_end_line: None,
            range_problem: None,
            kind_known: true,
            stale_unchecked: false,
        }
    }

    fn stale(path: &str, line: u32, kind: Option<&str>, missing_reason: bool) -> StaleSuppression {
        StaleSuppression {
            finding_id: None,
            path: PathBuf::from(path),
            line,
            col: 0,
            origin: SuppressionOrigin::Comment {
                finding_kind: kind.map(str::to_owned),
                reason: None,
                is_file_level: false,
                is_range: false,
                kind_known: true,
            },
            missing_reason,
            next_line_kinds: Vec::new(),
            next_line_blank: false,
            evidence: None,
            actions: Vec::<FindingAction>::new(),
            effective_severity: None,
        }
    }

    #[test]
    fn inventory_groups_sorts_and_relativizes() {
        let actives = vec![
            active("/repo/src/b.ts", 9, Some("unused-export"), None, false),
            active(
                "/repo/src/a.ts",
                4,
                Some("unused-export"),
                Some("public compatibility export"),
                false,
            ),
            active("/repo/src/a.ts", 2, None, None, true),
        ];
        let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
            active: &actives,
            stale: &[],
            root: Path::new("/repo"),
            request_outcomes: None,
            stale_unchecked_kinds: Vec::new(),
        });

        assert_eq!(output.summary.total, 3);
        assert_eq!(output.summary.files, 2);
        assert_eq!(output.summary.without_reason, 2);
        assert_eq!(output.files.len(), 2);
        let first = &output.files[0];
        assert_eq!(first.path.to_string_lossy().replace('\\', "/"), "src/a.ts");
        assert_eq!(first.suppressions[0].line, 2);
        assert_eq!(first.suppressions[0].kind, None);
        assert_eq!(first.suppressions[0].level, SuppressionInventoryLevel::File);
        assert_eq!(first.suppressions[1].line, 4);
        assert!(first.suppressions[1].reason_present);
    }

    #[test]
    fn by_kind_sorts_by_count_desc_then_kind() {
        let actives = vec![
            active("/repo/a.ts", 1, Some("unused-export"), None, false),
            active("/repo/a.ts", 3, Some("unused-export"), None, false),
            active("/repo/a.ts", 5, Some("complexity"), None, false),
            active("/repo/a.ts", 7, None, None, false),
        ];
        let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
            active: &actives,
            stale: &[],
            root: Path::new("/repo"),
            request_outcomes: None,
            stale_unchecked_kinds: Vec::new(),
        });

        let by_kind = &output.summary.by_kind;
        assert_eq!(by_kind[0].kind.as_deref(), Some("unused-export"));
        assert_eq!(by_kind[0].count, 2);
        // Ties sort blanket (None) before named kinds.
        assert_eq!(by_kind[1].kind, None);
        assert_eq!(by_kind[2].kind.as_deref(), Some("complexity"));
    }

    #[test]
    fn stale_join_counts_matching_path_and_kind_only() {
        let actives = vec![
            active("/repo/a.ts", 1, Some("unused-export"), None, false),
            active("/repo/b.ts", 1, Some("complexity"), None, false),
        ];
        let stales = vec![
            // Joins: path+kind matches an active marker.
            stale("/repo/a.ts", 1, Some("unused-export"), false),
            // Does not join: missing-reason findings are counted by
            // `without_reason`, not `stale`.
            stale("/repo/a.ts", 1, Some("unused-export"), true),
            // Does not join: no active marker on that path+kind.
            stale("/repo/c.ts", 1, Some("unused-export"), false),
        ];
        let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
            active: &actives,
            stale: &stales,
            root: Path::new("/repo"),
            request_outcomes: None,
            stale_unchecked_kinds: Vec::new(),
        });

        assert_eq!(output.summary.stale, 1);
    }

    #[test]
    fn json_output_uses_output_owned_root_contract() {
        let actives = vec![active(
            "/repo/src/api/client.ts",
            4,
            Some("unused-export"),
            Some("public compatibility export"),
            false,
        )];
        let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
            active: &actives,
            stale: &[],
            root: Path::new("/repo"),
            request_outcomes: None,
            stale_unchecked_kinds: Vec::new(),
        });

        let value = serialize_suppression_inventory_json_output(output, Some("run-suppressions"))
            .expect("suppression inventory output should serialize");

        assert_eq!(value["kind"], "suppression-inventory");
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["files"][0]["path"], "src/api/client.ts");
        let entry = &value["files"][0]["suppressions"][0];
        assert_eq!(entry["line"], 4);
        assert_eq!(entry["kind"], "unused-export");
        assert_eq!(entry["level"], "line");
        assert_eq!(entry["origin"], "comment");
        assert_eq!(entry["reason"], "public compatibility export");
        assert_eq!(entry["reason_present"], true);
        assert_eq!(
            value["_meta"]["telemetry"]["analysis_run_id"],
            "run-suppressions"
        );
    }

    #[test]
    fn blanket_marker_serializes_null_kind() {
        let actives = vec![active("/repo/a.ts", 2, None, None, true)];
        let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
            active: &actives,
            stale: &[],
            root: Path::new("/repo"),
            request_outcomes: None,
            stale_unchecked_kinds: Vec::new(),
        });

        let value = serialize_suppression_inventory_json_output(output, None)
            .expect("suppression inventory output should serialize");

        let entry = &value["files"][0]["suppressions"][0];
        assert!(entry["kind"].is_null(), "blanket kind must stay JSON null");
        assert_eq!(entry["level"], "file");
        assert_eq!(entry["reason_present"], false);
        assert!(entry["reason"].is_null());
        assert!(value["summary"]["by_kind"][0]["kind"].is_null());
        assert!(
            value["summary"].get("stale_unchecked_kinds").is_none(),
            "empty stale_unchecked_kinds must be omitted"
        );
    }

    #[test]
    fn stale_unchecked_kinds_sorts_dedups_and_serializes_when_non_empty() {
        let actives = vec![active(
            "/repo/a.ts",
            2,
            Some("unused-class-member"),
            None,
            false,
        )];
        let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
            active: &actives,
            stale: &[],
            root: Path::new("/repo"),
            request_outcomes: None,
            stale_unchecked_kinds: vec![
                "unused-export".to_owned(),
                "unused-class-member".to_owned(),
                "unused-export".to_owned(),
            ],
        });
        let value = serialize_suppression_inventory_json_output(output, None)
            .expect("suppression inventory output should serialize");
        assert_eq!(
            value["summary"]["stale_unchecked_kinds"],
            serde_json::json!(["unused-class-member", "unused-export"])
        );
    }

    #[test]
    fn non_core_active_kinds_populate_stale_unchecked_kinds_and_skip_range_problems() {
        let mut malformed = active("/repo/b.ts", 1, Some("code-duplication"), None, false);
        malformed.range_problem =
            Some(fallow_types::suppress::RangeMarkerProblemKind::UnclosedStart);
        let actives = vec![
            active("/repo/a.ts", 2, Some("code-duplication"), None, false),
            active("/repo/a.ts", 5, Some("complexity"), None, false),
            active("/repo/a.ts", 8, Some("unused-export"), None, false),
            malformed,
        ];
        let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
            active: &actives,
            stale: &[],
            root: Path::new("/repo"),
            request_outcomes: None,
            stale_unchecked_kinds: vec!["unused-class-member".to_owned()],
        });
        let value = serialize_suppression_inventory_json_output(output, None)
            .expect("suppression inventory output should serialize");
        assert_eq!(
            value["summary"]["stale_unchecked_kinds"],
            serde_json::json!(["code-duplication", "complexity", "unused-class-member"])
        );

        let malformed_only = vec![ActiveSuppression {
            path: PathBuf::from("/repo/b.ts"),
            kind: Some("code-duplication".to_owned()),
            is_file_level: false,
            reason: None,
            comment_line: 1,
            range_end_line: None,
            range_problem: Some(fallow_types::suppress::RangeMarkerProblemKind::UnclosedStart),
            kind_known: true,
            stale_unchecked: false,
        }];
        let malformed_output =
            build_suppression_inventory_output(SuppressionInventoryOutputInput {
                active: &malformed_only,
                stale: &[],
                root: Path::new("/repo"),
                request_outcomes: None,
                stale_unchecked_kinds: Vec::new(),
            });
        let malformed_value = serialize_suppression_inventory_json_output(malformed_output, None)
            .expect("suppression inventory output should serialize");
        assert!(
            malformed_value["summary"]
                .get("stale_unchecked_kinds")
                .is_none(),
            "range-problem markers have no effect and must not populate stale_unchecked_kinds"
        );
    }

    #[test]
    fn stale_join_matches_marker_identity_and_unknown_tokens() {
        let mut unknown = active("/repo/a.ts", 6, Some("bogus-kind"), Some("mixed"), false);
        unknown.kind_known = false;
        let actives = vec![
            active("/repo/a.ts", 6, Some("unused-export"), Some("mixed"), false),
            unknown,
            active("/repo/a.ts", 1, Some("unused-export"), None, true),
        ];
        let stales = vec![
            // Same file and kind, different line: must not join.
            stale("/repo/a.ts", 99, Some("unused-export"), false),
            // Same file, line, and kind, wrong scope (line vs file): must not join.
            stale("/repo/a.ts", 1, Some("unused-export"), false),
            // Exact unknown token identity: joins.
            StaleSuppression {
                origin: SuppressionOrigin::Comment {
                    finding_kind: Some("bogus-kind".to_owned()),
                    reason: Some("mixed".to_owned()),
                    is_file_level: false,
                    is_range: false,
                    kind_known: false,
                },
                ..stale("/repo/a.ts", 6, Some("bogus-kind"), false)
            },
        ];
        let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
            active: &actives,
            stale: &stales,
            root: Path::new("/repo"),
            request_outcomes: None,
            stale_unchecked_kinds: Vec::new(),
        });
        assert_eq!(output.summary.total, 3);
        assert_eq!(output.summary.stale, 1);

        let value = serialize_suppression_inventory_json_output(output, None)
            .expect("suppression inventory output should serialize");
        let entries = value["files"][0]["suppressions"]
            .as_array()
            .expect("suppressions array");
        let unknown_entry = entries
            .iter()
            .find(|e| e["kind"] == "bogus-kind")
            .expect("unknown token entry");
        assert_eq!(unknown_entry["kind_known"], false);
        let known_entry = entries
            .iter()
            .find(|e| e["kind"] == "unused-export" && e["line"] == 6)
            .expect("known token entry");
        assert!(known_entry.get("kind_known").is_none());
    }

    #[test]
    fn skipped_security_markers_populate_stale_unchecked_kinds() {
        let mut skipped = active("/repo/a.ts", 2, Some("weak-crypto"), None, false);
        skipped.stale_unchecked = true;
        let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
            active: &[skipped],
            stale: &[],
            root: Path::new("/repo"),
            request_outcomes: None,
            stale_unchecked_kinds: Vec::new(),
        });
        assert_eq!(
            output.summary.stale_unchecked_kinds,
            vec!["weak-crypto".to_owned()]
        );
    }
}
