use std::path::PathBuf;

use oxc_span::Span;
use rustc_hash::FxHashMap;

use super::concatenation::SuffixIndex;
use super::*;
use crate::duplication::normalize::HashedToken;
use crate::duplication::tokenize::{FileTokens, ParseStatus, SourceToken, TokenKind};

fn make_hashed_tokens(hashes: &[u64]) -> Vec<HashedToken> {
    hashes.iter().map(|&hash| HashedToken { hash }).collect()
}

fn compute_stats(
    groups: &[crate::duplication::types::CloneGroup],
    files: usize,
    lines: usize,
    tokens: usize,
) -> DuplicationStats {
    crate::duplication::duplication_stats(
        groups,
        CorpusTotals {
            files,
            lines,
            tokens,
        },
        crate::duplication::CarriedCounters::default(),
    )
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "test span values are trivially small"
)]
fn make_source_tokens(count: usize) -> Vec<SourceToken> {
    (0..count)
        .map(|i| SourceToken {
            kind: TokenKind::Identifier(
                format!("t{i}"),
                crate::duplication::tokenize::IdentifierRole::Local,
            ),
            span: Span::new((i * 3) as u32, (i * 3 + 2) as u32),
        })
        .collect()
}

fn make_file_tokens(source: &str, count: usize) -> FileTokens {
    FileTokens {
        tokens: make_source_tokens(count).into(),
        function_spans: Vec::new(),
        atomic_invocation_spans: Vec::new(),
        literal_argument_spans: Vec::new(),
        source: source.to_string(),
        line_count: source.lines().count().max(1),
        parse_status: ParseStatus::default(),
    }
}

fn make_boundary_test_file(path: &str, has_boundary: bool) -> FileData {
    let kind = if has_boundary {
        TokenKind::Boundary("markup".to_string())
    } else {
        TokenKind::Identifier(
            "value".to_string(),
            crate::duplication::tokenize::IdentifierRole::Local,
        )
    };
    FileData {
        exact: None,
        source_digest: None,
        path: PathBuf::from(path),
        hashed_tokens: vec![HashedToken { hash: 1 }],
        file_tokens: FileTokens {
            tokens: vec![SourceToken {
                kind,
                span: Span::new(0, 1),
            }]
            .into(),
            function_spans: Vec::new(),
            atomic_invocation_spans: Vec::new(),
            literal_argument_spans: Vec::new(),
            source: "x".to_string(),
            line_count: 1,
            parse_status: ParseStatus::default(),
        },
    }
}

#[test]
fn component_heavy_corpus_detects_boundary_ratio_at_threshold() {
    let files = vec![
        make_boundary_test_file("a.astro", true),
        make_boundary_test_file("b.ts", false),
        make_boundary_test_file("c.ts", false),
        make_boundary_test_file("d.ts", false),
        make_boundary_test_file("e.ts", false),
    ];

    let summary = summarize_boundaries(&files);
    assert!(summary.is_component_heavy);
    assert!(summary.has_any_boundary);
}

#[test]
fn component_heavy_corpus_ignores_sparse_boundary_files() {
    let mut files = vec![make_boundary_test_file("a.mdx", true)];
    for index in 0..10 {
        files.push(make_boundary_test_file(&format!("file{index}.ts"), false));
    }

    let summary = summarize_boundaries(&files);
    assert!(!summary.is_component_heavy);
    assert!(summary.has_any_boundary);
}

#[test]
fn boundary_precheck_skips_plain_js_ts_corpus() {
    let files = vec![
        make_boundary_test_file("a.ts", false),
        make_boundary_test_file("b.tsx", false),
        make_boundary_test_file("c.js", false),
        make_boundary_test_file("d.jsx", false),
    ];

    assert!(!files_may_have_boundaries(&files));
}

#[test]
fn boundary_precheck_keeps_component_and_style_corpus() {
    for path in [
        "App.vue",
        "Counter.svelte",
        "page.astro",
        "style.css",
        "style.scss",
        "style.sass",
        "style.less",
    ] {
        let files = vec![make_boundary_test_file(path, false)];
        assert!(files_may_have_boundaries(&files), "{path}");
    }
}

/// A component file with two sections of 8 tokens each, with a boundary
/// token before each section (token offsets 0 and 9).
fn make_two_section_file(path: &str) -> (PathBuf, Vec<HashedToken>, FileTokens) {
    const BOUNDARY: u64 = 1;
    let hashes: Vec<u64> = std::iter::once(BOUNDARY)
        .chain(10..18)
        .chain(std::iter::once(BOUNDARY))
        .chain(20..28)
        .collect();
    let source = "aa\n".repeat(hashes.len());
    let mut file_tokens = make_file_tokens(&source, hashes.len());
    let mut tokens = file_tokens.tokens.to_tokens();
    for (token, &hash) in tokens.iter_mut().zip(&hashes) {
        if hash == BOUNDARY {
            token.kind = TokenKind::Boundary("section".to_string());
        }
    }
    file_tokens.tokens = tokens.into();
    (
        PathBuf::from(path),
        make_hashed_tokens(&hashes),
        file_tokens,
    )
}

#[test]
fn identical_component_files_report_each_section() {
    let detector = CloneDetector::new(5, 1, false);
    let files = vec![
        make_two_section_file("a.vue"),
        make_two_section_file("b.vue"),
    ];
    let report = detector.detect(files.clone());
    let mut mixed: Vec<_> = files.into_iter().map(FileData::from).collect();
    let tokens = std::mem::take(&mut mixed[0].file_tokens.tokens);
    mixed[0].exact = Some(tokens.to_exact());
    let projected = detector.detect_inner(mixed, None, None);
    assert_eq!(
        serde_json::to_value(&projected).expect("projected report"),
        serde_json::to_value(&report).expect("full report")
    );

    let mut groups: Vec<(usize, usize, usize)> = report
        .clone_groups
        .iter()
        .map(|group| {
            (
                group.instances.len(),
                group.token_count,
                group.instances[0].start_line,
            )
        })
        .collect();
    groups.sort_unstable();
    assert_eq!(groups, vec![(2, 8, 2), (2, 8, 11)]);
}

#[test]
fn empty_input_produces_empty_report() {
    let detector = CloneDetector::new(5, 1, false);
    let report = detector.detect(vec![]);
    assert!(report.clone_groups.is_empty());
    assert_eq!(report.stats.total_files, 0);
}

