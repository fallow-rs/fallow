//! Behavior tests for stale `code-duplication` markers (issue #5406).

use std::path::Path;

use super::range_tests::{function, write_files};
use super::*;

const START: &str = "// fallow-ignore-start code-duplication -- kept";
const END: &str = "// fallow-ignore-end code-duplication";
const FILE_MARKER: &str = "// fallow-ignore-file code-duplication -- kept";

/// `file:line` of each stale marker.
fn stale(root: &Path, report: &DuplicationReport) -> Vec<String> {
    report
        .stale_suppressions
        .iter()
        .map(|finding| {
            let file = finding.path.strip_prefix(root).unwrap_or(&finding.path);
            format!(
                "{}:{}",
                file.to_string_lossy().replace('\\', "/"),
                finding.line
            )
        })
        .collect()
}

/// Two functions that are a near clone and no exact clone.
fn near_pair() -> (String, String) {
    let prefix = "export function calculate(input: number): number {\n  const doubled = input * 2;\n  const normalized = doubled + input;\n";
    let suffix = "\n  const bounded = Math.max(adjusted, 0);\n  const rounded = Math.round(bounded);\n  const weighted = rounded * normalized;\n  const clamped = Math.min(weighted, 1000);\n  const staged = clamped + doubled;\n  const balanced = staged - input;\n  const projected = balanced * 2;\n  const limited = Math.min(projected, 2000);\n  const restored = limited + normalized;\n  const checked = Math.max(restored, doubled);\n  const combined = checked + bounded;\n  const smoothed = Math.round(combined / 2);\n  const finalized = smoothed + staged;\n  return finalized + normalized;\n}\n";
    (
        format!("{prefix}  const adjusted = normalized + 2;{suffix}"),
        format!(
            "{prefix}  const offset = normalized > 10 ? 3 : 2;\n  const adjusted = normalized + offset;{suffix}"
        ),
    )
}

/// `min_tokens` is above the longest exact run of [`near_pair`], so only
/// near detection finds the pair.
fn near_config() -> DuplicationConfig {
    DuplicationConfig {
        near: true,
        min_tokens: 130,
        min_lines: 3,
        ..DuplicationConfig::default()
    }
}

#[test]
fn markers_on_a_near_clone_are_not_stale() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (first, second) = near_pair();
    let ranged = format!("{START}\n{second}{END}\n");
    let file_marked = format!("{FILE_MARKER}\n{second}");

    // One marker file at a time: two copies of `second` are an exact clone.
    for marked in [&ranged, &file_marked] {
        let files = write_files(dir.path(), &[("a.ts", &first), ("b.ts", marked)]);

        let report = find_duplication(dir.path(), &files, &near_config());

        assert!(
            stale(dir.path(), &report).is_empty(),
            "{marked}: {:?}",
            stale(dir.path(), &report)
        );
    }
}

#[test]
fn near_clone_markers_are_stale_without_near_detection() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (first, second) = near_pair();
    let ranged = format!("{START}\n{second}{END}\n");
    let files = write_files(dir.path(), &[("a.ts", &first), ("b.ts", &ranged)]);
    let config = DuplicationConfig {
        near: false,
        ..near_config()
    };

    let report = find_duplication(dir.path(), &files, &config);

    assert_eq!(stale(dir.path(), &report), vec!["b.ts:1"]);
}

/// A next-line marker whose clone partner a file marker hides is used: the
/// clone exists without the markers.
#[test]
fn next_line_marker_counts_a_partner_that_a_file_marker_hides() {
    let dir = tempfile::tempdir().expect("temp dir");
    let body = function("shared", 1);
    let next_line = format!("// fallow-ignore-next-line code-duplication -- kept\n{body}");
    let file_marked = format!("{FILE_MARKER}\n{body}");
    let files = write_files(dir.path(), &[("a.ts", &next_line), ("b.ts", &file_marked)]);

    let report = find_duplication(dir.path(), &files, &DuplicationConfig::default());

    assert!(report.clone_groups.is_empty());
    assert!(
        stale(dir.path(), &report).is_empty(),
        "{:?}",
        stale(dir.path(), &report)
    );
}

/// A file marker hides the file from the statistics, as before.
#[test]
fn file_marked_file_stays_out_of_the_statistics() {
    let dir = tempfile::tempdir().expect("temp dir");
    let body = function("shared", 1);
    let file_marked = format!("{FILE_MARKER}\n{body}");
    let files = write_files(
        dir.path(),
        &[("a.ts", &body), ("b.ts", &body), ("c.ts", &file_marked)],
    );

    let report = find_duplication(dir.path(), &files, &DuplicationConfig::default());

    assert_eq!(report.stats.total_files, 2);
    assert_eq!(report.clone_groups.len(), 1);
    assert_eq!(report.clone_groups[0].instances.len(), 2);
    assert!(stale(dir.path(), &report).is_empty());
}

