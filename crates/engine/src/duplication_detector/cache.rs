//! Persistent token cache for duplication analysis.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use bitcode::{Decode, Encode};
use fallow_io::path_guard::CacheTarget;
use fallow_types::source_fingerprint::SourceFingerprint;
use fallow_types::suppress::{
    PolicyRuleSuppression, RangeMarkerProblem, RangeMarkerProblemKind, SuppressionScope,
    SuppressionTarget,
};
use oxc_span::Span;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use tempfile::NamedTempFile;
use xxhash_rust::xxh3::xxh3_64;

use super::normalize::{HashedToken, NormalizationPlan};
use super::shared_parse::small_file_outcome;
use super::source_problems::ParseProblem;
use super::token_stream::{ExactKind, ExactTokens, TokenStream};
use super::tokenize::{FileTokens, ParseStatus, TypeStripping};
use super::{SourceDigest, TokenDetail, TokenizeOutcome, TokenizedFile};
use crate::suppress::{self, Rule, Suppression};
use fallow_extract::cache::DUPLICATION_CACHE_VERSION;

/// Number of shards per duplication token cache file. Must be a power of two.
const SHARD_COUNT: usize = 32;

/// Maximum serialized size accepted across all shards of one cache load.
const MAX_DUPLICATION_CACHE_SIZE: u64 = 512 * 1024 * 1024;

/// Maximum serialized size accepted for one shard file on load.
const MAX_DUPLICATION_CACHE_SHARD_SIZE: u64 = 64 * 1024 * 1024;

/// Extracted token payload cached for one file.
pub(super) struct TokenPayload<'a> {
    pub(super) hashed_tokens: &'a [HashedToken],
    pub(super) file_tokens: &'a FileTokens,
    pub(super) suppressions: &'a [Suppression],
    pub(super) range_problems: &'a [RangeMarkerProblem],
    pub(super) parse_problem: Option<ParseProblem>,
}

#[derive(Debug, Encode, Decode)]
struct CacheStore {
    version: u32,
    /// The key is from [`cache_key`].
    entries: FxHashMap<Vec<u8>, CachedTokenFile>,
}

/// The token data of one file that exact detection reads.
///
/// The entry has no source and no token texts. A run reads the source again
/// only for a file that holds a reported clone, a range marker, or a clone
/// candidate for the identifier check.
#[derive(Debug, Clone, Encode, Decode)]
pub(super) struct CachedTokenFile {
    mtime_ns: u64,
    /// Inode change time, or `0` where the platform reports none (always the
    /// case on Windows). Paired with `mtime_ns` so a same-length rewrite with
    /// a restored mtime cannot serve the previous file's token stream. When
    /// it is unavailable, `TokenCache::get_by_fingerprint` falls back to
    /// comparing the digest of the real file content instead of refusing the
    /// cache outright.
    ctime_ns: u64,
    file_size: u64,
    /// The length of the source without its byte order mark.
    source_len: u64,
    /// The hash of the source without its byte order mark.
    source_hash: u64,
    normalization_hash: u64,
    /// The hash of each token, in token order.
    token_hashes: Vec<u64>,
    token_kinds: Vec<ExactKind>,
    /// The span of each token, from [`pack_spans`].
    token_spans: Vec<u8>,
    function_spans: Vec<CachedSpan>,
    atomic_invocation_spans: Vec<CachedSpan>,
    literal_argument_spans: Vec<CachedSpan>,
    line_count: u64,
    suppressions: Vec<CachedSuppression>,
    range_problems: Vec<CachedRangeMarkerProblem>,
    /// The parse errors of the file, so a run that takes its tokens from the
    /// cache reports them again.
    parse_problem: Option<ParseProblem>,
}

#[derive(Debug, Clone, Encode, Decode)]
struct CachedRangeMarkerProblem {
    line: u32,
    kind: u8,
    token: Option<String>,
}

impl CachedTokenFile {
    fn source_fingerprint(&self) -> SourceFingerprint {
        SourceFingerprint::with_ctime(self.mtime_ns, self.ctime_ns, self.file_size)
    }

    fn source_digest(&self) -> SourceDigest {
        SourceDigest {
            len: usize::try_from(self.source_len).unwrap_or(usize::MAX),
            hash: self.source_hash,
        }
    }

    /// True when each token has one kind, one span and one hash. The
    /// detectors read the parts of a token at the same index.
    fn is_well_formed(&self) -> bool {
        let tokens = self.token_hashes.len();
        self.token_kinds.len() == tokens && packed_span_count(&self.token_spans) == Some(tokens)
    }
}

impl CacheStore {
    /// True when every entry belongs to `shard` and passes
    /// [`CachedTokenFile::is_well_formed`]. A cache directory is a path in the
    /// checkout, so the loader drops a shard that fails the check and the run
    /// tokenizes those files again.
    fn is_well_formed_for_shard(&self, shard: usize) -> bool {
        self.entries
            .iter()
            .all(|(key, entry)| shard_index(key) == shard && entry.is_well_formed())
    }
}

#[derive(Debug, Clone, Encode, Decode)]
struct CachedSpan {
    start: u32,
    end: u32,
}

#[derive(Debug, Clone, Encode, Decode)]
struct CachedSuppression {
    line: u32,
    comment_line: u32,
    kind: u8,
    policy_pack: String,
    policy_rule_id: String,
    /// `fallow-ignore-end` line of a range. 0 = not a range.
    range_end_line: u32,
}

#[derive(Debug, Clone)]
pub(super) struct TokenCacheEntry {
    pub hashed_tokens: Vec<HashedToken>,
    pub file_tokens: FileTokens,
    pub suppressions: Vec<Suppression>,
    pub range_problems: Vec<RangeMarkerProblem>,
    pub parse_problem: Option<ParseProblem>,
}

#[derive(Debug)]
struct CacheShard {
    store: CacheStore,
    dirty: bool,
    on_disk: bool,
}

impl CacheShard {
    fn empty() -> Self {
        Self {
            store: CacheStore::new(),
            dirty: false,
            on_disk: false,
        }
    }

    fn load(
        dir: &Path,
        write_base: &Path,
        file: TokenCacheFile,
        shard: usize,
        remaining_bytes: &AtomicU64,
    ) -> Self {
        let limit = remaining_bytes
            .load(Ordering::Relaxed)
            .min(MAX_DUPLICATION_CACHE_SHARD_SIZE);
        if limit == 0 {
            return Self::empty();
        }
        let name = file.shard_name(shard);
        let Ok(data) = CacheTarget::inside(write_base)
            .with_dir(dir)
            .read_file(&name, limit)
        else {
            return Self::empty();
        };
        let len = data.len() as u64;
        if remaining_bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(len)
            })
            .is_err()
        {
            return Self::empty();
        }
        match bitcode::decode::<CacheStore>(&data).ok().filter(|store| {
            store.version == DUPLICATION_CACHE_VERSION && store.is_well_formed_for_shard(shard)
        }) {
            Some(store) => Self {
                store,
                dirty: false,
                on_disk: true,
            },
            None => Self::empty(),
        }
    }
}

#[derive(Debug)]
pub(super) struct TokenCache {
    dir: PathBuf,
    file: TokenCacheFile,
    /// The directory that the writes must stay in, from
    /// `fallow_io::path_guard::cache_write_base`.
    write_base: PathBuf,
    shards: Vec<CacheShard>,
}

/// A span of the entry is not a range of its source. The entry comes from a
/// file in the checkout, so the run tokenizes the source file as for a miss.
#[derive(Debug)]
pub(super) struct MalformedEntry;

/// The entries of a consumed [`TokenCache`].
pub(super) struct TokenCacheEntries(Vec<FxHashMap<Vec<u8>, CachedTokenFile>>);

