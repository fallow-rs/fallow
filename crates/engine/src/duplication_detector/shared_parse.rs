//! Duplication tokens from the parse of the dead-code analysis.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};

use super::cache::TokenCacheEntry;
use super::exact_copies::exact_copies_config;
use super::kept_names::{KeptName, kept_names};
use super::normalize::{HashedToken, NormalizationPlan, normalize_and_hash_plan};
use super::tokenize::{
    FileTokens, ParsedScript, TokenStream, TypeStripping, standard_script_source_type,
    tokenize_file_with_options, tokenize_js_ts_program, tokenize_js_ts_program_without_source,
};
use super::{
    DuplicationConfig, IgnoreSet, TokenizeOutcome, TokenizedFile, build_ignore_set, stale_markers,
    token_cache_entry, without_byte_order_mark,
};
use crate::suppress::{self, Rule, Suppression};

/// Number of hash-map shards used by [`SharedParseTokens`] to avoid global
/// mutex contention across parallel parser threads.
const SHARED_PARSE_SHARDS: usize = 16;

/// Entry stored for a file observed during the dead-code parse.
pub(super) enum SharedParseEntry {
    /// Complete token data, hashes, source text, and suppressions.
    Full(Box<TokenCacheEntry>),
    /// Uncached exact-clone file without suppression markers: keeps hashes,
    /// compact exact token data, function and invocation spans, line count,
    /// and a content digest of the first read, omitting full source text and
    /// token strings.
    Compact {
        hashed_tokens: Vec<HashedToken>,
        kept_names: Vec<KeptName>,
        exact: super::token_stream::ExactTokens,
        function_spans: Vec<oxc_span::Span>,
        atomic_invocation_spans: Vec<oxc_span::Span>,
        literal_argument_spans: Vec<oxc_span::Span>,
        line_count: usize,
        source_digest: super::SourceDigest,
    },
    /// Non-focus file without suppression markers: keeps only hashed tokens,
    /// line count and the content digest until shingle prefiltering selects
    /// the file as a clone candidate.
    Deferred {
        hashed_tokens: Vec<HashedToken>,
        kept_names: Vec<KeptName>,
        line_count: usize,
        source_digest: super::SourceDigest,
    },
    /// Non-focus file without suppression markers and fewer than `min_tokens`
    /// tokens.
    TooSmall,
}

struct FocusedDeferral {
    raw: FxHashSet<PathBuf>,
    normalized: FxHashSet<PathBuf>,
    min_tokens: usize,
}

impl FocusedDeferral {
    fn new(focus_files: &FxHashSet<PathBuf>, min_tokens: usize) -> Self {
        let normalized = focus_files
            .iter()
            .map(|path| dunce::simplified(path).to_path_buf())
            .collect();
        Self {
            raw: focus_files.clone(),
            normalized,
            min_tokens,
        }
    }

    fn is_focus(&self, path: &Path) -> bool {
        self.raw.contains(path) || self.normalized.contains(dunce::simplified(path))
    }
}

fn shard_index(path: &Path) -> usize {
    let mut hasher = FxHasher::default();
    path.hash(&mut hasher);
    (hasher.finish() as usize) & (SHARED_PARSE_SHARDS - 1)
}

/// The duplication tokens of the files that the parse of another analysis
/// read.
///
/// The parse gives each JavaScript or TypeScript program to this store. The
/// store tokenizes the program as the duplication analysis does. In full mode
/// the duplication analysis does not read or parse these files again.
/// In focused mode the store can defer files without suppression markers.
/// The detector reads deferred candidates again, including files that match
/// a partner of a focus file.
pub struct SharedParseTokens {
    root: PathBuf,
    ignore_config: DuplicationConfig,
    ignores: OnceLock<Option<IgnoreSet>>,
    normalization: NormalizationPlan,
    type_stripping: TypeStripping,
    skip_imports: bool,
    read_started_ns: u64,
    /// When set, non-focus files without suppression markers store only
    /// `hashed_tokens` and `line_count` and hydrate full tokens only if
    /// shingle prefiltering keeps them.
    focused: Option<FocusedDeferral>,
    /// When set, uncached exact-clone runs without identifier consistency
    /// compact files without suppression markers during parse and drop files
    /// shorter than this token threshold.
    compact_min_tokens: Option<usize>,
    /// The tokens of each file, sharded by path hash.
    entries: [Mutex<FxHashMap<PathBuf, SharedParseEntry>>; SHARED_PARSE_SHARDS],
    /// The tokens for the exact comparison of [`exact_copies_config`].
    exact: Option<Box<Self>>,
}

#[cfg(test)]
thread_local! {
    pub(super) static IGNORE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The detector can use different ignore patterns with the same tokens.
pub(super) fn detection_ignores<'a>(
    config: &DuplicationConfig,
    shared: Option<&'a SharedParseTokens>,
    local: &'a OnceLock<Option<IgnoreSet>>,
) -> Option<&'a IgnoreSet> {
    let slot = shared
        .filter(|store| {
            store.ignore_config.ignore_defaults == config.ignore_defaults
                && store.ignore_config.ignore == config.ignore
                && store.ignore_config.tests == config.tests
        })
        .map_or(local, |store| &store.ignores);
    ignore_set(config, slot)
}

