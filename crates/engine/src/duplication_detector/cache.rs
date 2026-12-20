//! Persistent token cache for duplication analysis.

use std::path::{Path, PathBuf};

use bitcode::{Decode, Encode};
use fallow_io::path_guard::CacheTarget;
use fallow_types::source_fingerprint::SourceFingerprint;
use fallow_types::suppress::{
    PolicyRuleSuppression, RangeMarkerProblem, RangeMarkerProblemKind, SuppressionScope,
    SuppressionTarget,
};
use oxc_span::Span;
use rustc_hash::FxHashMap;
use tempfile::NamedTempFile;
use xxhash_rust::xxh3::xxh3_64;

use super::normalize::{HashedToken, NormalizationPlan};
use super::shared_parse::tokenized_file_from_entry;
use super::token_stream::{ExactTokens, PackedKind, PackedSpan, TokenStream};
use super::tokenize::{FileTokens, TypeStripping};
use super::{TokenDetail, TokenizeOutcome, TokenizedFile};
use crate::suppress::{Rule, Suppression};
use fallow_extract::cache::DUPLICATION_CACHE_VERSION;

const MAX_DUPLICATION_CACHE_SIZE: u64 = 512 * 1024 * 1024;

/// Extracted token payload cached for one file.
pub(super) struct TokenPayload<'a> {
    pub(super) hashed_tokens: &'a [HashedToken],
    pub(super) file_tokens: &'a FileTokens,
    pub(super) suppressions: &'a [Suppression],
    pub(super) range_problems: &'a [RangeMarkerProblem],
}

#[derive(Debug, Encode, Decode)]
struct CacheStore<'a> {
    version: u32,
    entries: FxHashMap<String, CachedTokenFile<'a>>,
}

/// The tokens of one file. The texts borrow from the bytes of the cache file
/// or from the tokens of this run, so the store holds no second copy of them.
#[derive(Debug, Clone, Encode, Decode)]
pub(super) struct CachedTokenFile<'a> {
    mtime_ns: u64,
    /// Inode change time, or `0` where the platform reports none (always the
    /// case on Windows). Paired with `mtime_ns` so a same-length rewrite with
    /// a restored mtime cannot serve the previous file's token stream. When
    /// it is unavailable, `TokenCache::get_by_fingerprint` falls back to
    /// comparing real file content against `source` instead of refusing the
    /// cache outright.
    ctime_ns: u64,
    file_size: u64,
    normalization_hash: u64,
    /// The hash of each token, in token order.
    token_hashes: Vec<u64>,
    token_kinds: Vec<PackedKind>,
    token_spans: Vec<PackedSpan>,
    /// The texts of the identifiers and literals, see [`TokenStream`].
    token_text: &'a str,
    token_text_ends: Vec<u32>,
    function_spans: Vec<CachedSpan>,
    atomic_invocation_spans: Vec<CachedSpan>,
    literal_argument_spans: Vec<CachedSpan>,
    source: &'a str,
    line_count: u64,
    suppressions: Vec<CachedSuppression>,
    range_problems: Vec<CachedRangeMarkerProblem>,
}

#[derive(Debug, Clone, Encode, Decode)]
struct CachedRangeMarkerProblem {
    line: u32,
    kind: u8,
    token: Option<String>,
}

impl CachedTokenFile<'_> {
    fn source_fingerprint(&self) -> SourceFingerprint {
        SourceFingerprint::with_ctime(self.mtime_ns, self.ctime_ns, self.file_size)
    }

    /// True when the token parts make a token stream with one hash per
    /// token. The detectors read the token of a hash at the same index.
    fn is_well_formed(&self) -> bool {
        let tokens = self.token_spans.len();
        TokenStream::parts_agree(
            &self.token_kinds,
            tokens,
            self.token_text,
            &self.token_text_ends,
        ) && self.token_hashes.len() == tokens
    }
}

