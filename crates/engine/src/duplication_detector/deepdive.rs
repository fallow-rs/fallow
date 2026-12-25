//! Deep-dive helpers for the `fallow duplication --trace` inspector: a stable
//! content fingerprint that addresses a clone group across runs, a group-level
//! refactoring suggestion, and a best-effort "dominant identifier" name for the
//! extracted function.
//!
//! These are pure functions over [`CloneInstance`] / [`CloneGroup`] so every
//! surface (human listing, `--trace dup:<fp>` lookup, the typed JSON wrappers,
//! and `trace_clone`) computes the same values without storing a field on the
//! core [`CloneGroup`] struct.

use std::path::Path;

use fallow_config::DetectionMode;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

use super::tokenize::{
    FragmentTokenizationKind, FragmentTokenizationStrategy, fragment_tokenization_kind,
};
use super::types::{CloneGroup, CloneInstance, RefactoringKind, RefactoringSuggestion};

/// Prefix marking a clone-group fingerprint addressable via `--trace`.
pub const FINGERPRINT_PREFIX: &str = "dup:";

/// Canonical identity for a clone group when assigning report-scoped handles.
///
/// Compact digests of canonically sorted fragments and locations make report
/// entries addressable without retaining a second copy of every source fragment
/// and path. Collision suffixes use lexical locations instead of these digests
/// so a different checkout prefix cannot change their order.
/// The separately hashed, sorted, deduplicated normalized instance sequences
/// provide the public content identity.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CloneFingerprintKey {
    fragments_digest: u128,
    locations_digest: u128,
    token_count: usize,
    line_count: usize,
    instance_count: usize,
}

const _: () = assert!(std::mem::size_of::<CloneFingerprintKey>() <= 64);

impl CloneFingerprintKey {
    /// Build a fingerprint key from clone-group parts.
    #[must_use]
    fn from_parts(instances: &[CloneInstance], token_count: usize, line_count: usize) -> Self {
        Self {
            fragments_digest: hash_distinct_fragments(instances),
            locations_digest: hash_sorted_locations(instances),
            token_count,
            line_count,
            instance_count: instances.len(),
        }
    }

    fn from_group(group: &CloneGroup) -> Self {
        Self::from_parts(&group.instances, group.token_count, group.line_count)
    }
}

/// Report-scoped clone fingerprint assignment.
///
/// Each handle has 16 hex digits. When a full hash occurs more than once,
/// every entry in that collision bucket receives a deterministic `-rN` suffix.
/// A group with a stored [`CloneGroup::handle`] keeps it, and does not count.
/// Legacy `-N` suffixes deliberately do not resolve, since their assignment
/// depended on the absolute checkout path and could address a different group.
#[derive(Debug, Clone)]
pub struct CloneFingerprintSet {
    by_key: FxHashMap<CloneFingerprintKey, String>,
    key_by_fingerprint: FxHashMap<String, CloneFingerprintKey>,
}

impl CloneFingerprintSet {
    /// Assign collision-free fingerprints for the report's clone groups.
    #[must_use]
    pub fn from_groups(groups: &[CloneGroup]) -> Self {
        Self::from_groups_with_ordered(groups).0
    }

    /// Assign collision-free fingerprints for the report's clone groups and
    /// return the assigned handle for each input group in order.
    #[must_use]
    pub(crate) fn from_groups_with_ordered(groups: &[CloneGroup]) -> (Self, Vec<String>) {
        let entries: Vec<_> = groups
            .par_iter()
            .map(|group| {
                (
                    group,
                    hash_instances(&group.instances),
                    CloneFingerprintKey::from_group(group),
                )
            })
            .collect();
        Self::from_hashed_entries_ordered(&entries)
    }

    /// Assign collision-free fingerprints for borrowed clone groups, with the
    /// same result as [`Self::from_groups`] for the same groups.
    #[must_use]
    pub(crate) fn from_group_refs(groups: &[&CloneGroup]) -> Self {
        let entries: Vec<_> = groups
            .par_iter()
            .map(|group| {
                (
                    *group,
                    hash_instances(&group.instances),
                    CloneFingerprintKey::from_group(group),
                )
            })
            .collect();
        Self::from_hashed_entries_ordered(&entries).0
    }

    /// Return the assigned fingerprint for a clone group.
    #[must_use]
    pub fn fingerprint_for_group(&self, group: &CloneGroup) -> String {
        self.by_key
            .get(&CloneFingerprintKey::from_group(group))
            .cloned()
            .unwrap_or_else(|| clone_fingerprint(&group.instances))
    }

    /// Return the config key used by `duplication.ignoredClones` for a group.
    #[must_use]
    pub fn ignored_clone_key_for_group(&self, group: &CloneGroup) -> String {
        format!(
            "{}:{}",
            self.fingerprint_for_group(group),
            group.instances.len()
        )
    }

    /// Return the assigned fingerprint for clone-group parts.
    #[must_use]
    pub(crate) fn fingerprint_for_parts(
        &self,
        instances: &[CloneInstance],
        token_count: usize,
        line_count: usize,
    ) -> String {
        let key = CloneFingerprintKey::from_parts(instances, token_count, line_count);
        self.by_key
            .get(&key)
            .cloned()
            .unwrap_or_else(|| clone_fingerprint(instances))
    }

