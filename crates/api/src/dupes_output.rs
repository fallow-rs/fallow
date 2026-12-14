//! Duplication reports with engine fingerprints and name suggestions.

use std::path::Path;

use fallow_engine::duplicates::{CloneFingerprintSet, dominant_identifier};
use fallow_output::CodeClimateIssue;
use fallow_output::dupes_output::{CloneInputs, CloneMetadata};
use fallow_types::duplicates::{CloneFamily, CloneGroup, CloneInstance, DuplicationReport};
use rayon::prelude::*;

pub use fallow_output::dupes_output::{
    AttributedInstance, CloneDemotionReason, CloneRegionFinding, CloneRegionGrade, CloneRegionSpan,
    set_duplication_audit_attribution, set_duplication_audit_grades,
};

/// The engine supplies report fingerprints and names before the formatter removes fragments.
#[derive(Clone, Debug)]
pub struct EngineCloneMetadata;

impl CloneInputs for EngineCloneMetadata {
    type Group = CloneGroup;
    type Instance = AttributedInstance;
}

impl CloneMetadata for EngineCloneMetadata {
    type Fingerprints = CloneFingerprintSet;

    fn fingerprints(groups: &[CloneGroup]) -> (Self::Fingerprints, Vec<String>) {
        CloneFingerprintSet::from_groups_with_ordered(groups)
    }

    fn fingerprint_for_parts(
        set: &Self::Fingerprints,
        instances: &[CloneInstance],
        token_count: usize,
        line_count: usize,
    ) -> String {
        set.fingerprint_for_parts(instances, token_count, line_count)
    }

    fn dominant_identifier(group: &CloneGroup) -> Option<String> {
        dominant_identifier(group)
    }

    fn map_groups(
        groups: &[CloneGroup],
        ordered: Vec<String>,
        build: impl Fn(&CloneGroup, String) -> CloneGroupFinding + Sync + Send,
    ) -> Vec<CloneGroupFinding> {
        groups
            .par_iter()
            .zip(ordered)
            .map(|(group, key)| build(group, key))
            .collect()
    }

    fn map_families(
        families: &[CloneFamily],
        build: impl Fn(&CloneFamily) -> CloneFamilyFinding + Sync + Send,
    ) -> Vec<CloneFamilyFinding> {
        families.par_iter().map(build).collect()
    }
}

/// The [`AttributedCloneGroup`](fallow_output::dupes_output::AttributedCloneGroup) contract with engine clone metadata.
pub type AttributedCloneGroup =
    fallow_output::dupes_output::AttributedCloneGroup<EngineCloneMetadata>;
/// The [`AttributedCloneGroupFinding`](fallow_output::dupes_output::AttributedCloneGroupFinding) contract with engine clone metadata.
pub type AttributedCloneGroupFinding =
    fallow_output::dupes_output::AttributedCloneGroupFinding<EngineCloneMetadata>;
/// The [`CloneGroupFinding`](fallow_output::dupes_output::CloneGroupFinding) contract with engine clone metadata.
pub type CloneGroupFinding = fallow_output::dupes_output::CloneGroupFinding<EngineCloneMetadata>;
/// The [`CloneFamilyFinding`](fallow_output::dupes_output::CloneFamilyFinding) contract with engine clone metadata.
pub type CloneFamilyFinding = fallow_output::dupes_output::CloneFamilyFinding<EngineCloneMetadata>;
/// The [`DuplicationGroup`](fallow_output::dupes_output::DuplicationGroup) contract with engine clone metadata.
pub type DuplicationGroup = fallow_output::dupes_output::DuplicationGroup<EngineCloneMetadata>;
/// The [`DuplicationGrouping`](fallow_output::dupes_output::DuplicationGrouping) contract with engine clone metadata.
pub type DuplicationGrouping =
    fallow_output::dupes_output::DuplicationGrouping<EngineCloneMetadata>;
