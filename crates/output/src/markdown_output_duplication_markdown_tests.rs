use std::path::{Path, PathBuf};

use fallow_types::duplication::{
    CloneFamily, CloneGroup, CloneInstance, DuplicationReport, DuplicationStats,
};

use super::build_duplication_markdown;

fn capped_report(shown: usize, corpus_groups: usize, corpus_families: usize) -> DuplicationReport {
    let group = |n: usize| CloneGroup {
        instances: vec![CloneInstance {
            is_symlink: false,
            file: PathBuf::from(format!("/project/src/a{n}.ts")),
            start_line: 1,
            end_line: 4,
            start_col: 0,
            end_col: 10,
            fragment: "const a = 1;".to_string(),
            added: None,
            token_end: None,
        }],
        token_count: 8,
        line_count: 4,
        similarity: None,
        ..Default::default()
    };
    let family = |n: usize| CloneFamily {
        files: vec![PathBuf::from(format!("/project/src/a{n}.ts"))],
        groups: vec![group(n)],
        total_duplicated_lines: 4,
        total_duplicated_tokens: 8,
        suggestions: Vec::new(),
    };
    DuplicationReport {
        clone_groups: (0..shown).map(group).collect(),
        near_clone_groups: Vec::new(),
        clone_families: (0..shown.min(corpus_families)).map(family).collect(),
        mirrored_directories: Vec::new(),
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        test_harness_profile: None,
        stats: DuplicationStats {
            clone_groups: corpus_groups,
            clone_families: corpus_families,
            clone_instances: corpus_groups,
            total_files: 40,
            files_with_clones: 12,
            total_lines: 1000,
            duplicated_lines: 252,
            total_tokens: 5000,
            duplicated_tokens: 1200,
            duplication_percentage: 25.2,
            ..DuplicationStats::default()
        },
    }
}

// The heading and the duplication rate beside it are read as one sentence
// about one scope, so a capped listing must not rewrite the heading.
#[test]
fn a_capped_listing_still_names_the_measured_corpus() {
    let md = build_duplication_markdown(&capped_report(3, 251, 163), Path::new("/project"));
    assert!(
        md.starts_with("## Fallow: 251 clone groups found (25.2% duplication)"),
        "got: {md}"
    );
    assert!(
            md.contains("_Listing 3 of them; 248 more clone groups and 160 more clone families withheld by a display limit._"),
            "got: {md}"
        );
}

// An untruncated run must render exactly as before, note included.
#[test]
fn an_untruncated_listing_carries_no_omission_note() {
    let md = build_duplication_markdown(&capped_report(3, 3, 0), Path::new("/project"));
    assert!(
        md.starts_with("## Fallow: 3 clone groups found (25.2% duplication)"),
        "got: {md}"
    );
    assert!(!md.contains("withheld by a display limit"), "got: {md}");
    assert!(!md.contains("### Near matches"), "got: {md}");
}

#[test]
fn near_matches_follow_families_and_leave_clone_totals_unchanged() {
    let mut report = capped_report(3, 3, 1);
    report.near_clone_groups.push(CloneGroup {
        instances: ["b.ts", "c.ts"]
            .map(|name| CloneInstance {
                file: Path::new("/project/src").join(name),
                start_line: 2,
                end_line: 11,
                ..CloneInstance::default()
            })
            .into(),
        line_count: 10,
        similarity: Some(0.85),
        ..CloneGroup::default()
    });

    let md = build_duplication_markdown(&report, Path::new("/project"));
    assert!(
        md.starts_with("## Fallow: 3 clone groups found (25.2% duplication)\n"),
        "{md}"
    );
    let (before, near) = md.split_once("### Near matches\n\n").expect("near matches");
    assert!(before.contains("### Clone Families"), "{md}");
    assert!(
        near.contains("**Near match 1** (10 lines, 2 instances, 85% similar)"),
        "{md}"
    );
    assert!(
        near.ends_with("**Summary:** 252 duplicated lines (25.2%) across 12 files\n"),
        "{md}"
    );
}

#[test]
fn near_only_test_harness_profile_renders_near_matches() {
    let report = DuplicationReport {
        test_harness_profile: Some(Box::new(
            fallow_types::duplication::TestHarnessDuplicationProfile {
                report_only: true,
                clone_groups: Vec::new(),
                near_clone_groups: vec![CloneGroup {
                    instances: vec![
                        CloneInstance {
                            file: PathBuf::from("/project/tests/a.test.ts"),
                            start_line: 1,
                            end_line: 10,
                            ..CloneInstance::default()
                        },
                        CloneInstance {
                            file: PathBuf::from("/project/tests/b.test.ts"),
                            start_line: 1,
                            end_line: 11,
                            ..CloneInstance::default()
                        },
                    ],
                    token_count: 40,
                    line_count: 11,
                    similarity: Some(0.85),
                    drifted: true,
                    drift_score: Some(0.15),
                    location: fallow_types::duplication::CloneLocation::Test,
                    ..CloneGroup::default()
                }],
                stats: DuplicationStats::default(),
                mixed_test_files: Vec::new(),
            },
        )),
        ..DuplicationReport::default()
    };

    let md = build_duplication_markdown(&report, Path::new("/project"));
    assert_eq!(
        md,
        concat!(
            "## Fallow: no code duplication found\n\n",
            "### Test Harness Duplication (report-only, non-gating)\n\n",
            "_1 test near match (excluded from duplication percentage)_\n\n",
            "**Test near match 1** (11 lines, 2 instances, drifted)\n\n",
            "- `tests/a.test.ts:1-10`\n",
            "- `tests/b.test.ts:1-11`\n\n",
        )
    );
}