impl CacheStore<'_> {
    /// True when every entry passes [`CachedTokenFile::is_well_formed`]. A
    /// cache directory is a path in the checkout, so the loader drops a store
    /// that fails the check and the run tokenizes the files again.
    fn is_well_formed(&self) -> bool {
        self.entries.values().all(CachedTokenFile::is_well_formed)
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
}

/// The bytes of the cache file. A [`TokenCache`] borrows its texts from them.
#[derive(Debug)]
pub(super) struct TokenCacheFile {
    dir: PathBuf,
    /// The directory that the writes must stay in, from
    /// `fallow_io::path_guard::cache_write_base`.
    write_base: PathBuf,
    data: Vec<u8>,
}

#[derive(Debug)]
pub(super) struct TokenCache<'a> {
    file: &'a TokenCacheFile,
    store: CacheStore<'a>,
    dirty: bool,
}

/// The entries of a consumed [`TokenCache`].
pub(super) struct TokenCacheEntries<'a>(FxHashMap<String, CachedTokenFile<'a>>);

impl<'a> TokenCacheEntries<'a> {
    /// Move the tokens of `path` out of the entries.
    pub(super) fn take(&mut self, path: &Path) -> Option<CachedTokenFile<'a>> {
        self.0.remove(&cache_key(path))
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TokenCacheMode {
    hash: u64,
}

impl TokenCacheMode {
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

impl TokenCacheFile {
    /// Read the cache file below `cache_root`. A file that does not exist, or
    /// that the guard refuses, gives no bytes and so an empty cache.
    #[must_use]
    pub(super) fn read(cache_root: &Path, write_base: &Path) -> Self {
        let dir = cache_root
            .join("cache")
            .join(format!("duplication-tokens-v{DUPLICATION_CACHE_VERSION}"));
        let data = CacheTarget::inside(write_base)
            .with_dir(&dir)
            .read_file("cache.bin", MAX_DUPLICATION_CACHE_SIZE)
            .unwrap_or_default();
        Self {
            dir,
            write_base: write_base.to_path_buf(),
            data,
        }
    }
}

impl<'a> TokenCache<'a> {
    #[must_use]
    pub(super) fn decode(file: &'a TokenCacheFile) -> Self {
        let store = bitcode::decode::<CacheStore<'a>>(&file.data)
            .ok()
            .filter(|store| store.version == DUPLICATION_CACHE_VERSION && store.is_well_formed())
            .unwrap_or_else(CacheStore::new);
        Self {
            file,
            store,
            dirty: false,
        }
    }

    /// The stored tokens. This consumes the cache, so no save can follow that
    /// writes a cache with missing entries.
    pub(super) fn into_entries(self) -> TokenCacheEntries<'a> {
        TokenCacheEntries(self.store.entries)
    }

    #[must_use]
    pub(super) fn get(
        &self,
        path: &Path,
        metadata: &std::fs::Metadata,
        mode: TokenCacheMode,
    ) -> Option<&CachedTokenFile<'a>> {
        self.get_by_fingerprint(path, SourceFingerprint::from_metadata(metadata), mode)
    }