impl TokenCacheEntries {
    /// Move the tokens of `path` out of the entries.
    pub(super) fn take(&mut self, path: &Path) -> Option<CachedTokenFile> {
        let key = cache_key(path);
        self.0[shard_index(key)].remove(key)
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TokenCacheMode {
    hash: u64,
}

impl TokenCacheMode {
    /// An unchanged page can switch dialect when its plugin config changes.
    pub(super) fn for_source(
        self,
        dialect: Option<fallow_types::discover::MarkdownDialect>,
    ) -> Self {
        use fallow_types::discover::MarkdownDialect;
        let tag = match dialect {
            None => return self,
            Some(MarkdownDialect::VueScriptBlocks) => b"vue",
            Some(MarkdownDialect::Mdx) => b"mdx",
        };
        Self {
            hash: xxhash_rust::xxh3::xxh3_64_with_seed(tag, self.hash),
        }
    }

    #[must_use]
    pub(super) fn new(
        normalization: NormalizationPlan,
        type_stripping: TypeStripping,
        skip_imports: bool,
    ) -> Self {
        let bytes = [
            normalization.identifiers.cache_tag(),
            u8::from(normalization.ignore_string_values),
            u8::from(normalization.ignore_numeric_values),
            type_stripping.cache_tag(),
            u8::from(skip_imports),
        ];
        Self {
            hash: xxh3_64(&bytes),
        }
    }
}

/// The file of a token cache. A file holds one entry per source path, so each
/// comparison of a run has its own file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TokenCacheFile {
    /// The tokens of the configured mode.
    Main,
    /// The tokens of the exact comparison in `structural` mode.
    ExactCopies,
}

impl TokenCacheFile {
    const fn prefix(self) -> &'static str {
        match self {
            Self::Main => "cache",
            Self::ExactCopies => "exact-copies",
        }
    }

    fn shard_name(self, shard: usize) -> String {
        format!("{}-{shard:02}.bin", self.prefix())
    }
}

impl TokenCache {
    /// Load `file` below `cache_root`. Shards that do not exist, that the guard
    /// refuses, or that do not decode load as empty.
    #[must_use]
    pub(super) fn load(cache_root: &Path, write_base: &Path, file: TokenCacheFile) -> Self {
        let dir = cache_root
            .join("cache")
            .join(format!("duplication-tokens-v{DUPLICATION_CACHE_VERSION}"));
        let shards = if dir.is_dir() {
            let remaining_bytes = AtomicU64::new(MAX_DUPLICATION_CACHE_SIZE);
            (0..SHARD_COUNT)
                .into_par_iter()
                .map(|shard| CacheShard::load(&dir, write_base, file, shard, &remaining_bytes))
                .collect()
        } else {
            std::iter::repeat_with(CacheShard::empty)
                .take(SHARD_COUNT)
                .collect()
        };
        Self {
            dir,
            file,
            write_base: write_base.to_path_buf(),
            shards,
        }
    }

    /// The stored tokens. This consumes the cache, so no save can follow that
    /// writes a cache with missing entries.
    pub(super) fn into_entries(self) -> TokenCacheEntries {
        TokenCacheEntries(
            self.shards
                .into_iter()
                .map(|shard| shard.store.entries)
                .collect(),
        )
    }

    #[must_use]
    pub(super) fn get(
        &self,
        path: &Path,
        metadata: &std::fs::Metadata,
        mode: TokenCacheMode,
    ) -> Option<&CachedTokenFile> {
        self.get_by_fingerprint(path, SourceFingerprint::from_metadata(metadata), mode)
    }

    /// Cache validation strategy (fast path -> slow path), mirroring
    /// [`fallow_extract`]'s module cache:
    ///
    /// 1. If mtime, ctime, and size all match the cached entry -> hit
    ///    immediately, no read required.
    /// 2. Otherwise, when ctime is unavailable (always the case on Windows,
    ///    where [`SourceFingerprint::ctime_ns`] is permanently `0`) -> read the
    ///    file and compare its digest with the cached digest instead. A
    ///    same-size rewrite with a restored mtime still misses here because
    ///    its content differs; an untouched file whose mtime moved for an
    ///    unrelated reason (or whose ctime this platform cannot report at
    ///    all) still hits.
    ///
    /// Step 1 requires ctime as well as mtime because mtime is
    /// writer-controlled: a same-length rewrite whose mtime is restored
    /// (`touch -r`, a codemod, a `git checkout` of an equal-length revision)
    /// leaves `(mtime, size)` unchanged, and serving the cached token stream
    /// for it means reporting duplicates against the OLD file's content.
    fn get_by_fingerprint(
        &self,
        path: &Path,
        fingerprint: SourceFingerprint,
        mode: TokenCacheMode,
    ) -> Option<&CachedTokenFile> {
        let key = cache_key(path);
        let entry = self.shards[shard_index(key)].store.entries.get(key)?;
        if entry.normalization_hash != mode.hash {
            return None;
        }
        // Metadata is the fast path, not the verdict. A match settles it without
        // touching the disk; a mismatch only means the timestamps cannot settle
        // it, so content decides. Returning `None` on a metadata mismatch would
        // re-tokenize an untouched file after a `touch` or a checkout that
        // rewrites timestamps, and on a platform with no ctime (Windows) it
        // would skip the cache entirely, since the fingerprint is never
        // trustworthy there. Content is the same authority on every platform,
        // so a size-preserving edit with a restored mtime still misses.
        if fingerprint.is_trustworthy_without_content() && entry.source_fingerprint() == fingerprint
        {
            return Some(entry);
        }
        let content = std::fs::read_to_string(path).ok()?;
        let content = super::without_byte_order_mark(&content);
        if SourceDigest::of(content) != entry.source_digest() {
            return None;
        }
        Some(entry)
    }

    /// Store the tokens of `path`. `read_started_ns` is the time before the
    /// caller took `metadata` and read the source. A fingerprint inside the
    /// settle window of that time is stored without its ctime, so the next
    /// run compares content for the file.
    pub(super) fn insert(
        &mut self,
        path: &Path,
        metadata: &std::fs::Metadata,
        read_started_ns: u64,
        mode: TokenCacheMode,
        payload: &TokenPayload<'_>,
    ) {
        let fingerprint =
            SourceFingerprint::from_metadata(metadata).for_content_read_at(read_started_ns);
        let key = cache_key(path);
        let shard = &mut self.shards[shard_index(key)];
        shard.store.entries.insert(
            key.to_vec(),
            CachedTokenFile::from_tokens(fingerprint, mode.hash, payload),
        );
        shard.dirty = true;
    }

    /// Store the current fingerprint of a cache hit, when it differs from the
    /// stored one. A hit through the content check proves that the stored
    /// tokens match the source read after `read_started_ns`, so a settled
    /// fingerprint lets the next run skip that read.
    pub(super) fn refresh_fingerprint(
        &mut self,
        path: &Path,
        metadata: &std::fs::Metadata,
        read_started_ns: u64,
    ) {
        let fingerprint =
            SourceFingerprint::from_metadata(metadata).for_content_read_at(read_started_ns);
        let key = cache_key(path);
        let shard = &mut self.shards[shard_index(key)];
        let Some(entry) = shard.store.entries.get_mut(key) else {
            return;
        };
        if entry.source_fingerprint() == fingerprint {
            return;
        }
        entry.mtime_ns = fingerprint.mtime_ns;
        entry.ctime_ns = fingerprint.ctime_ns;
        entry.file_size = fingerprint.file_size;
        shard.dirty = true;
    }

    pub(super) fn retain_paths(&mut self, files: &[crate::discover::DiscoveredFile]) {
        let current: rustc_hash::FxHashSet<&[u8]> =
            files.iter().map(|file| cache_key(&file.path)).collect();
        for shard in &mut self.shards {
            let before = shard.store.entries.len();
            shard
                .store
                .entries
                .retain(|path, _| current.contains(path.as_slice()));
            if shard.store.entries.len() != before {
                shard.dirty = true;
            }
        }
    }

