//! Consistent-identifier refinement of raw clone groups.
//!
//! With `normalization.ignoreIdentifiers`, every identifier hashes to one
//! value, so the matcher pairs `a = b + c` with `x = x + x`. With
//! `normalization.consistentIdentifiers`, this step checks each raw group
//! after the hash match: the names of each instance must map one-to-one to
//! the names of a reference instance.
//!
//! The rule has two parts:
//!
//! 1. Full-length classes. Instances that map one-to-one over the full
//!    length form one class. A one-to-one mapping is an equivalence
//!    relation, so the classes partition the instances. Each class with two
//!    or more instances stays a clone of the full length.
//! 2. Windows. When the group has more than one class, the step compares the
//!    first instance of each class with the first instance of each other
//!    class. For each pair it finds every maximal window that maps
//!    one-to-one: at a token that breaks the mapping, the next window starts
//!    one token after the last earlier occurrence of the conflicting name.
//!    Pairs of classes that share one window merge into one clone, because
//!    one-to-one mappings compose. Each window of `min_tokens` or more tokens
//!    stays a clone.
//!
//! Every emitted clone is consistent. The later subset removal drops a
//! window that a longer clone already covers. Above
//! `MAX_PAIRWISE_CLASSES` classes, the step compares each class only with
//! the first class, so the work stays bounded.

use rustc_hash::FxHashMap;
use xxhash_rust::xxh3::Xxh3;

use super::FileData;
use super::candidates::Candidates;
use super::concatenation::SuffixIndex;
use super::extraction::RawGroup;
use super::filtering::IntervalIndex;
use crate::duplication::tokenize::{IdentifierRole, PunctuationType, TokenKindRef};

/// Which identifier roles participate in the one-to-one consistency bijection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConsistencyScope {
    /// Do not enforce an identifier bijection.
    #[default]
    Disabled,
    /// Enforce a one-to-one bijection only on renameable local identifiers
    /// (`IdentifierRole::is_local`). Free references, member names, and TypeScript
    /// primitive type keywords stay matched verbatim by hash and never conflict
    /// with renamed locals.
    LocalsOnly,
    /// Like [`Self::LocalsOnly`], for a comparison that matches references to
    /// module-level declarations verbatim by hash.
    NestedLocalsOnly,
    /// Enforce a one-to-one bijection over all identifiers and TypeScript
    /// primitive type keywords by bare spelling, matching the legacy
    /// `ignoreIdentifiers` + `consistentIdentifiers` contract.
    AllRoles,
}

/// Refine raw groups so that each emitted group has a one-to-one identifier
/// mapping between its instances.
///
/// Processes groups longest-first and skips any group whose every instance is
/// already covered by strictly longer emitted full-length consistent clones
/// that do not start with a trimmed semicolon, then restores original input
/// order so downstream equal-length tie-breaking stays identical to unpruned
/// refinement.
pub(super) fn refine_groups<I: SuffixIndex>(
    mut raw_groups: Candidates<I>,
    files: &[FileData],
    min_tokens: usize,
    scope: ConsistencyScope,
) -> Candidates<I> {
    raw_groups.sort_by_length();
    let mut covered = IntervalIndex::new(files.len());
    let mut pending_cover: Vec<(usize, usize, usize)> = Vec::new();
    let mut current_len = usize::MAX;
    let mut refined = Vec::new();

    for group in raw_groups.iter() {
        if group.length < current_len {
            for &(file_id, start, end) in &pending_cover {
                covered.insert(file_id, start, end);
            }
            pending_cover.clear();
            current_len = group.length;
        }
        if group
            .instances()
            .all(|(file_id, offset)| covered.is_covered(file_id, offset, group.length))
        {
            continue;
        }
        let before = refined.len();
        refine_group(
            &group.materialize(),
            files,
            min_tokens,
            scope,
            group.start,
            &mut refined,
        );
        for (_, emitted) in &refined[before..] {
            // Queue full-length, non-trimmed emitted groups to be flushed once
            // `group.length` strictly decreases. Every queued group has length
            // strictly greater than any group it skips, so downstream subset
            // removal is guaranteed to process it first regardless of order.
            if emitted.length == group.length && leading_semicolon_count(emitted, files) == 0 {
                for &(file_id, offset) in &emitted.instances {
                    pending_cover.push((file_id, offset, offset + emitted.length));
                }
            }
        }
    }
    // Restore original raw-group order (preserving sub-group emission order
    // within each raw group) so equal-length subset tie-breaking matches
    // unpruned refinement verbatim.
    refined.sort_by_key(|&(orig_idx, _)| orig_idx);
    drop(raw_groups);
    let mut result = Candidates::new();
    for (_, group) in refined {
        result.push(group.length, &group.instances);
    }
    result
}