    /// Find the group addressed by an assigned fingerprint.
    ///
    /// Ambiguous short handles created by low-32 collisions are intentionally
    /// absent from the lookup table, so callers get `None` instead of the first
    /// matching group.
    #[must_use]
    pub(crate) fn find_group<'a>(
        &self,
        groups: &'a [CloneGroup],
        fingerprint: &str,
    ) -> Option<&'a CloneGroup> {
        let key = self.key_by_fingerprint.get(fingerprint)?;
        groups
            .iter()
            .find(|group| CloneFingerprintKey::from_group(group) == *key)
    }

    #[cfg(test)]
    fn from_hashed_entries(entries: &[(&CloneGroup, u64)]) -> Self {
        let with_keys: Vec<_> = entries
            .iter()
            .map(|(group, hash)| (*group, *hash, CloneFingerprintKey::from_group(group)))
            .collect();
        Self::from_hashed_entries_ordered(&with_keys).0
    }

    fn from_hashed_entries_ordered(
        entries: &[(&CloneGroup, u64, CloneFingerprintKey)],
    ) -> (Self, Vec<String>) {
        let mut full_counts: FxHashMap<u64, usize> =
            FxHashMap::with_capacity_and_hasher(entries.len(), rustc_hash::FxBuildHasher);
        for (group, hash, _) in entries {
            if group.handle.is_none() {
                *full_counts.entry(*hash).or_insert(0) += 1;
            }
        }

        // Only full collisions need location ordering. Within one report, a
        // shared checkout prefix cancels in lexical comparisons. Hashing that
        // prefix instead would arbitrarily reorder groups after relocation.
        let mut sorted_entries: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(orig_idx, (group, hash, key))| {
                let locations = if full_counts.get(hash).copied().unwrap_or(0) > 1 {
                    sorted_locations(&group.instances)
                } else {
                    Vec::new()
                };
                (orig_idx, key.clone(), *hash, locations)
            })
            .collect();
        sorted_entries.sort_unstable_by(
            |(_, left, left_hash, left_locations), (_, right, right_hash, right_locations)| {
                left.fragments_digest
                    .cmp(&right.fragments_digest)
                    .then_with(|| left_locations.cmp(right_locations))
                    .then_with(|| left.token_count.cmp(&right.token_count))
                    .then_with(|| left.line_count.cmp(&right.line_count))
                    .then_with(|| left.instance_count.cmp(&right.instance_count))
                    .then_with(|| left_hash.cmp(right_hash))
            },
        );

        let mut full_ordinals: FxHashMap<u64, usize> = FxHashMap::default();
        let mut by_key =
            FxHashMap::with_capacity_and_hasher(entries.len(), rustc_hash::FxBuildHasher);
        let mut key_by_fingerprint =
            FxHashMap::with_capacity_and_hasher(entries.len(), rustc_hash::FxBuildHasher);

        for (orig_idx, key, hash, _) in &sorted_entries {
            let full_handle = fingerprint_for_hash(*hash);
            let fingerprint = if let Some(handle) = &entries[*orig_idx].0.handle {
                handle.clone()
            } else if full_counts.get(hash).copied().unwrap_or(0) == 1 {
                full_handle
            } else {
                let ordinal = full_ordinals.entry(*hash).or_insert(0);
                *ordinal += 1;
                format!("{full_handle}-r{ordinal}")
            };

            key_by_fingerprint.insert(fingerprint.clone(), key.clone());
            by_key.insert(key.clone(), fingerprint);
        }

        let mut ordered = vec![String::new(); entries.len()];
        for (orig_idx, key, _, _) in &sorted_entries {
            if let Some(fingerprint) = by_key.get(key) {
                ordered[*orig_idx].clone_from(fingerprint);
            }
        }

        (
            Self {
                by_key,
                key_by_fingerprint,
            },
            ordered,
        )
    }
}

/// Compute a mode-independent normalized content fingerprint for a clone
/// group from all distinct instance token sequences.
///
/// Whitespace, comments, and line endings are absent from the normalized token
/// hashes. Sorting and deduplicating sequences makes the fingerprint independent
/// of instance order while ensuring a token edit in any distinct instance
/// changes the group identity. Instance count is deliberately excluded and is
/// appended separately by [`CloneFingerprintSet::ignored_clone_key_for_group`].
///
/// Use the report fingerprint set to distinguish full hash collisions.
///
/// Hashes the empty string for an empty group (never produced by the detector,
/// which guarantees `>= 2` instances), so the result is still a well-formed
/// `dup:<16hex>` handle.
#[must_use]
pub fn clone_fingerprint(instances: &[CloneInstance]) -> String {
    fingerprint_for_hash(hash_instances(instances))
}

/// The [`clone_fingerprint`] of each group, in the order of `groups`.
///
/// Each fingerprint tokenizes the fragments of its group again, so the groups
/// hash on all cores.
#[must_use]
pub fn clone_fingerprints(groups: &[CloneGroup]) -> Vec<String> {
    groups
        .par_iter()
        .map(|group| clone_fingerprint(&group.instances))
        .collect()
}

/// Store the report handle in each group. It then stays when a filter removes
/// another group.
pub(super) fn assign_handles(groups: &mut [CloneGroup]) {
    let (_, handles) = CloneFingerprintSet::from_groups_with_ordered(groups);
    for (group, handle) in groups.iter_mut().zip(handles) {
        group.handle = Some(handle);
    }
}

/// The number of groups with each content hash. Each group has its handle from
/// [`assign_handles`].
pub(super) fn handle_counts(groups: &[CloneGroup]) -> FxHashMap<String, usize> {
    let mut counts = FxHashMap::default();
    for handle in groups.iter().filter_map(|group| group.handle.as_deref()) {
        *counts
            .entry(split_ordinal(handle).0.to_owned())
            .or_insert(0) += 1;
    }
    counts
}