    pub(super) fn save_if_dirty(&self) -> Result<bool, String> {
        fallow_io::path_guard::ensure_no_outside_link(
            &self.write_base,
            &self.dir.join(".gitignore"),
        )
        .map_err(|e| format!("Skipped the duplication cache save: {e}"))?;
        ensure_cache_gitignore(&self.dir)?;
        if !self.shards.iter().any(|shard| shard.dirty) {
            return Ok(false);
        }

        // Encode and persist one dirty shard at a time so peak memory stays
        // proportional to a single shard rather than the whole corpus.
        for (index, shard) in self.shards.iter().enumerate() {
            if !shard.dirty {
                continue;
            }
            let shard_path = self.dir.join(self.file.shard_name(index));
            fallow_io::path_guard::ensure_no_outside_link(&self.write_base, &shard_path)
                .map_err(|e| format!("Skipped the duplication cache save: {e}"))?;
            if shard.store.entries.is_empty() {
                if shard.on_disk
                    && let Err(error) = std::fs::remove_file(&shard_path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(format!(
                        "Failed to remove empty duplication cache shard: {error}"
                    ));
                }
                continue;
            }
            let data = bitcode::encode(&shard.store);
            let mut tmp = NamedTempFile::new_in(&self.dir)
                .map_err(|e| format!("Failed to create duplication cache temp file: {e}"))?;
            std::io::Write::write_all(&mut tmp, &data)
                .map_err(|e| format!("Failed to write duplication cache temp file: {e}"))?;
            tmp.persist(&shard_path)
                .map_err(|e| format!("Failed to persist duplication cache: {}", e.error))?;
        }
        Ok(true)
    }

    #[cfg(test)]
    fn save(&self) -> Result<(), String> {
        self.save_if_dirty().map(|_| ())
    }
}

fn ensure_cache_gitignore(cache_dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(cache_dir)
        .map_err(|e| format!("Failed to create duplication cache dir: {e}"))?;
    let path = cache_dir.join(".gitignore");
    if fallow_io::read_guard::read_regular_text(&path)
        .ok()
        .as_deref()
        == Some("*\n")
    {
        return Ok(());
    }
    std::fs::write(path, "*\n")
        .map_err(|e| format!("Failed to write duplication cache .gitignore: {e}"))
}

impl CacheStore {
    fn new() -> Self {
        Self {
            version: DUPLICATION_CACHE_VERSION,
            entries: FxHashMap::default(),
        }
    }
}

impl CachedTokenFile {
    fn from_tokens(
        fingerprint: SourceFingerprint,
        normalization_hash: u64,
        payload: &TokenPayload<'_>,
    ) -> Self {
        let file_tokens = payload.file_tokens;
        let digest = SourceDigest::of(&file_tokens.source);
        let ExactTokens { spans, kinds } = file_tokens.tokens.to_exact();
        Self {
            mtime_ns: fingerprint.mtime_ns,
            ctime_ns: fingerprint.ctime_ns,
            file_size: fingerprint.file_size,
            source_len: digest.len as u64,
            source_hash: digest.hash,
            normalization_hash,
            token_hashes: payload
                .hashed_tokens
                .iter()
                .map(|token| token.hash)
                .collect(),
            token_kinds: kinds,
            token_spans: pack_spans(&spans),
            function_spans: cached_spans(&file_tokens.function_spans),
            atomic_invocation_spans: cached_spans(&file_tokens.atomic_invocation_spans),
            literal_argument_spans: cached_spans(&file_tokens.literal_argument_spans),
            line_count: file_tokens.line_count as u64,
            suppressions: payload
                .suppressions
                .iter()
                .map(cached_suppression)
                .collect(),
            range_problems: payload
                .range_problems
                .iter()
                .map(|problem| CachedRangeMarkerProblem {
                    line: problem.line,
                    kind: problem.kind.to_code(),
                    token: problem.token.clone(),
                })
                .collect(),
            parse_problem: payload.parse_problem,
        }
    }

    pub(super) const fn parse_problem(&self) -> Option<ParseProblem> {
        self.parse_problem
    }

    /// Whether the run must tokenize the source of this file again.
    ///
    /// The range mask needs the line of each token. With `reads_names`,
    /// detection compares identifier names, and a file with markers cannot
    /// wait for the shingle filter as a deferred file does.
    pub(super) fn needs_source(&self, min_tokens: usize, reads_names: bool) -> bool {
        !self.is_too_small(min_tokens)
            && self
                .suppressions
                .iter()
                .any(|suppression| reads_names || suppression.range_end_line != 0)
    }

    fn is_too_small(&self, min_tokens: usize) -> bool {
        self.token_hashes.is_empty() || self.token_hashes.len() < min_tokens
    }

    /// The file for clone detection, or `None` for a small file with no
    /// marker. The detector reads the source of a file with a reported clone
    /// again. With `reads_names`, the file is deferred: the run tokenizes it
    /// again when the shingle filter keeps it.
    pub(super) fn into_outcome(
        self,
        path: &Path,
        min_tokens: usize,
        reads_names: bool,
    ) -> Result<Option<TokenizeOutcome>, MalformedEntry> {
        let suppressions = self.suppressions();
        let range_problems = self.range_problems();
        if self.is_too_small(min_tokens) {
            return Ok(small_file_outcome(path, &suppressions, range_problems));
        }
        let digest = self.source_digest();
        let line_count = usize::try_from(self.line_count).unwrap_or(usize::MAX);
        let (detail, source_digest) = if reads_names {
            (TokenDetail::Deferred(digest), None)
        } else {
            let tokens = ExactTokens {
                spans: unpack_spans(&self.token_spans, self.token_hashes.len(), digest.len)
                    .ok_or(MalformedEntry)?,
                kinds: self.token_kinds,
            };
            (TokenDetail::Exact(tokens), Some(digest))
        };
        Ok(Some(TokenizeOutcome::Tokenized(Box::new(TokenizedFile {
            path: path.to_path_buf(),
            hashed_tokens: hashed_tokens(self.token_hashes),
            file_tokens: FileTokens {
                tokens: TokenStream::default(),
                function_spans: spans(&self.function_spans, digest.len).ok_or(MalformedEntry)?,
                atomic_invocation_spans: spans(&self.atomic_invocation_spans, digest.len)
                    .ok_or(MalformedEntry)?,
                literal_argument_spans: spans(&self.literal_argument_spans, digest.len)
                    .ok_or(MalformedEntry)?,
                source: String::new(),
                line_count,
                parse_status: ParseStatus::Clean,
            },
            metadata: None,
            file_suppressed: suppress::is_file_suppressed(&suppressions, Rule::CodeDuplication),
            suppressions,
            range_problems,
            detail,
            source_digest,
            parse_problem: self.parse_problem,
        }))))
    }

    fn range_problems(&self) -> Vec<RangeMarkerProblem> {
        self.range_problems
            .iter()
            .filter_map(|problem| {
                Some(RangeMarkerProblem {
                    line: problem.line,
                    kind: RangeMarkerProblemKind::from_code(problem.kind)?,
                    token: problem.token.clone(),
                })
            })
            .collect()
    }

    fn suppressions(&self) -> Vec<Suppression> {
        self.suppressions
            .iter()
            .map(|suppression| {
                let target = if suppression.kind == 0 {
                    None
                } else if suppression.kind == Rule::PolicyViolation.cache_index()
                    && !suppression.policy_pack.is_empty()
                    && !suppression.policy_rule_id.is_empty()
                {
                    Some(SuppressionTarget::PolicyRule(PolicyRuleSuppression::new(
                        suppression.policy_pack.clone(),
                        suppression.policy_rule_id.clone(),
                    )))
                } else {
                    SuppressionTarget::from_cache_index(suppression.kind)
                };
                Suppression {
                    line: suppression.line,
                    comment_line: suppression.comment_line,
                    target,
                    reason: None,
                    scope: if suppression.range_end_line == 0 {
                        SuppressionScope::for_line(suppression.line)
                    } else {
                        SuppressionScope::Range {
                            end_line: suppression.range_end_line,
                        }
                    },
                }
            })
            .collect()
    }
}

/// The stored hashes as detection tokens. The conversion keeps the allocation.
fn hashed_tokens(hashes: Vec<u64>) -> Vec<HashedToken> {
    hashes
        .into_iter()
        .map(|hash| HashedToken { hash })
        .collect()
}

fn spans(cached: &[CachedSpan], source_len: usize) -> Option<Vec<Span>> {
    cached
        .iter()
        .map(|span| span_in_source(span.start, span.end, source_len))
        .collect()
}

/// The span, or `None` when it is not a range of a source of `source_len` bytes.
fn span_in_source(start: u32, end: u32, source_len: usize) -> Option<Span> {
    (start <= end && end as usize <= source_len).then(|| Span::new(start, end))
}

