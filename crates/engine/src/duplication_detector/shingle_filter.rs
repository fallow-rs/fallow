//! Duplicate-analysis prefilters based on k-token shingles.

use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::path::{Path, PathBuf};

use super::{TokenizedFile, normalize::HashedToken};

const GLOBAL_SHINGLE_BASE: u64 = 1_000_003;

pub(super) fn filter_to_duplicate_candidates(files: &mut Vec<TokenizedFile>, min_tokens: usize) {
    let window = min_tokens.max(1);
    let duplicate_shingles = find_duplicate_shingles(files, window);
    if duplicate_shingles.is_empty() {
        files.clear();
        return;
    }

    let before = files.len();
    let keep: Vec<bool> = files
        .par_iter()
        .map(|file| has_matching_rolling_shingle(&file.hashed_tokens, window, &duplicate_shingles))
        .collect();
    let mut keep = keep.into_iter();
    files.retain(|_| keep.next().unwrap_or(false));
    tracing::debug!(
        candidates_kept = files.len(),
        candidates_skipped = before.saturating_sub(files.len()),
        shingle_window = window,
        "duplication shingle prefilter"
    );
}

pub(super) fn filter_to_focus_candidates(
    files: &mut Vec<TokenizedFile>,
    focus_files: &FxHashSet<PathBuf>,
    min_tokens: usize,
) {
    let mut keep = active_candidate_mask(files, focus_files, min_tokens).into_iter();
    files.retain(|_| keep.next().unwrap_or(false));
}

pub(super) fn normalized_focus_set(focus_files: &FxHashSet<PathBuf>) -> FxHashSet<PathBuf> {
    focus_files
        .iter()
        .map(|p| dunce::simplified(p).to_path_buf())
        .collect()
}

pub(super) fn is_focus_path(
    path: &Path,
    focus_files: &FxHashSet<PathBuf>,
    normalized_focus: &FxHashSet<PathBuf>,
) -> bool {
    focus_files.contains(path) || normalized_focus.contains(dunce::simplified(path))
}

/// For each file, whether it is a focus file or shares a rolling shingle of
/// `window` tokens with one.
/// `None` when the focus files have no shingle of length `window`.
pub(super) fn focus_candidate_mask(
    files: &[TokenizedFile],
    focus_files: &FxHashSet<PathBuf>,
    window: usize,
) -> Option<Vec<bool>> {
    let normalized_focus = normalized_focus_set(focus_files);
    direct_matches(files, window.max(1), |file| {
        is_focus_path(&file.path, focus_files, &normalized_focus)
    })
}

fn direct_matches(
    files: &[TokenizedFile],
    window: usize,
    focused: impl Fn(&TokenizedFile) -> bool + Sync,
) -> Option<Vec<bool>> {
    let mut shingles = FxHashSet::default();
    for file in files.iter().filter(|file| focused(file)) {
        for_each_rolling_shingle_hash(&file.hashed_tokens, window, |hash| {
            shingles.insert(hash);
        });
    }
    if shingles.is_empty() {
        return None;
    }
    Some(
        files
            .par_iter()
            .map(|file| {
                focused(file)
                    || has_matching_rolling_shingle(&file.hashed_tokens, window, &shingles)
            })
            .collect(),
    )
}