#[test]
fn single_file_no_clones() {
    let detector = CloneDetector::new(3, 1, false);
    let hashed = make_hashed_tokens(&[1, 2, 3, 4, 5]);
    let ft = make_file_tokens("a b c d e", 5);
    let report = detector.detect(vec![(PathBuf::from("a.ts"), hashed, ft)]);
    assert!(report.clone_groups.is_empty());
}

#[test]
fn detects_exact_duplicate_across_files() {
    let detector = CloneDetector::new(3, 1, false);

    let hashes = vec![10, 20, 30, 40, 50];
    let source_a = "a\nb\nc\nd\ne";
    let source_b = "a\nb\nc\nd\ne";

    let hashed_a = make_hashed_tokens(&hashes);
    let hashed_b = make_hashed_tokens(&hashes);
    let ft_a = make_file_tokens(source_a, 5);
    let ft_b = make_file_tokens(source_b, 5);

    let report = detector.detect(vec![
        (PathBuf::from("a.ts"), hashed_a, ft_a),
        (PathBuf::from("b.ts"), hashed_b, ft_b),
    ]);

    assert!(
        !report.clone_groups.is_empty(),
        "Should detect at least one clone group"
    );
}

#[test]
fn no_detection_below_min_tokens() {
    let detector = CloneDetector::new(10, 1, false);

    let hashes = vec![10, 20, 30]; // Only 3 tokens, min is 10
    let hashed_a = make_hashed_tokens(&hashes);
    let hashed_b = make_hashed_tokens(&hashes);
    let ft_a = make_file_tokens("abc", 3);
    let ft_b = make_file_tokens("abc", 3);

    let report = detector.detect(vec![
        (PathBuf::from("a.ts"), hashed_a, ft_a),
        (PathBuf::from("b.ts"), hashed_b, ft_b),
    ]);

    assert!(report.clone_groups.is_empty());
}

#[test]
fn byte_offset_to_line_col_basic() {
    let source = "abc\ndef\nghi";
    assert_eq!(utils::byte_offset_to_line_col(source, 0), (1, 0));
    assert_eq!(utils::byte_offset_to_line_col(source, 4), (2, 0));
    assert_eq!(utils::byte_offset_to_line_col(source, 5), (2, 1));
    assert_eq!(utils::byte_offset_to_line_col(source, 8), (3, 0));
}

#[test]
fn byte_offset_beyond_source() {
    let source = "abc";
    let (line, col) = utils::byte_offset_to_line_col(source, 100);
    assert_eq!(line, 1);
    assert_eq!(col, 3);
}

#[test]
fn skip_local_filters_same_directory() {
    let detector = CloneDetector::new(3, 1, true);

    let hashes = vec![10, 20, 30, 40, 50];
    let source = "a\nb\nc\nd\ne";

    let hashed_a = make_hashed_tokens(&hashes);
    let hashed_b = make_hashed_tokens(&hashes);
    let ft_a = make_file_tokens(source, 5);
    let ft_b = make_file_tokens(source, 5);

    let report = detector.detect(vec![
        (PathBuf::from("src/a.ts"), hashed_a, ft_a),
        (PathBuf::from("src/b.ts"), hashed_b, ft_b),
    ]);

    assert!(
        report.clone_groups.is_empty(),
        "Same-directory clones should be filtered with skip_local"
    );
}

#[test]
fn skip_local_keeps_cross_directory() {
    let detector = CloneDetector::new(3, 1, true);

    let hashes = vec![10, 20, 30, 40, 50];
    let source = "a\nb\nc\nd\ne";

    let hashed_a = make_hashed_tokens(&hashes);
    let hashed_b = make_hashed_tokens(&hashes);
    let ft_a = make_file_tokens(source, 5);
    let ft_b = make_file_tokens(source, 5);

    let report = detector.detect(vec![
        (PathBuf::from("src/components/a.ts"), hashed_a, ft_a),
        (PathBuf::from("src/utils/b.ts"), hashed_b, ft_b),
    ]);

    assert!(
        !report.clone_groups.is_empty(),
        "Cross-directory clones should be kept with skip_local"
    );
}

#[test]
fn stats_computation() {
    use crate::duplication::types::{CloneGroup, CloneInstance};

    let groups = vec![CloneGroup {
        instances: vec![
            CloneInstance {
                is_symlink: false,
                file: PathBuf::from("a.ts"),
                start_line: 1,
                end_line: 5,
                start_col: 0,
                end_col: 10,
                fragment: "...".to_string(),
                added: None,
                token_end: None,
            },
            CloneInstance {
                is_symlink: false,
                file: PathBuf::from("b.ts"),
                start_line: 10,
                end_line: 14,
                start_col: 0,
                end_col: 10,
                fragment: "...".to_string(),
                added: None,
                token_end: None,
            },
        ],
        token_count: 50,
        line_count: 5,
        similarity: None,
        ..Default::default()
    }];

    let stats = compute_stats(&groups, 10, 200, 1000);
    assert_eq!(stats.total_files, 10);
    assert_eq!(stats.files_with_clones, 2);
    assert_eq!(stats.clone_groups, 1);
    assert_eq!(stats.clone_instances, 2);
    assert_eq!(stats.duplicated_lines, 10); // 5 lines in each of 2 instances
    assert!(stats.duplication_percentage > 0.0);
}

#[test]
fn lcp_construction_basic() {
    let text: Vec<i64> = vec![1, 0, 2, 0, 2, 0];
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    assert_eq!(lcp_arr, vec![0, 1, 3, 0, 0, 2]);
}

#[test]
fn lcp_stops_at_sentinels() {
    let text: Vec<i64> = vec![0, 1, 2, -1, 0, 1, 2];
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    let rank_0 = sa.iter().position(|&s| s == 0).expect("pos 0 in SA");
    let rank_4 = sa.iter().position(|&s| s == 4).expect("pos 4 in SA");
    let (lo, hi) = if rank_0 < rank_4 {
        (rank_0, rank_4)
    } else {
        (rank_4, rank_0)
    };

    let min_lcp = lcp_arr[(lo + 1)..=hi].iter().copied().min().unwrap_or(0);
    assert_eq!(
        min_lcp, 3,
        "LCP between identical sequences across sentinel should be 3"
    );
}