/// The spans as pairs of LEB128 numbers: the signed distance of the start from
/// the start of the previous span, and the length. Most numbers take one byte,
/// where a span takes eight.
fn pack_spans(spans: &[Span]) -> Vec<u8> {
    let mut packed = Vec::with_capacity(spans.len() * 2);
    let mut previous = 0u32;
    for span in spans {
        let distance = span.start.wrapping_sub(previous).cast_signed();
        push_number(
            &mut packed,
            (distance.cast_unsigned() << 1) ^ (distance >> 31).cast_unsigned(),
        );
        push_number(&mut packed, span.end.wrapping_sub(span.start));
        previous = span.start;
    }
    packed.shrink_to_fit();
    packed
}

fn push_number(packed: &mut Vec<u8>, mut number: u32) {
    while number >= 0x80 {
        packed.push(number.to_le_bytes()[0] | 0x80);
        number >>= 7;
    }
    packed.push(number.to_le_bytes()[0]);
}

/// The number of spans in `packed`, or `None` when the bytes end inside a span.
fn packed_span_count(packed: &[u8]) -> Option<usize> {
    let numbers = packed.iter().filter(|&&byte| byte < 0x80).count();
    (numbers % 2 == 0 && packed.last().is_none_or(|&byte| byte < 0x80)).then_some(numbers / 2)
}

/// The `count` spans that [`pack_spans`] packed, or `None` when the bytes are
/// not `count` ranges of a source of `source_len` bytes.
fn unpack_spans(packed: &[u8], count: usize, source_len: usize) -> Option<Vec<Span>> {
    // Each span takes two bytes or more, which limits the allocation.
    if packed.len() / 2 < count {
        return None;
    }
    let mut spans = Vec::with_capacity(count);
    let mut rest = packed;
    let mut previous = 0u32;
    for _ in 0..count {
        let number = pull_number(&mut rest)?;
        let distance = (number >> 1).cast_signed() ^ (number & 1).cast_signed().wrapping_neg();
        // The distance wraps, as in `pack_spans`. The range check below rejects
        // a start that is not in the source.
        let start = previous.wrapping_add_signed(distance);
        let end = start.checked_add(pull_number(&mut rest)?)?;
        spans.push(span_in_source(start, end, source_len)?);
        previous = start;
    }
    rest.is_empty().then_some(spans)
}

/// Take one number of [`push_number`] from the front of `packed`. `None` when
/// the bytes end inside the number or the number has more than 32 bits.
fn pull_number(packed: &mut &[u8]) -> Option<u32> {
    let mut number = 0u32;
    for shift in [0, 7, 14, 21, 28] {
        let (&byte, rest) = packed.split_first()?;
        *packed = rest;
        let bits = u32::from(byte & 0x7f);
        if shift == 28 && byte > 0x0f {
            return None;
        }
        number |= bits << shift;
        if byte < 0x80 {
            return Some(number);
        }
    }
    None
}

fn cached_spans(spans: &[Span]) -> Vec<CachedSpan> {
    spans
        .iter()
        .map(|span| CachedSpan {
            start: span.start,
            end: span.end,
        })
        .collect()
}

/// Convert a [`Suppression`] into its cache-serializable form, flattening the
/// target into a discriminant plus optional policy pack/rule strings.
fn cached_suppression(suppression: &Suppression) -> CachedSuppression {
    let (kind, policy_pack, policy_rule_id) = match &suppression.target {
        None => (0, String::new(), String::new()),
        Some(SuppressionTarget::Group(group)) => {
            (group.cache_index(), String::new(), String::new())
        }
        Some(SuppressionTarget::Finding(kind)) => {
            (kind.cache_index(), String::new(), String::new())
        }
        Some(SuppressionTarget::PolicyRule(target)) => (
            Rule::PolicyViolation.cache_index(),
            target.pack.clone(),
            target.rule_id.clone(),
        ),
    };
    CachedSuppression {
        line: suppression.line,
        comment_line: suppression.comment_line,
        kind,
        policy_pack,
        policy_rule_id,
        range_end_line: suppression.range_end_line().unwrap_or(0),
    }
}

/// The bytes of `path`. The lossy text is not a key, because two names that
/// are not UTF-8 can have one lossy text. The run compares these bytes and
/// makes no path from them.
fn cache_key(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}