/// A partner of a focus file can share a line with a clone in another file.
/// If a match crosses the candidate set, use the full duplicate filter.
/// This bounds the work even when a chain of matches spans the entire project.
fn active_candidate_mask(
    files: &[TokenizedFile],
    focus_files: &FxHashSet<PathBuf>,
    min_tokens: usize,
) -> Vec<bool> {
    let window = min_tokens.max(1);
    let normalized = normalized_focus_set(focus_files);
    let focused = |file: &TokenizedFile| {
        !file.file_suppressed && is_focus_path(&file.path, focus_files, &normalized)
    };
    let Some(mut keep) = direct_matches(files, window, focused) else {
        return files.iter().map(focused).collect();
    };
    let mut partner_shingles = FxHashSet::default();
    for (file, kept) in files.iter().zip(&mut keep) {
        *kept &= !file.file_suppressed;
        if *kept && !focused(file) {
            for_each_rolling_shingle_hash(&file.hashed_tokens, window, |hash| {
                partner_shingles.insert(hash);
            });
        }
    }
    let indirect = !partner_shingles.is_empty()
        && files.par_iter().zip(&keep).any(|(file, &kept)| {
            !kept
                && !file.file_suppressed
                && has_matching_rolling_shingle(&file.hashed_tokens, window, &partner_shingles)
        });
    drop(partner_shingles);
    if indirect {
        let duplicates = find_duplicate_shingles(files, window);
        files.par_iter().zip(&mut keep).for_each(|(file, kept)| {
            if !*kept && !file.file_suppressed {
                *kept = has_matching_rolling_shingle(&file.hashed_tokens, window, &duplicates);
            }
        });
    }
    tracing::debug!(
        candidates_kept = keep.iter().filter(|&&kept| kept).count(),
        indirect,
        shingle_window = window,
        "focused duplication shingle prefilter"
    );
    keep
}

/// Copy the same active candidates that a run without a delta would keep.
pub(super) fn clone_focused_active_candidates(
    files: &[TokenizedFile],
    focus_files: &FxHashSet<PathBuf>,
    min_tokens: usize,
) -> Vec<TokenizedFile> {
    let mask = active_candidate_mask(files, focus_files, min_tokens);
    files
        .iter()
        .zip(mask)
        .filter(|(_, keep)| *keep)
        .map(|(file, _)| file.clone())
        .collect()
}