    /// Cache validation strategy (fast path -> slow path), mirroring
    /// [`fallow_extract`]'s module cache:
    ///
    /// 1. If mtime, ctime, and size all match the cached entry -> hit
    ///    immediately, no read required.
    /// 2. Otherwise, when ctime is unavailable (always the case on Windows,
    ///    where [`SourceFingerprint::ctime_ns`] is permanently `0`) -> read the
    ///    file and compare content against the cached source instead. A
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
    ) -> Option<&CachedTokenFile<'a>> {
        let entry = self.store.entries.get(&cache_key(path))?;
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
        if xxh3_64(content.as_bytes()) != xxh3_64(entry.source.as_bytes()) {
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
        payload: &TokenPayload<'a>,
    ) {
        let fingerprint =
            SourceFingerprint::from_metadata(metadata).for_content_read_at(read_started_ns);
        self.store.entries.insert(
            cache_key(path),
            CachedTokenFile::from_tokens(
                fingerprint,
                mode.hash,
                payload.hashed_tokens,
                payload.file_tokens,
                payload.suppressions,
                payload.range_problems,
            ),
        );
        self.dirty = true;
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
        let Some(entry) = self.store.entries.get_mut(&cache_key(path)) else {
            return;
        };
        if entry.source_fingerprint() == fingerprint {
            return;
        }
        entry.mtime_ns = fingerprint.mtime_ns;
        entry.ctime_ns = fingerprint.ctime_ns;
        entry.file_size = fingerprint.file_size;
        self.dirty = true;
    }

    pub(super) fn retain_paths(&mut self, files: &[crate::discover::DiscoveredFile]) {
        let current: rustc_hash::FxHashSet<String> =
            files.iter().map(|file| cache_key(&file.path)).collect();
        let before = self.store.entries.len();
        self.store.entries.retain(|path, _| current.contains(path));
        if self.store.entries.len() != before {
            self.dirty = true;
        }
    }

    pub(super) fn save_if_dirty(&self) -> Result<bool, String> {
        for name in [".gitignore", "cache.bin"] {
            fallow_io::path_guard::ensure_no_outside_link(
                &self.file.write_base,
                &self.file.dir.join(name),
            )
            .map_err(|e| format!("Skipped the duplication cache save: {e}"))?;
        }
        ensure_cache_gitignore(&self.file.dir)?;
        if !self.dirty {
            return Ok(false);
        }

        let data = bitcode::encode(&self.store);
        let mut tmp = NamedTempFile::new_in(&self.file.dir)
            .map_err(|e| format!("Failed to create duplication cache temp file: {e}"))?;
        std::io::Write::write_all(&mut tmp, &data)
            .map_err(|e| format!("Failed to write duplication cache temp file: {e}"))?;
        tmp.persist(self.file.dir.join("cache.bin"))
            .map_err(|e| format!("Failed to persist duplication cache: {}", e.error))?;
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
    if std::fs::read_to_string(&path).ok().as_deref() == Some("*\n") {
        return Ok(());
    }
    std::fs::write(path, "*\n")
        .map_err(|e| format!("Failed to write duplication cache .gitignore: {e}"))
}

impl CacheStore<'_> {
    fn new() -> Self {
        Self {
            version: DUPLICATION_CACHE_VERSION,
            entries: FxHashMap::default(),
        }
    }
}

impl<'a> CachedTokenFile<'a> {
    fn from_tokens(
        fingerprint: SourceFingerprint,
        normalization_hash: u64,
        hashed_tokens: &[HashedToken],
        file_tokens: &'a FileTokens,
        suppressions: &[Suppression],
        range_problems: &[RangeMarkerProblem],
    ) -> Self {
        let (token_kinds, token_spans, token_text, token_text_ends) = file_tokens.tokens.parts();
        Self {
            mtime_ns: fingerprint.mtime_ns,
            ctime_ns: fingerprint.ctime_ns,
            file_size: fingerprint.file_size,
            normalization_hash,
            token_hashes: hashed_tokens.iter().map(|token| token.hash).collect(),
            token_kinds,
            token_spans,
            token_text,
            token_text_ends: token_text_ends.to_vec(),
            function_spans: file_tokens
                .function_spans
                .iter()
                .map(|span| cached_span(*span))
                .collect(),
            atomic_invocation_spans: file_tokens
                .atomic_invocation_spans
                .iter()
                .map(|span| cached_span(*span))
                .collect(),
            literal_argument_spans: file_tokens
                .literal_argument_spans
                .iter()
                .map(|span| cached_span(*span))
                .collect(),
            source: &file_tokens.source,
            line_count: file_tokens.line_count as u64,
            suppressions: suppressions.iter().map(cached_suppression).collect(),
            range_problems: range_problems
                .iter()
                .map(|problem| CachedRangeMarkerProblem {
                    line: problem.line,
                    kind: problem.kind.to_code(),
                    token: problem.token.clone(),
                })
                .collect(),
        }
    }