/// Only the built-in patterns stay the same across projects.
fn ignore_set<'a>(
    config: &DuplicationConfig,
    local: &'a OnceLock<Option<IgnoreSet>>,
) -> Option<&'a IgnoreSet> {
    static DEFAULTS: OnceLock<Option<IgnoreSet>> = OnceLock::new();
    let slot = if config.ignore_defaults
        && config.tests.ignores_test_files()
        && config.tests.patterns.is_empty()
        && config.ignore.is_empty()
    {
        &DEFAULTS
    } else {
        local
    };
    slot.get_or_init(|| build_ignore_set(config)).as_ref()
}

impl SharedParseTokens {
    /// An empty store for a duplication analysis of `root` with `config`.
    ///
    /// Make the store before the parse starts. The token cache records the
    /// time of this call as the time before the source reads.
    #[must_use]
    pub fn new(root: &Path, config: &DuplicationConfig) -> Self {
        Self {
            exact: exact_copies_config(config).map(|config| Box::new(Self::new(root, &config))),
            ..Self::new_inner(root, config, None, None)
        }
    }

    /// An empty store for an uncached exact-clone analysis that compacts
    /// files without suppression markers directly during parse.
    #[must_use]
    pub fn new_compact(root: &Path, config: &DuplicationConfig) -> Self {
        let normalization = NormalizationPlan::from(fallow_config::ResolvedNormalization::resolve(
            config.mode,
            &config.normalization,
        ));
        let compact_min_tokens = (!config.near
            && super::consistency_scope_for_plan(normalization)
                == super::ConsistencyScope::Disabled)
            .then_some(config.min_tokens);
        Self {
            exact: exact_copies_config(config)
                .map(|config| Box::new(Self::new_compact(root, &config))),
            ..Self::new_inner(root, config, None, compact_min_tokens)
        }
    }

    /// An empty store for an uncached focused exact-clone analysis.
    ///
    /// Focus files and files with suppression markers keep full tokens. Other
    /// files keep only hashed tokens and line counts until shingle
    /// prefiltering selects them as candidates.
    #[must_use]
    pub fn new_focused(
        root: &Path,
        config: &DuplicationConfig,
        focus_files: &FxHashSet<PathBuf>,
    ) -> Self {
        let focused = (!config.near).then(|| FocusedDeferral::new(focus_files, config.min_tokens));
        Self {
            exact: exact_copies_config(config)
                .map(|config| Box::new(Self::new_focused(root, &config, focus_files))),
            ..Self::new_inner(root, config, focused, None)
        }
    }

    fn new_inner(
        root: &Path,
        config: &DuplicationConfig,
        focused: Option<FocusedDeferral>,
        compact_min_tokens: Option<usize>,
    ) -> Self {
        Self {
            root: root.to_path_buf(),
            // A full cache hit supplies no programs. Defer the globs until the first path check.
            ignore_config: DuplicationConfig {
                ignore_defaults: config.ignore_defaults,
                ignore: config.ignore.clone(),
                tests: config.tests.clone(),
                ..DuplicationConfig::default()
            },
            ignores: OnceLock::new(),
            normalization: NormalizationPlan::from(fallow_config::ResolvedNormalization::resolve(
                config.mode,
                &config.normalization,
            )),
            type_stripping: TypeStripping::for_config(config),
            skip_imports: config.ignore_imports,
            read_started_ns: fallow_types::source_fingerprint::now_ns(),
            focused,
            compact_min_tokens,
            entries: std::array::from_fn(|_| Mutex::new(FxHashMap::default())),
            exact: None,
        }
    }

    /// Whether the store can serve a duplication analysis with `config`.
    pub(super) fn serves(
        &self,
        config: &DuplicationConfig,
        has_cache: bool,
        has_focus: bool,
    ) -> bool {
        let normalization = NormalizationPlan::from(fallow_config::ResolvedNormalization::resolve(
            config.mode,
            &config.normalization,
        ));
        if normalization != self.normalization
            || TypeStripping::for_config(config) != self.type_stripping
            || config.ignore_imports != self.skip_imports
        {
            return false;
        }
        if let Some(focused) = &self.focused {
            return !has_cache
                && has_focus
                && !config.near
                && config.min_tokens == focused.min_tokens;
        }
        if let Some(min_tokens) = self.compact_min_tokens {
            return !has_cache
                && !config.near
                && config.min_tokens == min_tokens
                && super::consistency_scope_for_plan(normalization)
                    == super::ConsistencyScope::Disabled;
        }
        true
    }