#[test]
fn rank_reduction_maps_correctly() {
    let files = vec![
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("a.ts"),
            hashed_tokens: make_hashed_tokens(&[100, 200, 300]),
            file_tokens: make_file_tokens("a b c", 3),
        },
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("b.ts"),
            hashed_tokens: make_hashed_tokens(&[200, 300, 400]),
            file_tokens: make_file_tokens("d e f", 3),
        },
    ];

    let ranked = ranking::rank_reduce(&files);

    assert_eq!(ranked[0], vec![0, 1, 2]);
    assert_eq!(ranked[1], vec![1, 2, 3]);
}

#[test]
fn three_file_grouping() {
    let detector = CloneDetector::new(3, 1, false);

    let hashes = vec![10, 20, 30, 40, 50];
    let source = "a\nb\nc\nd\ne";

    let data: Vec<(PathBuf, Vec<HashedToken>, FileTokens)> = (0..3)
        .map(|i| {
            (
                PathBuf::from(format!("file{i}.ts")),
                make_hashed_tokens(&hashes),
                make_file_tokens(source, 5),
            )
        })
        .collect();

    let report = detector.detect(data);

    assert!(
        !report.clone_groups.is_empty(),
        "Should detect clones across 3 identical files"
    );

    let max_instances = report
        .clone_groups
        .iter()
        .map(|g| g.instances.len())
        .max()
        .unwrap_or(0);
    assert_eq!(
        max_instances, 3,
        "3 identical files should produce a group with 3 instances"
    );
}

#[test]
fn overlapping_clones_largest_wins() {
    let detector = CloneDetector::new(3, 1, false);

    let hashes: Vec<u64> = (1..=10).collect();
    let source = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj";

    let hashed_a = make_hashed_tokens(&hashes);
    let hashed_b = make_hashed_tokens(&hashes);
    let ft_a = make_file_tokens(source, 10);
    let ft_b = make_file_tokens(source, 10);

    let report = detector.detect(vec![
        (PathBuf::from("a.ts"), hashed_a, ft_a),
        (PathBuf::from("b.ts"), hashed_b, ft_b),
    ]);

    assert!(!report.clone_groups.is_empty());
    assert_eq!(
        report.clone_groups[0].token_count, 10,
        "Maximal clone should cover all 10 tokens"
    );
}

#[test]
fn no_self_overlap() {
    let detector = CloneDetector::new(3, 1, false);

    let hashes = vec![1, 2, 3, 1, 2, 3];
    let source = "aa\nbb\ncc\ndd\nee\nff\ngg";

    let hashed = make_hashed_tokens(&hashes);
    let ft = make_file_tokens(source, 6);

    let report = detector.detect(vec![(PathBuf::from("a.ts"), hashed, ft)]);

    for group in &report.clone_groups {
        let mut file_instances: FxHashMap<&PathBuf, Vec<(usize, usize)>> = FxHashMap::default();
        for inst in &group.instances {
            file_instances
                .entry(&inst.file)
                .or_default()
                .push((inst.start_line, inst.end_line));
        }
        for (_file, mut ranges) in file_instances {
            ranges.sort_unstable();
            for w in ranges.windows(2) {
                assert!(
                    w[1].0 > w[0].1,
                    "Clone instances in the same file should not overlap: {:?} and {:?}",
                    w[0],
                    w[1]
                );
            }
        }
    }
}

#[test]
fn single_file_internal_duplication() {
    let detector = CloneDetector::new(3, 1, false);

    let hashes = vec![10, 20, 30, 99, 10, 20, 30];
    let source = "a\nb\nc\nx\na\nb\nc";

    let hashed = make_hashed_tokens(&hashes);
    let ft = make_file_tokens(source, 7);

    let report = detector.detect(vec![(PathBuf::from("a.ts"), hashed, ft)]);

    assert!(
        !report.clone_groups.is_empty(),
        "Should detect internal duplication within a single file"
    );
}

#[test]
fn lcp_empty_input() {
    let lcp_arr = lcp::build_lcp(&[], &[]);
    assert!(lcp_arr.is_empty());
}

#[test]
fn lcp_single_element() {
    let text: Vec<i64> = vec![42];
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);
    assert_eq!(lcp_arr, vec![0]);
}

#[test]
fn lcp_no_common_prefixes() {
    let text: Vec<i64> = vec![0, 1, 2, 3];
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    assert_eq!(lcp_arr[0], 0);

    for v in &lcp_arr {
        assert_eq!(*v, 0);
    }
}

#[test]
fn lcp_all_identical() {
    let text: Vec<i64> = vec![5, 5, 5, 5];
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);
    assert_eq!(lcp_arr, vec![0, 1, 2, 3]);
}

#[test]
fn lcp_multiple_sentinels_between_files() {
    let text: Vec<i64> = vec![10, 20, -1, 10, 20, -2, 10, 20];
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    let positions = [0usize, 3, 6];
    let mut ranks: Vec<usize> = positions
        .iter()
        .map(|&p| sa.iter().position(|&s| s == p).unwrap())
        .collect();
    ranks.sort_unstable();

    for w in ranks.windows(2) {
        let min_lcp = lcp_arr[(w[0] + 1)..=w[1]].iter().copied().min().unwrap();
        assert_eq!(
            min_lcp, 2,
            "LCP between identical sequences across sentinels should be 2"
        );
    }
}

#[test]
fn lcp_sentinel_at_start() {
    let text: Vec<i64> = vec![-1, 5, 10];
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    assert_eq!(lcp_arr[0], 0);
}

#[test]
fn concat_empty_files_list() {
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&[]);
    assert!(text.is_empty());
    assert!(file_of.is_empty());
    assert!(file_offsets.is_empty());
}

#[test]
fn concat_single_file_no_sentinel() {
    let files = vec![vec![1u32, 2, 3]];
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&files);

    assert_eq!(text, vec![1i64, 2, 3]);
    assert_eq!(file_of, vec![0, 0, 0]);
    assert_eq!(file_offsets, vec![0]);
}

#[test]
fn concat_two_files_one_sentinel() {
    let files = vec![vec![1u32, 2], vec![3u32, 4]];
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&files);

    assert_eq!(text, vec![1i64, 2, -1, 3, 4]);
    assert_eq!(file_of, vec![0, 0, usize::MAX, 1, 1]);
    assert_eq!(file_offsets, vec![0, 3]);
}