    /// The file for clone detection. With `compact`, a file without markers
    /// keeps only the token data that exact detection reads.
    pub(super) fn into_outcome(
        self,
        path: &Path,
        min_tokens: usize,
        compact: bool,
    ) -> Option<TokenizeOutcome> {
        if !compact
            || !self.suppressions.is_empty()
            || self.token_spans.is_empty()
            || self.token_hashes.len() < min_tokens
        {
            return tokenized_file_from_entry(path, self.into_entry(), None, min_tokens);
        }
        Some(TokenizeOutcome::Tokenized(Box::new(TokenizedFile {
            path: path.to_path_buf(),
            file_tokens: FileTokens {
                tokens: TokenStream::default(),
                function_spans: Vec::new(),
                atomic_invocation_spans: spans(&self.atomic_invocation_spans),
                literal_argument_spans: spans(&self.literal_argument_spans),
                source: self.source.to_owned(),
                line_count: self.line_count(),
            },
            range_problems: self.range_problems(),
            detail: TokenDetail::Exact(ExactTokens {
                kinds: self
                    .token_kinds
                    .iter()
                    .map(|kind| kind.exact_kind())
                    .collect(),
                spans: self.token_spans,
            }),
            hashed_tokens: hashed_tokens(self.token_hashes),
            metadata: None,
            suppressions: Vec::new(),
            file_suppressed: false,
            source_digest: None,
        })))
    }