/// Number of leading semicolon tokens shared by every instance of `group`,
/// matching `trim::trim_leading_semicolons` so `covered` only records ranges
/// that survive trimming without shrinking.
fn leading_semicolon_count(group: &RawGroup, files: &[FileData]) -> usize {
    let Some(&(file_id, offset)) = group.instances.first() else {
        return 0;
    };
    let tokens = &files[file_id].file_tokens.tokens;
    (0..group.length)
        .take_while(|&delta| {
            tokens.get(offset + delta).is_some_and(|token| {
                matches!(
                    token.kind,
                    TokenKindRef::Punctuation(PunctuationType::Semicolon)
                )
            })
        })
        .count()
}

fn refine_group(
    group: &RawGroup,
    files: &[FileData],
    min_tokens: usize,
    scope: ConsistencyScope,
    orig_idx: usize,
    out: &mut Vec<(usize, RawGroup)>,
) {
    let names: Vec<Vec<Option<&str>>> = group
        .instances
        .iter()
        .map(|&(file_id, offset)| identifier_names(&files[file_id], offset, group.length, scope))
        .collect();
    for planned in plan_groups(&names, group.length, min_tokens) {
        out.push((
            orig_idx,
            RawGroup {
                instances: planned
                    .instances
                    .iter()
                    .map(|&index| {
                        let (file_id, offset) = group.instances[index];
                        (file_id, offset + planned.start)
                    })
                    .collect(),
                length: planned.length,
            },
        ));
    }
}

/// One consistent clone: instance indices into the raw group, and a token
/// range relative to the start of each instance.
#[derive(Debug, PartialEq, Eq)]
struct PlannedGroup {
    instances: Vec<usize>,
    start: usize,
    length: usize,
}

fn plan_groups(names: &[Vec<Option<&str>>], length: usize, min_tokens: usize) -> Vec<PlannedGroup> {
    let classes = full_length_classes(names);
    if classes.len() == 1 && classes[0].len() == names.len() {
        return vec![PlannedGroup {
            instances: (0..names.len()).collect(),
            start: 0,
            length,
        }];
    }
    let mut planned = Vec::new();
    for class in &classes {
        if class.len() >= 2 {
            planned.push(PlannedGroup {
                instances: class.clone(),
                start: 0,
                length,
            });
        }
    }
    planned.extend(window_groups(names, &classes, min_tokens));
    planned
}

/// The identifier spelling at each position of one instance, `None` for tokens
/// excluded from the consistency bijection.
fn identifier_names(
    file: &FileData,
    offset: usize,
    length: usize,
    scope: ConsistencyScope,
) -> Vec<Option<&'_ str>> {
    (offset..offset + length)
        .map(|index| match file.file_tokens.tokens.get(index)?.kind {
            TokenKindRef::Identifier(name, role) => match scope {
                ConsistencyScope::LocalsOnly => role.is_local().then_some(name),
                ConsistencyScope::NestedLocalsOnly => {
                    matches!(role, IdentifierRole::Local).then_some(name)
                }
                ConsistencyScope::AllRoles => Some(name),
                ConsistencyScope::Disabled => None,
            },
            TokenKindRef::Keyword(kw) if scope == ConsistencyScope::AllRoles => {
                kw.ts_primitive_name()
            }
            _ => None,
        })
        .collect()
}

/// A one-to-one mapping between the identifier names of two instances.
#[derive(Default)]
struct Bijection<'a> {
    forward: FxHashMap<&'a str, &'a str>,
    backward: FxHashMap<&'a str, &'a str>,
}

impl<'a> Bijection<'a> {
    /// Add the pair `left -> right`. Returns `false` when the pair breaks
    /// the mapping.
    fn accept(&mut self, left: &'a str, right: &'a str) -> bool {
        match (self.forward.get(left), self.backward.get(right)) {
            (Some(&mapped), _) if mapped != right => false,
            (_, Some(&mapped)) if mapped != left => false,
            (Some(_), Some(_)) => true,
            _ => {
                self.forward.insert(left, right);
                self.backward.insert(right, left);
                true
            }
        }
    }

    #[cfg(test)]
    fn clear(&mut self) {
        self.forward.clear();
        self.backward.clear();
    }
}

fn accept_position<'a>(
    mapping: &mut Bijection<'a>,
    reference: Option<&'a str>,
    other: Option<&'a str>,
) -> bool {
    match (reference, other) {
        (Some(left), Some(right)) => mapping.accept(left, right),
        _ => true,
    }
}