/// The [`DupesReportPayload`](fallow_output::dupes_output::DupesReportPayload) contract with engine clone metadata.
pub type DupesReportPayload = fallow_output::dupes_output::DupesReportPayload<EngineCloneMetadata>;
/// The [`CombinedDupesSection`](fallow_output::dupes_output::CombinedDupesSection) contract with engine clone metadata.
pub type CombinedDupesSection =
    fallow_output::dupes_output::CombinedDupesSection<EngineCloneMetadata>;

/// Build CodeClimate issues from duplication analysis results.
#[must_use]
pub fn build_duplication_codeclimate(
    report: &DuplicationReport,
    root: &Path,
) -> Vec<CodeClimateIssue> {
    let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
    fallow_output::dupes_output::build_duplication_codeclimate(report, root, |group| {
        fingerprints.fingerprint_for_group(group)
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use fallow_output::{
        CloneFamilyActionType, CloneGroupActionType, CodeClimateSeverity,
        codeclimate_fingerprint_hash,
    };
    use fallow_types::duplicates::{
        CloneInstance, CloneLocation, DuplicationStats, RefactoringKind, RefactoringSuggestion,
    };

    use super::*;

    const TEST_FINGERPRINT: &str = "dup:00000000";

    fn instance(path: &str) -> CloneInstance {
        CloneInstance {
            is_symlink: false,
            file: PathBuf::from(path),
            start_line: 1,
            end_line: 10,
            start_col: 0,
            end_col: 0,
            fragment: String::new(),
            added: None,
        }
    }

    fn group(instances: usize) -> CloneGroup {
        CloneGroup {
            instances: (0..instances)
                .map(|i| instance(&format!("/root/file_{i}.ts")))
                .collect(),
            token_count: 100,
            line_count: 20,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }
    }

    fn report_with_fragment(fragment: &str) -> DuplicationReport {
        let mut clones = group(2);
        for instance in &mut clones.instances {
            instance.fragment = fragment.to_owned();
        }
        DuplicationReport {
            clone_groups: vec![clones],
            near_clone_groups: Vec::new(),
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        }
    }

    fn codeclimate_fingerprints(fragment: &str) -> Vec<String> {
        build_duplication_codeclimate(&report_with_fragment(fragment), Path::new("/root"))
            .into_iter()
            .map(|issue| issue.fingerprint)
            .collect()
    }

    /// The prefix holds more than 64 characters, so each `\r` moves a later
    /// character out of a raw 64-character prefix.
    const LF_FRAGMENT: &str = "export function total(items) {\n  let sum = 0;\n  for (const item of items) {\n    sum += item.price;\n  }\n  return sum;\n}\n";

    #[test]
    fn codeclimate_clone_fingerprints_ignore_crlf_line_endings() {
        let crlf = LF_FRAGMENT.replace('\n', "\r\n");
        assert_eq!(
            codeclimate_fingerprints(LF_FRAGMENT),
            codeclimate_fingerprints(&crlf)
        );
    }

    #[test]
    fn codeclimate_clone_fingerprints_keep_the_lf_hash() {
        let prefix: String = LF_FRAGMENT.chars().take(64).collect();
        let expected: Vec<String> = ["file_0.ts", "file_1.ts"]
            .iter()
            .map(|path| {
                codeclimate_fingerprint_hash(&[
                    "fallow/code-duplication",
                    path,
                    "1",
                    "100",
                    "20",
                    &prefix,
                ])
            })
            .collect();
        assert_eq!(codeclimate_fingerprints(LF_FRAGMENT), expected);
    }

    fn grade(levels: &[&'static str]) -> fallow_output::CloneGroupSarifGrade {
        fallow_output::CloneGroupSarifGrade {
            introduced: Some(true),
            added: vec![None; levels.len()],
            levels: levels.to_vec(),
        }
    }

    fn two_group_report() -> DuplicationReport {
        DuplicationReport {
            clone_groups: vec![group(2), group(3)],
            near_clone_groups: Vec::new(),
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        }
    }

    /// A stale `code-duplication` marker. Its issue comes after the clone
    /// issues, with `major` severity.
    fn stale_marker() -> fallow_types::results::StaleSuppression {
        fallow_types::results::StaleSuppression {
            finding_id: None,
            path: PathBuf::from("/root/stale.ts"),
            line: 3,
            col: 0,
            origin: fallow_types::results::SuppressionOrigin::Comment {
                issue_kind: Some("code-duplication".to_owned()),
                reason: None,
                is_file_level: false,
                is_range: false,
                kind_known: true,
            },
            missing_reason: false,
            next_line_kinds: Vec::new(),
            next_line_blank: false,
            evidence: None,
            actions: fallow_types::results::StaleSuppression::actions_for(false),
            effective_severity: Some(fallow_types::output_dead_code::EffectiveSeverity::Error),
        }
    }

    #[test]
    fn duplication_audit_grades_set_the_severity_of_each_instance() {
        let mut report = two_group_report();
        report.stale_suppressions.push(stale_marker());
        let root = Path::new("/root");
        let plain = build_duplication_codeclimate(&report, root);
        let mut issues = plain.clone();
        set_duplication_audit_grades(
            &mut issues,
            &report,
            &[
                grade(&["note", "error"]),
                grade(&["warning", "note", "warning"]),
            ],
        );
        let severities: Vec<_> = issues
            .iter()
            .map(|issue| (issue.check_name.as_str(), issue.severity))
            .collect();
        assert_eq!(
            severities,
            [
                ("fallow/code-duplication", CodeClimateSeverity::Info),
                ("fallow/code-duplication", CodeClimateSeverity::Major),
                ("fallow/code-duplication", CodeClimateSeverity::Minor),
                ("fallow/code-duplication", CodeClimateSeverity::Info),
                ("fallow/code-duplication", CodeClimateSeverity::Minor),
                ("fallow/stale-suppression", CodeClimateSeverity::Major),
            ]
        );
        for (graded, original) in issues.iter().zip(&plain) {
            assert_eq!(graded.fingerprint, original.fingerprint);
        }
    }

    #[test]
    fn duplication_audit_grade_with_fewer_levels_keeps_the_rest_of_its_group() {
        let mut report = two_group_report();
        report.stale_suppressions.push(stale_marker());
        let mut issues = build_duplication_codeclimate(&report, Path::new("/root"));
        set_duplication_audit_grades(
            &mut issues,
            &report,
            &[grade(&["note"]), grade(&["note", "note", "note"])],
        );
        let severities: Vec<_> = issues.iter().map(|issue| issue.severity).collect();
        assert_eq!(
            severities,
            [
                CodeClimateSeverity::Info,
                CodeClimateSeverity::Minor,
                CodeClimateSeverity::Info,
                CodeClimateSeverity::Info,
                CodeClimateSeverity::Info,
                CodeClimateSeverity::Major,
            ]
        );
    }

    #[test]
    fn duplication_audit_grades_of_another_report_keep_the_severity() {
        let report = two_group_report();
        let mut issues = build_duplication_codeclimate(&report, Path::new("/root"));
        set_duplication_audit_grades(&mut issues, &report, &[grade(&["error", "error"])]);
        assert!(
            issues
                .iter()
                .all(|issue| issue.severity == CodeClimateSeverity::Minor)
        );
    }

    #[test]
    fn duplication_audit_attribution_follows_each_group() {
        use fallow_output::AuditFindingAttribution as A;
        let report = DuplicationReport {
            clone_groups: vec![group(2), group(3)],
            near_clone_groups: Vec::new(),
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        let root = Path::new("/root");
        let plain = build_duplication_codeclimate(&report, root);
        let mut issues = plain.clone();
        set_duplication_audit_attribution(&mut issues, &report, [false, true]);
        let attributions: Vec<_> = issues
            .iter()
            .map(|issue| issue.audit.map(|context| context.attribution))
            .collect();
        assert_eq!(
            attributions,
            [
                Some(A::Inherited),
                Some(A::Inherited),
                Some(A::Introduced),
                Some(A::Introduced),
                Some(A::Introduced),
            ]
        );
        for (with, without) in issues.iter().zip(&plain) {
            assert_eq!(with.fingerprint, without.fingerprint);
            assert_eq!(
                serde_json::to_value(with).expect("issue serializes"),
                serde_json::to_value(without).expect("issue serializes"),
                "the wire shape does not carry the attribution"
            );
        }
    }

    #[test]
    fn clone_group_finding_position_0_is_extract_shared() {
        let finding = CloneGroupFinding::with_fingerprint(group(2), TEST_FINGERPRINT.to_string());
        assert_eq!(finding.actions.len(), 3);
        assert_eq!(finding.actions[0].kind, CloneGroupActionType::ExtractShared);
        assert_eq!(finding.actions[1].kind, CloneGroupActionType::SuppressLine);
        assert_eq!(finding.actions[2].kind, CloneGroupActionType::SuppressRange);
        assert!(finding.introduced.is_none());
        assert!(finding.demotion_reason.is_none());
    }

    #[test]
    fn clone_group_finding_omits_audit_only_fields_outside_audit() {
        // `fallow dupes --format json` serializes findings straight from Rust;
        // the audit-only `introduced` / `demotion_reason` keys must not appear.
        let finding = CloneGroupFinding::with_fingerprint(group(2), TEST_FINGERPRINT.to_string());
        let value = serde_json::to_value(&finding).expect("finding serializes");
        assert!(value.get("introduced").is_none());
        assert!(value.get("demotion_reason").is_none());
    }

    #[test]
    fn suppressed_fragments_leave_locations_and_fingerprints_intact() {
        let mut with_text = group(2);
        for (index, instance) in with_text.instances.iter_mut().enumerate() {
            instance.fragment = format!("const shared{index} = compute(input);");
        }
        let family = CloneFamily {
            files: vec![PathBuf::from("/root/file_0.ts")],
            groups: vec![with_text.clone()],
            total_duplicated_lines: 20,
            total_duplicated_tokens: 100,
            suggestions: Vec::new(),
        };
        let report = DuplicationReport {
            clone_groups: vec![with_text],
            near_clone_groups: Vec::new(),
            clone_families: vec![family],
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };

        let kept = DupesReportPayload::from_report_with_fragments(&report, true);
        let dropped = DupesReportPayload::from_report_with_fragments(&report, false);

        assert_eq!(
            kept.clone_groups[0].fingerprint, dropped.clone_groups[0].fingerprint,
            "fingerprints are computed before the text is dropped"
        );

        let kept_value = serde_json::to_value(&kept).expect("payload serializes");
        assert!(kept_value["clone_groups"][0]["instances"][0]["fragment"].is_string());

        let value = serde_json::to_value(&dropped).expect("payload serializes");
        let instance = &value["clone_groups"][0]["instances"][0];
        assert!(
            instance.get("fragment").is_none(),
            "the verbatim source text must be absent, not empty"
        );
        assert!(instance.get("file").is_some());
        assert!(instance.get("start_line").is_some());
        assert!(instance.get("end_col").is_some());
        assert!(
            value["clone_families"][0]["groups"][0]["instances"][0]
                .get("fragment")
                .is_none(),
            "nested clone-family copies carry the same text and must be dropped too"
        );
    }

    #[test]
    fn clone_demotion_reason_wire_name_matches_serde_representation() {
        let reason = CloneDemotionReason::NoAddedLines;
        assert_eq!(
            serde_json::to_value(reason).expect("reason serializes"),
            serde_json::Value::String(reason.wire_name())
        );
        assert_eq!(reason.wire_name(), "no-added-lines");
    }

    #[test]
    fn attributed_clone_group_finding_actions_match_clone_group_shape() {
        let attributed = AttributedCloneGroup {
            primary_owner: "src".to_string(),
            token_count: 100,
            line_count: 20,
            similarity: None,
            location: CloneLocation::Source,
            instances: vec![
                AttributedInstance {
                    instance: instance("/root/src/a.ts"),
                    owner: "src".to_string(),
                },
                AttributedInstance {
                    instance: instance("/root/src/b.ts"),
                    owner: "src".to_string(),
                },
            ],
        };
        let finding =
            AttributedCloneGroupFinding::with_fingerprint(attributed, TEST_FINGERPRINT.to_string());
        assert_eq!(finding.actions.len(), 3);
        assert_eq!(finding.actions[0].kind, CloneGroupActionType::ExtractShared);
        assert_eq!(finding.actions[1].kind, CloneGroupActionType::SuppressLine);
        assert_eq!(finding.actions[2].kind, CloneGroupActionType::SuppressRange);
    }

    #[test]
    fn clone_group_finding_surfaces_dominant_identifier() {
        let fragment = "function parseCsv() { parseCsv(); parseCsv(); return parseCsv; }";
        let g = CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("/root/a.ts"),
                    start_line: 1,
                    end_line: 3,
                    start_col: 0,
                    end_col: 0,
                    fragment: fragment.to_string(),
                    added: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("/root/b.ts"),
                    start_line: 1,
                    end_line: 3,
                    start_col: 0,
                    end_col: 0,
                    fragment: fragment.to_string(),
                    added: None,
                },
            ],
            token_count: 100,
            line_count: 3,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        };
        let finding = CloneGroupFinding::with_fingerprint(g, TEST_FINGERPRINT.to_string());
        assert_eq!(finding.suggested_name.as_deref(), Some("parseCsv"));
    }

    #[test]
    fn clone_family_finding_position_0_is_extract_shared_then_suggestions_then_suppress() {
        let family = CloneFamily {
            files: vec![PathBuf::from("/root/a.ts"), PathBuf::from("/root/b.ts")],
            groups: vec![group(2), group(2)],
            total_duplicated_lines: 40,
            total_duplicated_tokens: 200,
            suggestions: vec![
                RefactoringSuggestion {
                    kind: RefactoringKind::ExtractFunction,
                    description: "Extract helper".to_string(),
                    estimated_savings: 10,
                },
                RefactoringSuggestion {
                    kind: RefactoringKind::ExtractModule,
                    description: "Extract module".to_string(),
                    estimated_savings: 30,
                },
            ],
        };
        let fingerprints = CloneFingerprintSet::from_groups(&family.groups);
        let finding = CloneFamilyFinding::with_fingerprints(family, &fingerprints);
        assert_eq!(finding.actions.len(), 4);
        assert_eq!(
            finding.actions[0].kind,
            CloneFamilyActionType::ExtractShared
        );
        assert_eq!(
            finding.actions[1].kind,
            CloneFamilyActionType::ApplySuggestion
        );
        assert_eq!(finding.actions[1].description, "Extract helper");
        assert_eq!(
            finding.actions[2].kind,
            CloneFamilyActionType::ApplySuggestion
        );
        assert_eq!(finding.actions[2].description, "Extract module");
        assert_eq!(finding.actions[3].kind, CloneFamilyActionType::SuppressLine);
        assert_eq!(finding.groups.len(), 2);
        for inner in &finding.groups {
            assert_eq!(inner.actions.len(), 3);
            assert_eq!(inner.actions[0].kind, CloneGroupActionType::ExtractShared);
            assert_eq!(inner.actions[1].kind, CloneGroupActionType::SuppressLine);
            assert_eq!(inner.actions[2].kind, CloneGroupActionType::SuppressRange);
        }
    }

    #[test]
    fn clone_family_finding_with_no_suggestions_emits_two_actions() {
        let family = CloneFamily {
            files: vec![PathBuf::from("/root/a.ts")],
            groups: vec![group(2)],
            total_duplicated_lines: 20,
            total_duplicated_tokens: 100,
            suggestions: Vec::new(),
        };
        let fingerprints = CloneFingerprintSet::from_groups(&family.groups);
        let finding = CloneFamilyFinding::with_fingerprints(family, &fingerprints);
        assert_eq!(finding.actions.len(), 2);
        assert_eq!(
            finding.actions[0].kind,
            CloneFamilyActionType::ExtractShared
        );
        assert_eq!(finding.actions[1].kind, CloneFamilyActionType::SuppressLine);
    }

    #[test]
    fn payload_from_report_wraps_all_findings() {
        let report = DuplicationReport {
            clone_groups: vec![group(2), group(3)],
            near_clone_groups: Vec::new(),
            clone_families: vec![CloneFamily {
                files: vec![PathBuf::from("/root/a.ts")],
                groups: vec![group(2)],
                total_duplicated_lines: 20,
                total_duplicated_tokens: 100,
                suggestions: Vec::new(),
            }],
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        let payload = DupesReportPayload::from_report(&report);
        assert_eq!(payload.clone_groups.len(), 2);
        assert_eq!(payload.clone_families.len(), 1);
        for finding in &payload.clone_groups {
            assert_eq!(finding.actions.len(), 3);
        }
        assert_eq!(payload.clone_families[0].actions.len(), 2);
    }

    #[test]
    fn family_reuse_distinguishes_raw_path_spellings() {
        let make_group = |path: &str| CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from(path),
                    start_line: 1,
                    end_line: 10,
                    start_col: 0,
                    end_col: 1,
                    fragment: "const sharedValue = 1;".to_string(),
                    added: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("src/b.ts"),
                    start_line: 1,
                    end_line: 10,
                    start_col: 0,
                    end_col: 1,
                    fragment: "const sharedValue = 1;".to_string(),
                    added: None,
                },
            ],
            token_count: 50,
            line_count: 10,
            similarity: None,
            location: CloneLocation::Source,
        };
        let canonical = make_group("src/a.ts");
        let dotted = make_group("src/./a.ts");
        let report = DuplicationReport {
            clone_groups: vec![canonical, dotted.clone()],
            near_clone_groups: Vec::new(),
            clone_families: vec![CloneFamily {
                files: vec![PathBuf::from("src/./a.ts"), PathBuf::from("src/b.ts")],
                groups: vec![dotted],
                total_duplicated_lines: 10,
                total_duplicated_tokens: 50,
                suggestions: Vec::new(),
            }],
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };

        for include_fragments in [true, false] {
            let payload =
                DupesReportPayload::from_report_with_fragments(&report, include_fragments);
            let family_group = &payload.clone_families[0].groups[0];
            assert_eq!(
                family_group.group.instances[0].file.as_os_str(),
                OsStr::new("src/./a.ts")
            );
            assert_eq!(
                family_group.fingerprint,
                payload.clone_groups[1].fingerprint
            );
            assert_ne!(
                payload.clone_groups[0].fingerprint,
                payload.clone_groups[1].fingerprint
            );
        }
    }

    #[test]
    fn duplication_codeclimate_uses_relative_normalized_paths() {
        let report = DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("/root/app/[id]/page.tsx"),
                    start_line: 4,
                    end_line: 8,
                    start_col: 0,
                    end_col: 0,
                    fragment: "const duplicate = 1;".to_string(),
                    added: None,
                }],
                token_count: 42,
                line_count: 5,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            }],
            near_clone_groups: Vec::new(),
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };

        let issues = build_duplication_codeclimate(&report, Path::new("/root"));

        assert_eq!(issues.len(), 1);
        let issue = &issues[0];
        assert_eq!(issue.check_name, "fallow/code-duplication");
        assert_eq!(issue.location.path, "app/%5Bid%5D/page.tsx");
        assert_eq!(issue.location.lines.begin, 4);
        assert_eq!(issue.categories, vec!["Duplication"]);
        assert!(
            issue.description.contains("(clone group dup:"),
            "{}",
            issue.description
        );
        assert_eq!(issue.location.lines.end, Some(8));
    }
}