/// Deterministic shard index for `key` in `0..SHARD_COUNT`.
fn shard_index(key: &[u8]) -> usize {
    const { assert!(SHARD_COUNT.is_power_of_two()) };
    let hash = xxh3_64(key);
    usize::try_from(hash & ((SHARD_COUNT as u64) - 1)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duplication::tokenize::{IdentifierRole, SourceToken, TokenKind};
    use fallow_config::{DetectionMode, ResolvedNormalization};

    fn mode() -> TokenCacheMode {
        TokenCacheMode::new(
            NormalizationPlan::from(ResolvedNormalization::resolve(
                DetectionMode::Exact,
                &fallow_config::NormalizationConfig::default(),
            )),
            TypeStripping::None,
            false,
        )
    }

    fn entry(source: &str) -> TokenCacheEntry {
        TokenCacheEntry {
            hashed_tokens: vec![HashedToken { hash: 42 }],
            file_tokens: FileTokens {
                tokens: vec![SourceToken {
                    kind: TokenKind::Identifier("value".to_string(), IdentifierRole::Local),
                    span: Span::new(0, 5),
                }]
                .into(),
                function_spans: vec![Span::new(0, 5)],
                atomic_invocation_spans: Vec::new(),
                literal_argument_spans: Vec::new(),
                source: source.to_owned(),
                line_count: 1,
                parse_status: ParseStatus::default(),
            },
            suppressions: vec![Suppression::finding(2, 1, Rule::CodeDuplication)],
            range_problems: Vec::new(),
            parse_problem: None,
        }
    }

    fn tokenized(hit: &CachedTokenFile, file: &Path) -> TokenizedFile {
        match hit.clone().into_outcome(file, 1, false) {
            Ok(Some(TokenizeOutcome::Tokenized(tokenized))) => *tokenized,
            _ => panic!("the entry holds enough tokens"),
        }
    }

    fn payload(entry: &TokenCacheEntry) -> TokenPayload<'_> {
        TokenPayload {
            hashed_tokens: &entry.hashed_tokens,
            file_tokens: &entry.file_tokens,
            suppressions: &entry.suppressions,
            range_problems: &entry.range_problems,
            parse_problem: entry.parse_problem,
        }
    }

    fn insert_entry(
        cache: &mut TokenCache,
        file: &Path,
        metadata: &std::fs::Metadata,
        mode: TokenCacheMode,
        entry: &TokenCacheEntry,
    ) {
        cache.insert(file, metadata, u64::MAX, mode, &payload(entry));
    }

    #[test]
    fn token_cache_roundtrips_hit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        cache.save().expect("save cache");

        let loaded = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let hit = loaded
            .get(&file, &metadata, mode())
            .expect("cache should hit");
        let hit = tokenized(hit, &file);
        assert_eq!(hit.hashed_tokens[0].hash, 42);
        assert_eq!(
            hit.source_digest,
            Some(SourceDigest::of("const value = 1;\n"))
        );
        let TokenDetail::Exact(tokens) = &hit.detail else {
            panic!("a hit gives exact tokens");
        };
        assert_eq!(tokens.spans[0], Span::new(0, 5));
        assert_eq!(tokens.kinds[0], ExactKind::Other);
        assert_eq!(hit.suppressions.len(), 1);
        assert_eq!(hit.suppressions[0].line, 2);
        assert_eq!(hit.suppressions[0].comment_line, 1);
        assert_eq!(
            hit.suppressions[0].finding_kind_target(),
            Some(Rule::CodeDuplication)
        );
    }

    #[test]
    fn token_cache_save_writes_gitignore() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        cache.save().expect("save cache");

        let gitignore = dir
            .path()
            .join("cache")
            .join(format!("duplication-tokens-v{DUPLICATION_CACHE_VERSION}"))
            .join(".gitignore");
        assert_eq!(
            std::fs::read_to_string(gitignore).expect("read gitignore"),
            "*\n"
        );
    }

    #[test]
    #[cfg(unix)]
    fn token_cache_skips_a_save_through_a_linked_cache_dir() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).expect("root");
        std::fs::create_dir_all(&outside).expect("outside");
        std::os::unix::fs::symlink(&outside, root.join(".fallow")).expect("link");
        let cache = TokenCache::load(&root.join(".fallow"), &root, TokenCacheFile::Main);
        assert!(cache.save().is_err());
        assert_eq!(std::fs::read_dir(&outside).expect("outside").count(), 0);
    }

    #[test]
    #[cfg(unix)]
    fn token_cache_reads_no_cache_file_link_out_of_the_base() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).expect("root");
        let file = root.join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");
        let mut cache = TokenCache::load(&outside, &outside, TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        cache.save().expect("save cache");

        let linked = root
            .join(".fallow")
            .join(cache.dir.strip_prefix(&outside).expect("rel"));
        std::fs::create_dir_all(&linked).expect("cache dir");
        let shard_name = TokenCacheFile::Main.shard_name(shard_index(cache_key(&file)));
        std::os::unix::fs::symlink(cache.dir.join(&shard_name), linked.join(&shard_name))
            .expect("link");

        let loaded = TokenCache::load(&root.join(".fallow"), &root, TokenCacheFile::Main);
        assert!(loaded.get(&file, &metadata, mode()).is_none());
    }

    #[test]
    fn token_cache_drops_a_store_without_one_hash_per_token() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");
        let more = {
            let mut entry = entry("const value = 1;\n");
            entry.hashed_tokens.push(HashedToken { hash: 7 });
            entry
        };
        let fewer = {
            let mut entry = entry("const value = 1;\n");
            entry.hashed_tokens.clear();
            entry
        };
        for bad in [more, fewer] {
            let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
            insert_entry(&mut cache, &file, &metadata, mode(), &bad);
            cache.save().expect("save cache");

            let loaded = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
            assert!(loaded.get(&file, &metadata, mode()).is_none());
        }
    }

    #[test]
    fn token_cache_misses_when_metadata_changes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        cache.save().expect("save cache");

        std::fs::write(&file, "const value = 12345;\n").expect("rewrite source");
        let changed_metadata = std::fs::metadata(&file).expect("metadata");
        let loaded = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        assert!(loaded.get(&file, &changed_metadata, mode()).is_none());
    }

    #[test]
    fn token_cache_misses_when_normalization_changes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        cache.save().expect("save cache");

        let changed_mode = TokenCacheMode::new(
            NormalizationPlan::from(ResolvedNormalization::resolve(
                DetectionMode::Loose,
                &fallow_config::NormalizationConfig::default(),
            )),
            TypeStripping::None,
            false,
        );
        let loaded = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        assert!(loaded.get(&file, &metadata, changed_mode).is_none());
    }

    #[test]
    fn token_cache_mode_distinguishes_identifier_blinding_and_type_stripping() {
        use super::super::normalize::IdentifierBlinding;

        let make = |identifiers, type_stripping| {
            TokenCacheMode::new(
                NormalizationPlan {
                    identifiers,
                    ignore_string_values: false,
                    ignore_numeric_values: false,
                    consistent_identifiers: false,
                },
                type_stripping,
                true,
            )
            .hash
        };
        let hashes = [
            make(IdentifierBlinding::None, TypeStripping::None),
            make(IdentifierBlinding::LocalsOnly, TypeStripping::None),
            make(IdentifierBlinding::All, TypeStripping::None),
            make(
                IdentifierBlinding::LocalsOnly,
                TypeStripping::FunctionBodies,
            ),
            make(IdentifierBlinding::LocalsOnly, TypeStripping::All),
        ];
        for i in 0..hashes.len() {
            for j in (i + 1)..hashes.len() {
                assert_ne!(
                    hashes[i], hashes[j],
                    "cache mode {i} and {j} must not collide"
                );
            }
        }
    }

    #[test]
    fn token_cache_ignores_wrong_version() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let cache_dir = dir
            .path()
            .join("cache")
            .join(format!("duplication-tokens-v{DUPLICATION_CACHE_VERSION}"));
        std::fs::create_dir_all(&cache_dir).expect("cache dir");
        let mut store = CacheStore::new();
        store.version = DUPLICATION_CACHE_VERSION + 1;
        let entry = entry("const value = 1;\n");
        store.entries.insert(
            cache_key(&file).to_vec(),
            CachedTokenFile::from_tokens(
                SourceFingerprint::from_metadata(&metadata),
                mode().hash,
                &payload(&entry),
            ),
        );
        let shard_name = TokenCacheFile::Main.shard_name(shard_index(cache_key(&file)));
        std::fs::write(cache_dir.join(shard_name), bitcode::encode(&store)).expect("write cache");

        let loaded = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        assert!(loaded.get(&file, &metadata, mode()).is_none());
    }

    /// A token cache that the previous version wrote holds no range data. A
    /// run that reads it would report the clone inside the range.
    #[test]
    fn range_run_does_not_read_the_previous_version_cache() {
        use crate::discover::{DiscoveredFile, FileId};
        use crate::duplication::DuplicationConfig;

        let dir = tempfile::tempdir().expect("temp dir");
        let cache_root = tempfile::tempdir().expect("cache root");
        let body = "export function shared(items: number[], factor: number): number {\n  let total = 0;\n  for (const item of items) {\n    if (item > 1) {\n      total += item * factor;\n    } else {\n      total -= item;\n    }\n  }\n  const scaled = total / items.length;\n  console.log(\"result\", scaled, factor);\n  return Math.round(scaled * 100) / 100;\n}\n";
        let wrapped = format!(
            "// fallow-ignore-start code-duplication -- kept\n{body}// fallow-ignore-end code-duplication\n"
        );
        let files: Vec<DiscoveredFile> = [("a.ts", body.to_string()), ("b.ts", wrapped)]
            .into_iter()
            .enumerate()
            .map(|(index, (name, content))| {
                let path = dir.path().join(name);
                std::fs::write(&path, &content).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path,
                    size_bytes: content.len() as u64,
                }
            })
            .collect();
        let config = DuplicationConfig {
            min_corpus_size_for_token_cache: 0,
            ..DuplicationConfig::default()
        };
        let run = || {
            super::super::detect_duplication(
                dir.path(),
                &files,
                &config,
                None,
                Some(cache_root.path()),
            )
            .report
        };
        assert!(
            run().clone_groups.is_empty(),
            "the range applies on a cold run"
        );

        // Rewrite the cache as the previous version stored it: its own
        // directory and version, and no range in the suppressions.
        let cache_dir = cache_root.path().join("cache");
        let current = cache_dir.join(format!("duplication-tokens-v{DUPLICATION_CACHE_VERSION}"));
        let previous = cache_dir.join(format!(
            "duplication-tokens-v{}",
            DUPLICATION_CACHE_VERSION - 1
        ));
        std::fs::create_dir_all(&previous).expect("previous cache dir");
        for entry in std::fs::read_dir(&current).expect("read current cache dir") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("bin") {
                continue;
            }
            let bytes = std::fs::read(&path).expect("read cache shard");
            let mut store: CacheStore = bitcode::decode(&bytes).expect("decode cache shard");
            store.version = DUPLICATION_CACHE_VERSION - 1;
            for cached in store.entries.values_mut() {
                cached.suppressions.clear();
                cached.range_problems.clear();
            }
            let file_name = path.file_name().expect("shard file name");
            std::fs::write(previous.join(file_name), bitcode::encode(&store))
                .expect("write previous cache shard");
        }
        std::fs::remove_dir_all(&current).expect("remove current cache");

        assert!(
            run().clone_groups.is_empty(),
            "a range run must not read the previous version cache"
        );
    }

    /// A warm run moves the cached tokens into its result. The cache that it
    /// saves after a change must still hold the files that did not change.
    #[test]
    fn a_warm_run_after_a_change_saves_every_entry() {
        use crate::discover::{DiscoveredFile, FileId};
        use crate::duplication::DuplicationConfig;

        let dir = tempfile::tempdir().expect("temp dir");
        let source = |index: u32, value: &str| {
            format!(
                "export function total{index}(items: number[]) {{\n  let sum = {value};\n  for (const item of items) {{\n    if (item > 10) {{\n      sum += item * 2;\n    }} else {{\n      sum -= item;\n    }}\n  }}\n  return sum;\n}}\n"
            )
        };
        let write = |index: u32, value: &str| {
            let path = dir.path().join(format!("file{index}.ts"));
            let content = source(index, value);
            std::fs::write(&path, &content).expect("write source");
            DiscoveredFile {
                id: FileId(index),
                path,
                size_bytes: content.len() as u64,
            }
        };
        let mut files: Vec<DiscoveredFile> = (0..5).map(|index| write(index, "0")).collect();
        let config = DuplicationConfig {
            min_tokens: 20,
            min_lines: 3,
            min_corpus_size_for_token_cache: 0,
            ..DuplicationConfig::default()
        };
        let run = |files: &[DiscoveredFile], cache_root: &Path| {
            let report = super::super::detect_duplication(
                dir.path(),
                files,
                &config,
                None,
                Some(cache_root),
            )
            .report;
            assert!(!report.clone_groups.is_empty(), "the copies are clones");
            let mut tokens: Vec<(Vec<u8>, Vec<u64>, u64)> =
                TokenCache::load(cache_root, cache_root, TokenCacheFile::Main)
                    .shards
                    .into_iter()
                    .flat_map(|shard| shard.store.entries)
                    .map(|(path, entry)| (path, entry.token_hashes, entry.source_hash))
                    .collect();
            tokens.sort();
            (
                serde_json::to_string(&report).expect("serialize report"),
                tokens,
            )
        };

        let kept = tempfile::tempdir().expect("cache root");
        run(&files, kept.path());
        let unchanged = run(&files, kept.path());
        assert_eq!(unchanged.1.len(), files.len());
        files[2] = write(2, "12345");
        let changed = run(&files, kept.path());
        let fresh = tempfile::tempdir().expect("cache root");
        assert_eq!(changed, run(&files, fresh.path()));
        assert_eq!(changed, run(&files, kept.path()), "the next run agrees");
    }

    /// The cache holds no source and no token texts. A warm run reads them
    /// again for the files that need them, so its report must stay equal.
    #[test]
    fn a_warm_run_reports_the_clones_of_a_run_without_a_cache() {
        use crate::discover::{DiscoveredFile, FileId};
        use crate::duplication::DuplicationConfig;

        let dir = tempfile::tempdir().expect("temp dir");
        let body = |local: &str, limit: u32| {
            format!(
                "export function total(items: number[]) {{\n  let {local} = 0;\n  for (const item of items) {{\n    if (item > {limit}) {{\n      {local} += item * 2;\n    }} else {{\n      {local} -= item;\n    }}\n  }}\n  return {local};\n}}\n"
            )
        };
        let same = body("sum", 10);
        let sources = [
            ("a.ts", same.clone()),
            ("bom.ts", format!("\u{feff}{same}")),
            ("renamed.ts", body("count", 10)),
            ("literal.ts", body("sum", 99)),
            (
                "file-marker.ts",
                format!("// fallow-ignore-file code-duplication\n{same}"),
            ),
            (
                "line-marker.ts",
                format!("// fallow-ignore-next-line code-duplication\n{same}{same}"),
            ),
            (
                "range.ts",
                format!(
                    "// fallow-ignore-start code-duplication\n{same}// fallow-ignore-end code-duplication\n{same}"
                ),
            ),
            (
                "small.ts",
                "// fallow-ignore-next-line code-duplication\nexport const one = 1;\n".to_owned(),
            ),
            (
                "page.vue",
                format!("<script lang=\"ts\">\n{same}</script>\n"),
            ),
        ];
        let files: Vec<DiscoveredFile> = sources
            .iter()
            .enumerate()
            .map(|(index, (name, content))| {
                let path = dir.path().join(name);
                std::fs::write(&path, content).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path,
                    size_bytes: content.len() as u64,
                }
            })
            .collect();
        let focus: rustc_hash::FxHashSet<PathBuf> =
            std::iter::once(files[1].path.clone()).collect();

        for (mode, near) in [
            (DetectionMode::Exact, false),
            (DetectionMode::Exact, true),
            (DetectionMode::Structural, false),
            (DetectionMode::Loose, false),
        ] {
            for shingle_minimum in [0, 64] {
                for focus in [None, Some(&focus)] {
                    let config = DuplicationConfig {
                        mode,
                        near,
                        min_tokens: 20,
                        min_lines: 3,
                        min_corpus_size_for_token_cache: 0,
                        min_corpus_size_for_shingle_filter: shingle_minimum,
                        ..DuplicationConfig::default()
                    };
                    let cache = tempfile::tempdir().expect("cache root");
                    let run = |cache_root| {
                        let report = super::super::detect_duplication(
                            dir.path(),
                            &files,
                            &config,
                            focus,
                            cache_root,
                        )
                        .report;
                        assert!(!report.clone_groups.is_empty(), "the copies are clones");
                        serde_json::to_string(&report).expect("serialize report")
                    };
                    let expected = run(None);
                    let context = format!("{mode:?} near={near} shingle={shingle_minimum}");
                    assert_eq!(run(Some(cache.path())), expected, "cold run, {context}");
                    assert_eq!(run(Some(cache.path())), expected, "warm run, {context}");
                }
            }
        }
    }

    #[test]
    fn ignored_files_do_not_count_for_the_token_cache_minimum() {
        use crate::discover::{DiscoveredFile, FileId};
        use crate::duplication::DuplicationConfig;

        let dir = tempfile::tempdir().expect("temp dir");
        let files: Vec<DiscoveredFile> = ["a.ts", "b.ts", "c.test.ts"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let path = dir.path().join(name);
                std::fs::write(&path, "export const value = 1;\n").expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path,
                    size_bytes: 24,
                }
            })
            .collect();
        for (minimum, writes_cache) in [(3, false), (2, true)] {
            let config = DuplicationConfig {
                min_corpus_size_for_token_cache: minimum,
                ..DuplicationConfig::default()
            };
            let cache = tempfile::tempdir().expect("cache root");
            super::super::detect_duplication(dir.path(), &files, &config, None, Some(cache.path()));
            assert_eq!(
                cache.path().join("cache").exists(),
                writes_cache,
                "{minimum}"
            );
            assert_eq!(
                super::super::token_cache_corpus_size(dir.path(), &files, &config),
                2
            );
        }
    }

    /// Two files that hold one clone, and a configuration that caches them.
    fn clone_pair(
        dir: &Path,
        names: [&std::ffi::OsStr; 2],
    ) -> (
        Vec<crate::discover::DiscoveredFile>,
        crate::duplication::DuplicationConfig,
    ) {
        let source = "export function total(items: number[]) {\n  let sum = 0;\n  for (const item of items) {\n    if (item > 10) {\n      sum += item * 2;\n    } else {\n      sum -= item;\n    }\n  }\n  return sum + \"\u{e9}\u{e9}\u{e9}\".length;\n}\n";
        let files = names
            .into_iter()
            .zip(0..)
            .map(|(name, index)| {
                let path = dir.join(name);
                std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
                std::fs::write(&path, source).expect("write source");
                crate::discover::DiscoveredFile {
                    id: crate::discover::FileId(index),
                    path,
                    size_bytes: source.len() as u64,
                }
            })
            .collect();
        let config = crate::duplication::DuplicationConfig {
            min_tokens: 20,
            min_lines: 3,
            min_corpus_size_for_token_cache: 0,
            ..crate::duplication::DuplicationConfig::default()
        };
        (files, config)
    }

    /// A cache directory is a path in the checkout, so its bytes are untrusted.
    /// A run must not report a location from a span that is not in the source.
    #[test]
    fn a_malformed_entry_gives_the_report_of_a_run_without_a_cache() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (files, config) = clone_pair(dir.path(), ["a.ts".as_ref(), "b.ts".as_ref()]);
        let run = |cache_root: Option<&Path>| {
            let report =
                super::super::detect_duplication(dir.path(), &files, &config, None, cache_root)
                    .report;
            serde_json::to_string(&report).expect("serialize report")
        };
        let expected = run(None);
        assert!(expected.contains("total"), "the copies are clones");

        let replace_last_span = |entry: &mut CachedTokenFile, bytes: &[u8]| {
            let spans = pack_spans(&vec![Span::new(0, 0); entry.token_hashes.len() - 1]);
            entry.token_spans = spans;
            entry.token_spans.extend_from_slice(bytes);
        };
        let past_the_end = |entry: &mut CachedTokenFile| {
            entry.atomic_invocation_spans = vec![CachedSpan {
                start: 0,
                end: u32::MAX,
            }];
        };
        type Damage<'a> = (&'a str, Box<dyn Fn(&mut CachedTokenFile) + 'a>);
        let cases: [Damage<'_>; 5] = [
            (
                "a start before the source",
                Box::new(|entry| replace_last_span(entry, &[1, 1])),
            ),
            (
                "an end after the source",
                Box::new(|entry| replace_last_span(entry, &[0, 0xff, 0x7f])),
            ),
            (
                "a number of more than 32 bits",
                Box::new(|entry| {
                    replace_last_span(entry, &[0, 0x81, 0x80, 0x80, 0x80, 0x10]);
                }),
            ),
            (
                "a number of more than five bytes",
                Box::new(|entry| {
                    replace_last_span(entry, &[0, 0x81, 0x80, 0x80, 0x80, 0x80, 0x00]);
                }),
            ),
            ("an invocation after the source", Box::new(past_the_end)),
        ];
        for (name, damage) in cases {
            let root = tempfile::tempdir().expect("cache root");
            run(Some(root.path()));
            let mut cache = TokenCache::load(root.path(), root.path(), TokenCacheFile::Main);
            let total: usize = cache
                .shards
                .iter()
                .map(|shard| shard.store.entries.len())
                .sum();
            assert_eq!(total, files.len());
            for shard in &mut cache.shards {
                if !shard.store.entries.is_empty() {
                    for entry in shard.store.entries.values_mut() {
                        damage(entry);
                    }
                    shard.dirty = true;
                }
            }
            cache.save().expect("save cache");
            assert_eq!(run(Some(root.path())), expected, "{name}");
        }
    }

    /// Two directory names that differ only in bytes that are not UTF-8 have
    /// one lossy text. macOS and Windows file systems do not accept such names.
    #[test]
    #[cfg(target_os = "linux")]
    fn paths_with_one_lossy_text_have_their_own_entries() {
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().expect("temp dir");
        let names = [b"\xfe/a.ts", b"\xff/a.ts"].map(|name| std::ffi::OsStr::from_bytes(name));
        assert_eq!(names[0].to_string_lossy(), names[1].to_string_lossy());
        let (files, config) = clone_pair(dir.path(), names);
        let cache = tempfile::tempdir().expect("cache root");
        for run in ["cold", "warm"] {
            let report = super::super::detect_duplication(
                dir.path(),
                &files,
                &config,
                None,
                Some(cache.path()),
            )
            .report;
            assert_eq!(report.stats.total_files, 2, "{run} run");
            assert_eq!(report.clone_groups.len(), 1, "{run} run");
        }
        assert_eq!(
            TokenCache::load(cache.path(), cache.path(), TokenCacheFile::Main)
                .shards
                .iter()
                .map(|shard| shard.store.entries.len())
                .sum::<usize>(),
            2
        );
    }

    #[test]
    fn a_deferred_file_that_changed_during_the_run_leaves_the_corpus() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        let before = "const value = 1;\n";
        std::fs::write(&file, before).expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");
        let entry = TokenCacheEntry {
            suppressions: Vec::new(),
            ..entry(before)
        };
        let cached = CachedTokenFile::from_tokens(
            SourceFingerprint::from_metadata(&metadata),
            mode().hash,
            &payload(&entry),
        );
        let hydrated = || {
            let Ok(Some(TokenizeOutcome::Tokenized(deferred))) =
                cached.clone().into_outcome(&file, 1, true)
            else {
                panic!("the entry holds enough tokens");
            };
            let mut files = vec![*deferred];
            super::super::shared_parse::hydrate_deferred_files(
                &mut files,
                TypeStripping::None,
                false,
                NormalizationPlan::from(ResolvedNormalization::resolve(
                    DetectionMode::Structural,
                    &fallow_config::NormalizationConfig::default(),
                )),
            );
            files.len()
        };
        assert_eq!(hydrated(), 1);
        std::fs::write(&file, "const other = 2;\n").expect("rewrite source");
        assert_eq!(hydrated(), 0);
    }

    #[test]
    fn packed_spans_round_trip() {
        let spans = [
            Span::new(3, 8),
            Span::new(3, 3),
            Span::new(300, 70_000),
            Span::new(0, 1),
            Span::new(u32::MAX - 1, u32::MAX),
            Span::new(1, 2),
        ];
        let packed = pack_spans(&spans);
        assert_eq!(packed_span_count(&packed), Some(spans.len()));
        assert_eq!(
            unpack_spans(&packed, spans.len(), u32::MAX as usize).as_deref(),
            Some(spans.as_slice())
        );
        assert_eq!(packed_span_count(&packed[..packed.len() - 1]), None);
    }

    #[test]
    fn token_cache_still_hits_when_only_the_timestamps_moved() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        let key = cache_key(&file);
        let cached = cache.shards[shard_index(key)]
            .store
            .entries
            .get_mut(key)
            .expect("cached token entry");
        cached.mtime_ns = cached.mtime_ns.saturating_add(1);

        assert!(
            cache.get(&file, &metadata, mode()).is_some(),
            "a touch rewrites the timestamp without changing a byte, so the tokens are still good"
        );
    }

    #[test]
    fn token_cache_misses_when_the_timestamps_moved_and_the_content_did_too() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        let key = cache_key(&file);
        let cached = cache.shards[shard_index(key)]
            .store
            .entries
            .get_mut(key)
            .expect("cached token entry");
        cached.mtime_ns = cached.mtime_ns.saturating_add(1);

        std::fs::write(&file, "const value = 2;\n").expect("rewrite source");

        assert!(
            cache.get(&file, &metadata, mode()).is_none(),
            "content is the authority, so a real edit misses however the timestamps look"
        );
    }

    /// Restore the mtime of a rewritten file, then wait until its ctime differs
    /// from `ctime_before`. A filesystem with a coarse clock can give the rewrite
    /// the same ctime as the first write. The test is about a moved ctime, so it
    /// applies the timestamps again until the clock ticks. Windows reports no
    /// ctime, so the loop stops at once there.
    fn restore_mtime_once_ctime_moves(
        path: &std::path::Path,
        accessed: std::time::SystemTime,
        modified: std::time::SystemTime,
        ctime_before: u64,
    ) {
        for _ in 0..200 {
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .expect("open source for timestamp restore")
                .set_times(
                    std::fs::FileTimes::new()
                        .set_accessed(accessed)
                        .set_modified(modified),
                )
                .expect("restore source timestamps");
            let metadata = std::fs::metadata(path).expect("source metadata after restore");
            let ctime = SourceFingerprint::from_metadata(&metadata).ctime_ns;
            if ctime == 0 || ctime != ctime_before {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the ctime of {} did not move", path.display());
    }

    /// A rewrite that keeps the byte length and restores the mtime is invisible
    /// to `(mtime, size)`, so the ctime half of the fingerprint is what stops
    /// the cache from replaying the previous file's token stream.
    #[test]
    fn token_cache_misses_when_only_the_ctime_moved() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");
        let modified = metadata.modified().expect("mtime");
        let accessed = metadata.accessed().unwrap_or(modified);
        let ctime_before = SourceFingerprint::from_metadata(&metadata).ctime_ns;

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);

        std::fs::write(&file, "const other = 1;\n").expect("rewrite source");
        restore_mtime_once_ctime_moves(&file, accessed, modified, ctime_before);
        let rewritten = std::fs::metadata(&file).expect("metadata after rewrite");
        assert_eq!(rewritten.len(), metadata.len());
        assert_eq!(rewritten.modified().expect("mtime after rewrite"), modified);

        assert!(cache.get(&file, &rewritten, mode()).is_none());
    }

    /// A fingerprint with no known mtime is untrustworthy, so the lookup
    /// falls through to comparing real file content instead of refusing
    /// outright. When that content genuinely changed, it must still miss.
    #[test]
    fn token_cache_misses_when_mtime_is_unknown_and_content_changed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);

        std::fs::write(&file, "const value = 12345;\n").expect("rewrite source");

        let unknown_mtime = SourceFingerprint::new(0, metadata.len());
        assert!(
            cache
                .get_by_fingerprint(&file, unknown_mtime, mode())
                .is_none()
        );
    }

    /// Windows never reports ctime, so `is_trustworthy_without_content()` is
    /// permanently false there and every lookup must fall through to the
    /// content-hash comparison. Building the fingerprints directly (instead
    /// of relying on the host's own metadata) exercises that exact code path
    /// on any platform, including one where ctime is normally available.
    #[test]
    fn token_cache_hits_via_content_when_ctime_is_absent() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        let stale_fingerprint = SourceFingerprint::new(1, metadata.len());
        let key = cache_key(&file);
        cache.shards[shard_index(key)].store.entries.insert(
            key.to_vec(),
            CachedTokenFile::from_tokens(stale_fingerprint, mode().hash, &payload(&entry)),
        );

        // A different mtime than what was cached models the metadata-only
        // change (e.g. an unrelated `touch`); ctime stays absent on both
        // sides and the file's real content never changed.
        let live_fingerprint = SourceFingerprint::new(2, metadata.len());
        let hit = cache
            .get_by_fingerprint(&file, live_fingerprint, mode())
            .expect(
                "content fallback should hit when ctime is unavailable and content is unchanged",
            );
        assert_eq!(tokenized(hit, &file).hashed_tokens[0].hash, 42);
    }

    /// The cache stores the digest of the source without the byte order mark, so the
    /// content check must compare the file on disk without the mark too.
    #[test]
    fn token_cache_hits_via_content_for_a_file_with_a_byte_order_mark() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "\u{feff}const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        let key = cache_key(&file);
        cache.shards[shard_index(key)].store.entries.insert(
            key.to_vec(),
            CachedTokenFile::from_tokens(
                SourceFingerprint::new(1, metadata.len()),
                mode().hash,
                &payload(&entry),
            ),
        );

        let live_fingerprint = SourceFingerprint::new(2, metadata.len());
        assert!(
            cache
                .get_by_fingerprint(&file, live_fingerprint, mode())
                .is_some()
        );
    }

    /// The invariant the ctime work exists to protect: a same-size rewrite
    /// with a restored mtime must still miss, even when ctime is absent on
    /// every platform and the content-hash fallback is the only thing left
    /// to catch it.
    #[test]
    fn token_cache_misses_via_content_when_ctime_is_absent_and_content_changed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");
        let modified = metadata.modified().expect("mtime");
        let accessed = metadata.accessed().unwrap_or(modified);
        let real_mtime_ns = SourceFingerprint::from_metadata(&metadata).mtime_ns;

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        let no_ctime_fingerprint = SourceFingerprint::new(real_mtime_ns, metadata.len());
        let key = cache_key(&file);
        cache.shards[shard_index(key)].store.entries.insert(
            key.to_vec(),
            CachedTokenFile::from_tokens(no_ctime_fingerprint, mode().hash, &payload(&entry)),
        );

        std::fs::write(&file, "const other = 1;\n").expect("rewrite source, same byte length");
        let handle = std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .expect("open source for timestamp restore");
        handle
            .set_times(
                std::fs::FileTimes::new()
                    .set_accessed(accessed)
                    .set_modified(modified),
            )
            .expect("restore source timestamps");
        let rewritten = std::fs::metadata(&file).expect("metadata after rewrite");
        assert_eq!(rewritten.len(), metadata.len());

        assert!(
            cache
                .get_by_fingerprint(&file, no_ctime_fingerprint, mode())
                .is_none(),
            "a size-preserving content change with a restored mtime must miss even without ctime"
        );
    }

    /// A same-length write in the same timestamp tick as the cached read keeps
    /// mtime, ctime and size. The fingerprint that the run stores must then
    /// not stand in for the content, or the next run replays the old tokens.
    #[test]
    fn a_same_tick_rewrite_misses_the_token_cache() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        let before = "const alpha = 1;\n";
        let after = "const bravo = 1;\n";
        let read_started_ns = fallow_types::source_fingerprint::now_ns();
        std::fs::write(&file, before).expect("write source");
        let entry = entry(before);
        std::fs::write(&file, after).expect("rewrite source with equal-length content");
        // The metadata of the rewrite stands in for the metadata of a write in
        // the same tick as the read: all three values match the live file.
        let same_tick = std::fs::metadata(&file).expect("metadata after rewrite");

        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        cache.insert(&file, &same_tick, read_started_ns, mode(), &payload(&entry));

        assert!(
            cache.get(&file, &same_tick, mode()).is_none(),
            "a fingerprint from inside the settle window must not replay the old tokens"
        );
    }

    #[test]
    fn a_content_hit_stores_the_settled_fingerprint() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");
        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        let entry = entry("const value = 1;\n");
        cache.insert(&file, &metadata, 0, mode(), &payload(&entry));
        let stored = |cache: &TokenCache| {
            let key = cache_key(&file);
            cache.shards[shard_index(key)]
                .store
                .entries
                .get(key)
                .expect("cached token entry")
                .source_fingerprint()
        };
        assert!(!stored(&cache).is_trustworthy_without_content());

        cache.refresh_fingerprint(&file, &metadata, u64::MAX);

        assert_eq!(stored(&cache), SourceFingerprint::from_metadata(&metadata));
    }

    #[test]
    fn dirty_save_rewrites_only_the_changed_shard_and_removes_emptied_shards() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut paths: Vec<PathBuf> = Vec::new();
        for index in 0..128 {
            let candidate = dir.path().join(format!("file_{index}.ts"));
            if paths.is_empty()
                || shard_index(cache_key(&candidate)) != shard_index(cache_key(&paths[0]))
            {
                std::fs::write(&candidate, format!("const value = {index};\n"))
                    .expect("write source");
                paths.push(candidate);
                if paths.len() == 2 {
                    break;
                }
            }
        }
        assert_eq!(paths.len(), 2, "must find two paths in distinct shards");
        let shard_a = shard_index(cache_key(&paths[0]));
        let shard_b = shard_index(cache_key(&paths[1]));
        assert_ne!(shard_a, shard_b);

        let meta_a = std::fs::metadata(&paths[0]).expect("meta a");
        let meta_b = std::fs::metadata(&paths[1]).expect("meta b");
        let mut cache = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        insert_entry(
            &mut cache,
            &paths[0],
            &meta_a,
            mode(),
            &entry("const value = 0;\n"),
        );
        insert_entry(
            &mut cache,
            &paths[1],
            &meta_b,
            mode(),
            &entry("const value = 1;\n"),
        );
        assert!(cache.save_if_dirty().expect("initial save"));

        let path_a = cache.dir.join(TokenCacheFile::Main.shard_name(shard_a));
        let path_b = cache.dir.join(TokenCacheFile::Main.shard_name(shard_b));
        assert!(path_a.is_file() && path_b.is_file());
        let mtime_b_before = std::fs::metadata(&path_b)
            .expect("meta shard b")
            .modified()
            .expect("mtime shard b");

        std::thread::sleep(std::time::Duration::from_millis(20));

        // Modifying only paths[0] must leave shard B untouched on disk.
        let mut warm = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        insert_entry(
            &mut warm,
            &paths[0],
            &meta_a,
            mode(),
            &entry("const value = 99;\n"),
        );
        assert!(warm.save_if_dirty().expect("partial save"));
        let mtime_b_after = std::fs::metadata(&path_b)
            .expect("meta shard b after")
            .modified()
            .expect("mtime shard b after");
        assert_eq!(
            mtime_b_before, mtime_b_after,
            "untouched shard must not be rewritten"
        );

        // Retaining only paths[0] empties shard B and must remove its file.
        let mut pruned = TokenCache::load(dir.path(), dir.path(), TokenCacheFile::Main);
        pruned.retain_paths(&[crate::discover::DiscoveredFile {
            id: crate::discover::FileId(0),
            path: paths[0].clone(),
            size_bytes: meta_a.len(),
        }]);
        assert!(pruned.save_if_dirty().expect("prune save"));
        assert!(path_a.is_file());
        assert!(!path_b.exists(), "emptied shard must be removed from disk");
    }
}