fn maps_one_to_one(reference: &[Option<&str>], other: &[Option<&str>]) -> bool {
    let mut mapping = Bijection::default();
    reference
        .iter()
        .zip(other)
        .all(|(&left, &right)| accept_position(&mut mapping, left, right))
}

/// Canonical alpha-renaming signature of one instance's identifier sequence.
///
/// Two sequences with matching `Some`/`None` positions map one-to-one if and
/// only if their first-appearance ordinal sequences are identical. Bucketing
/// by this hash makes `full_length_classes` linear (`O(instances * length)`)
/// instead of quadratic (`O(instances * classes * length)`).
fn canonical_signature_hash<'a>(
    names: &[Option<&'a str>],
    ordinals: &mut FxHashMap<&'a str, u32>,
) -> u64 {
    ordinals.clear();
    let mut next_ordinal = 1_u32;
    let mut hasher = Xxh3::new();
    for &item in names {
        let code = match item {
            None => 0_u32,
            Some(name) => *ordinals.entry(name).or_insert_with(|| {
                let id = next_ordinal;
                next_ordinal += 1;
                id
            }),
        };
        hasher.update(&code.to_le_bytes());
    }
    hasher.digest()
}

/// Partition instance indices into classes that map one-to-one over the full
/// length.
fn full_length_classes<'a>(names: &[Vec<Option<&'a str>>]) -> Vec<Vec<usize>> {
    let mut classes: Vec<Vec<usize>> = Vec::new();
    let mut buckets: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
    let mut ordinals: FxHashMap<&'a str, u32> = FxHashMap::default();
    for (index, instance_names) in names.iter().enumerate() {
        let signature = canonical_signature_hash(instance_names, &mut ordinals);
        let bucket = buckets.entry(signature).or_default();
        let matched = bucket
            .iter()
            .copied()
            .find(|&class_idx| maps_one_to_one(&names[classes[class_idx][0]], instance_names));
        if let Some(class_idx) = matched {
            classes[class_idx].push(index);
        } else {
            let class_idx = classes.len();
            classes.push(vec![index]);
            bucket.push(class_idx);
        }
    }
    classes
}

/// Above this number of classes, each class is compared only with the first
/// class instead of with every other class.
const MAX_PAIRWISE_CLASSES: usize = 32;

/// Clones of the windows that two or more classes share.
fn window_groups(
    names: &[Vec<Option<&str>>],
    classes: &[Vec<usize>],
    min_tokens: usize,
) -> Vec<PlannedGroup> {
    let mut pairs_by_window: FxHashMap<(usize, usize), Vec<(usize, usize)>> = FxHashMap::default();
    let firsts = if classes.len() > MAX_PAIRWISE_CLASSES {
        1
    } else {
        classes.len()
    };
    for left in 0..firsts {
        for right in left + 1..classes.len() {
            let windows = maximal_windows(&names[classes[left][0]], &names[classes[right][0]]);
            for window in windows {
                if window.1 - window.0 >= min_tokens {
                    pairs_by_window
                        .entry(window)
                        .or_default()
                        .push((left, right));
                }
            }
        }
    }
    let mut windows: Vec<_> = pairs_by_window.into_iter().collect();
    windows.sort_unstable_by_key(|&(window, _)| window);
    let mut planned = Vec::new();
    for ((start, end), pairs) in windows {
        for component in connected_classes(classes.len(), &pairs) {
            let mut instances: Vec<usize> = component
                .iter()
                .flat_map(|&class| classes[class].iter().copied())
                .collect();
            instances.sort_unstable();
            planned.push(PlannedGroup {
                instances,
                start,
                length: end - start,
            });
        }
    }
    planned
}

/// Connected components of the classes that the pairs link, in order of
/// their smallest class. Classes without a pair are left out.
fn connected_classes(class_count: usize, pairs: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..class_count).collect();
    let find = |parent: &mut Vec<usize>, mut class: usize| {
        while parent[class] != class {
            parent[class] = parent[parent[class]];
            class = parent[class];
        }
        class
    };
    for &(left, right) in pairs {
        let (left, right) = (find(&mut parent, left), find(&mut parent, right));
        parent[left.max(right)] = left.min(right);
    }
    let mut linked = vec![false; class_count];
    for &(left, right) in pairs {
        linked[left] = true;
        linked[right] = true;
    }
    let mut components: Vec<Vec<usize>> = Vec::new();
    let mut component_of_root: FxHashMap<usize, usize> = FxHashMap::default();
    for class in (0..class_count).filter(|&class| linked[class]) {
        let root = find(&mut parent, class);
        let index = *component_of_root.entry(root).or_insert_with(|| {
            components.push(Vec::new());
            components.len() - 1
        });
        components[index].push(class);
    }
    components
}