    /// An empty store for a run that tokenizes each file itself, and whose
    /// token cache, scope and delta slot `input` describes.
    pub(super) fn for_input(input: &super::TokenizeCorpusInput<'_>) -> Self {
        let (root, config) = (input.root, input.config);
        if input.cache_root.is_some() || input.retain_full_corpus {
            return Self::new(root, config);
        }
        match input.focus_files {
            Some(focus_files) => Self::new_focused(root, config, focus_files),
            None => Self::new_compact(root, config),
        }
    }

    /// The tokens for the exact comparison of [`exact_copies_config`].
    pub(super) fn exact(&self) -> Option<&Self> {
        self.exact.as_deref()
    }

    /// The time before the parse read the sources.
    pub(super) const fn read_started_ns(&self) -> u64 {
        self.read_started_ns
    }

    /// Take the entry of the file at `path` out of the store.
    pub(super) fn take(&self, path: &Path) -> Option<SharedParseEntry> {
        self.entries[shard_index(path)].lock().ok()?.remove(path)
    }

    fn insert(&self, path: PathBuf, entry: SharedParseEntry) {
        let shard = shard_index(&path);
        if let Ok(mut entries) = self.entries[shard].lock() {
            entries.insert(path, entry);
        }
    }

    /// Whether the duplication analysis skips `path` by an ignore pattern.
    /// The analysis checks the pattern and the symlinks again, so a file that
    /// this check keeps only costs the tokenization.
    fn ignored(&self, path: &Path) -> bool {
        let Some(ignores) = ignore_set(&self.ignore_config, &self.ignores) else {
            return false;
        };
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        ignores.match_path(relative, &mut Vec::new()).is_some()
    }
}

impl fallow_extract::ProgramObserver for SharedParseTokens {
    fn observe(&self, program: &fallow_extract::ObservedProgram<'_, '_>) {
        if standard_script_source_type(program.path) != Some(program.source_type)
            || self.ignored(program.path)
        {
            return;
        }
        if let Some(exact) = &self.exact {
            exact.observe(program);
        }
        self.record(
            program.path,
            &ParsedScript {
                source: program.source,
                parser_source: program.parser_source,
                source_type: program.source_type,
                program: program.program,
            },
        );
    }

    /// Only a full entry can reach the token cache, and a later run reads the
    /// problem from there.
    fn observe_parse_errors(&self, path: &Path, error_count: u32, panicked: bool) {
        if let Ok(mut entries) = self.entries[shard_index(path)].lock()
            && let Some(SharedParseEntry::Full(entry)) = entries.get_mut(path)
        {
            entry.parse_problem = Some(super::source_problems::ParseProblem {
                error_count,
                panicked,
                nesting_limit: None,
            });
        }
    }
}

impl SharedParseTokens {
    /// Store the tokens of the parse of `path`, a standard JS/TS file that no
    /// ignore pattern skips.
    pub(super) fn record(&self, path: &Path, parsed: &ParsedScript<'_, '_>) {
        if let Some(focused) = &self.focused
            && !focused.is_focus(path)
            && !parsed.source.contains("fallow-")
        {
            let file_tokens = tokenize_js_ts_program_without_source(
                parsed,
                self.type_stripping,
                self.skip_imports,
            );
            let entry = if file_tokens.tokens.is_empty()
                || file_tokens.tokens.len() < focused.min_tokens
            {
                SharedParseEntry::TooSmall
            } else {
                let hashed_tokens =
                    normalize_and_hash_plan(&file_tokens.tokens, self.normalization);
                let line_count = file_tokens.line_count;
                SharedParseEntry::Deferred {
                    kept_names: kept_names(&file_tokens.tokens, &hashed_tokens, self.normalization),
                    hashed_tokens,
                    line_count,
                    source_digest: super::SourceDigest::of(parsed.source),
                }
            };
            self.insert(path.to_path_buf(), entry);
            return;
        }
        if let Some(min_tokens) = self.compact_min_tokens
            && !parsed.source.contains("fallow-")
        {
            let file_tokens = tokenize_js_ts_program_without_source(
                parsed,
                self.type_stripping,
                self.skip_imports,
            );
            let entry = if file_tokens.tokens.is_empty() || file_tokens.tokens.len() < min_tokens {
                SharedParseEntry::TooSmall
            } else {
                let hashed_tokens =
                    normalize_and_hash_plan(&file_tokens.tokens, self.normalization);
                let exact = file_tokens.tokens.to_exact();
                SharedParseEntry::Compact {
                    kept_names: kept_names(&file_tokens.tokens, &hashed_tokens, self.normalization),
                    hashed_tokens,
                    exact,
                    function_spans: file_tokens.function_spans,
                    atomic_invocation_spans: file_tokens.atomic_invocation_spans,
                    literal_argument_spans: file_tokens.literal_argument_spans,
                    line_count: file_tokens.line_count,
                    source_digest: super::SourceDigest::of(parsed.source),
                }
            };
            self.insert(path.to_path_buf(), entry);
            return;
        }
        let file_tokens = tokenize_js_ts_program(parsed, self.type_stripping, self.skip_imports);
        let entry = token_cache_entry(parsed.source, file_tokens, self.normalization);
        self.insert(path.to_path_buf(), SharedParseEntry::Full(Box::new(entry)));
    }
}

