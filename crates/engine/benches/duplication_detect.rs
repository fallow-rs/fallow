#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]
#![allow(
    clippy::significant_drop_tightening,
    reason = "the external Criterion macro owns the benchmark lifecycle"
)]

use std::fmt::Write as _;
use std::path::PathBuf;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use fallow_engine::duplication::{
    CloneGroup, CloneInstance, DuplicationReport, refresh_clone_families,
};

fn make_hashed_tokens(hashes: &[u64]) -> Vec<fallow_engine::duplication::normalize::HashedToken> {
    hashes
        .iter()
        .map(|&hash| fallow_engine::duplication::normalize::HashedToken { hash })
        .collect()
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "bench span values are trivially small"
)]
fn make_file_tokens_for(count: usize) -> fallow_engine::duplication::tokenize::FileTokens {
    use fallow_engine::duplication::tokenize::{
        FileTokens, IdentifierRole, ParseStatus, SourceToken, TokenKind,
    };
    use oxc_span::Span;

    let tokens: Vec<SourceToken> = (0..count)
        .map(|i| SourceToken {
            kind: TokenKind::Identifier(format!("t{i}"), IdentifierRole::Local),
            span: Span::new((i * 3) as u32, (i * 3 + 2) as u32),
        })
        .collect();

    let mut source = String::with_capacity(count * 4);
    for i in 0..count {
        source.push_str("xx");
        if i < count - 1 {
            source.push('\n');
        }
    }
    let line_count = source.lines().count().max(1);
    FileTokens {
        tokens: tokens.into(),
        function_spans: Vec::new(),
        atomic_invocation_spans: Vec::new(),
        literal_argument_spans: Vec::new(),
        source,
        line_count,
        parse_status: ParseStatus::default(),
    }
}

type DupeInput = Vec<(
    PathBuf,
    Vec<fallow_engine::duplication::normalize::HashedToken>,
    fallow_engine::duplication::tokenize::FileTokens,
)>;

/// Build N identical files with `tokens_per_file` tokens each.
fn make_identical_files(n: usize, tokens_per_file: usize) -> DupeInput {
    let hashes: Vec<u64> = (1..=tokens_per_file as u64).collect();
    (0..n)
        .map(|i| {
            (
                PathBuf::from(format!("dir{i}/file{i}.ts")),
                make_hashed_tokens(&hashes),
                make_file_tokens_for(tokens_per_file),
            )
        })
        .collect()
}

/// Build files with diverse content (low duplication).
fn make_diverse_files(n: usize, tokens_per_file: usize) -> DupeInput {
    (0..n)
        .map(|i| {
            let base = (i * tokens_per_file * 10) as u64;
            let hashes: Vec<u64> = (base..base + tokens_per_file as u64).collect();
            (
                PathBuf::from(format!("dir{i}/file{i}.ts")),
                make_hashed_tokens(&hashes),
                make_file_tokens_for(tokens_per_file),
            )
        })
        .collect()
}

/// Build files that repeat several shared blocks with per-file separators.
/// This creates many high-LCP intervals without requiring a huge fixture.
fn make_interval_pressure_files(n: usize, blocks: usize, block_tokens: usize) -> DupeInput {
    (0..n)
        .map(|i| {
            let mut hashes = Vec::with_capacity(blocks * (block_tokens + 1));
            for block in 0..blocks {
                hashes.extend((1..=block_tokens as u64).map(|token| token + block as u64 * 10_000));
                hashes.push(1_000_000 + (i * blocks + block) as u64);
            }
            (
                PathBuf::from(format!("dir{i}/pressure{i}.ts")),
                make_hashed_tokens(&hashes),
                make_file_tokens_for(hashes.len()),
            )
        })
        .collect()
}

/// Build files that hold one long run of a single repeated token, as in a
/// generated stylesheet. Every repeat length is its own nested LCP interval.
fn make_repeated_token_run_files(n: usize, run_tokens: usize) -> DupeInput {
    (0..n)
        .map(|i| {
            let mut hashes = vec![7; run_tokens];
            hashes.push(1_000_000 + i as u64);
            (
                PathBuf::from(format!("dir{i}/run{i}.css")),
                make_hashed_tokens(&hashes),
                make_file_tokens_for(hashes.len()),
            )
        })
        .collect()
}

#[derive(Clone, Copy)]
enum NearCorpus {
    Mixed,
    ManyExactGroups,
}

/// Loose normalization preserves the patterns but ignores the weights.
/// Each change to a weight separates two exact fragments of a near pair.
fn write_score_function(source: &mut String, corpus: NearCorpus, id: u32, variant: u32) {
    writeln!(
        source,
        "export function score{id}_{variant}(input: string) {{\n  let score = {variant};"
    )
    .unwrap();
    let rules = match corpus {
        NearCorpus::Mixed => 3 + id % 6,
        NearCorpus::ManyExactGroups => 6,
    };
    for rule in 0..rules {
        let delta = match corpus {
            NearCorpus::Mixed if rule + 1 < rules => 0,
            _ => variant,
        };
        let weight = 100 * id + 10 * rule + delta;
        writeln!(
            source,
            "  score += /^item-{id}-{rule}$/.test(input) ? {weight} : 0;"
        )
        .unwrap();
    }
    source.push_str("  return score;\n}\n");
}