#[test]
fn concat_three_files_unique_sentinels() {
    let files = vec![vec![10u32], vec![20u32], vec![30u32]];
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&files);

    assert_eq!(text, vec![10i64, -1, 20, -2, 30]);
    assert_eq!(file_of, vec![0, usize::MAX, 1, usize::MAX, 2]);
    assert_eq!(file_offsets, vec![0, 2, 4]);
}

#[test]
fn concat_empty_file_in_middle() {
    let files = vec![vec![1u32, 2], vec![], vec![3u32, 4]];
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&files);

    assert_eq!(file_offsets.len(), 3);
    assert_eq!(text.len(), 6);
    assert_eq!(
        file_offsets[1], 3,
        "Empty file offset is after first sentinel"
    );

    assert_eq!(text[2], -1);
    assert_eq!(text[3], -2);
    assert_eq!(file_of[2], usize::MAX);
    assert_eq!(file_of[3], usize::MAX);
}

fn make_file_data(path: &str, source: &str, num_tokens: usize) -> FileData {
    FileData {
        exact: None,
        source_digest: None,
        path: PathBuf::from(path),
        hashed_tokens: make_hashed_tokens(&(0..num_tokens as u64).collect::<Vec<_>>()),
        file_tokens: make_file_tokens(source, num_tokens),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "test helper; thin wrapper bundling fixture inputs for clone-group extraction"
)]
fn extract_clone_groups_for_test(
    sa: &[usize],
    lcp: &[usize],
    file_of: &[usize],
    file_offsets: &[usize],
    min_tokens: usize,
    files: &[FileData],
    focus_file_ids: Option<&[bool]>,
) -> Vec<extraction::RawGroup> {
    let sa_u32: Vec<u32> = sa
        .iter()
        .map(|&v| u32::try_from(v).expect("test sa fits u32"))
        .collect();
    let mut plcp = vec![0; sa.len()];
    for (&pos, &length) in sa.iter().zip(lcp) {
        plcp[pos] = u32::try_from(length).expect("test lcp fits u32");
    }
    let (text, _, _) = concatenation::concatenate_with_sentinels(&ranking::rank_reduce(files));
    let (symbols, _) = suffix_array::test_symbols(&text);
    let index = concatenation::FileIndex::new(
        file_offsets.iter().copied().map(u32::from_usize).collect(),
        sa.len(),
    );
    for (pos, &file) in file_of.iter().enumerate() {
        assert_eq!(index.resolve(pos).map_or(usize::MAX, |(fid, _)| fid), file);
    }
    extraction::extract_clone_groups(&extraction::CloneGroupExtractionInput {
        sa: &sa_u32,
        plcp: &plcp,
        text: &symbols,
        index: &index,
        min_tokens,
        files,
        focus_file_ids,
        may_have_boundaries: files_may_have_boundaries(files),
    })
    .to_groups()
}

#[test]
fn extraction_empty_sa() {
    let groups = extract_clone_groups_for_test(&[], &[], &[], &[], 3, &[], None);
    assert!(groups.is_empty());
}

#[test]
fn extraction_single_suffix_no_groups() {
    let groups = extract_clone_groups_for_test(&[0], &[0], &[0], &[0], 1, &[], None);
    assert!(groups.is_empty());
}

#[test]
fn extraction_below_min_tokens_no_groups() {
    let files = vec![
        make_file_data("a.ts", "ab", 2),
        make_file_data("b.ts", "ab", 2),
    ];
    let ranked = ranking::rank_reduce(&files);
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&ranked);
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    let groups = extract_clone_groups_for_test(
        &sa,
        &lcp_arr,
        &file_of,
        &file_offsets,
        10, // min_tokens > file length
        &files,
        None,
    );
    assert!(groups.is_empty());
}

#[test]
fn extraction_skips_sentinel_positions() {
    let files = vec![
        make_file_data("a.ts", "aa\nbb\ncc", 3),
        make_file_data("b.ts", "aa\nbb\ncc", 3),
    ];
    let ranked = ranking::rank_reduce(&files);
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&ranked);
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    let groups =
        extract_clone_groups_for_test(&sa, &lcp_arr, &file_of, &file_offsets, 2, &files, None);

    for group in &groups {
        for &(fid, _offset) in &group.instances {
            assert_ne!(
                fid,
                usize::MAX,
                "Sentinel positions must not appear in instances"
            );
        }
    }
}

#[test]
fn extraction_produces_valid_offsets() {
    let files = vec![
        make_file_data("a.ts", "aa\nbb\ncc\ndd\nee", 5),
        make_file_data("b.ts", "aa\nbb\ncc\ndd\nee", 5),
    ];
    let ranked = ranking::rank_reduce(&files);
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&ranked);
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    let groups =
        extract_clone_groups_for_test(&sa, &lcp_arr, &file_of, &file_offsets, 2, &files, None);

    for group in &groups {
        for &(fid, offset) in &group.instances {
            assert!(
                offset + group.length <= files[fid].hashed_tokens.len(),
                "Instance offset {offset} + length {} exceeds file {fid} token count {}",
                group.length,
                files[fid].hashed_tokens.len()
            );
        }
    }
}

#[test]
fn extraction_removes_overlapping_same_file() {
    let hashed = make_hashed_tokens(&[1, 2, 1, 2, 1]);
    let file = FileData {
        exact: None,
        source_digest: None,
        path: PathBuf::from("a.ts"),
        hashed_tokens: hashed,
        file_tokens: make_file_tokens("aa\nbb\ncc\ndd\nee", 5),
    };
    let files = vec![file];
    let ranked = ranking::rank_reduce(&files);
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&ranked);
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    let groups =
        extract_clone_groups_for_test(&sa, &lcp_arr, &file_of, &file_offsets, 2, &files, None);

    for group in &groups {
        let mut same_file: Vec<(usize, usize)> = group
            .instances
            .iter()
            .filter(|&&(fid, _)| fid == 0)
            .map(|&(_, offset)| (offset, offset + group.length))
            .collect();
        same_file.sort_unstable();
        for w in same_file.windows(2) {
            assert!(
                w[1].0 >= w[0].1,
                "Overlapping instances: [{}, {}) and [{}, {})",
                w[0].0,
                w[0].1,
                w[1].0,
                w[1].1
            );
        }
    }
}

#[test]
fn rank_reduce_empty_files() {
    let ranked = ranking::rank_reduce(&[]);
    assert!(ranked.is_empty());
}