/// The markers of a file too small to hold a clone, or `None` when the file
/// has no marker to check.
pub(super) fn small_file_outcome(
    path: &Path,
    suppressions: &[Suppression],
    range_problems: Vec<fallow_types::suppress::RangeMarkerProblem>,
) -> Option<TokenizeOutcome> {
    let markers = stale_markers::stale_check_markers(suppressions);
    (!markers.is_empty() || !range_problems.is_empty()).then(|| {
        TokenizeOutcome::TooSmall(super::SmallFileMarkers {
            path: path.to_path_buf(),
            suppressions: markers,
            range_problems,
        })
    })
}

/// Convert a [`TokenCacheEntry`] into a [`TokenizeOutcome`].
pub(super) fn tokenized_file_from_entry(
    path: &Path,
    mut entry: TokenCacheEntry,
    metadata: Option<std::fs::Metadata>,
    min_tokens: usize,
) -> Option<TokenizeOutcome> {
    let suppressions = std::mem::take(&mut entry.suppressions);
    let range_problems = std::mem::take(&mut entry.range_problems);
    if entry.file_tokens.tokens.is_empty() || entry.hashed_tokens.len() < min_tokens {
        return small_file_outcome(path, &suppressions, range_problems);
    }
    let file_suppressed = suppress::is_file_suppressed(&suppressions, Rule::CodeDuplication);
    Some(TokenizeOutcome::Tokenized(Box::new(TokenizedFile {
        path: path.to_path_buf(),
        hashed_tokens: std::mem::take(&mut entry.hashed_tokens),
        kept_names: std::mem::take(&mut entry.kept_names),
        file_tokens: entry.file_tokens,
        metadata,
        suppressions,
        range_problems,
        file_suppressed,
        detail: super::TokenDetail::Full,
        source_digest: None,
        parse_problem: entry.parse_problem,
    })))
}

/// Convert a [`SharedParseEntry`] into a [`TokenizeOutcome`].
pub(super) fn tokenized_file_from_shared(
    path: &Path,
    entry: SharedParseEntry,
    metadata: Option<std::fs::Metadata>,
    min_tokens: usize,
) -> Option<TokenizeOutcome> {
    match entry {
        SharedParseEntry::TooSmall => None,
        SharedParseEntry::Compact {
            hashed_tokens,
            kept_names,
            exact,
            function_spans,
            atomic_invocation_spans,
            literal_argument_spans,
            line_count,
            source_digest,
        } => {
            if hashed_tokens.len() < min_tokens {
                return None;
            }
            Some(TokenizeOutcome::Tokenized(Box::new(TokenizedFile {
                path: path.to_path_buf(),
                hashed_tokens,
                kept_names,
                file_tokens: FileTokens {
                    tokens: TokenStream::default(),
                    function_spans,
                    atomic_invocation_spans,
                    literal_argument_spans,
                    source: String::new(),
                    line_count,
                    parse_status: super::token_types::ParseStatus::Clean,
                },
                metadata,
                suppressions: Vec::new(),
                range_problems: Vec::new(),
                file_suppressed: false,
                detail: super::TokenDetail::Exact(exact),
                source_digest: Some(source_digest),
                parse_problem: None,
            })))
        }
        SharedParseEntry::Deferred {
            hashed_tokens,
            kept_names,
            line_count,
            source_digest,
        } => {
            if hashed_tokens.len() < min_tokens {
                return None;
            }
            Some(TokenizeOutcome::Tokenized(Box::new(TokenizedFile {
                path: path.to_path_buf(),
                hashed_tokens,
                kept_names,
                file_tokens: FileTokens {
                    tokens: TokenStream::default(),
                    function_spans: Vec::new(),
                    atomic_invocation_spans: Vec::new(),
                    literal_argument_spans: Vec::new(),
                    source: String::new(),
                    line_count,
                    parse_status: super::token_types::ParseStatus::Clean,
                },
                metadata,
                suppressions: Vec::new(),
                range_problems: Vec::new(),
                file_suppressed: false,
                detail: super::TokenDetail::Deferred(source_digest),
                source_digest: None,
                parse_problem: None,
            })))
        }
        SharedParseEntry::Full(entry) => {
            tokenized_file_from_entry(path, *entry, metadata, min_tokens)
        }
    }
}