fn near_detector(corpus: NearCorpus) -> impl Fn() -> DuplicationReport {
    use fallow_config::DuplicationConfig;
    use fallow_engine::duplication::find_duplication;
    use fallow_types::discover::{DiscoveredFile, FileId};

    let (pairs, min_tokens) = match corpus {
        NearCorpus::Mixed => (400, 50),
        NearCorpus::ManyExactGroups => (1_000, 12),
    };
    let root = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    for file in 0..500 {
        let path = root.path().join(format!("module{file}.ts"));
        let mut source = String::new();
        for index in 4 * file..4 * file + 4 {
            // The second half of the files contains the copies.
            let (id, variant) = if (1_000..1_000 + pairs).contains(&index) {
                (index - 1_000, 1)
            } else {
                (index, 0)
            };
            write_score_function(&mut source, corpus, id, variant);
        }
        std::fs::write(&path, &source).unwrap();
        files.push(DiscoveredFile {
            id: FileId(file),
            path,
            size_bytes: source.len() as u64,
        });
    }
    let config = DuplicationConfig {
        near: true,
        min_tokens,
        min_lines: 2,
        ..DuplicationConfig::default()
    };
    move || find_duplication(root.path(), &files, &config)
}

fn near_full(c: &mut Criterion) {
    let detect = near_detector(NearCorpus::Mixed);
    let report = detect();
    assert_eq!(report.near_clone_groups.len(), 400);
    assert!(!report.clone_groups.is_empty());
    drop(report);
    c.bench_function("near_full", |bencher| bencher.iter(&detect));
}

fn near_many_exact_groups(c: &mut Criterion) {
    let detect = near_detector(NearCorpus::ManyExactGroups);
    let report = detect();
    assert_eq!(report.near_clone_groups.len(), 1_000);
    assert_eq!(report.clone_groups.len(), 5_000);
    drop(report);
    c.bench_function("near_many_exact_groups", |bencher| bencher.iter(&detect));
}

fn make_family_grouping_report(family_count: usize, groups_per_family: usize) -> DuplicationReport {
    let mut report = DuplicationReport::default();
    report
        .clone_groups
        .reserve(family_count * groups_per_family);
    for family in 0..family_count {
        for group in 0..groups_per_family {
            let start_line = group * 10 + 1;
            report.clone_groups.push(CloneGroup {
                instances: vec![
                    CloneInstance {
                        is_symlink: false,
                        file: PathBuf::from(format!("src/family-{family}/left.ts")),
                        start_line,
                        end_line: start_line + 5,
                        start_col: 0,
                        end_col: 0,
                        fragment: String::new(),
                        added: None,
                        token_end: None,
                    },
                    CloneInstance {
                        is_symlink: false,
                        file: PathBuf::from(format!("src/family-{family}/right.ts")),
                        start_line,
                        end_line: start_line + 5,
                        start_col: 0,
                        end_col: 0,
                        fragment: String::new(),
                        added: None,
                        token_end: None,
                    },
                ],
                token_count: 30,
                line_count: 6,
                similarity: None,
                ..Default::default()
            });
        }
    }
    report
}

fn dupe_detect_2x500_identical(c: &mut Criterion) {
    use fallow_engine::duplication::detect::CloneDetector;
    let data = make_identical_files(2, 500);
    c.bench_function("dupe_detect_2x500_identical", |bencher| {
        bencher.iter_batched(
            || data.clone(),
            |d| CloneDetector::new(30, 5, false).detect(d),
            BatchSize::LargeInput,
        );
    });
}

fn dupe_detect_2x2000_identical(c: &mut Criterion) {
    use fallow_engine::duplication::detect::CloneDetector;
    let data = make_identical_files(2, 2000);
    c.bench_function("dupe_detect_2x2000_identical", |bencher| {
        bencher.iter_batched(
            || data.clone(),
            |d| CloneDetector::new(30, 5, false).detect(d),
            BatchSize::LargeInput,
        );
    });
}

fn dupe_detect_10x500_identical(c: &mut Criterion) {
    use fallow_engine::duplication::detect::CloneDetector;
    let data = make_identical_files(10, 500);
    c.bench_function("dupe_detect_10x500_identical", |bencher| {
        bencher.iter_batched(
            || data.clone(),
            |d| CloneDetector::new(30, 5, false).detect(d),
            BatchSize::LargeInput,
        );
    });
}

fn dupe_detect_50x200_diverse(c: &mut Criterion) {
    use fallow_engine::duplication::detect::CloneDetector;
    let data = make_diverse_files(50, 200);
    c.bench_function("dupe_detect_50x200_diverse", |bencher| {
        bencher.iter_batched(
            || data.clone(),
            |d| CloneDetector::new(30, 5, false).detect(d),
            BatchSize::LargeInput,
        );
    });
}