/// The shingle prefilter of a large corpus keeps the partner of a marker
/// file, and drops the marker files that share no shingle.
#[test]
fn shingle_prefilter_keeps_the_marker_partners() {
    let dir = tempfile::tempdir().expect("temp dir");
    let body = function("shared", 1);
    let file_marked = format!("{FILE_MARKER}\n{body}");
    let lonely = format!(
        "{FILE_MARKER}\nexport const lonely = [{}];\n",
        (0..40)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let files = write_files(
        dir.path(),
        &[("a.ts", &body), ("b.ts", &file_marked), ("c.ts", &lonely)],
    );
    let config = DuplicationConfig {
        min_corpus_size_for_shingle_filter: 0,
        min_tokens: 30,
        ..DuplicationConfig::default()
    };

    let report = find_duplication(dir.path(), &files, &config);

    assert_eq!(stale(dir.path(), &report), vec!["c.ts:1"]);
}

#[test]
fn warm_token_cache_keeps_the_file_marker_usage() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cache = tempfile::tempdir().expect("cache dir");
    let body = function("shared", 1);
    let used = format!("{FILE_MARKER}\n{body}");
    let unused = format!(
        "{FILE_MARKER}\n{}",
        function("other", 7).replace("factor", "scale")
    );
    let files = write_files(
        dir.path(),
        &[("a.ts", &body), ("b.ts", &used), ("c.ts", &unused)],
    );
    let config = DuplicationConfig {
        min_corpus_size_for_token_cache: 0,
        ..DuplicationConfig::default()
    };

    let cold = detect_duplication(dir.path(), &files, &config, None, Some(cache.path())).report;
    let warm = detect_duplication(dir.path(), &files, &config, None, Some(cache.path())).report;

    for report in [&cold, &warm] {
        assert_eq!(stale(dir.path(), report), vec!["c.ts:1"]);
        assert_eq!(report.stats.total_files, 1);
    }
}

#[test]
fn focus_run_reports_only_the_markers_of_focus_files() {
    let dir = tempfile::tempdir().expect("temp dir");
    let marker = "// fallow-ignore-next-line code-duplication\nexport const one = 1;\n";
    let files = write_files(dir.path(), &[("a.ts", marker), ("b.ts", marker)]);
    let focus: FxHashSet<PathBuf> = std::iter::once(dir.path().join("a.ts")).collect();

    let report = detect_duplication(
        dir.path(),
        &files,
        &DuplicationConfig::default(),
        Some(&focus),
        None,
    )
    .report;

    assert_eq!(stale(dir.path(), &report), vec!["a.ts:1"]);
}

#[test]
fn turned_off_check_reports_no_marker() {
    let dir = tempfile::tempdir().expect("temp dir");
    let marker = "// fallow-ignore-file code-duplication\nexport const one = 1;\n";
    let files = write_files(dir.path(), &[("a.ts", marker)]);
    let config = DuplicationConfig {
        check_stale_markers: false,
        ..DuplicationConfig::default()
    };

    let report = find_duplication(dir.path(), &files, &config);

    assert!(report.stale_suppressions.is_empty());
}

/// Issue #5580: a `stale-suppression` comment hides the stale finding of the
/// `code-duplication` marker below it, in a small file and in a file with a
/// clone. A file-level comment hides each stale marker of its file.
#[test]
fn stale_suppression_comment_hides_a_stale_marker() {
    let dir = tempfile::tempdir().expect("temp dir");
    let hide = "// fallow-ignore-next-line stale-suppression";
    let stale_marker = "// fallow-ignore-next-line code-duplication";
    let body = function("shared", 1);
    let small = format!("{hide}\n{stale_marker}\nexport const one = 1;\n");
    let with_clone = format!("{body}{hide}\n{stale_marker}\nexport const two = 2;\n");
    let file_level = format!(
        "// fallow-ignore-file stale-suppression\n{stale_marker}\nexport const three = 3;\n"
    );
    let plain = format!("{stale_marker}\nexport const four = 4;\n");
    let files = write_files(
        dir.path(),
        &[
            ("a.ts", &small),
            ("b.ts", &with_clone),
            ("c.ts", &body),
            ("d.ts", &file_level),
            ("e.ts", &plain),
        ],
    );

    let report = find_duplication(dir.path(), &files, &DuplicationConfig::default());

    assert_eq!(report.clone_groups.len(), 1);
    assert_eq!(stale(dir.path(), &report), vec!["e.ts:1"]);
}

/// When near detection is active in strict mode, a file-suppressed near clone
/// can share no exact token shingle with its renamed partner. The check pass
/// must keep the full unmasked corpus so the valid marker is not reported stale.
#[test]
fn near_check_pass_keeps_renamed_partner_under_shingle_filter() {
    let dir = tempfile::tempdir().expect("temp dir");
    let first = format!(
        "{FILE_MARKER}\n\
export function computeAlpha(alphaInput: number): number {{\n\
    const alphaStep = alphaInput * 2;\n\
    const alphaShift = alphaStep + 10;\n\
    const alphaScale = alphaShift - 3;\n\
    const alphaFinal = alphaScale / 4;\n\
    return alphaFinal + 1;\n\
}}\n"
    );
    let partner = "\
export function computeBeta(betaInput: number): number {\n\
    const betaStep = betaInput * 2;\n\
    const betaShift = betaStep + 10;\n\
    const betaScale = betaShift - 3;\n\
    const betaFinal = betaScale / 4;\n\
    return betaFinal + 1;\n\
}\n";
    let files = write_files(
        dir.path(),
        &[("suppressed.ts", &first), ("partner.ts", partner)],
    );
    let focus: FxHashSet<PathBuf> = std::iter::once(dir.path().join("suppressed.ts")).collect();

    let config_for = |min_corpus_size_for_shingle_filter| DuplicationConfig {
        mode: fallow_config::DetectionMode::Exact,
        near: true,
        min_tokens: 20,
        min_lines: 4,
        min_corpus_size_for_shingle_filter,
        ..DuplicationConfig::default()
    };

    let filtered =
        detect_duplication(dir.path(), &files, &config_for(0), Some(&focus), None).report;
    let unfiltered = detect_duplication(
        dir.path(),
        &files,
        &config_for(usize::MAX),
        Some(&focus),
        None,
    )
    .report;

    assert!(
        filtered.stale_suppressions.is_empty(),
        "valid near-clone suppression must not become stale under shingle filtering"
    );
    assert_eq!(stale(dir.path(), &filtered), stale(dir.path(), &unfiltered));
}