#[test]
fn rank_reduce_single_empty_file() {
    let files = vec![FileData {
        exact: None,
        source_digest: None,
        path: PathBuf::from("a.ts"),
        hashed_tokens: vec![],
        file_tokens: make_file_tokens("", 0),
    }];
    let ranked = ranking::rank_reduce(&files);
    assert_eq!(ranked.len(), 1);
    assert!(ranked[0].is_empty());
}

#[test]
fn rank_reduce_all_same_hash() {
    let files = vec![FileData {
        exact: None,
        source_digest: None,
        path: PathBuf::from("a.ts"),
        hashed_tokens: make_hashed_tokens(&[42, 42, 42]),
        file_tokens: make_file_tokens("a b c", 3),
    }];
    let ranked = ranking::rank_reduce(&files);
    assert_eq!(ranked[0][0], ranked[0][1]);
    assert_eq!(ranked[0][1], ranked[0][2]);
}

#[test]
fn stats_empty_groups() {
    let stats = compute_stats(&[], 5, 100, 500);
    assert_eq!(stats.total_files, 5);
    assert_eq!(stats.files_with_clones, 0);
    assert_eq!(stats.clone_groups, 0);
    assert_eq!(stats.clone_instances, 0);
    assert_eq!(stats.duplicated_lines, 0);
    assert_eq!(stats.duplicated_tokens, 0);
    assert!((stats.duplication_percentage - 0.0).abs() < f64::EPSILON);
}

#[test]
fn stats_multiple_groups_same_file() {
    use crate::duplication::types::{CloneGroup, CloneInstance};

    let groups = vec![
        CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("a.ts"),
                    start_line: 1,
                    end_line: 5,
                    start_col: 0,
                    end_col: 10,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("b.ts"),
                    start_line: 1,
                    end_line: 5,
                    start_col: 0,
                    end_col: 10,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                },
            ],
            token_count: 20,
            line_count: 5,
            similarity: None,
            ..Default::default()
        },
        CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("a.ts"),
                    start_line: 3,
                    end_line: 8,
                    start_col: 0,
                    end_col: 10,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("b.ts"),
                    start_line: 3,
                    end_line: 8,
                    start_col: 0,
                    end_col: 10,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                },
            ],
            token_count: 30,
            line_count: 6,
            similarity: None,
            ..Default::default()
        },
    ];

    let stats = compute_stats(&groups, 2, 100, 500);
    assert_eq!(stats.files_with_clones, 2);
    assert_eq!(stats.clone_groups, 2);
    assert_eq!(stats.clone_instances, 4);
    assert_eq!(stats.duplicated_lines, 16);
}

#[test]
fn stats_coalesces_nested_adjacent_and_disjoint_ranges_per_file() {
    use crate::duplication::types::{CloneGroup, CloneInstance};

    let instance = |file: &str, start_line, end_line| CloneInstance {
        is_symlink: false,
        file: PathBuf::from(file),
        start_line,
        end_line,
        start_col: 0,
        end_col: 0,
        fragment: String::new(),
        added: None,
        token_end: None,
    };
    let groups = vec![
        CloneGroup {
            instances: vec![
                instance("a.ts", 10, 20),
                instance("a.ts", 12, 15),
                instance("a.ts", 21, 25),
                instance("a.ts", 40, 42),
            ],
            token_count: 10,
            line_count: 11,
            similarity: None,
            ..Default::default()
        },
        CloneGroup {
            instances: vec![instance("b.ts", 5, 5), instance("b.ts", 9, 8)],
            token_count: 5,
            line_count: 1,
            similarity: None,
            ..Default::default()
        },
    ];

    let stats = compute_stats(&groups, 2, 100, 100);

    assert_eq!(stats.files_with_clones, 2);
    assert_eq!(stats.clone_instances, 6);
    assert_eq!(stats.duplicated_lines, 20);
}

#[test]
fn byte_offset_to_line_col_fast_matches_simple() {
    let source = "abc\ndef\nghi";
    let line_table: Vec<usize> = source
        .bytes()
        .enumerate()
        .filter_map(|(i, b)| if b == b'\n' { Some(i) } else { None })
        .collect();

    for offset in 0..source.len() {
        let fast = utils::byte_offset_to_line_col_fast(source, offset, &line_table);
        let simple = utils::byte_offset_to_line_col(source, offset);
        assert_eq!(fast, simple, "Mismatch at offset {offset}");
    }
}

#[test]
fn byte_offset_to_line_col_fast_beyond_source() {
    let source = "abc\ndef";
    let line_table: Vec<usize> = source
        .bytes()
        .enumerate()
        .filter_map(|(i, b)| if b == b'\n' { Some(i) } else { None })
        .collect();

    let (line, col) = utils::byte_offset_to_line_col_fast(source, 1000, &line_table);
    let (line_s, col_s) = utils::byte_offset_to_line_col(source, 1000);
    assert_eq!((line, col), (line_s, col_s));
}

#[test]
fn byte_offset_to_line_col_fast_empty_source() {
    let source = "";
    let line_table: Vec<usize> = vec![];
    let (line, col) = utils::byte_offset_to_line_col_fast(source, 0, &line_table);
    assert_eq!(line, 1);
    assert_eq!(col, 0);
}

#[test]
fn byte_offset_to_line_col_fast_at_newlines() {
    let source = "a\nb\nc";
    let line_table: Vec<usize> = vec![1, 3]; // newlines at byte 1 and 3

    let (line, col) = utils::byte_offset_to_line_col_fast(source, 1, &line_table);
    assert_eq!(line, 1, "Newline byte belongs to line 1");
    assert_eq!(col, 1, "Column should be 1 (after 'a')");

    let (line, col) = utils::byte_offset_to_line_col_fast(source, 2, &line_table);
    assert_eq!(line, 2, "Byte after first newline is line 2");
    assert_eq!(col, 0, "Column should be 0 at start of line");
}

#[test]
fn byte_offset_to_line_col_multibyte_chars() {
    let source = "\u{1F600}\n\u{1F601}"; // 4 bytes + \n + 4 bytes
    let (line, col) = utils::byte_offset_to_line_col(source, 0);
    assert_eq!(line, 1);
    assert_eq!(col, 0);

    let (line, col) = utils::byte_offset_to_line_col(source, 4);
    assert_eq!(line, 1);
    assert_eq!(col, 4, "the column counts bytes, not characters");

    let (line, col) = utils::byte_offset_to_line_col(source, 5);
    assert_eq!(line, 2);
    assert_eq!(col, 0);
}