/// Remove the stored handle of each group, except when `before` has more groups
/// with that content hash. Such a group would get another suffix.
pub(super) fn release_handles(groups: &mut [CloneGroup], before: &FxHashMap<String, usize>) {
    let now = handle_counts(groups);
    for group in groups {
        group.handle = group.handle.take().filter(|handle| {
            let hash = split_ordinal(handle).0;
            now.get(hash) != before.get(hash)
        });
    }
}

/// Assign handles that no group of `before` can get. In a bucket that `before`
/// has, the ordinals start after its last one. A filter can only lower the
/// ordinals of the other groups, so the handles stay different.
pub(super) fn assign_handles_after(groups: &mut [CloneGroup], before: &FxHashMap<String, usize>) {
    assign_handles(groups);
    for group in groups {
        group.handle = group.handle.take().map(|handle| {
            let (hash, ordinal) = split_ordinal(&handle);
            before.get(hash).map_or_else(
                || handle.clone(),
                |count| format!("{hash}-r{}", count + ordinal.unwrap_or(1)),
            )
        });
    }
}

fn split_ordinal(handle: &str) -> (&str, Option<usize>) {
    handle
        .split_once("-r")
        .map_or((handle, None), |(hash, n)| (hash, n.parse().ok()))
}

/// The digest leaves out `\r`. It orders the groups of one full-hash
/// collision, so a `\r` would swap their `-rN` suffixes between a CRLF and
/// an LF checkout.
fn hash_distinct_fragments(instances: &[CloneInstance]) -> u128 {
    let mut fragments = instances
        .iter()
        .map(|instance| without_carriage_returns(&instance.fragment))
        .collect::<Vec<_>>();
    fragments.sort_unstable();
    fragments.dedup();

    let mut hasher = Xxh3::new();
    for fragment in fragments {
        update_hash_bytes(&mut hasher, fragment.as_bytes());
    }
    hasher.digest128()
}

fn without_carriage_returns(fragment: &str) -> std::borrow::Cow<'_, str> {
    if fragment.contains('\r') {
        std::borrow::Cow::Owned(fragment.replace('\r', ""))
    } else {
        std::borrow::Cow::Borrowed(fragment)
    }
}

fn sorted_locations(instances: &[CloneInstance]) -> Vec<(&Path, usize, usize)> {
    let mut locations = instances
        .iter()
        .map(|instance| {
            (
                instance.file.as_path(),
                instance.start_line,
                instance.end_line,
            )
        })
        .collect::<Vec<_>>();
    locations.sort_unstable();
    locations
}

fn hash_sorted_locations(instances: &[CloneInstance]) -> u128 {
    let mut hasher = Xxh3::new();
    for (path, start_line, end_line) in sorted_locations(instances) {
        update_hash_bytes(&mut hasher, path.as_os_str().as_encoded_bytes());
        hasher.update(&start_line.to_le_bytes());
        hasher.update(&end_line.to_le_bytes());
    }
    hasher.digest128()
}

fn update_hash_bytes(hasher: &mut Xxh3, bytes: &[u8]) {
    hasher.update(&bytes.len().to_le_bytes());
    hasher.update(bytes);
}

fn hash_instances(instances: &[CloneInstance]) -> u64 {
    let mut sequences = distinct_fragment_inputs(instances)
        .into_iter()
        .map(|(kind, fragment)| normalized_fragment_sequence(kind.path(), fragment))
        .collect::<Vec<_>>();
    sequences.sort_unstable();
    sequences.dedup();
    hash_normalized_sequences(&sequences)
}

fn distinct_fragment_inputs(instances: &[CloneInstance]) -> Vec<(FragmentTokenizationKind, &str)> {
    let mut fragments = instances
        .iter()
        .map(|instance| {
            (
                fragment_tokenization_kind(
                    &instance.file,
                    FragmentTokenizationStrategy::Fingerprint,
                ),
                instance.fragment.as_str(),
            )
        })
        .collect::<Vec<_>>();
    fragments.sort_unstable();
    fragments.dedup();
    fragments
}

fn normalized_fragment_sequence(path: &Path, fragment: &str) -> Vec<u64> {
    let mut tokens = super::tokenize::tokenize_file(path, fragment, false).tokens;
    if tokens.is_empty() {
        // A clone can stop inside a block, so its fragment may not parse on its
        // own. Without this fallback, every such group hashes to the same empty
        // sequence and the baseline matches groups by report order.
        tokens = super::tokenize::tokenize_unparsed_fragment(fragment);
    }
    super::normalize::normalize_and_hash(&tokens, DetectionMode::Exact)
        .into_iter()
        .map(|token| token.hash)
        .collect()
}

fn hash_normalized_sequences(sequences: &[Vec<u64>]) -> u64 {
    let byte_len = sequences
        .iter()
        .map(|sequence| sequence.len().saturating_add(1))
        .sum::<usize>()
        .saturating_mul(std::mem::size_of::<u64>());
    let mut bytes = Vec::with_capacity(byte_len);
    for sequence in sequences {
        bytes.extend_from_slice(&(sequence.len() as u64).to_le_bytes());
        for hash in sequence {
            bytes.extend_from_slice(&hash.to_le_bytes());
        }
    }
    xxh3_64(&bytes)
}