/// Hydrate full [`FileTokens`] from disk for surviving deferred candidate
/// files before clone detection.
///
/// A file that changed after its first read leaves `files`. The shingle filter
/// and the corpus totals used the hashes of the first read, so the new content
/// must not enter the report. Runs in parallel when more than one deferred file
/// remains.
pub(super) fn hydrate_deferred_files(
    files: &mut Vec<TokenizedFile>,
    type_stripping: TypeStripping,
    skip_imports: bool,
    normalization: NormalizationPlan,
) {
    let deferred_count = files
        .iter()
        .filter(|file| matches!(file.detail, super::TokenDetail::Deferred(_)))
        .count();
    if deferred_count == 0 {
        return;
    }
    let hydrate_one = |file: &mut TokenizedFile| -> bool {
        let super::TokenDetail::Deferred(expected) = file.detail else {
            return true;
        };
        let Ok(raw) = std::fs::read_to_string(&file.path) else {
            return false;
        };
        let source = without_byte_order_mark(&raw);
        if super::SourceDigest::of(source) != expected {
            return false;
        }
        let file_tokens =
            tokenize_file_with_options(&file.path, source, type_stripping, skip_imports);
        file.hashed_tokens = normalize_and_hash_plan(&file_tokens.tokens, normalization);
        file.file_tokens = file_tokens;
        file.detail = super::TokenDetail::Full;
        !file.file_tokens.tokens.is_empty()
    };
    if deferred_count == 1 {
        files.retain_mut(hydrate_one);
        return;
    }
    let keep: Vec<bool> = files.par_iter_mut().map(hydrate_one).collect();
    let mut keep = keep.into_iter();
    files.retain(|_| keep.next().unwrap_or(false));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::DiscoveredFile;
    use fallow_types::discover::FileId;

    /// Sources whose parse differs between the extraction options and the
    /// options of the duplication tokenizer, or that need a second parse.
    const SOURCES: &[(&str, &str)] = &[
        (
            "commonjs.js",
            "const fs = require('fs');\nif (!fs) { return; }\nmodule.exports = function read(path) { return fs.readFileSync(path, 'utf8'); };\n",
        ),
        (
            "markup.ts",
            "export const view = () => <section className=\"card\"><h1>{title}</h1><p>{body}</p></section>;\nexport const other = 1;\n",
        ),
        (
            "bom.ts",
            "\u{feff}export function sum(values: number[]): number {\n  return values.reduce((total, value) => total + value, 0);\n}\n",
        ),
        (
            "component.gts",
            "import Component from '@glimmer/component';\nexport default class Card extends Component {\n  <template><p>{{@title}}</p></template>\n}\n",
        ),
        (
            "template.ts",
            "// fallow-ignore-next-line code-duplication\nexport const text = `a ${1} b // fallow-ignore-file`;\nexport const regex = /a+b/gu;\n",
        ),
    ];

    fn write_files(root: &Path, sources: &[(&str, &str)]) -> Vec<DiscoveredFile> {
        sources
            .iter()
            .enumerate()
            .map(|(index, (name, source))| {
                let path = root.join(name);
                std::fs::write(&path, source).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path,
                    size_bytes: source.len() as u64,
                }
            })
            .collect()
    }

    fn parse_observed(files: &[DiscoveredFile], store: &SharedParseTokens) {
        let patterns = fallow_types::extract::FlagPatterns::default();
        let _ = fallow_extract::parse_all_files_observed(
            files,
            None,
            &fallow_extract::ParseRequest {
                needs: fallow_extract::ParseNeeds::default(),
                cancellation: None,
                flag_patterns: &patterns,
                mode: fallow_types::shared_state::ExtractionMode::Standard,
                observer: Some(store as &dyn fallow_extract::ProgramObserver),
            },
        );
    }

    fn assert_same_entry(name: &str, shared: &TokenCacheEntry, own: &TokenCacheEntry) {
        assert_eq!(
            shared.file_tokens.tokens.to_tokens().len(),
            own.file_tokens.tokens.to_tokens().len(),
            "{name}: token count"
        );
        assert_eq!(
            shared.file_tokens.tokens, own.file_tokens.tokens,
            "{name}: tokens"
        );
        assert_eq!(
            shared.file_tokens.function_spans, own.file_tokens.function_spans,
            "{name}: function spans"
        );
        assert_eq!(
            shared.file_tokens.atomic_invocation_spans, own.file_tokens.atomic_invocation_spans,
            "{name}: atomic invocation spans"
        );
        assert_eq!(
            shared.file_tokens.literal_argument_spans, own.file_tokens.literal_argument_spans,
            "{name}: literal argument spans"
        );
        assert_eq!(
            shared.file_tokens.source, own.file_tokens.source,
            "{name}: source"
        );
        assert_eq!(
            shared.file_tokens.line_count, own.file_tokens.line_count,
            "{name}: line count"
        );
        let hashes = |entry: &TokenCacheEntry| {
            entry
                .hashed_tokens
                .iter()
                .map(|token| token.hash)
                .collect::<Vec<_>>()
        };
        assert_eq!(hashes(shared), hashes(own), "{name}: hashes");
        let lines = |entry: &TokenCacheEntry| {
            entry
                .suppressions
                .iter()
                .map(|suppression| suppression.line)
                .collect::<Vec<_>>()
        };
        assert_eq!(lines(shared), lines(own), "{name}: suppressions");
    }

    #[test]
    fn the_shared_parse_gives_the_tokens_of_the_duplication_tokenizer() {
        for config in [
            DuplicationConfig::default(),
            DuplicationConfig {
                cross_language: true,
                ignore_imports: false,
                mode: fallow_config::DetectionMode::Loose,
                ..DuplicationConfig::default()
            },
        ] {
            let dir = tempfile::tempdir().expect("temp dir");
            let files = write_files(dir.path(), SOURCES);
            let store = SharedParseTokens::new(dir.path(), &config);
            parse_observed(&files, &store);
            let normalization = NormalizationPlan::from(
                fallow_config::ResolvedNormalization::resolve(config.mode, &config.normalization),
            );
            for (file, (name, raw)) in files.iter().zip(SOURCES) {
                let SharedParseEntry::Full(shared) = store
                    .take(&file.path)
                    .unwrap_or_else(|| panic!("{name}: no tokens"))
                else {
                    panic!("{name}: expected full shared entry");
                };
                let source = raw.strip_prefix('\u{feff}').unwrap_or(raw);
                let own_tokens = if config.cross_language {
                    super::super::tokenize::tokenize_file_cross_language(
                        &file.path,
                        source,
                        true,
                        config.ignore_imports,
                    )
                } else {
                    super::super::tokenize::tokenize_file(&file.path, source, config.ignore_imports)
                };
                let own = token_cache_entry(source, own_tokens, normalization);
                assert!(!own.file_tokens.tokens.is_empty(), "{name}: no own tokens");
                assert_same_entry(name, &shared, &own);
            }
        }
    }

    #[test]
    fn the_store_skips_markup_and_ignored_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("src")).expect("create src");
        let files = write_files(
            dir.path(),
            &[
                (
                    "src/card.vue",
                    "<script setup lang=\"ts\">\nconst a = 1;\n</script>\n",
                ),
                ("src/card.test.ts", "export const value = 1;\n"),
                ("src/card.ts", "export const value = 1;\n"),
            ],
        );
        let mut config = DuplicationConfig::default();
        config.tests.ignore = true;
        let store = SharedParseTokens::new(dir.path(), &config);
        parse_observed(&files, &store);
        assert!(
            store.take(&files[0].path).is_none(),
            "a Vue file has no shared tokens"
        );
        assert!(
            store.take(&files[1].path).is_none(),
            "an ignored test file has no shared tokens"
        );
        assert!(
            store.take(&files[2].path).is_some(),
            "a script file has shared tokens"
        );
    }

    #[test]
    fn shared_parse_compiles_custom_ignores_only_on_first_use() {
        use super::super::detect_duplication_sharing_parse;

        let root = Path::new("/project");
        let config = DuplicationConfig {
            ignore: vec!["**/generated/**".into()],
            ..DuplicationConfig::default()
        };
        let before = IGNORE_BUILDS.get();
        let store = SharedParseTokens::new_compact(root, &config);
        assert_eq!(IGNORE_BUILDS.get(), before);
        assert!(store.ignored(&root.join("generated/a.ts")));
        assert!(!store.ignored(&root.join("src/a.ts")));
        let detect = |config: &DuplicationConfig| {
            detect_duplication_sharing_parse(root, &[], config, None, None, Some(&store));
        };
        detect(&config);
        assert_eq!(IGNORE_BUILDS.get(), before + 1);

        detect(&DuplicationConfig {
            ignore: vec!["**/vendor/**".into()],
            ..config
        });
        assert_eq!(IGNORE_BUILDS.get(), before + 2);
    }

    #[test]
    fn a_store_serves_only_its_own_token_settings() {
        let config = DuplicationConfig::default();
        let store = SharedParseTokens::new(Path::new("/project"), &config);
        assert!(store.serves(&config, false, false));
        assert!(store.serves(&config, true, true));
        assert!(!store.serves(
            &DuplicationConfig {
                cross_language: !config.cross_language,
                ..config.clone()
            },
            false,
            false,
        ));
        assert!(!store.serves(
            &DuplicationConfig {
                ignore_imports: !config.ignore_imports,
                ..config.clone()
            },
            false,
            false,
        ));
        assert!(!store.serves(
            &DuplicationConfig {
                mode: fallow_config::DetectionMode::Loose,
                ..config
            },
            false,
            false,
        ));
    }

    #[test]
    fn focused_store_serves_only_compatible_uncached_exact_runs() {
        let config = DuplicationConfig {
            min_tokens: 15,
            min_lines: 3,
            min_corpus_size_for_shingle_filter: 2,
            ..DuplicationConfig::default()
        };
        let mut focus = FxHashSet::default();
        focus.insert(PathBuf::from("/project/focus.ts"));

        let store = SharedParseTokens::new_focused(Path::new("/project"), &config, &focus);
        assert!(store.serves(&config, false, true));
        assert!(!store.serves(&config, true, true));
        assert!(!store.serves(&config, false, false));
        assert!(!store.serves(
            &DuplicationConfig {
                near: true,
                ..config.clone()
            },
            false,
            true,
        ));
        assert!(!store.serves(
            &DuplicationConfig {
                min_tokens: config.min_tokens + 1,
                ..config
            },
            false,
            true,
        ));
    }

    #[test]
    fn unchanged_partner_contributes_line_coverage_without_a_direct_focus_match() {
        use super::super::{
            AuditDupeDeltaSlot, SharedParseDuplicateInput, detect_duplication,
            detect_duplication_sharing_parse_with_delta,
        };

        let dir = tempfile::tempdir().expect("create temp dir");
        let sum = "export const sum = aa + bb + cc + weight;";
        let entries = [
            ("changed.ts", sum),
            ("copy.ts", sum),
            (
                "left.ts",
                "export const total = aa + bb + cc; const result = Math.max(left, right) * scale;",
            ),
            (
                "right.ts",
                "export const limit = 0; const result = Math.max(left, right) * scale;",
            ),
        ];
        let files = write_files(dir.path(), &entries);
        let focus = FxHashSet::from_iter([files[0].path.clone()]);
        let config = DuplicationConfig {
            mode: fallow_config::DetectionMode::Exact,
            min_tokens: 5,
            min_lines: 1,
            min_corpus_size_for_shingle_filter: 1,
            ..DuplicationConfig::default()
        };
        let mut full = detect_duplication(dir.path(), &files, &config, None, None).report;
        assert_eq!(full.clone_groups.len(), 2);
        crate::changed_files::filter_duplication_by_changed_files(&mut full, &focus, dir.path());
        assert_eq!(full.clone_groups.len(), 1);
        let store = SharedParseTokens::new_focused(dir.path(), &config, &focus);
        parse_observed(&files, &store);
        let slot = AuditDupeDeltaSlot::default();
        for (shared_parse, delta_slot) in [
            (None, None),
            (None, Some(&slot)),
            (Some(&store), Some(&slot)),
        ] {
            let report = detect_duplication_sharing_parse_with_delta(&SharedParseDuplicateInput {
                root: dir.path(),
                files: &files,
                config: &config,
                focus_files: Some(&focus),
                cache_root: None,
                shared_parse,
                delta_slot,
                discovered_symlinks: None,
            })
            .report;
            assert_eq!(report.clone_groups.len(), 1);
            assert_eq!(
                serde_json::to_value(report).expect("focused report"),
                serde_json::to_value(&full).expect("full report")
            );
        }
    }

    #[test]
    fn focused_store_defers_non_focus_files_and_matches_full_detection() {
        let dir = tempfile::tempdir().expect("temp dir");
        let shared_body = "\
export function computeSummary(items: number[], offset: number): number {
  let total = offset;
  for (let i = 0; i < items.length; i += 1) {
    const value = items[i] * 2 + offset;
    if (value > 10) {
      total += value;
    } else {
      total -= value;
    }
  }
  return total;
}
";
        let files = write_files(
            dir.path(),
            &[
                ("focus.ts", shared_body),
                ("match.ts", shared_body),
                ("tiny.ts", "export const x = 1;\n"),
                (
                    "suppressed.ts",
                    &format!("// fallow-ignore-file code-duplication\n{shared_body}"),
                ),
            ],
        );
        let config = DuplicationConfig {
            min_tokens: 15,
            min_lines: 3,
            min_corpus_size_for_shingle_filter: 2,
            ..DuplicationConfig::default()
        };
        let mut focus = FxHashSet::default();
        focus.insert(files[0].path.clone());

        let store = SharedParseTokens::new_focused(dir.path(), &config, &focus);
        parse_observed(&files, &store);
        let check_store = SharedParseTokens::new_focused(dir.path(), &config, &focus);
        parse_observed(&files, &check_store);
        assert!(matches!(
            check_store.take(&files[0].path),
            Some(SharedParseEntry::Full(_))
        ));
        assert!(matches!(
            check_store.take(&files[1].path),
            Some(SharedParseEntry::Deferred { .. })
        ));
        assert!(matches!(
            check_store.take(&files[2].path),
            Some(SharedParseEntry::TooSmall)
        ));
        assert!(matches!(
            check_store.take(&files[3].path),
            Some(SharedParseEntry::Full(_))
        ));

        let delta_slot = super::super::AuditDupeDeltaSlot::default();
        let focused_report = super::super::detect_duplication_sharing_parse_with_delta(
            &super::super::SharedParseDuplicateInput {
                root: dir.path(),
                files: &files,
                config: &config,
                focus_files: Some(&focus),
                cache_root: None,
                shared_parse: Some(&store),
                delta_slot: Some(&delta_slot),
                discovered_symlinks: None,
            },
        );
        let baseline_report =
            super::super::detect_duplication(dir.path(), &files, &config, Some(&focus), None);
        assert_eq!(
            serde_json::to_value(&focused_report.report).expect("focused json"),
            serde_json::to_value(&baseline_report.report).expect("baseline json"),
        );

        let delta_state = delta_slot
            .into_inner()
            .expect("delta lock")
            .expect("captured delta");
        let mut base_sources = FxHashMap::default();
        base_sources.insert(files[0].path.clone(), shared_body.to_string());
        let base_delta =
            delta_state.run_base_delta(dir.path(), &files, &config, Some(&focus), &base_sources);
        assert_eq!(
            serde_json::to_value(&base_delta.report).expect("base delta json"),
            serde_json::to_value(&baseline_report.report).expect("baseline json"),
        );
    }

    #[test]
    fn base_delta_with_near_enabled_hydrates_deferred_partners_before_near_detection() {
        let dir = tempfile::tempdir().expect("temp dir");
        let focus_body = "\
export function computeSummary(items: number[], offset: number): number {
  let total = offset;
  for (let i = 0; i < items.length; i += 1) {
    const value = items[i] * 2 + offset;
    if (value > 10) {
      total += value;
    } else {
      total -= value;
    }
  }
  return total;
}
";
        let near_partner = "\
export function computeSummaryVariant(items: number[], offset: number): number {
  let total = offset;
  for (let i = 0; i < items.length; i += 1) {
    const value = items[i] * 2 + offset;
    if (value > 10) {
      total += value + 1;
    } else {
      total -= value;
    }
  }
  return total;
}
";
        let files = write_files(
            dir.path(),
            &[("focus.ts", focus_body), ("partner.ts", near_partner)],
        );
        let head_config = DuplicationConfig {
            min_tokens: 15,
            min_lines: 3,
            min_corpus_size_for_shingle_filter: 2,
            ..DuplicationConfig::default()
        };
        let mut focus = FxHashSet::default();
        focus.insert(files[0].path.clone());
        let store = SharedParseTokens::new_focused(dir.path(), &head_config, &focus);
        parse_observed(&files, &store);

        let delta_slot = super::super::AuditDupeDeltaSlot::default();
        let _ = super::super::detect_duplication_sharing_parse_with_delta(
            &super::super::SharedParseDuplicateInput {
                root: dir.path(),
                files: &files,
                config: &head_config,
                focus_files: Some(&focus),
                cache_root: None,
                shared_parse: Some(&store),
                delta_slot: Some(&delta_slot),
                discovered_symlinks: None,
            },
        );
        let delta_state = delta_slot
            .into_inner()
            .expect("delta lock")
            .expect("captured delta");

        let near_config = DuplicationConfig {
            near: true,
            ..head_config
        };
        let mut base_sources = FxHashMap::default();
        base_sources.insert(files[0].path.clone(), focus_body.to_string());
        let replay = delta_state.run_base_delta(
            dir.path(),
            &files,
            &near_config,
            Some(&focus),
            &base_sources,
        );
        let baseline =
            super::super::detect_duplication(dir.path(), &files, &near_config, Some(&focus), None);
        assert_eq!(
            serde_json::to_value(&replay.report).expect("replay json"),
            serde_json::to_value(&baseline.report).expect("baseline json"),
        );
    }

    #[test]
    fn stale_marker_check_hydrates_deferred_non_focus_partner() {
        let dir = tempfile::tempdir().expect("temp dir");
        let shared_body = "\
export function computeSummary(items: number[], offset: number): number {
  let total = offset;
  for (let i = 0; i < items.length; i += 1) {
    const value = items[i] * 2 + offset;
    if (value > 10) {
      total += value;
    } else {
      total -= value;
    }
  }
  return total;
}
";
        let files = write_files(
            dir.path(),
            &[
                (
                    "focus.ts",
                    &format!("// fallow-ignore-file code-duplication\n{shared_body}"),
                ),
                ("partner.ts", shared_body),
            ],
        );
        let config = DuplicationConfig {
            min_tokens: 15,
            min_lines: 3,
            min_corpus_size_for_shingle_filter: 2,
            check_stale_markers: true,
            ..DuplicationConfig::default()
        };
        let mut focus = FxHashSet::default();
        focus.insert(files[0].path.clone());
        let store = SharedParseTokens::new_focused(dir.path(), &config, &focus);
        parse_observed(&files, &store);

        let focused_report = super::super::detect_duplication_sharing_parse(
            dir.path(),
            &files,
            &config,
            Some(&focus),
            None,
            Some(&store),
        );
        let baseline_report =
            super::super::detect_duplication(dir.path(), &files, &config, Some(&focus), None);
        assert!(focused_report.report.stale_suppressions.is_empty());
        assert_eq!(
            serde_json::to_value(&focused_report.report).expect("focused json"),
            serde_json::to_value(&baseline_report.report).expect("baseline json"),
        );
    }
}