#[test]
fn byte_offset_to_line_col_inside_multibyte() {
    let source = "\u{1F600}abc"; // 4-byte emoji + 3 ASCII
    let (line, col) = utils::byte_offset_to_line_col(source, 2);
    assert_eq!(line, 1);
    assert_eq!(col, 0, "Should snap to character boundary");
}

#[test]
fn pipeline_rank_concat_sa_lcp_roundtrip() {
    let files = vec![
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("a.ts"),
            hashed_tokens: make_hashed_tokens(&[10, 20, 30, 40]),
            file_tokens: make_file_tokens("a\nb\nc\nd", 4),
        },
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("b.ts"),
            hashed_tokens: make_hashed_tokens(&[10, 20, 30, 50]),
            file_tokens: make_file_tokens("e\nf\ng\nh", 4),
        },
    ];

    let ranked = ranking::rank_reduce(&files);
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&ranked);
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    let mut sorted_sa = sa.clone();
    sorted_sa.sort_unstable();
    let expected: Vec<usize> = (0..text.len()).collect();
    assert_eq!(sorted_sa, expected);

    assert_eq!(lcp_arr[0], 0);

    let groups =
        extract_clone_groups_for_test(&sa, &lcp_arr, &file_of, &file_offsets, 3, &files, None);
    assert!(
        !groups.is_empty(),
        "Should find clone group for shared [10,20,30]"
    );

    let has_len_3 = groups.iter().any(|g| g.length == 3);
    assert!(has_len_3, "Should have a group of length 3");
}

#[test]
fn pipeline_no_false_positives_with_different_files() {
    let files = vec![
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("a.ts"),
            hashed_tokens: make_hashed_tokens(&[1, 2, 3, 4, 5]),
            file_tokens: make_file_tokens("a\nb\nc\nd\ne", 5),
        },
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("b.ts"),
            hashed_tokens: make_hashed_tokens(&[6, 7, 8, 9, 10]),
            file_tokens: make_file_tokens("f\ng\nh\ni\nj", 5),
        },
    ];

    let ranked = ranking::rank_reduce(&files);
    let (text, file_of, file_offsets) = concatenation::concatenate_with_sentinels(&ranked);
    let sa = suffix_array::build_suffix_array(&text);
    let lcp_arr = lcp::build_lcp(&text, &sa);

    let groups =
        extract_clone_groups_for_test(&sa, &lcp_arr, &file_of, &file_offsets, 2, &files, None);
    assert!(
        groups.is_empty(),
        "Completely different files should produce no clone groups"
    );
}

#[test]
fn min_tokens_zero_returns_empty() {
    let detector = CloneDetector::new(0, 1, false);
    let hashes = vec![10, 20, 30];
    let report = detector.detect(vec![(
        PathBuf::from("a.ts"),
        make_hashed_tokens(&hashes),
        make_file_tokens("abc", 3),
    )]);
    assert!(report.clone_groups.is_empty());
}

#[test]
fn detector_stats_are_consistent() {
    let detector = CloneDetector::new(3, 1, false);
    let hashes = vec![10, 20, 30, 40, 50];
    let source = "a\nb\nc\nd\ne";

    let report = detector.detect(vec![
        (
            PathBuf::from("a.ts"),
            make_hashed_tokens(&hashes),
            make_file_tokens(source, 5),
        ),
        (
            PathBuf::from("b.ts"),
            make_hashed_tokens(&hashes),
            make_file_tokens(source, 5),
        ),
    ]);

    let stats = &report.stats;
    assert_eq!(stats.total_files, 2);
    assert_eq!(stats.total_lines, 10); // 5 lines per file
    assert_eq!(stats.total_tokens, 10); // 5 tokens per file
    assert_eq!(stats.clone_groups, report.clone_groups.len());
    assert!(stats.duplication_percentage >= 0.0);
    assert!(stats.duplication_percentage <= 100.0);
    assert!(stats.duplicated_tokens <= stats.total_tokens);
    assert!(stats.duplicated_lines <= stats.total_lines);
    assert!(stats.files_with_clones <= stats.total_files);
}

#[test]
fn detector_groups_sorted_by_token_count_desc() {
    let detector = CloneDetector::new(3, 1, false);

    let hashes_a: Vec<u64> = vec![10, 20, 30, 99, 40, 50, 60, 70];
    let hashes_b: Vec<u64> = vec![10, 20, 30, 88, 40, 50, 60, 70];
    let source = "a\nb\nc\nd\ne\nf\ng\nh";

    let report = detector.detect(vec![
        (
            PathBuf::from("dir_a/a.ts"),
            make_hashed_tokens(&hashes_a),
            make_file_tokens(source, 8),
        ),
        (
            PathBuf::from("dir_b/b.ts"),
            make_hashed_tokens(&hashes_b),
            make_file_tokens(source, 8),
        ),
    ]);

    for w in report.clone_groups.windows(2) {
        assert!(
            w[0].token_count >= w[1].token_count,
            "Groups should be sorted by token_count desc: {} < {}",
            w[0].token_count,
            w[1].token_count
        );
    }
}

mod proptests {
    use super::*;
    use proptest::prelude::*;
    use rustc_hash::FxHashSet;