    fn line_count(&self) -> usize {
        usize::try_from(self.line_count).unwrap_or(usize::MAX)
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

    fn into_entry(self) -> TokenCacheEntry {
        let file_tokens = FileTokens {
            tokens: TokenStream::from_parts(
                &self.token_kinds,
                self.token_spans.iter().map(|&span| span.into()),
                self.token_text.to_owned(),
                self.token_text_ends.clone(),
            )
            .unwrap_or_default(),
            function_spans: spans(&self.function_spans),
            atomic_invocation_spans: spans(&self.atomic_invocation_spans),
            literal_argument_spans: spans(&self.literal_argument_spans),
            source: self.source.to_owned(),
            line_count: self.line_count(),
        };
        let suppressions = self
            .suppressions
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
            .collect();
        let range_problems = self.range_problems();
        TokenCacheEntry {
            hashed_tokens: hashed_tokens(self.token_hashes),
            file_tokens,
            suppressions,
            range_problems,
        }
    }
}

/// The stored hashes as detection tokens. The conversion keeps the allocation.
fn hashed_tokens(hashes: Vec<u64>) -> Vec<HashedToken> {
    hashes
        .into_iter()
        .map(|hash| HashedToken { hash })
        .collect()
}

fn spans(cached: &[CachedSpan]) -> Vec<Span> {
    cached
        .iter()
        .map(|span| Span::new(span.start, span.end))
        .collect()
}

/// Convert an oxc [`Span`] into its cache-serializable form.
const fn cached_span(span: Span) -> CachedSpan {
    CachedSpan {
        start: span.start,
        end: span.end,
    }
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

fn cache_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duplication::tokenize::{IdentifierRole, SourceToken, TokenKind, TokenKindRef};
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
            },
            suppressions: vec![Suppression::finding(2, 1, Rule::CodeDuplication)],
            range_problems: Vec::new(),
        }
    }

    fn insert_entry<'a>(
        cache: &mut TokenCache<'a>,
        file: &Path,
        metadata: &std::fs::Metadata,
        mode: TokenCacheMode,
        entry: &'a TokenCacheEntry,
    ) {
        cache.insert(
            file,
            metadata,
            u64::MAX,
            mode,
            &TokenPayload {
                hashed_tokens: &entry.hashed_tokens,
                file_tokens: &entry.file_tokens,
                suppressions: &entry.suppressions,
                range_problems: &entry.range_problems,
            },
        );
    }

    #[test]
    fn token_cache_roundtrips_hit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        cache.save().expect("save cache");

        let loaded_file = TokenCacheFile::read(dir.path(), dir.path());
        let loaded = TokenCache::decode(&loaded_file);
        let hit = loaded
            .get(&file, &metadata, mode())
            .expect("cache should hit")
            .clone()
            .into_entry();
        assert_eq!(hit.hashed_tokens[0].hash, 42);
        assert_eq!(hit.file_tokens.source, "const value = 1;\n");
        let token = hit.file_tokens.tokens.get(0).expect("one token");
        assert_eq!(token.span.start, 0);
        assert_eq!(hit.file_tokens.function_spans, vec![Span::new(0, 5)]);
        assert_eq!(
            token.kind,
            TokenKindRef::Identifier("value", IdentifierRole::Local)
        );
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
        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let cache = TokenCache::decode(&cache_file);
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
        let cache_file = TokenCacheFile::read(&root.join(".fallow"), &root);
        let cache = TokenCache::decode(&cache_file);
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
        let cache_file = TokenCacheFile::read(&outside, &outside);
        let mut cache = TokenCache::decode(&cache_file);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        cache.save().expect("save cache");

        let linked = root
            .join(".fallow")
            .join(cache.file.dir.strip_prefix(&outside).expect("rel"));
        std::fs::create_dir_all(&linked).expect("cache dir");
        std::os::unix::fs::symlink(cache.file.dir.join("cache.bin"), linked.join("cache.bin"))
            .expect("link");

        let loaded_file = TokenCacheFile::read(&root.join(".fallow"), &root);
        let loaded = TokenCache::decode(&loaded_file);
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
            let cache_file = TokenCacheFile::read(dir.path(), dir.path());
            let mut cache = TokenCache::decode(&cache_file);
            insert_entry(&mut cache, &file, &metadata, mode(), &bad);
            cache.save().expect("save cache");

            let loaded_file = TokenCacheFile::read(dir.path(), dir.path());
            let loaded = TokenCache::decode(&loaded_file);
            assert!(loaded.get(&file, &metadata, mode()).is_none());
        }
    }

    #[test]
    fn token_cache_misses_when_metadata_changes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        cache.save().expect("save cache");

        std::fs::write(&file, "const value = 12345;\n").expect("rewrite source");
        let changed_metadata = std::fs::metadata(&file).expect("metadata");
        let loaded_file = TokenCacheFile::read(dir.path(), dir.path());
        let loaded = TokenCache::decode(&loaded_file);
        assert!(loaded.get(&file, &changed_metadata, mode()).is_none());
    }

    #[test]
    fn token_cache_misses_when_normalization_changes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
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
        let loaded_file = TokenCacheFile::read(dir.path(), dir.path());
        let loaded = TokenCache::decode(&loaded_file);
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
            cache_key(&file),
            CachedTokenFile::from_tokens(
                SourceFingerprint::from_metadata(&metadata),
                mode().hash,
                &entry.hashed_tokens,
                &entry.file_tokens,
                &entry.suppressions,
                &entry.range_problems,
            ),
        );
        std::fs::write(cache_dir.join("cache.bin"), bitcode::encode(&store)).expect("write cache");

        let loaded_file = TokenCacheFile::read(dir.path(), dir.path());
        let loaded = TokenCache::decode(&loaded_file);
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
        let bytes = std::fs::read(current.join("cache.bin")).expect("read cache");
        let mut store: CacheStore = bitcode::decode(&bytes).expect("decode cache");
        store.version = DUPLICATION_CACHE_VERSION - 1;
        for entry in store.entries.values_mut() {
            entry.suppressions.clear();
            entry.range_problems.clear();
        }
        std::fs::create_dir_all(&previous).expect("previous cache dir");
        std::fs::write(previous.join("cache.bin"), bitcode::encode(&store)).expect("write cache");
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
            let file = TokenCacheFile::read(cache_root, cache_root);
            let mut tokens: Vec<(String, Vec<u64>, String)> = TokenCache::decode(&file)
                .store
                .entries
                .into_iter()
                .map(|(path, entry)| (path, entry.token_hashes, entry.source.to_owned()))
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

    #[test]
    fn token_cache_still_hits_when_only_the_timestamps_moved() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        let cached = cache
            .store
            .entries
            .get_mut(&cache_key(&file))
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

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
        let entry = entry("const value = 1;\n");
        insert_entry(&mut cache, &file, &metadata, mode(), &entry);
        let cached = cache
            .store
            .entries
            .get_mut(&cache_key(&file))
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

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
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

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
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

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
        let entry = entry("const value = 1;\n");
        let stale_fingerprint = SourceFingerprint::new(1, metadata.len());
        cache.store.entries.insert(
            cache_key(&file),
            CachedTokenFile::from_tokens(
                stale_fingerprint,
                mode().hash,
                &entry.hashed_tokens,
                &entry.file_tokens,
                &entry.suppressions,
                &entry.range_problems,
            ),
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
        let hit = hit.clone().into_entry();
        assert_eq!(hit.hashed_tokens[0].hash, 42);
        assert_eq!(hit.file_tokens.source, "const value = 1;\n");
    }

    /// The cache stores the source without the byte order mark, so the
    /// content check must compare the file on disk without the mark too.
    #[test]
    fn token_cache_hits_via_content_for_a_file_with_a_byte_order_mark() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("src.ts");
        std::fs::write(&file, "\u{feff}const value = 1;\n").expect("write source");
        let metadata = std::fs::metadata(&file).expect("metadata");

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
        let entry = entry("const value = 1;\n");
        cache.store.entries.insert(
            cache_key(&file),
            CachedTokenFile::from_tokens(
                SourceFingerprint::new(1, metadata.len()),
                mode().hash,
                &entry.hashed_tokens,
                &entry.file_tokens,
                &entry.suppressions,
                &entry.range_problems,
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

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
        let entry = entry("const value = 1;\n");
        let no_ctime_fingerprint = SourceFingerprint::new(real_mtime_ns, metadata.len());
        cache.store.entries.insert(
            cache_key(&file),
            CachedTokenFile::from_tokens(
                no_ctime_fingerprint,
                mode().hash,
                &entry.hashed_tokens,
                &entry.file_tokens,
                &entry.suppressions,
                &entry.range_problems,
            ),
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

        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
        cache.insert(
            &file,
            &same_tick,
            read_started_ns,
            mode(),
            &TokenPayload {
                hashed_tokens: &entry.hashed_tokens,
                file_tokens: &entry.file_tokens,
                suppressions: &entry.suppressions,
                range_problems: &entry.range_problems,
            },
        );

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
        let cache_file = TokenCacheFile::read(dir.path(), dir.path());
        let mut cache = TokenCache::decode(&cache_file);
        let entry = entry("const value = 1;\n");
        cache.insert(
            &file,
            &metadata,
            0,
            mode(),
            &TokenPayload {
                hashed_tokens: &entry.hashed_tokens,
                file_tokens: &entry.file_tokens,
                suppressions: &entry.suppressions,
                range_problems: &entry.range_problems,
            },
        );
        let stored = |cache: &TokenCache| {
            cache
                .store
                .entries
                .get(&cache_key(&file))
                .expect("cached token entry")
                .source_fingerprint()
        };
        assert!(!stored(&cache).is_trustworthy_without_content());

        cache.refresh_fingerprint(&file, &metadata, u64::MAX);

        assert_eq!(stored(&cache), SourceFingerprint::from_metadata(&metadata));
    }
}