fn dupe_detect_100x200_mixed(c: &mut Criterion) {
    use fallow_engine::duplication::detect::CloneDetector;
    let hashes: Vec<u64> = (1..=200).collect();
    let data: DupeInput = (0..100_u64)
        .map(|i| {
            let h = if i < 20 {
                make_hashed_tokens(&hashes)
            } else {
                let base = i * 10000;
                let unique_hashes: Vec<u64> = (base..base + 200).collect();
                make_hashed_tokens(&unique_hashes)
            };
            (
                PathBuf::from(format!("dir{i}/file{i}.ts")),
                h,
                make_file_tokens_for(200),
            )
        })
        .collect();

    c.bench_function("dupe_detect_100x200_mixed", |bencher| {
        bencher.iter_batched(
            || data.clone(),
            |d| CloneDetector::new(30, 5, false).detect(d),
            BatchSize::LargeInput,
        );
    });
}

fn dupe_detect_100x200_mixed_focused(c: &mut Criterion) {
    use fallow_engine::duplication::detect::CloneDetector;
    use rustc_hash::FxHashSet;

    let hashes: Vec<u64> = (1..=200).collect();
    let data: DupeInput = (0..100_u64)
        .map(|i| {
            let h = if i < 20 {
                make_hashed_tokens(&hashes)
            } else {
                let base = i * 10000;
                let unique_hashes: Vec<u64> = (base..base + 200).collect();
                make_hashed_tokens(&unique_hashes)
            };
            (
                PathBuf::from(format!("dir{i}/file{i}.ts")),
                h,
                make_file_tokens_for(200),
            )
        })
        .collect();
    let focus: FxHashSet<PathBuf> = std::iter::once(PathBuf::from("dir0/file0.ts")).collect();

    c.bench_function("dupe_detect_100x200_mixed_focused", |bencher| {
        bencher.iter_batched(
            || data.clone(),
            |d| CloneDetector::new(30, 5, false).detect_touching_files(d, &focus),
            BatchSize::LargeInput,
        );
    });
}

fn dupe_detect_80x20x80_interval_pressure(c: &mut Criterion) {
    use fallow_engine::duplication::detect::CloneDetector;
    let data = make_interval_pressure_files(80, 20, 80);
    c.bench_function("dupe_detect_80x20x80_interval_pressure", |bencher| {
        bencher.iter_batched(
            || data.clone(),
            |d| CloneDetector::new(30, 5, false).detect(d),
            BatchSize::LargeInput,
        );
    });
}

fn dupe_detect_2x5000_identical(c: &mut Criterion) {
    use fallow_engine::duplication::detect::CloneDetector;
    let data = make_identical_files(2, 5000);
    c.bench_function("dupe_detect_2x5000_identical", |bencher| {
        bencher.iter_batched(
            || data.clone(),
            |d| CloneDetector::new(30, 5, false).detect(d),
            BatchSize::LargeInput,
        );
    });
}

fn dupe_detect_5x5000_repeated_token_run(c: &mut Criterion) {
    use fallow_engine::duplication::detect::CloneDetector;
    let data = make_repeated_token_run_files(5, 5000);
    c.bench_function("dupe_detect_5x5000_repeated_token_run", |bencher| {
        bencher.iter_batched(
            || data.clone(),
            |d| CloneDetector::new(30, 5, false).detect(d),
            BatchSize::LargeInput,
        );
    });
}

fn clone_family_grouping_1000x3(c: &mut Criterion) {
    let report = make_family_grouping_report(1_000, 3);
    c.bench_function("clone_family_grouping_1000x3", |bencher| {
        bencher.iter_batched(
            || report.clone(),
            |mut report| {
                refresh_clone_families(&mut report, PathBuf::new().as_path());
                std::hint::black_box(report.clone_families.len())
            },
            BatchSize::LargeInput,
        );
    });
}

fn clone_group_spread_high_occurrence(c: &mut Criterion) {
    let instances = (0..4_096)
        .map(|index| CloneInstance {
            is_symlink: false,
            file: PathBuf::from(format!("packages/{}/src/module-{index}.ts", index % 64)),
            start_line: index * 300 + 1,
            end_line: index * 300 + 40,
            start_col: 0,
            end_col: 0,
            fragment: String::new(),
            added: None,
            token_end: None,
        })
        .collect::<Vec<_>>();

    c.bench_function("clone_group_spread_high_occurrence", |bencher| {
        bencher.iter(|| {
            std::hint::black_box(fallow_types::duplication::clone_group_spread(&instances))
        });
    });
}

criterion_group!(
    benches,
    dupe_detect_2x500_identical,
    dupe_detect_2x2000_identical,
    dupe_detect_10x500_identical,
    dupe_detect_50x200_diverse,
    dupe_detect_100x200_mixed,
    dupe_detect_100x200_mixed_focused,
    dupe_detect_80x20x80_interval_pressure,
    dupe_detect_2x5000_identical,
    dupe_detect_5x5000_repeated_token_run,
    near_full,
    near_many_exact_groups,
    clone_family_grouping_1000x3,
    clone_group_spread_high_occurrence
);
criterion_main!(benches);