    proptest! {
        #[test]
        fn stats_line_union_matches_set_reference(
            ranges in prop::collection::vec((0usize..200, 0usize..50), 0..100)
        ) {
            use crate::duplication::types::{CloneGroup, CloneInstance};

            let instances = ranges
                .iter()
                .map(|&(start, len)| CloneInstance { is_symlink: false,
                    file: PathBuf::from("a.ts"),
                    start_line: start,
                    end_line: start + len,
                    start_col: 0,
                    end_col: 0,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                })
                .collect::<Vec<_>>();
            let expected = ranges
                .iter()
                .flat_map(|&(start, len)| start..=start + len)
                .collect::<FxHashSet<_>>()
                .len();
            let groups = vec![CloneGroup {
                instances,
                token_count: 1,
                line_count: 1,
                similarity: None,
                ..Default::default()
            }];

            let stats = compute_stats(&groups, 1, 300, 300);
            prop_assert_eq!(stats.duplicated_lines, expected);
        }

        /// LCP values are always non-negative (they are usize, so >= 0).
        /// Also: LCP array has the same length as the suffix array.
        #[test]
        fn lcp_values_same_length_as_sa(values in prop::collection::vec(0i64..50i64, 1..80)) {
            let sa = suffix_array::build_suffix_array(&values);
            let lcp_arr = lcp::build_lcp(&values, &sa);
            prop_assert_eq!(lcp_arr.len(), sa.len(), "LCP array should have same length as SA");
            if !lcp_arr.is_empty() {
                prop_assert_eq!(lcp_arr[0], 0, "LCP[0] should always be 0");
            }
        }

        /// LCP values should never exceed the remaining text length.
        #[test]
        fn lcp_values_bounded_by_text_length(values in prop::collection::vec(0i64..20i64, 1..60)) {
            let n = values.len();
            let sa = suffix_array::build_suffix_array(&values);
            let lcp_arr = lcp::build_lcp(&values, &sa);
            for (i, &lcp_val) in lcp_arr.iter().enumerate() {
                if i > 0 {
                    let remaining_curr = n - sa[i];
                    let remaining_prev = n - sa[i - 1];
                    let max_possible = remaining_curr.min(remaining_prev);
                    prop_assert!(
                        lcp_val <= max_possible,
                        "LCP[{}]={} exceeds max possible {} (suffixes at {} and {})",
                        i, lcp_val, max_possible, sa[i], sa[i - 1]
                    );
                }
            }
        }

        /// Detected clones always have >= min_tokens tokens.
        #[test]
        fn clones_respect_min_tokens(
            min_tokens in 3..15usize,
            hash_values in prop::collection::vec(1u64..20u64, 5..30),
        ) {
            let detector = CloneDetector::new(min_tokens, 1, false);
            let source_a = (0..hash_values.len()).fold(String::new(), |mut acc, i| {
                use std::fmt::Write;
                let _ = writeln!(acc, "t{i}");
                acc
            });
            let source_b = source_a.clone();

            let hashed_a = make_hashed_tokens(&hash_values);
            let hashed_b = make_hashed_tokens(&hash_values);
            let ft_a = make_file_tokens(&source_a, hash_values.len());
            let ft_b = make_file_tokens(&source_b, hash_values.len());

            let report = detector.detect(vec![
                (PathBuf::from("dir_a/a.ts"), hashed_a, ft_a),
                (PathBuf::from("dir_b/b.ts"), hashed_b, ft_b),
            ]);

            for group in &report.clone_groups {
                prop_assert!(
                    group.token_count >= min_tokens,
                    "Clone group has {} tokens, but min is {}",
                    group.token_count, min_tokens
                );
            }
        }

        /// Clone groups should always have at least 2 instances.
        #[test]
        fn clone_groups_have_at_least_two_instances(
            hash_values in prop::collection::vec(1u64..10u64, 5..20),
        ) {
            let detector = CloneDetector::new(3, 1, false);
            let source = (0..hash_values.len()).fold(String::new(), |mut acc, i| {
                use std::fmt::Write;
                let _ = writeln!(acc, "t{i}");
                acc
            });

            let hashed_a = make_hashed_tokens(&hash_values);
            let hashed_b = make_hashed_tokens(&hash_values);
            let ft_a = make_file_tokens(&source, hash_values.len());
            let ft_b = make_file_tokens(&source, hash_values.len());

            let report = detector.detect(vec![
                (PathBuf::from("dir_a/a.ts"), hashed_a, ft_a),
                (PathBuf::from("dir_b/b.ts"), hashed_b, ft_b),
            ]);

            for group in &report.clone_groups {
                prop_assert!(
                    group.instances.len() >= 2,
                    "Clone group should have at least 2 instances, got {}",
                    group.instances.len()
                );
            }
        }
    }
}

#[test]
fn all_files_empty_tokens_returns_empty_report() {
    let detector = CloneDetector::new(3, 1, false);
    let ft_a = make_file_tokens("", 0);
    let ft_b = make_file_tokens("", 0);
    let report = detector.detect(vec![
        (PathBuf::from("a.ts"), vec![], ft_a),
        (PathBuf::from("b.ts"), vec![], ft_b),
    ]);
    assert!(report.clone_groups.is_empty());
    assert_eq!(report.stats.total_files, 2);
    assert_eq!(report.stats.total_tokens, 0);
    assert_eq!(report.stats.total_lines, 2);
}

#[test]
fn mixed_empty_and_nonempty_files() {
    let detector = CloneDetector::new(3, 1, false);
    let hashes = vec![10, 20, 30, 40, 50];
    let source = "a\nb\nc\nd\ne";
    let report = detector.detect(vec![
        (
            PathBuf::from("a.ts"),
            make_hashed_tokens(&hashes),
            make_file_tokens(source, 5),
        ),
        (PathBuf::from("b.ts"), vec![], make_file_tokens("", 0)),
    ]);
    assert!(report.clone_groups.is_empty());
    assert_eq!(report.stats.total_files, 2);
    assert_eq!(report.stats.total_tokens, 5);
    assert_eq!(report.stats.total_lines, 6);
}

#[test]
fn min_lines_filters_short_clones() {
    let detector = CloneDetector::new(3, 10, false);
    let hashes = vec![10, 20, 30];
    let source = "aa\nbb\ncc";
    let report = detector.detect(vec![
        (
            PathBuf::from("a.ts"),
            make_hashed_tokens(&hashes),
            make_file_tokens(source, 3),
        ),
        (
            PathBuf::from("b.ts"),
            make_hashed_tokens(&hashes),
            make_file_tokens(source, 3),
        ),
    ]);
    assert!(
        report.clone_groups.is_empty(),
        "Clones spanning fewer lines than min_lines should be filtered"
    );
}

#[test]
fn many_files_with_shared_prefix() {
    let detector = CloneDetector::new(3, 1, false);
    let data: Vec<(PathBuf, Vec<HashedToken>, FileTokens)> = (0..5)
        .map(|i| {
            let mut hashes: Vec<u64> = vec![10, 20, 30, 40];
            hashes.push(100 + i); // unique suffix per file
            let source = "a\nb\nc\nd\ne";
            (
                PathBuf::from(format!("dir{i}/file.ts")),
                make_hashed_tokens(&hashes),
                make_file_tokens(source, 5),
            )
        })
        .collect();

    let report = detector.detect(data);
    assert!(!report.clone_groups.is_empty());
    assert_eq!(report.stats.total_files, 5);
    assert_eq!(report.stats.total_tokens, 25);
    assert_eq!(report.stats.total_lines, 25);
    let max_tokens = report
        .clone_groups
        .iter()
        .map(|g| g.token_count)
        .max()
        .unwrap_or(0);
    assert!(max_tokens >= 4);
}