/// Report whether a baseline key comes from the shared empty-sequence bucket.
///
/// Versions before the fix for issue #3290 gave every clone group whose code
/// did not parse on its own the hash of an empty token sequence, with a `-rN`
/// suffix in report order. Such a key cannot address one group, so a baseline
/// that contains one must be saved again. A report with only one such group
/// had no suffix, so its key is not detected here. That group shows as new
/// once, until the next save.
#[must_use]
pub fn is_unparsed_collision_key(key: &str) -> bool {
    let bucket = format!(
        "{FINGERPRINT_PREFIX}{:016x}-r",
        hash_normalized_sequences(&[Vec::new()])
    );
    key.starts_with(&bucket)
}

fn fingerprint_for_hash(hash: u64) -> String {
    format!("{FINGERPRINT_PREFIX}{hash:016x}")
}

/// Build a per-group `ExtractFunction` refactoring suggestion.
///
/// Mirrors the per-group branch of the families suggestion generator:
/// the savings is `(instances - 1)` copies of the group's line count, since one
/// copy survives as the extracted function and the rest collapse to call sites.
#[must_use]
pub fn group_refactoring_suggestion(group: &CloneGroup) -> RefactoringSuggestion {
    let estimated_savings = group.line_count * group.instances.len().saturating_sub(1);
    RefactoringSuggestion {
        kind: RefactoringKind::ExtractFunction,
        description: format!(
            "Extract the shared {}-line block into one function and call it from {} sites",
            group.line_count,
            group.instances.len(),
        ),
        estimated_savings,
    }
}

/// Best-effort name for the extracted function, derived from the most frequent
/// non-generic identifier in the representative fragment.
///
/// Returns `None` when the dominant identifier is generic (`data`, `result`,
/// loop counters), appears only once, or ties with another, so absence is the
/// low-confidence signal for both human and agent consumers. This is a
/// lexical heuristic over the raw fragment, not an AST analysis; it is advisory
/// and consumers should verify before applying.
#[must_use]
pub fn dominant_identifier(group: &CloneGroup) -> Option<String> {
    let fragment = group.instances.first().map(|inst| inst.fragment.as_str())?;
    let mut counts: FxHashMap<&str, usize> = FxHashMap::default();
    for word in identifier_words(fragment) {
        if is_generic_identifier(word) {
            continue;
        }
        *counts.entry(word).or_insert(0) += 1;
    }

    let mut best: Option<IdentifierCandidate<'_>> = None;
    let mut runner_up: Option<IdentifierCandidate<'_>> = None;
    for (word, count) in counts {
        let candidate = IdentifierCandidate {
            word,
            count,
            score: identifier_score(word, count),
        };
        if best
            .as_ref()
            .is_none_or(|cur| candidate_ranks_ahead(&candidate, cur))
        {
            runner_up = best.replace(candidate);
        } else if runner_up
            .as_ref()
            .is_none_or(|cur| candidate_ranks_ahead(&candidate, cur))
        {
            runner_up = Some(candidate);
        }
    }

    let best = best?;
    if best.count < 2 {
        return None;
    }

    if runner_up
        .as_ref()
        .is_some_and(|next| best.score.saturating_sub(next.score) < 2)
    {
        return None;
    }

    if is_plain_single_token(best.word) {
        let next_count = runner_up.as_ref().map_or(0, |candidate| candidate.count);
        if best.count < 3 || best.count < next_count + 2 {
            return None;
        }
    }

    Some(best.word.to_string())
}

fn candidate_ranks_ahead(a: &IdentifierCandidate<'_>, b: &IdentifierCandidate<'_>) -> bool {
    b.score
        .cmp(&a.score)
        .then_with(|| b.count.cmp(&a.count))
        .then_with(|| a.word.cmp(b.word))
        .is_lt()
}

#[derive(Debug)]
struct IdentifierCandidate<'a> {
    word: &'a str,
    count: usize,
    score: usize,
}

fn identifier_score(word: &str, count: usize) -> usize {
    let quality_bonus = if has_identifier_separator_or_case_transition(word) {
        5
    } else if word.chars().count() >= 8 {
        2
    } else {
        0
    };
    count * 5 + quality_bonus
}

fn is_plain_single_token(word: &str) -> bool {
    !has_identifier_separator_or_case_transition(word) && word.chars().count() < 8
}

fn has_identifier_separator_or_case_transition(word: &str) -> bool {
    if word.contains('_') || word.contains('$') {
        return true;
    }

    let mut previous = None;
    for ch in word.chars() {
        if previous.is_some_and(|prev: char| prev.is_ascii_lowercase() && ch.is_ascii_uppercase()) {
            return true;
        }
        previous = Some(ch);
    }
    false
}

/// Yield identifier-like words (`[A-Za-z_$][A-Za-z0-9_$]*`) from raw source.
fn identifier_words(source: &str) -> impl Iterator<Item = &str> {
    source
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
        .filter(|word| {
            !word.is_empty()
                && word
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        })
}