/// Every maximal `[start, end)` window in which the names of two instances
/// map one-to-one.
///
/// Runs in `O(n)` time by storing the last position of each active mapping:
/// when a conflict advances `start` past a previous occurrence, entries with
/// `last_pos < start` become stale without clearing or rescanning the window.
fn maximal_windows(left: &[Option<&str>], right: &[Option<&str>]) -> Vec<(usize, usize)> {
    let mut windows = Vec::new();
    let mut forward: FxHashMap<&str, (&str, usize)> = FxHashMap::default();
    let mut backward: FxHashMap<&str, (&str, usize)> = FxHashMap::default();
    let mut start = 0;
    for position in 0..left.len() {
        let (Some(left_name), Some(right_name)) = (left[position], right[position]) else {
            continue;
        };
        let left_conflict = forward
            .get(left_name)
            .filter(|&&(_, last_pos)| last_pos >= start)
            .filter(|&&(mapped, _)| mapped != right_name)
            .map(|&(_, last_pos)| last_pos);
        let right_conflict = backward
            .get(right_name)
            .filter(|&&(_, last_pos)| last_pos >= start)
            .filter(|&&(mapped, _)| mapped != left_name)
            .map(|&(_, last_pos)| last_pos);
        if left_conflict.is_some() || right_conflict.is_some() {
            windows.push((start, position));
            if let Some(last_pos) = left_conflict {
                start = start.max(last_pos + 1);
            }
            if let Some(last_pos) = right_conflict {
                start = start.max(last_pos + 1);
            }
        }
        forward.insert(left_name, (right_name, position));
        backward.insert(right_name, (left_name, position));
    }
    windows.push((start, left.len()));
    windows
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use oxc_span::Span;

    use super::*;
    use crate::duplication::normalize::{
        HashedToken, IdentifierBlinding, NormalizationPlan, normalize_and_hash_plan,
    };
    use crate::duplication::tokenize::{
        FileTokens, IdentifierRole, KeywordType, OperatorType, ParseStatus, TokenStream,
    };

    fn names<'a>(tokens: &[&'a str]) -> Vec<Option<&'a str>> {
        tokens
            .iter()
            .map(|&token| (token != "+" && token != "=").then_some(token))
            .collect()
    }

    fn repeated(
        head: &'static str,
        tail: &'static str,
        body: &[&'static str],
    ) -> Vec<Option<&'static str>> {
        let mut tokens = vec![Some(head)];
        tokens.extend((0..30).map(|index| Some(body[index % body.len()])));
        tokens.push(Some(tail));
        tokens.extend((0..30).map(|index| Some(body[(index + 1) % body.len()])));
        tokens
    }

    fn group(instances: &[usize], start: usize, length: usize) -> PlannedGroup {
        PlannedGroup {
            instances: instances.to_vec(),
            start,
            length,
        }
    }

    fn make_role_file(
        path: &str,
        tokens: &[TokenKindRef<'_>],
        plan: NormalizationPlan,
    ) -> FileData {
        let mut stream = TokenStream::with_capacity(tokens.len());
        let mut source = String::new();
        for &kind in tokens {
            let text = match kind {
                TokenKindRef::Identifier(name, _) => name,
                TokenKindRef::Keyword(kw) => kw.ts_primitive_name().unwrap_or("kw"),
                TokenKindRef::Operator(OperatorType::Not) => "!",
                TokenKindRef::Operator(OperatorType::BitwiseNot) => "~",
                TokenKindRef::Punctuation(PunctuationType::Semicolon) => ";",
                _ => "t",
            };
            let start = u32::try_from(source.len()).unwrap();
            source.push_str(text);
            let end = u32::try_from(source.len()).unwrap();
            source.push('\n');
            stream.push_kind(kind, Span::new(start, end));
        }
        let file_tokens = FileTokens {
            tokens: stream,
            source,
            line_count: tokens.len(),
            parse_status: ParseStatus::default(),
            function_spans: Vec::new(),
            atomic_invocation_spans: Vec::new(),
            literal_argument_spans: Vec::new(),
        };
        let hashed_tokens: Vec<HashedToken> = normalize_and_hash_plan(&file_tokens.tokens, plan);
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from(path),
            file_tokens,
            hashed_tokens,
        }
    }

    fn locals_plan() -> NormalizationPlan {
        NormalizationPlan {
            identifiers: IdentifierBlinding::LocalsOnly,
            ignore_string_values: false,
            ignore_numeric_values: false,
            consistent_identifiers: true,
        }
    }

    fn all_plan() -> NormalizationPlan {
        NormalizationPlan {
            identifiers: IdentifierBlinding::All,
            ignore_string_values: false,
            ignore_numeric_values: false,
            consistent_identifiers: true,
        }
    }

    #[test]
    fn window_after_a_conflict_starts_after_the_conflicting_name() {
        let all = [repeated("a", "a", &["b"]), repeated("x", "z", &["y"])];
        let planned = plan_groups(&all, 62, 50);
        assert_eq!(planned, vec![group(&[0, 1], 1, 61)]);
    }

    #[test]
    fn pair_keeps_its_window_when_a_third_instance_breaks_often() {
        let all = [
            repeated("a", "a", &["b"]),
            repeated("x", "z", &["y"]),
            repeated("p", "p", &["q", "r", "q", "s"]),
        ];
        let planned = plan_groups(&all, 62, 50);
        assert!(planned.contains(&group(&[0, 1], 1, 61)), "{planned:?}");
        assert!(
            planned
                .iter()
                .all(|planned| !planned.instances.contains(&2)),
            "{planned:?}"
        );
    }

    #[test]
    fn three_instances_share_one_window() {
        let all = [
            repeated("a", "a", &["b"]),
            repeated("x", "z", &["y"]),
            repeated("p", "r", &["q"]),
        ];
        assert_eq!(
            plan_groups(&all, 62, 50),
            vec![group(&[1, 2], 0, 62), group(&[0, 1, 2], 1, 61)]
        );
    }

    #[test]
    fn consistent_pair_of_three_instances_keeps_the_full_length() {
        let all = [
            repeated("a", "c", &["b"]),
            repeated("x", "w", &["y"]),
            repeated("p", "p", &["q"]),
        ];
        let planned = plan_groups(&all, 62, 50);
        assert!(planned.contains(&group(&[0, 1], 0, 62)), "{planned:?}");
    }

    #[test]
    fn short_windows_of_three_instances_are_dropped() {
        let all = [
            repeated("a", "a", &["b", "c"]),
            repeated("x", "x", &["y", "y", "z"]),
            repeated("p", "p", &["q", "r", "q", "s"]),
        ];
        assert_eq!(plan_groups(&all, 62, 10), vec![]);
    }

    #[test]
    fn bijection_rejects_two_names_for_one() {
        let mut mapping = Bijection::default();
        assert!(mapping.accept("a", "x"));
        assert!(mapping.accept("b", "y"));
        assert!(mapping.accept("a", "x"));
        assert!(!mapping.accept("c", "x"), "x already stands for a");
        assert!(!mapping.accept("a", "z"), "a already maps to x");
    }

    #[test]
    fn all_roles_enforces_bare_name_and_includes_ts_primitives() {
        let l = IdentifierRole::Local;
        let m = IdentifierRole::Member;
        let f0 = make_role_file(
            "a.ts",
            &[
                TokenKindRef::Identifier("id", l),
                TokenKindRef::Identifier("id", m),
                TokenKindRef::Keyword(KeywordType::TsString),
            ],
            all_plan(),
        );
        let f1 = make_role_file(
            "b.ts",
            &[
                TokenKindRef::Identifier("name", l),
                TokenKindRef::Identifier("value", m),
                TokenKindRef::Keyword(KeywordType::TsNumber),
            ],
            all_plan(),
        );
        let n0 = identifier_names(&f0, 0, 3, ConsistencyScope::AllRoles);
        let n1 = identifier_names(&f1, 0, 3, ConsistencyScope::AllRoles);
        assert_eq!(n0, vec![Some("id"), Some("id"), Some("string")]);
        assert_eq!(n1, vec![Some("name"), Some("value"), Some("number")]);
        assert!(
            !maps_one_to_one(&n0, &n1),
            "AllRoles must reject mapping bare name `id` to both `name` and `value`"
        );

        let local_n0 = identifier_names(&f0, 0, 3, ConsistencyScope::LocalsOnly);
        let local_n1 = identifier_names(&f1, 0, 3, ConsistencyScope::LocalsOnly);
        assert_eq!(local_n0, vec![Some("id"), None, None]);
        assert_eq!(local_n1, vec![Some("name"), None, None]);
        assert!(maps_one_to_one(&local_n0, &local_n1));
    }

    #[test]
    fn full_length_classes_keeps_pairs_past_large_distinct_prefix() {
        // 600 distinct alpha-equivalence classes followed by a matching pair:
        // canonical bucketing must keep every class without dropping the tail pair.
        let mut instances: Vec<Vec<Option<&'static str>>> = (0..600)
            .map(|mask| {
                let mut seq = Vec::with_capacity(14);
                seq.push(Some("a"));
                for bit in 0..12 {
                    seq.push(Some(if (mask >> bit) & 1 == 1 { "a" } else { "b" }));
                }
                seq.push(Some("b"));
                seq
            })
            .collect();
        let tail_pattern = instances[599].clone();
        instances.push(tail_pattern);

        let classes = full_length_classes(&instances);
        assert_eq!(classes.len(), 600);
        assert_eq!(classes[599], vec![599, 600]);
    }

    #[test]
    fn window_groups_compares_class_zero_with_classes_beyond_128() {
        let mut instances: Vec<Vec<Option<&'static str>>> = Vec::with_capacity(140);
        let base = vec![Some("a"), Some("a"), Some("b"), Some("c"), Some("d")];
        instances.push(base);
        for mask in 1..=138_usize {
            let mut seq = vec![Some("x"), Some("y")];
            for bit in 0..3 {
                seq.push(Some(if (mask >> bit) & 1 == 1 { "x" } else { "z" }));
            }
            instances.push(seq);
        }
        // Class at the end matches class 0 on suffix [1..5) (length 4).
        instances.push(vec![Some("p"), Some("q"), Some("r"), Some("s"), Some("t")]);

        let classes = full_length_classes(&instances);
        let last_idx = instances.len() - 1;
        let planned = window_groups(&instances, &classes, 4);
        assert!(
            planned.iter().any(|g| g.start == 1
                && g.length == 4
                && g.instances.contains(&0)
                && g.instances.contains(&last_idx)),
            "class 0 must still be compared with classes beyond index 128"
        );
    }

    #[test]
    fn same_file_overlapping_left_extension_does_not_drop_valid_clone() {
        // Token pattern `001010010100` (0 = `!`, 1 = `~`), min_tokens = 3:
        // left-shifting `(0, 1)` and `(0, 6)` matches 7 tokens at `[0, 5]`,
        // which overlap and are rejected by extraction. `(0, 1)` and `(0, 6)`
        // (length 3, `010`) must survive consistency refinement.
        let z = TokenKindRef::Operator(OperatorType::Not);
        let o = TokenKindRef::Operator(OperatorType::BitwiseNot);
        let file = make_role_file("a.ts", &[z, z, o, z, o, z, z, o, z, o, z, z], locals_plan());
        let raw_groups = vec![
            RawGroup {
                instances: vec![(0, 2), (0, 7)],
                length: 5,
            },
            RawGroup {
                instances: vec![(0, 3), (0, 8)],
                length: 4,
            },
            RawGroup {
                instances: vec![(0, 1), (0, 6)],
                length: 3,
            },
            RawGroup {
                instances: vec![(0, 4), (0, 9)],
                length: 3,
            },
        ];
        let refined = refine_groups(
            Candidates::<u32>::from(raw_groups),
            &[file],
            3,
            ConsistencyScope::LocalsOnly,
        )
        .to_groups();
        assert!(
            refined
                .iter()
                .any(|g| g.length == 3 && g.instances == vec![(0, 1), (0, 6)]),
            "valid same-file clone at offsets [1, 6] must not be dropped"
        );
    }

    #[test]
    fn consistent_rename_is_one_class() {
        let reference = names(&["a", "=", "b", "+", "c"]);
        let renamed = names(&["x", "=", "y", "+", "z"]);
        assert_eq!(full_length_classes(&[reference, renamed]), vec![vec![0, 1]]);
    }

    #[test]
    fn inconsistent_rename_gives_maximal_windows() {
        let reference = names(&["a", "=", "b", "+", "c"]);
        let collapsed = names(&["x", "=", "x", "+", "x"]);
        assert_eq!(
            full_length_classes(&[reference.clone(), collapsed.clone()]).len(),
            2
        );
        assert_eq!(
            maximal_windows(&reference, &collapsed),
            vec![(0, 2), (1, 4), (3, 5)]
        );
    }

    #[test]
    fn window_covers_the_full_length_without_conflict() {
        let reference = names(&["a", "+", "a"]);
        let renamed = names(&["b", "+", "b"]);
        assert_eq!(maximal_windows(&reference, &renamed), vec![(0, 3)]);
    }

    #[test]
    fn linear_maximal_windows_matches_quadratic_reference() {
        fn reference_windows<'a>(
            left: &[Option<&'a str>],
            right: &[Option<&'a str>],
        ) -> Vec<(usize, usize)> {
            let mut windows = Vec::new();
            let mut mapping = Bijection::default();
            let mut last_left: FxHashMap<&'a str, usize> = FxHashMap::default();
            let mut last_right: FxHashMap<&'a str, usize> = FxHashMap::default();
            let mut start = 0;
            for position in 0..left.len() {
                let (Some(left_name), Some(right_name)) = (left[position], right[position]) else {
                    continue;
                };
                if mapping.accept(left_name, right_name) {
                    last_left.insert(left_name, position);
                    last_right.insert(right_name, position);
                    continue;
                }
                windows.push((start, position));
                let left_conflict = mapping
                    .forward
                    .get(left_name)
                    .is_some_and(|&mapped| mapped != right_name);
                let right_conflict = mapping
                    .backward
                    .get(right_name)
                    .is_some_and(|&mapped| mapped != left_name);
                if left_conflict {
                    start = start.max(last_left[left_name] + 1);
                }
                if right_conflict {
                    start = start.max(last_right[right_name] + 1);
                }
                mapping.clear();
                last_left.clear();
                last_right.clear();
                for earlier in start..=position {
                    if let (Some(left_name), Some(right_name)) = (left[earlier], right[earlier]) {
                        mapping.accept(left_name, right_name);
                        last_left.insert(left_name, earlier);
                        last_right.insert(right_name, earlier);
                    }
                }
            }
            windows.push((start, left.len()));
            windows
        }

        let alphabet = ["a", "b", "c", "d", "e"];
        let mut seed = 0x5eed_cafe_u64;
        for _ in 0..200 {
            let mut left = Vec::with_capacity(64);
            let mut right = Vec::with_capacity(64);
            for _ in 0..64 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                if seed.trailing_zeros() >= 2 {
                    left.push(None);
                    right.push(None);
                } else {
                    let l = alphabet[(seed as usize) % alphabet.len()];
                    let r = alphabet[((seed >> 8) as usize) % alphabet.len()];
                    left.push(Some(l));
                    right.push(Some(r));
                }
            }
            assert_eq!(
                maximal_windows(&left, &right),
                reference_windows(&left, &right)
            );
        }
    }

    #[test]
    fn shorter_windows_do_not_suppress_longer_later_group() {
        let l = IdentifierRole::Local;
        let f = IdentifierRole::Free;
        let files = vec![
            make_role_file(
                "a.ts",
                &[
                    TokenKindRef::Identifier("a", l),
                    TokenKindRef::Identifier("b", l),
                    TokenKindRef::Identifier("c", l),
                    TokenKindRef::Identifier("d", l),
                    TokenKindRef::Identifier("a", l),
                    TokenKindRef::Identifier("d", l),
                    TokenKindRef::Identifier("e", l),
                    TokenKindRef::Identifier("f", l),
                ],
                locals_plan(),
            ),
            make_role_file(
                "b.ts",
                &[
                    TokenKindRef::Identifier("x", l),
                    TokenKindRef::Identifier("y", l),
                    TokenKindRef::Identifier("z", l),
                    TokenKindRef::Identifier("w", l),
                    TokenKindRef::Identifier("p", l),
                    TokenKindRef::Identifier("q", l),
                    TokenKindRef::Identifier("r", l),
                    TokenKindRef::Identifier("s", l),
                ],
                locals_plan(),
            ),
            make_role_file(
                "c.ts",
                &[
                    TokenKindRef::Identifier("sentinel_free", f),
                    TokenKindRef::Identifier("b", l),
                    TokenKindRef::Identifier("c", l),
                    TokenKindRef::Identifier("d", l),
                    TokenKindRef::Identifier("a", l),
                    TokenKindRef::Identifier("d", l),
                    TokenKindRef::Identifier("e", l),
                    TokenKindRef::Identifier("f", l),
                ],
                locals_plan(),
            ),
            make_role_file(
                "d.ts",
                &[
                    TokenKindRef::Identifier("sentinel_free", f),
                    TokenKindRef::Identifier("y", l),
                    TokenKindRef::Identifier("z", l),
                    TokenKindRef::Identifier("w", l),
                    TokenKindRef::Identifier("p", l),
                    TokenKindRef::Identifier("q", l),
                    TokenKindRef::Identifier("r", l),
                    TokenKindRef::Identifier("s", l),
                ],
                locals_plan(),
            ),
        ];

        let raw_groups = vec![
            RawGroup {
                instances: vec![(0, 0), (1, 0)],
                length: 8,
            },
            RawGroup {
                instances: vec![(2, 0), (3, 0)],
                length: 8,
            },
            RawGroup {
                instances: vec![(0, 1), (2, 1)],
                length: 6,
            },
        ];

        let refined = refine_groups(
            Candidates::<u32>::from(raw_groups),
            &files,
            4,
            ConsistencyScope::LocalsOnly,
        )
        .to_groups();
        assert!(
            refined
                .iter()
                .any(|g| g.length == 6 && g.instances == vec![(0, 1), (2, 1)]),
            "shorter split windows must not suppress a longer consistent group"
        );
    }

    fn normalize_refined_groups(
        groups: Vec<RawGroup>,
        files: &[FileData],
        min_tokens: usize,
    ) -> Vec<(usize, Vec<(usize, usize)>)> {
        let mut groups = super::super::trim::trim_leading_semicolons(
            Candidates::<u32>::from(groups),
            files,
            min_tokens,
        )
        .to_groups();
        groups.sort_by_key(|g| std::cmp::Reverse(g.length));
        let mut covered = IntervalIndex::new(files.len());
        let mut surviving = Vec::new();
        for rg in groups {
            if rg
                .instances
                .iter()
                .all(|&(fid, off)| covered.is_covered(fid, off, rg.length))
            {
                continue;
            }
            for &(fid, off) in &rg.instances {
                covered.insert(fid, off, off + rg.length);
            }
            let mut insts = rg.instances;
            insts.sort_unstable();
            surviving.push((rg.length, insts));
        }
        surviving.sort();
        surviving
    }

    fn enumerate_raw_pairs(files: &[FileData], min_tokens: usize) -> Vec<RawGroup> {
        let mut raw = Vec::new();
        for f1 in 0..files.len() {
            for f2 in f1..files.len() {
                let n1 = files[f1].hashed_tokens.len();
                let n2 = files[f2].hashed_tokens.len();
                for o1 in 0..n1 {
                    let o2_start = if f1 == f2 { o1 + min_tokens } else { 0 };
                    for o2 in o2_start..n2 {
                        let len = matching_prefix_len(files, f1, o1, f2, o2);
                        if len >= min_tokens {
                            raw.push(RawGroup {
                                instances: vec![(f1, o1), (f2, o2)],
                                length: len,
                            });
                        }
                    }
                }
            }
        }
        raw
    }

    fn matching_prefix_len(
        files: &[FileData],
        f1: usize,
        o1: usize,
        f2: usize,
        o2: usize,
    ) -> usize {
        let h1 = &files[f1].hashed_tokens;
        let h2 = &files[f2].hashed_tokens;
        let mut len = 0;
        while o1 + len < h1.len()
            && o2 + len < h2.len()
            && (f1 != f2 || o1 + len < o2)
            && h1[o1 + len].hash == h2[o2 + len].hash
        {
            len += 1;
        }
        len
    }

    fn make_random_token_files(seed: &mut u64) -> Vec<FileData> {
        let idents = ["a", "b", "c", "d"];
        let mut files = Vec::new();
        for fidx in 0..3 {
            let mut toks = Vec::with_capacity(14);
            for _ in 0..14 {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 7;
                *seed ^= *seed << 17;
                let r = (*seed as usize) % 6;
                let kind = match r {
                    0 => TokenKindRef::Punctuation(PunctuationType::Semicolon),
                    1 => TokenKindRef::Operator(OperatorType::Not),
                    _ => TokenKindRef::Identifier(idents[r - 2], IdentifierRole::Local),
                };
                toks.push(kind);
            }
            files.push(make_role_file(&format!("f{fidx}.ts"), &toks, locals_plan()));
        }
        files
    }

    #[test]
    fn covered_pruning_matches_unpruned_refinement_after_trim_and_subsets() {
        let mut seed = 0x1234_5678_9abc_def0_u64;
        let min_tokens = 4;
        for scope in [ConsistencyScope::LocalsOnly, ConsistencyScope::AllRoles] {
            for _ in 0..80 {
                let files = make_random_token_files(&mut seed);
                let raw = enumerate_raw_pairs(&files, min_tokens);
                let mut unpruned = Vec::with_capacity(raw.len());
                for (idx, group) in raw.iter().enumerate() {
                    refine_group(group, &files, min_tokens, scope, idx, &mut unpruned);
                }
                let unpruned: Vec<RawGroup> = unpruned.into_iter().map(|(_, g)| g).collect();
                let got = normalize_refined_groups(
                    refine_groups(Candidates::<u32>::from(raw), &files, min_tokens, scope)
                        .to_groups(),
                    &files,
                    min_tokens,
                );
                let want = normalize_refined_groups(unpruned, &files, min_tokens);
                assert_eq!(
                    got, want,
                    "pruned refine_groups diverged from unpruned reference for {scope:?}"
                );
            }
        }
    }
}