/// The rolling shingle hashes that occur two or more times over all files,
/// in one file or in different files.
///
/// The hashes of each file are computed on all cores into one buffer of the
/// exact size, then sorted, so equal hashes are neighbors. The buffer holds
/// one hash for each token of the corpus, and it is the largest allocation of
/// the prefilter.
fn find_duplicate_shingles(files: &[TokenizedFile], window: usize) -> FxHashSet<u64> {
    let counts: Vec<usize> = files
        .iter()
        .map(|file| shingle_count(file.hashed_tokens.len(), window))
        .collect();
    let total_shingles: usize = counts.iter().sum();
    if total_shingles < 2 {
        return FxHashSet::default();
    }
    let mut hashes = vec![0_u64; total_shingles];
    let mut slices = Vec::with_capacity(files.len());
    let mut rest = hashes.as_mut_slice();
    for &count in &counts {
        let (slice, tail) = rest.split_at_mut(count);
        slices.push(slice);
        rest = tail;
    }
    let base_power = shingle_base_power(window);
    files
        .par_iter()
        .zip(slices.into_par_iter())
        .for_each(|(file, slice)| {
            fill_rolling_shingle_hashes(&file.hashed_tokens, window, base_power, slice);
        });
    hashes.par_sort_unstable();

    // Compact duplicate hashes in place so the hash set allocates once at exact
    // size without rehashing or re-inserting repeated entries.
    let mut write = 0_usize;
    let mut i = 0_usize;
    while i + 1 < hashes.len() {
        let h = hashes[i];
        if hashes[i + 1] == h {
            hashes[write] = h;
            write += 1;
            i += 2;
            while i < hashes.len() && hashes[i] == h {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    hashes.truncate(write);
    hashes.shrink_to_fit();

    let mut duplicates = FxHashSet::with_capacity_and_hasher(write, rustc_hash::FxBuildHasher);
    duplicates.extend(hashes);
    duplicates
}

/// The number of shingles of `window` tokens in `tokens` tokens.
const fn shingle_count(tokens: usize, window: usize) -> usize {
    if tokens < window {
        0
    } else {
        tokens - window + 1
    }
}

const fn shingle_base_power(window: usize) -> u64 {
    let mut result = 1_u64;
    let mut base = GLOBAL_SHINGLE_BASE;
    let mut exp = window.saturating_sub(1);
    while exp > 0 {
        if exp & 1 == 1 {
            result = result.wrapping_mul(base);
        }
        base = base.wrapping_mul(base);
        exp >>= 1;
    }
    result
}

fn fill_rolling_shingle_hashes(
    tokens: &[HashedToken],
    window: usize,
    base_power: u64,
    out: &mut [u64],
) {
    if tokens.len() < window || out.is_empty() {
        return;
    }

    let mut hash = 0_u64;
    for token in &tokens[..window] {
        hash = hash
            .wrapping_mul(GLOBAL_SHINGLE_BASE)
            .wrapping_add(token.hash);
    }
    out[0] = hash;

    for ((out_tok, in_tok), slot) in tokens.iter().zip(&tokens[window..]).zip(&mut out[1..]) {
        let outgoing = out_tok.hash.wrapping_mul(base_power);
        hash = hash
            .wrapping_sub(outgoing)
            .wrapping_mul(GLOBAL_SHINGLE_BASE)
            .wrapping_add(in_tok.hash);
        *slot = hash;
    }
}

pub(super) fn for_each_rolling_shingle_hash(
    tokens: &[HashedToken],
    window: usize,
    mut visit: impl FnMut(u64),
) {
    if tokens.len() < window {
        return;
    }

    let base_power = shingle_base_power(window);
    let mut hash = 0_u64;
    for token in &tokens[..window] {
        hash = hash
            .wrapping_mul(GLOBAL_SHINGLE_BASE)
            .wrapping_add(token.hash);
    }
    visit(hash);

    for (out_tok, in_tok) in tokens.iter().zip(&tokens[window..]) {
        let outgoing = out_tok.hash.wrapping_mul(base_power);
        hash = hash
            .wrapping_sub(outgoing)
            .wrapping_mul(GLOBAL_SHINGLE_BASE)
            .wrapping_add(in_tok.hash);
        visit(hash);
    }
}

pub(super) fn has_matching_rolling_shingle(
    tokens: &[HashedToken],
    window: usize,
    target_shingles: &FxHashSet<u64>,
) -> bool {
    if tokens.len() < window {
        return false;
    }

    let base_power = shingle_base_power(window);
    let mut hash = 0_u64;
    for token in &tokens[..window] {
        hash = hash
            .wrapping_mul(GLOBAL_SHINGLE_BASE)
            .wrapping_add(token.hash);
    }
    if target_shingles.contains(&hash) {
        return true;
    }

    for (out_tok, in_tok) in tokens.iter().zip(&tokens[window..]) {
        let outgoing = out_tok.hash.wrapping_mul(base_power);
        hash = hash
            .wrapping_sub(outgoing)
            .wrapping_mul(GLOBAL_SHINGLE_BASE)
            .wrapping_add(in_tok.hash);
        if target_shingles.contains(&hash) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duplication::tokenize::{FileTokens, ParseStatus};
    use proptest::prelude::*;

    fn file(path: &str, hashes: &[u64]) -> TokenizedFile {
        TokenizedFile {
            path: PathBuf::from(path),
            hashed_tokens: hashes.iter().map(|&hash| HashedToken { hash }).collect(),
            kept_names: Vec::new(),
            file_tokens: FileTokens {
                tokens: crate::duplication::tokenize::TokenStream::default(),
                function_spans: Vec::new(),
                atomic_invocation_spans: Vec::new(),
                literal_argument_spans: Vec::new(),
                source: String::new(),
                line_count: 1,
                parse_status: ParseStatus::default(),
            },
            metadata: None,
            suppressions: Vec::new(),
            range_problems: Vec::new(),
            file_suppressed: false,
            detail: super::super::TokenDetail::Full,
            source_digest: None,
            parse_problem: None,
        }
    }

    #[test]
    fn keeps_focus_and_matching_candidates_only() {
        let mut files = vec![
            file("focus.ts", &[1, 2, 3, 4, 5]),
            file("candidate.ts", &[9, 1, 2, 3, 8]),
            file("unrelated.ts", &[10, 11, 12, 13, 14]),
        ];
        let focus = FxHashSet::from_iter([PathBuf::from("focus.ts")]);

        filter_to_focus_candidates(&mut files, &focus, 3);

        let paths = files
            .into_iter()
            .map(|file| file.path)
            .collect::<FxHashSet<_>>();
        assert!(paths.contains(&PathBuf::from("focus.ts")));
        assert!(paths.contains(&PathBuf::from("candidate.ts")));
        assert!(!paths.contains(&PathBuf::from("unrelated.ts")));
    }

    #[test]
    fn focus_filter_uses_exact_min_tokens_window() {
        let shared_short = [1, 2, 3, 4, 5, 6, 7];
        let shared_full = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let mut focus_tokens = vec![99];
        focus_tokens.extend(shared_full);
        let mut short_match = vec![88];
        short_match.extend(shared_short);
        short_match.extend([70, 71, 72, 73, 74]);
        let mut full_match = vec![77];
        full_match.extend(shared_full);

        let mut files = vec![
            file("focus.ts", &focus_tokens),
            file("short-only.ts", &short_match),
            file("full-match.ts", &full_match),
        ];
        let focus = FxHashSet::from_iter([PathBuf::from("focus.ts")]);

        filter_to_focus_candidates(&mut files, &focus, 12);

        let paths = files
            .into_iter()
            .map(|file| file.path)
            .collect::<FxHashSet<_>>();
        assert!(paths.contains(&PathBuf::from("focus.ts")));
        assert!(paths.contains(&PathBuf::from("full-match.ts")));
        assert!(!paths.contains(&PathBuf::from("short-only.ts")));
    }

    #[test]
    fn focus_filter_clears_files_when_focus_has_no_shingles() {
        let mut files = vec![
            file("a.ts", &[1, 2, 3, 4, 5]),
            file("b.ts", &[1, 2, 3, 4, 5]),
        ];
        let focus = FxHashSet::from_iter([PathBuf::from("missing.ts")]);

        filter_to_focus_candidates(&mut files, &focus, 3);

        assert!(files.is_empty());
    }

    #[test]
    fn clone_focused_active_candidates_skips_suppressed_and_unrelated_files() {
        let mut suppressed_focus = file("suppressed-focus.ts", &[1, 2, 3, 4, 5]);
        suppressed_focus.file_suppressed = true;
        let mut suppressed_match = file("suppressed-match.ts", &[10, 11, 12, 13, 14]);
        suppressed_match.file_suppressed = true;
        let files = vec![
            suppressed_focus,
            file("active-focus.ts", &[10, 11, 12, 13, 14]),
            suppressed_match,
            file("active-match.ts", &[99, 10, 11, 12, 88]),
            file("only-matches-suppressed.ts", &[99, 1, 2, 3, 88]),
            file("unrelated.ts", &[50, 51, 52, 53, 54]),
        ];
        let focus = FxHashSet::from_iter([
            PathBuf::from("suppressed-focus.ts"),
            PathBuf::from("active-focus.ts"),
        ]);

        let kept = clone_focused_active_candidates(&files, &focus, 3);
        let paths: Vec<PathBuf> = kept.into_iter().map(|file| file.path).collect();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("active-focus.ts"),
                PathBuf::from("active-match.ts"),
            ]
        );
    }

    #[test]
    fn keeps_only_files_with_duplicate_shingles() {
        let mut files = vec![
            file("a.ts", &[1, 2, 3, 4, 9]),
            file("b.ts", &[8, 1, 2, 3, 7]),
            file("unique.ts", &[10, 11, 12, 13, 14]),
        ];

        filter_to_duplicate_candidates(&mut files, 3);

        let paths = files
            .into_iter()
            .map(|file| file.path)
            .collect::<FxHashSet<_>>();
        assert!(paths.contains(&PathBuf::from("a.ts")));
        assert!(paths.contains(&PathBuf::from("b.ts")));
        assert!(!paths.contains(&PathBuf::from("unique.ts")));
    }

    #[test]
    fn keeps_file_with_internal_duplicate_shingles() {
        let mut files = vec![
            file("self.ts", &[1, 2, 3, 8, 1, 2, 3]),
            file("unique.ts", &[10, 11, 12, 13, 14]),
        ];

        filter_to_duplicate_candidates(&mut files, 3);

        let paths = files
            .into_iter()
            .map(|file| file.path)
            .collect::<FxHashSet<_>>();
        assert!(paths.contains(&PathBuf::from("self.ts")));
        assert!(!paths.contains(&PathBuf::from("unique.ts")));
    }

    /// The set-based reference: a hash is a duplicate on its second sighting.
    fn sequential_duplicate_shingles(files: &[TokenizedFile], window: usize) -> FxHashSet<u64> {
        let mut seen = FxHashSet::default();
        let mut duplicates = FxHashSet::default();
        for file in files {
            for_each_rolling_shingle_hash(&file.hashed_tokens, window, |hash| {
                if !seen.insert(hash) {
                    duplicates.insert(hash);
                }
            });
        }
        duplicates
    }

    proptest! {
        #[test]
        fn duplicate_shingles_match_the_sequential_reference(
            corpus in prop::collection::vec(prop::collection::vec(0_u64..6, 0..40), 0..12),
            window in 1_usize..6,
        ) {
            let files: Vec<TokenizedFile> = corpus
                .iter()
                .enumerate()
                .map(|(index, hashes)| file(&format!("f{index}.ts"), hashes))
                .collect();

            prop_assert_eq!(
                find_duplicate_shingles(&files, window),
                sequential_duplicate_shingles(&files, window)
            );

            let duplicates = sequential_duplicate_shingles(&files, window);
            let expected: Vec<PathBuf> = files
                .iter()
                .filter(|file| {
                    has_matching_rolling_shingle(&file.hashed_tokens, window, &duplicates)
                })
                .map(|file| file.path.clone())
                .collect();
            let mut kept = files;
            filter_to_duplicate_candidates(&mut kept, window);
            let kept: Vec<PathBuf> = kept.into_iter().map(|file| file.path).collect();
            prop_assert_eq!(kept, expected);
        }

        #[test]
        fn keeps_files_that_share_a_focus_shingle(
            shared in prop::collection::vec(1_u64..1_000, 5..20),
            focus_prefix in prop::collection::vec(10_000_u64..20_000, 0..8),
            focus_suffix in prop::collection::vec(20_000_u64..30_000, 0..8),
            match_prefix in prop::collection::vec(30_000_u64..40_000, 0..8),
            match_suffix in prop::collection::vec(40_000_u64..50_000, 0..8),
            noise in prop::collection::vec(50_000_u64..60_000, 5..20),
        ) {
            let mut focus_hashes = focus_prefix;
            focus_hashes.extend(shared.iter().copied());
            focus_hashes.extend(focus_suffix);

            let mut match_hashes = match_prefix;
            match_hashes.extend(shared);
            match_hashes.extend(match_suffix);

            let mut files = vec![
                file("focus.ts", &focus_hashes),
                file("matching.ts", &match_hashes),
                file("noise.ts", &noise),
            ];
            let focus = FxHashSet::from_iter([PathBuf::from("focus.ts")]);

            filter_to_focus_candidates(&mut files, &focus, 5);

            let kept = files
                .into_iter()
                .map(|file| file.path)
                .collect::<FxHashSet<_>>();
            prop_assert!(kept.contains(&PathBuf::from("focus.ts")));
            prop_assert!(kept.contains(&PathBuf::from("matching.ts")));
        }
    }

    #[test]
    fn huge_window_on_empty_or_short_corpus_returns_immediately() {
        let mut empty: Vec<TokenizedFile> = Vec::new();
        filter_to_duplicate_candidates(&mut empty, 1_000_000_000_000);
        assert!(empty.is_empty());

        let mut short = vec![file("short.ts", &[1, 2, 3])];
        filter_to_duplicate_candidates(&mut short, 1_000_000_000_000);
        assert!(short.is_empty());
    }
}