/// Identifiers too generic to make a useful extracted-function name, plus the
/// reserved words that show up as bare tokens in a fragment.
const GENERIC_IDENTIFIERS: &[&str] = &[
    "data",
    "result",
    "results",
    "item",
    "items",
    "value",
    "values",
    "val",
    "obj",
    "object",
    "arr",
    "array",
    "list",
    "map",
    "set",
    "key",
    "keys",
    "tmp",
    "temp",
    "acc",
    "cur",
    "curr",
    "prev",
    "next",
    "node",
    "el",
    "elem",
    "element",
    "args",
    "arg",
    "opts",
    "options",
    "params",
    "param",
    "props",
    "ctx",
    "context",
    "res",
    "req",
    "err",
    "error",
    "fn",
    "cb",
    "callback",
    "out",
    "input",
    "output",
    "name",
    "id",
    "index",
    "idx",
    "x",
    "y",
    "z",
    "i",
    "j",
    "k",
    "n",
    "m",
    "a",
    "b",
    "c",
    "e",
    "_",
    "const",
    "let",
    "var",
    "function",
    "return",
    "if",
    "else",
    "for",
    "while",
    "do",
    "switch",
    "case",
    "break",
    "continue",
    "new",
    "this",
    "true",
    "false",
    "null",
    "undefined",
    "void",
    "typeof",
    "instanceof",
    "in",
    "of",
    "class",
    "extends",
    "super",
    "import",
    "export",
    "from",
    "default",
    "async",
    "await",
    "yield",
    "type",
    "interface",
    "enum",
    "as",
    "is",
    "keyof",
    "readonly",
    "public",
    "private",
    "protected",
    "static",
    "get",
    "delete",
    "throw",
    "try",
    "catch",
    "finally",
    "string",
    "number",
    "boolean",
    "any",
    "unknown",
    "never",
    "bigint",
    "symbol",
    "Math",
    "JSON",
    "Object",
    "Array",
    "Promise",
    "BigInt",
    "Number",
    "String",
    "Boolean",
    "Symbol",
    "RegExp",
    "Date",
];