#[test]
fn skip_local_with_root_level_files() {
    let detector = CloneDetector::new(3, 1, true);
    let hashes = vec![10, 20, 30, 40, 50];
    let source = "a\nb\nc\nd\ne";
    let report = detector.detect(vec![
        (
            PathBuf::from("a.ts"),
            make_hashed_tokens(&hashes),
            make_file_tokens(source, 5),
        ),
        (
            PathBuf::from("b.ts"),
            make_hashed_tokens(&hashes),
            make_file_tokens(source, 5),
        ),
    ]);
    assert!(
        report.clone_groups.is_empty(),
        "Root-level files with skip_local should be filtered (same implicit directory)"
    );
}

#[test]
fn partial_overlap_between_two_files() {
    let detector = CloneDetector::new(3, 1, false);
    let hashes_a: Vec<u64> = vec![1, 2, 10, 20, 30, 40, 7, 8];
    let hashes_b: Vec<u64> = vec![3, 4, 10, 20, 30, 40, 9, 11];
    let source = "a\nb\nc\nd\ne\nf\ng\nh";
    let report = detector.detect(vec![
        (
            PathBuf::from("a.ts"),
            make_hashed_tokens(&hashes_a),
            make_file_tokens(source, 8),
        ),
        (
            PathBuf::from("b.ts"),
            make_hashed_tokens(&hashes_b),
            make_file_tokens(source, 8),
        ),
    ]);
    assert!(!report.clone_groups.is_empty());
    let has_shared = report.clone_groups.iter().any(|g| g.token_count >= 4);
    assert!(has_shared, "Should detect the shared [10,20,30,40] block");
}

#[test]
fn report_clone_families_and_mirrored_directories_empty() {
    let detector = CloneDetector::new(3, 1, false);
    let hashes = vec![10, 20, 30, 40, 50];
    let source = "a\nb\nc\nd\ne";
    let report = detector.detect(vec![
        (
            PathBuf::from("a.ts"),
            make_hashed_tokens(&hashes),
            make_file_tokens(source, 5),
        ),
        (
            PathBuf::from("b.ts"),
            make_hashed_tokens(&hashes),
            make_file_tokens(source, 5),
        ),
    ]);
    assert!(report.clone_families.is_empty());
    assert!(report.mirrored_directories.is_empty());
}

#[test]
fn stats_duplication_percentage_within_bounds() {
    for min_tokens in [1, 3, 5] {
        let detector = CloneDetector::new(min_tokens, 1, false);
        let hashes: Vec<u64> = (1..=10).collect();
        let source = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj";
        let report = detector.detect(vec![
            (
                PathBuf::from("dir_a/a.ts"),
                make_hashed_tokens(&hashes),
                make_file_tokens(source, 10),
            ),
            (
                PathBuf::from("dir_b/b.ts"),
                make_hashed_tokens(&hashes),
                make_file_tokens(source, 10),
            ),
        ]);
        assert!(report.stats.duplication_percentage >= 0.0);
        assert!(report.stats.duplication_percentage <= 100.0);
    }
}

#[test]
fn file_index_matches_dense_map_across_empty_files_and_block_edges() {
    let mut ranked = vec![vec![7; 255]];
    ranked.extend(std::iter::repeat_n(Vec::new(), 257));
    ranked.extend([vec![8; 511], vec![], vec![9], vec![]]);
    let (text, dense, starts) = concatenation::concatenate_with_sentinels(&ranked);
    let compact = concatenation::FileIndex::new(
        starts.iter().copied().map(u32::from_usize).collect(),
        text.len(),
    );
    let wide = concatenation::FileIndex::new(starts.clone(), text.len());
    for (pos, file) in dense.into_iter().enumerate() {
        let expected = (file != usize::MAX).then(|| (file, pos - starts[file]));
        assert_eq!(compact.resolve(pos), expected, "compact position {pos}");
        assert_eq!(wide.resolve(pos), expected, "wide position {pos}");
    }
}

#[test]
fn compact_index_capacity_falls_back_to_wide_above_limit() {
    assert!(concatenation::total_len_fits_compact(
        concatenation::COMPACT_MAX_LEN,
        0
    ));
    assert!(!concatenation::total_len_fits_compact(
        concatenation::COMPACT_MAX_LEN + 1,
        0
    ));
    assert!(!concatenation::total_len_fits_compact(
        32_768 * 32_767 + 1,
        32_767
    ));
    assert!(!concatenation::total_len_fits_compact(usize::MAX, 1));
}

#[test]
fn compact_and_wide_detection_cores_produce_identical_raw_groups() {
    let detector = CloneDetector::new(3, 1, false);
    let shared: Vec<u64> = vec![10, 20, 30, 40, 10, 20, 30, 40];
    let files = vec![
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("a.ts"),
            hashed_tokens: make_hashed_tokens(&shared),
            file_tokens: make_file_tokens("a\nb\nc\nd\ne\nf\ng\nh", shared.len()),
        },
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("b.ts"),
            hashed_tokens: make_hashed_tokens(&shared),
            file_tokens: make_file_tokens("a\nb\nc\nd\ne\nf\ng\nh", shared.len()),
        },
        make_boundary_test_file("c.vue", true),
    ];

    for focus in [None, Some([true, false, false].as_slice())] {
        let compact = detector
            .extract_raw_groups_typed::<u32>(&mut files.clone(), focus)
            .expect("compact core produces groups");
        let wide = detector
            .extract_raw_groups_typed::<usize>(&mut files.clone(), focus)
            .expect("wide core produces groups");

        let compact_groups: Vec<(usize, Vec<(usize, usize)>)> = compact
            .0
            .to_groups()
            .into_iter()
            .map(|g| (g.length, g.instances))
            .collect();
        let wide_groups: Vec<(usize, Vec<(usize, usize)>)> = wide
            .0
            .to_groups()
            .into_iter()
            .map(|g| (g.length, g.instances))
            .collect();
        assert_eq!(compact_groups, wide_groups);
    }
}