fn is_generic_identifier(word: &str) -> bool {
    word.chars().count() == 1 || GENERIC_IDENTIFIERS.contains(&word)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn instance(fragment: &str) -> CloneInstance {
        CloneInstance {
            is_symlink: false,
            file: PathBuf::from("a.ts"),
            start_line: 1,
            end_line: 5,
            start_col: 0,
            end_col: 0,
            fragment: fragment.to_string(),
            added: None,
        }
    }

    fn group(fragments: &[&str], line_count: usize) -> CloneGroup {
        CloneGroup {
            instances: fragments.iter().map(|f| instance(f)).collect(),
            token_count: 40,
            line_count,
            similarity: None,
            ..Default::default()
        }
    }

    fn relocated_collision_groups(root: &Path) -> Vec<CloneGroup> {
        ["src", "other"]
            .into_iter()
            .map(|directory| {
                let mut clone = group(&["alpha()", "alpha()"], 2);
                for (index, instance) in clone.instances.iter_mut().enumerate() {
                    instance.file = root.join(directory).join(format!("file-{index}.ts"));
                }
                clone
            })
            .collect()
    }

    /// A clone that stops before the closing brace of its function does not
    /// parse on its own.
    fn unclosed_function_fragment(constant: u32) -> String {
        format!(
            "export function scale(items: number[]): number[] {{\n  const out = items.map((item) => item * {constant});\n  return out;\n"
        )
    }

    /// Groups with unique code, plus pairs with the same code in other files,
    /// so the set holds both plain handles and `-rN` handles.
    fn many_groups(root: &Path) -> Vec<CloneGroup> {
        let mut groups: Vec<CloneGroup> = (0..1500)
            .map(|index| {
                let fragment = format!("const value{index} = compute({index}, {index} + 1);");
                group(&[&fragment, &fragment], 2)
            })
            .collect();
        for _ in 0..20 {
            groups.extend(relocated_collision_groups(root));
        }
        groups
    }

    fn fingerprints_on(threads: usize, groups: &[CloneGroup]) -> Vec<String> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("test pool should start");
        pool.install(|| {
            let fingerprints = CloneFingerprintSet::from_groups(groups);
            groups
                .iter()
                .map(|group| fingerprints.fingerprint_for_group(group))
                .collect()
        })
    }

    #[test]
    fn fingerprints_do_not_depend_on_the_thread_count() {
        let groups = many_groups(Path::new("/project"));
        let serial = fingerprints_on(1, &groups);
        assert_eq!(fingerprints_on(8, &groups), serial);
        let refs: Vec<&CloneGroup> = groups.iter().collect();
        let from_refs = CloneFingerprintSet::from_group_refs(&refs);
        let from_refs: Vec<String> = groups
            .iter()
            .map(|group| from_refs.fingerprint_for_group(group))
            .collect();
        assert_eq!(from_refs, serial);
        let one_by_one: Vec<String> = groups
            .iter()
            .map(|group| clone_fingerprint(&group.instances))
            .collect();
        assert_eq!(clone_fingerprints(&groups), one_by_one);
        assert!(
            serial.iter().any(|fingerprint| fingerprint.contains("-r")),
            "the groups must hold a full-hash collision"
        );
    }

    #[test]
    fn unparseable_fragments_keep_distinct_fingerprints() {
        let first = unclosed_function_fragment(7);
        let second = unclosed_function_fragment(13);
        assert_ne!(
            hash_instances(&group(&[&first, &first], 3).instances),
            hash_instances(&group(&[&second, &second], 3).instances),
            "different code must not share the empty-sequence hash"
        );
    }

    #[test]
    fn detects_keys_from_the_old_empty_sequence_bucket() {
        assert!(is_unparsed_collision_key("dup:c77b3abb6f87acd9-r3:2"));
        assert!(!is_unparsed_collision_key("dup:c77b3abb6f87acd9:2"));
        assert!(!is_unparsed_collision_key("dup:6f87acd9:2"));
        let fragment = unclosed_function_fragment(7);
        let fingerprints = CloneFingerprintSet::from_groups(&[group(&[&fragment, &fragment], 3)]);
        let key = fingerprints.ignored_clone_key_for_group(&group(&[&fragment, &fragment], 3));
        assert!(!is_unparsed_collision_key(&key));
    }

    #[test]
    fn unparseable_fragments_ignore_whitespace_and_comments() {
        let compact = unclosed_function_fragment(7);
        let spaced = compact.replace("  return out;", "  // done\n    return   out;");
        assert_eq!(
            hash_instances(&group(&[&compact], 3).instances),
            hash_instances(&group(&[&spaced], 3).instances),
        );
    }

    #[test]
    fn baseline_reports_only_the_new_unparseable_clone() {
        use super::super::types::DuplicationReport;
        use crate::baseline::{DuplicationBaselineData, filter_new_clone_groups};

        let root = Path::new("/project");
        let pair = |constant: u32, name: &str| {
            let fragment = unclosed_function_fragment(constant);
            let mut clone = group(&[&fragment, &fragment], 3);
            for (index, instance) in clone.instances.iter_mut().enumerate() {
                instance.file = root.join(format!("src/{name}-{index}.ts"));
            }
            clone
        };
        let baseline_report = DuplicationReport {
            clone_groups: vec![pair(7, "a"), pair(13, "c"), pair(29, "e")],
            ..Default::default()
        };
        let baseline = DuplicationBaselineData::from_report(&baseline_report, root);

        let mut current = baseline_report.clone_groups;
        current.push(pair(3, "g"));
        let filtered = filter_new_clone_groups(
            DuplicationReport {
                clone_groups: current,
                ..Default::default()
            },
            &baseline,
            root,
        );
        let files: Vec<_> = filtered
            .clone_groups
            .iter()
            .flat_map(|clone| clone.instances.iter().map(|i| i.file.clone()))
            .collect();
        assert_eq!(
            files,
            vec![root.join("src/g-0.ts"), root.join("src/g-1.ts")]
        );
    }

    #[test]
    fn fingerprint_set_relocation_preserves_collision_identity() {
        const RELOCATIONS: usize = 32;
        let groups = relocated_collision_groups(Path::new("/original/checkout"));
        let fingerprints = CloneFingerprintSet::from_groups(&groups);
        let expected = fingerprints.fingerprint_for_group(&groups[0]);
        for index in 0..RELOCATIONS {
            let root = PathBuf::from(format!("/different/checkout-{index}/with spaces/café"));
            let mut relocated = relocated_collision_groups(&root);
            relocated.reverse();
            for group in &mut relocated {
                group.instances.reverse();
            }
            let actual = CloneFingerprintSet::from_groups(&relocated);
            assert_eq!(
                actual.fingerprint_for_group(&relocated[1]),
                expected,
                "{root:?}"
            );
            assert!(std::ptr::eq(
                actual
                    .find_group(&relocated, &expected)
                    .expect("relocated trace handle resolves"),
                &raw const relocated[1],
            ));
            assert_eq!(
                actual.fingerprint_for_parts(
                    &relocated[1].instances,
                    relocated[1].token_count,
                    relocated[1].line_count
                ),
                expected,
            );
        }
    }

    #[test]
    fn corrected_collision_handles_do_not_alias_legacy_ordinals() {
        let groups = relocated_collision_groups(Path::new("/project"));
        let fingerprints = CloneFingerprintSet::from_groups(&groups);
        for group in &groups {
            let corrected = fingerprints.fingerprint_for_group(group);
            assert!(corrected.contains("-r"));
            let legacy = corrected.replacen("-r", "-", 1);
            assert!(fingerprints.find_group(&groups, &legacy).is_none());
            assert!(fingerprints.find_group(&groups, &corrected).is_some());
        }
    }

    #[test]
    fn relocated_collision_suppression_matches_only_corrected_handles() {
        use super::super::types::DuplicationReport;
        use crate::baseline::{DuplicationBaselineData, filter_new_clone_groups};

        let original = DuplicationReport {
            clone_groups: relocated_collision_groups(Path::new("/original/checkout")),
            ..Default::default()
        };
        let fingerprints = CloneFingerprintSet::from_groups(&original.clone_groups);
        let reviewed = fingerprints.ignored_clone_key_for_group(&original.clone_groups[0]);
        let baseline =
            DuplicationBaselineData::from_report(&original, Path::new("/original/checkout"));
        let root = Path::new("/relocated/with spaces/café");
        let mut relocated = DuplicationReport {
            clone_groups: relocated_collision_groups(root),
            ..Default::default()
        };
        relocated.clone_groups.reverse();
        for group in &mut relocated.clone_groups {
            group.instances.reverse();
        }
        let remaining_location = relocated.clone_groups[0].instances[0].file.clone();

        let mut ignored = relocated.clone();
        super::super::apply_ignored_clones_filter(&mut ignored, std::slice::from_ref(&reviewed));
        assert_eq!(ignored.clone_groups.len(), 1);
        assert_eq!(
            ignored.clone_groups[0].instances[0].file,
            remaining_location
        );
        assert_eq!(ignored.stats.clone_groups_ignored, 1);

        let mut partial_baseline =
            DuplicationBaselineData::from_report(&original, Path::new("/original/checkout"));
        partial_baseline.normalized_clone_fingerprints = vec![reviewed.clone()];
        // The baseline filter returns the report order, so the instance order
        // of the reversed input does not survive. The location still names
        // the group that stays.
        let filtered = filter_new_clone_groups(relocated.clone(), &partial_baseline, root);
        assert_eq!(filtered.clone_groups.len(), 1);
        assert!(
            filtered.clone_groups[0]
                .instances
                .iter()
                .any(|instance| instance.file == remaining_location)
        );
        assert!(
            filter_new_clone_groups(relocated.clone(), &baseline, root)
                .clone_groups
                .is_empty()
        );

        let legacy = reviewed.replacen("-r", "-", 1);
        super::super::apply_ignored_clones_filter(&mut relocated, std::slice::from_ref(&legacy));
        assert_eq!(relocated.clone_groups.len(), original.clone_groups.len());
        partial_baseline.normalized_clone_fingerprints = vec![legacy];
        let filtered = filter_new_clone_groups(relocated, &partial_baseline, root);
        assert_eq!(filtered.clone_groups.len(), original.clone_groups.len());
    }

    #[test]
    fn fingerprint_is_stable_and_prefixed() {
        let g = group(&["foo(bar)", "foo(baz)"], 3);
        let fp1 = clone_fingerprint(&g.instances);
        let fp2 = clone_fingerprint(&g.instances);
        assert_eq!(fp1, fp2);
        assert!(fp1.starts_with("dup:"));
        assert_eq!(fp1.len(), "dup:".len() + 16);
    }

    #[test]
    fn compact_fingerprint_key_is_independent_of_instance_order() {
        let mut original = group(&["alpha()", "beta()"], 3);
        original.instances[0].file = PathBuf::from("src/a.ts");
        original.instances[0].start_line = 2;
        original.instances[1].file = PathBuf::from("src/b.ts");
        original.instances[1].start_line = 8;
        let mut reordered = original.clone();
        reordered.instances.reverse();

        assert_eq!(
            CloneFingerprintKey::from_group(&original),
            CloneFingerprintKey::from_group(&reordered)
        );
    }

    #[test]
    fn duplicate_fragments_are_deduplicated_before_tokenization() {
        let mut clones = group(&["alpha()", "alpha()", "alpha()"], 2);
        clones.instances[0].file = PathBuf::from("src/a.ts");
        clones.instances[1].file = PathBuf::from("src/b.ts");
        clones.instances[2].file = PathBuf::from("src/c.ts");
        assert_eq!(distinct_fragment_inputs(&clones.instances).len(), 1);

        clones.instances[2].file = PathBuf::from("src/c.css");
        assert_eq!(
            distinct_fragment_inputs(&clones.instances).len(),
            2,
            "equal source still needs separate tokenization when syntax differs"
        );
    }

    #[test]
    fn fingerprint_differs_for_different_content() {
        let a = group(&["alpha()"], 2);
        let b = group(&["beta()"], 2);
        assert_ne!(
            clone_fingerprint(&a.instances),
            clone_fingerprint(&b.instances)
        );
    }

    /// Two groups whose fragments differ only in a comment share one full
    /// hash, so the `-rN` suffix follows the order of their fragment digests.
    fn colliding_groups(variant: usize, line_ending: &str) -> Vec<CloneGroup> {
        ["left", "right"]
            .into_iter()
            .map(|side| {
                let fragment = format!("alpha();{line_ending}// {side} {variant}{line_ending}");
                let mut clone = group(&[&fragment, &fragment], 2);
                for (index, instance) in clone.instances.iter_mut().enumerate() {
                    instance.file = PathBuf::from(format!("{side}-{index}.ts"));
                }
                clone
            })
            .collect()
    }

    #[test]
    fn collision_suffixes_ignore_line_endings() {
        for variant in 0..16 {
            let lf = colliding_groups(variant, "\n");
            let crlf = colliding_groups(variant, "\r\n");
            let lf_set = CloneFingerprintSet::from_groups(&lf);
            let crlf_set = CloneFingerprintSet::from_groups(&crlf);
            let lf_handles: Vec<_> = lf.iter().map(|g| lf_set.fingerprint_for_group(g)).collect();
            let crlf_handles: Vec<_> = crlf
                .iter()
                .map(|g| crlf_set.fingerprint_for_group(g))
                .collect();
            assert!(lf_handles[0].ends_with("-r1") || lf_handles[0].ends_with("-r2"));
            assert_eq!(lf_handles, crlf_handles, "variant {variant}");
        }
    }

    #[test]
    fn fingerprint_ignores_formatting_comments_and_line_endings() {
        let compact = group(
            &["const total = left + right;", "const total = left + right;"],
            2,
        );
        let formatted = group(
            &[
                "const  total=left + right; // reviewed\r\n",
                "/* reviewed */\nconst total = left + right;",
            ],
            3,
        );

        assert_eq!(
            clone_fingerprint(&compact.instances),
            clone_fingerprint(&formatted.instances)
        );
    }

    #[test]
    fn fingerprint_changes_when_any_distinct_instance_changes_tokens() {
        let reviewed = group(&["alpha()", "alpha()"], 2);
        let edited = group(&["alpha()", "beta()"], 2);

        assert_ne!(
            clone_fingerprint(&reviewed.instances),
            clone_fingerprint(&edited.instances)
        );
    }

    #[test]
    fn fingerprint_is_independent_of_instance_order_and_count() {
        let two = group(&["alpha()", "beta()"], 2);
        let three_reordered = group(&["beta()", "alpha()", "alpha()"], 2);

        assert_eq!(
            clone_fingerprint(&two.instances),
            clone_fingerprint(&three_reordered.instances)
        );

        let two_set = CloneFingerprintSet::from_groups(std::slice::from_ref(&two));
        let three_set = CloneFingerprintSet::from_groups(std::slice::from_ref(&three_reordered));
        assert_ne!(
            two_set.ignored_clone_key_for_group(&two),
            three_set.ignored_clone_key_for_group(&three_reordered)
        );
    }

    #[test]
    fn fingerprint_set_always_uses_the_full_hash() {
        let a = group(&["alpha()"], 2);
        let b = group(&["beta()"], 2);
        let c = group(&["gamma()"], 2);
        let entries = vec![
            (&a, 0x0000_0001_1234_5678_u64),
            (&b, 0x0000_0002_1234_5678_u64),
            (&c, 0x0000_0003_8765_4321_u64),
        ];

        let fingerprints = CloneFingerprintSet::from_hashed_entries(&entries);

        assert_eq!(
            fingerprints.fingerprint_for_group(&a),
            "dup:0000000112345678"
        );
        assert_eq!(
            fingerprints.fingerprint_for_group(&b),
            "dup:0000000212345678"
        );
        assert_eq!(
            fingerprints.fingerprint_for_group(&c),
            "dup:0000000387654321"
        );
        assert!(
            fingerprints
                .find_group(&[a.clone(), b.clone(), c.clone()], "dup:12345678")
                .is_none()
        );
        assert_eq!(
            fingerprints
                .find_group(&[a, b, c], "dup:0000000212345678")
                .and_then(|group| group.instances.first())
                .map(|inst| inst.fragment.as_str()),
            Some("beta()")
        );
    }

    #[test]
    fn fingerprint_set_suffixes_full_hash_collisions() {
        let a = group(&["alpha()"], 2);
        let b = group(&["beta()"], 2);
        let mut entries = vec![
            (&a, 0x0000_0001_1234_5678_u64),
            (&b, 0x0000_0001_1234_5678_u64),
        ];

        let fingerprints = CloneFingerprintSet::from_hashed_entries(&entries);
        entries.reverse();
        let reversed_fingerprints = CloneFingerprintSet::from_hashed_entries(&entries);

        let a_fingerprint = fingerprints.fingerprint_for_group(&a);
        let b_fingerprint = fingerprints.fingerprint_for_group(&b);
        assert_eq!(
            a_fingerprint,
            reversed_fingerprints.fingerprint_for_group(&a)
        );
        assert_eq!(
            b_fingerprint,
            reversed_fingerprints.fingerprint_for_group(&b)
        );
        let mut assigned = vec![a_fingerprint, b_fingerprint];
        assigned.sort_unstable();
        assert_eq!(
            assigned,
            ["dup:0000000112345678-r1", "dup:0000000112345678-r2"]
        );
        assert!(
            fingerprints
                .find_group(&[a.clone(), b.clone()], "dup:12345678")
                .is_none()
        );
        assert!(
            fingerprints
                .find_group(&[a, b], "dup:0000000112345678")
                .is_none()
        );
    }

    #[test]
    fn group_suggestion_savings_is_lines_times_extra_copies() {
        let g = group(&["x", "x", "x"], 10); // 3 instances, 10 lines
        let suggestion = group_refactoring_suggestion(&g);
        assert_eq!(suggestion.kind, RefactoringKind::ExtractFunction);
        assert_eq!(suggestion.estimated_savings, 20); // 10 * (3 - 1)
    }

    #[test]
    fn dominant_identifier_picks_repeated_domain_name() {
        let g = group(
            &["function buildInvoice(invoice) { return invoice.total + invoice.tax; }"],
            3,
        );
        assert_eq!(dominant_identifier(&g).as_deref(), Some("invoice"));
    }

    #[test]
    fn dominant_identifier_none_on_generic() {
        let g = group(&["const data = result.map((item) => item.value);"], 3);
        assert_eq!(dominant_identifier(&g), None);
    }

    #[test]
    fn dominant_identifier_skips_ts_primitive_keywords_and_globals() {
        let g = group(
            &["const parseUser = z.string(); parseUser(z.number()); parseUser.or(z.string());"],
            4,
        );
        assert_eq!(dominant_identifier(&g).as_deref(), Some("parseUser"));
        let only_keywords = group(&["const x: string = y as string; return x as any;"], 3);
        assert_eq!(dominant_identifier(&only_keywords), None);
        let g_global = group(&["Math.max(Math.floor(Math.abs(v)), 0)"], 3);
        assert_eq!(dominant_identifier(&g_global), None);
    }

    #[test]
    fn dominant_identifier_none_on_single_letter_type_param() {
        let g = group(
            &["function id<T>(x: T): T { const a: T = x; return a as T; }"],
            3,
        );
        assert_eq!(dominant_identifier(&g), None);
    }

    #[test]
    fn dominant_identifier_none_on_tie() {
        let g = group(&["alpha(); beta();"], 2); // each appears once, no count >= 2
        assert_eq!(dominant_identifier(&g), None);
    }

    #[test]
    fn dominant_identifier_prefers_structured_names() {
        let g = group(
            &["parseSchema(input); parseSchema(cache); helper(); helper();"],
            3,
        );
        assert_eq!(dominant_identifier(&g).as_deref(), Some("parseSchema"));
    }

    #[test]
    fn dominant_identifier_requires_plain_token_margin() {
        let low_signal = group(&["schema(); schema(); parseUser();"], 3);
        assert_eq!(dominant_identifier(&low_signal), None);

        let strong = group(&["schema(); schema(); schema(); schema(); parseUser();"], 3);
        assert_eq!(dominant_identifier(&strong).as_deref(), Some("schema"));
    }

    #[test]
    fn dominant_identifier_is_stable_across_word_order() {
        let first = group(
            &["helper(); parseSchema(input); helper(); parseSchema(cache);"],
            3,
        );
        let second = group(
            &["parseSchema(input); helper(); parseSchema(cache); helper();"],
            3,
        );

        assert_eq!(dominant_identifier(&first), dominant_identifier(&second));
        assert_eq!(dominant_identifier(&first).as_deref(), Some("parseSchema"));
    }
}
