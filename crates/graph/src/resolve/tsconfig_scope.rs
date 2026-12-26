//! Match file paths against the `files`, `include` and `exclude` entries of a
//! tsconfig, relative to the directory of that tsconfig.

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use globset::{GlobSet, GlobSetBuilder};
use serde_json::Value;

use fallow_config::{MergedTsconfig, TsconfigFileSet, TsconfigPattern};

use super::fallbacks::normalize_path_lexically;
use super::specifier::{merged_tsconfig_cached, read_tsconfig_json_cached, same_path};
use super::types::{CanonicalizeCache, NearestTsconfig, ResolveContext};
use crate::read_trace::TracedPath;

/// The config of a JavaScript project. A `tsconfig.json` in the same directory
/// has priority, as in the TypeScript language server.
const JSCONFIG: &str = "jsconfig.json";

pub(super) fn local_tsconfig_chain(ctx: &ResolveContext<'_>, from_file: &Path) -> Arc<[PathBuf]> {
    if let Some(chain) = ctx.tsconfig_cache.chain(from_file) {
        return chain;
    }
    let chain: Arc<[PathBuf]> = local_tsconfig_chain_uncached(ctx, from_file).into();
    ctx.tsconfig_cache
        .store_chain(from_file, Arc::clone(&chain));
    chain
}

/// The nearest config on the walk from `from_file` up to the root: a
/// `tsconfig.json`, else a `jsconfig.json` that sets module resolution.
fn nearest_tsconfig_path(ctx: &ResolveContext<'_>, from_file: &Path) -> Option<PathBuf> {
    let dir = from_file.parent()?;
    if let NearestTsconfig::Found(cached) = ctx.tsconfig_cache.get_nearest(dir) {
        return cached;
    }
    let root = ctx.root;
    let mut current = dir;
    let mut walked: Vec<&Path> = Vec::new();
    let found = loop {
        if let NearestTsconfig::Found(cached) = ctx.tsconfig_cache.get_nearest(current) {
            break cached;
        }
        walked.push(current);
        let candidate = current.join("tsconfig.json");
        if candidate.traced_is_file() {
            break Some(candidate);
        }
        let candidate = current.join(JSCONFIG);
        if candidate.traced_is_file() && sets_module_resolution(ctx, &candidate) {
            break Some(candidate);
        }
        if current == root {
            break None;
        }
        let Some(parent) = current.parent() else {
            break None;
        };
        if !parent.starts_with(root) {
            break None;
        }
        current = parent;
    };
    for ancestor in walked {
        ctx.tsconfig_cache.insert_nearest(ancestor, found.clone());
    }
    found
}

/// True when a config, after its `extends` chain, sets an option that changes
/// import targets. Many projects have a `jsconfig.json` only for the editor.
/// Such a file must not hide the `paths` of a tsconfig above it.
fn sets_module_resolution(ctx: &ResolveContext<'_>, config: &Path) -> bool {
    merged_tsconfig_cached(ctx, config).is_some_and(|merged| {
        ["paths", "baseUrl", "rootDirs"]
            .iter()
            .any(|option| merged.compiler_option(option).is_some())
    })
}

/// The config that decides `paths`, `baseUrl` and `rootDirs` for one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ConfigOwner {
    /// The root has no config on the walk from the file. The tsconfig
    /// discovery of `oxc_resolver` looks above the root.
    Discovered,
    /// This `tsconfig.json`, or a config that it references, contains the
    /// file.
    Tsconfig(Arc<Path>),
    /// The root has a config on the walk from the file, and none contains the
    /// file. The discovery would continue above the root.
    Unowned,
    /// This `jsconfig.json`, or a config that it references, contains the
    /// file.
    Jsconfig(Arc<Path>),
}

/// Find the owner of `from_file` on the walk from the file up to the root.
///
/// A config contains the file through its `files`, `include` and `exclude`,
/// or through a direct reference that contains the file. This is the test
/// that the tsconfig discovery of `oxc_resolver` applies to each directory.
/// The caller caches the decision for each file.
pub(super) fn config_owner(ctx: &ResolveContext<'_>, from_file: &Path) -> ConfigOwner {
    if !from_file.starts_with(ctx.root) {
        return ConfigOwner::Discovered;
    }
    let mut probe = from_file.to_path_buf();
    let mut owner = ConfigOwner::Discovered;
    while let Some(config) = nearest_tsconfig_path(ctx, &probe) {
        if let Some(applies) = applying_config(ctx, &config, from_file) {
            return if config.ends_with(JSCONFIG) {
                ConfigOwner::Jsconfig(applies.into())
            } else {
                ConfigOwner::Tsconfig(applies.into())
            };
        }
        owner = ConfigOwner::Unowned;
        let Some(dir) = config.parent() else {
            break;
        };
        if dir == ctx.root {
            break;
        }
        // `nearest_tsconfig_path` starts at the parent of its argument, so
        // the next lookup starts above this directory.
        probe = dir.to_path_buf();
    }
    owner
}

/// True for a `jsconfig.json` that sets no import targets, or that does not
/// load. [`config_owner`] skips such a file.
pub(super) fn is_editor_only_jsconfig(ctx: &ResolveContext<'_>, config: &Path) -> bool {
    config.ends_with(JSCONFIG) && !sets_module_resolution(ctx, config)
}

/// The nearest config above `from_file` that contains it, also above the root.
/// The walk skips an editor-only `jsconfig.json`.
pub(super) fn owner_above_root(ctx: &ResolveContext<'_>, from_file: &Path) -> Option<PathBuf> {
    fallow_io::audit_snapshot::lookup_parents(from_file).find_map(|dir| {
        let tsconfig = dir.join("tsconfig.json");
        let config = if tsconfig.traced_is_file() {
            tsconfig
        } else {
            let jsconfig = dir.join(JSCONFIG);
            if !jsconfig.traced_is_file() || is_editor_only_jsconfig(ctx, &jsconfig) {
                return None;
            }
            jsconfig
        };
        applying_config(ctx, &config, from_file)
    })
}

/// `config` when it contains `from_file`, else its first direct reference
/// that contains the file.
fn applying_config(ctx: &ResolveContext<'_>, config: &Path, from_file: &Path) -> Option<PathBuf> {
    if tsconfig_applies_to_file(ctx, config, from_file) {
        return Some(config.to_path_buf());
    }
    tsconfig_references(ctx, config)
        .iter()
        .find(|reference| tsconfig_applies_to_file(ctx, reference, from_file))
        .cloned()
}

/// The tsconfig files whose `paths`, `baseUrl` and `rootDirs` count for
/// `from_file`, in lookup order.
///
/// A config counts only when it contains the file, as in TypeScript. The
/// nearest config comes first when it contains the file. A solution-style
/// nearest config (`files: []`) does not contain it, so the referenced
/// configs that contain the file come first, and the nearest config is left
/// out. The `paths` that it inherits through `extends` then do not hide the
/// `paths` of the config that owns the file. When no config of the chain
/// contains the file, the nearest config is the fallback.
fn local_tsconfig_chain_uncached(ctx: &ResolveContext<'_>, from_file: &Path) -> Vec<PathBuf> {
    let Some(first) = nearest_tsconfig_path(ctx, from_file) else {
        return Vec::new();
    };
    let mut chain = Vec::new();
    let mut seen = rustc_hash::FxHashSet::default();
    collect_local_tsconfig_chain(ctx, from_file, &first, &mut chain, &mut seen);
    let Some((nearest, references)) = chain.split_first() else {
        return chain;
    };
    if references.is_empty() || tsconfig_applies_to_file(ctx, nearest, from_file) {
        return chain;
    }
    references.to_vec()
}

/// Maximum depth of tsconfig `references` chains walked by
/// `collect_local_tsconfig_chain`.
const MAX_LOCAL_TSCONFIG_CHAIN_DEPTH: usize = 16;

/// Deduplication key for a tsconfig path: canonical parent directory joined
/// with the file name, falling back to lexical normalization.
///
/// Keying on the canonical parent directory collapses directory-symlink cycles
/// while keeping distinct package directories that share one symlinked config.
fn canonical_parent_config_key(ctx: &ResolveContext<'_>, path: &Path) -> PathBuf {
    if let (Some(parent), Some(file_name)) = (path.parent(), path.file_name())
        && let Some(canonical_parent) = ctx.canonicalize_cache.get(parent)
    {
        return canonical_parent.join(file_name);
    }
    normalize_path_lexically(path)
}

pub(super) fn collect_local_tsconfig_chain(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    tsconfig_path: &Path,
    chain: &mut Vec<PathBuf>,
    seen: &mut rustc_hash::FxHashSet<PathBuf>,
) {
    collect_local_tsconfig_chain_inner(ctx, from_file, tsconfig_path, chain, seen, 0);
}

fn collect_local_tsconfig_chain_inner(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    tsconfig_path: &Path,
    chain: &mut Vec<PathBuf>,
    seen: &mut rustc_hash::FxHashSet<PathBuf>,
    depth: usize,
) {
    if depth > MAX_LOCAL_TSCONFIG_CHAIN_DEPTH
        || !seen.insert(canonical_parent_config_key(ctx, tsconfig_path))
    {
        return;
    }
    let Some(json) = read_tsconfig_json_cached(ctx, tsconfig_path) else {
        return;
    };
    chain.push(tsconfig_path.to_path_buf());

    let references = tsconfig_references_of(ctx, tsconfig_path, &json);
    for reference in references.iter() {
        if tsconfig_applies_to_file(ctx, reference, from_file) {
            collect_local_tsconfig_chain_inner(ctx, from_file, reference, chain, seen, depth + 1);
        }
    }
}

/// The `references` of a tsconfig that point to an existing file.
fn tsconfig_references(ctx: &ResolveContext<'_>, tsconfig_path: &Path) -> Arc<[PathBuf]> {
    match read_tsconfig_json_cached(ctx, tsconfig_path) {
        Some(json) => tsconfig_references_of(ctx, tsconfig_path, &json),
        None => Arc::from([]),
    }
}

fn tsconfig_references_of(
    ctx: &ResolveContext<'_>,
    tsconfig_path: &Path,
    json: &Value,
) -> Arc<[PathBuf]> {
    ctx.tsconfig_cache.references(tsconfig_path, || {
        let tsconfig_dir = tsconfig_path.parent().unwrap_or(ctx.root);
        referenced_tsconfig_paths(tsconfig_dir, json)
            .into_iter()
            .filter(|reference| reference.traced_is_file())
            .collect()
    })
}

fn referenced_tsconfig_paths(base_dir: &Path, json: &Value) -> Vec<PathBuf> {
    json.get("references")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|reference| reference.get("path").and_then(Value::as_str))
        .map(|path| resolve_tsconfig_reference_path(base_dir, path))
        .collect()
}

pub(super) fn resolve_tsconfig_reference_path(base_dir: &Path, reference: &str) -> PathBuf {
    let path = base_dir.join(reference);
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext == "json" || ext == "jsonc")
    {
        return path;
    }
    if path.traced_is_dir() {
        return path.join("tsconfig.json");
    }
    let mut with_json = OsString::from(path.as_os_str());
    with_json.push(".json");
    let with_json = PathBuf::from(with_json);
    if with_json.traced_is_file() {
        with_json
    } else {
        path.join("tsconfig.json")
    }
}

#[cfg(test)]
pub(super) fn glob_values_match(base_dir: &Path, values: &[Value], path: &Path) -> bool {
    let patterns: Vec<TsconfigPattern> = values
        .iter()
        .filter_map(Value::as_str)
        .map(|value| TsconfigPattern {
            base: base_dir.to_path_buf(),
            pattern: value.to_owned(),
        })
        .collect();
    compile_patterns_with_prefix(&patterns).is_some_and(|(_, set)| set.is_match(path))
}

/// Compiled `files`, `include`, and `exclude` rules of one merged tsconfig.
///
/// Import resolution tests each referenced tsconfig against every source file
/// that walks its chain. This type compiles the `include` patterns once and
/// compiles the `exclude` patterns on the first match, using direct segment
/// matching instead of `globset` regex DFAs.
pub(super) struct CompiledTsconfigScope {
    files: Vec<PathBuf>,
    include: IncludeScope,
    exclude_patterns: Option<Vec<TsconfigPattern>>,
    exclude_set: OnceLock<Option<CompiledPatternSet>>,
}

enum IncludeScope {
    /// Compiled `include` patterns with an optional shared literal prefix.
    Patterns {
        common_prefix: Option<PathBuf>,
        set: CompiledPatternSet,
    },
    /// No `files` and no `include`: every file under the tsconfig directory.
    DefaultDir(PathBuf),
    /// Empty or invalid `include`, or `files` without `include`.
    Never,
}

/// Lightweight matcher for tsconfig `include` and `exclude` patterns.
///
/// Common ASCII patterns with literal segments, single-segment `*` wildcards,
/// and `**` directory wildcards match directly without allocating regex NFAs
/// or per-thread lazy DFA caches. Any pattern outside that proven subset
/// (`?`, `[`, `]`, `{`, `}`, `\`, non-ASCII, empty/trailing segments, or
/// embedded `**`) falls back to `globset::GlobSet` so matching stays identical
/// to the `globset` path.
struct CompiledPatternSet {
    direct: Vec<CompiledTsconfigPattern>,
    fallback: Option<GlobSet>,
}

struct CompiledTsconfigPattern {
    /// Normalized literal directory/file prefix bytes (no trailing `/` unless
    /// it is the root `"/"`).
    prefix: Vec<u8>,
    tail: PatternTail,
}

enum PatternTail {
    /// Exact match against `prefix`.
    Exact,
    /// Matches any non-empty descendant path under `prefix/` (`**/*` or `**`).
    AnyUnder,
    /// Segment-by-segment wildcard match on the path relative to `prefix/`.
    Segments(Vec<PatternSegment>),
}

enum PatternSegment {
    /// Matches zero or more path segments (`**` before another segment).
    GlobStar,
    /// Matches one or more path segments (trailing `**` after another segment).
    GlobStarTail,
    /// Exact ASCII segment equality.
    Literal(Vec<u8>),
    /// Single-segment ASCII wildcard containing `*` (never `**`, `?`, `[`, `{`, `\`).
    Wildcard(Vec<u8>),
}

/// `literal` is path text from [`slash_separated`].
fn is_direct_eligible(literal: &str, rest: &str) -> bool {
    if !literal.is_ascii() || literal.contains('\\') {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    if !rest.is_ascii()
        || rest.starts_with('/')
        || rest.ends_with('/')
        || rest.contains("//")
        || rest.contains(['?', '[', ']', '{', '}', '\\'])
    {
        return false;
    }
    let mut prev_globstar = false;
    for seg in rest.split('/') {
        if seg == "**" {
            if prev_globstar {
                return false;
            }
            prev_globstar = true;
        } else {
            if seg.contains("**") {
                return false;
            }
            prev_globstar = false;
        }
    }
    true
}

/// Path text with `/` between the segments. The direct matcher compares both
/// the literal prefix and the candidate in this form. On Unix a `\` is part of
/// a file name and stays.
fn slash_separated(text: Cow<'_, str>) -> Cow<'_, str> {
    if std::path::MAIN_SEPARATOR == '\\' && text.contains('\\') {
        Cow::Owned(text.replace('\\', "/"))
    } else {
        text
    }
}

fn candidate_bytes(path: &Path) -> Cow<'_, [u8]> {
    if std::path::MAIN_SEPARATOR == '\\' {
        match slash_separated(path.to_string_lossy()) {
            Cow::Borrowed(text) => Cow::Borrowed(text.as_bytes()),
            Cow::Owned(text) => Cow::Owned(text.into_bytes()),
        }
    } else {
        Cow::Borrowed(path.as_os_str().as_encoded_bytes())
    }
}

impl CompiledPatternSet {
    fn is_match<P: AsRef<Path>>(&self, path: P) -> bool {
        let path = path.as_ref();
        if !self.direct.is_empty() {
            let candidate = candidate_bytes(path);
            if self
                .direct
                .iter()
                .any(|pattern| pattern.is_match(&candidate))
            {
                return true;
            }
        }
        self.fallback.as_ref().is_some_and(|set| set.is_match(path))
    }
}

impl CompiledTsconfigPattern {
    /// `literal` is path text from [`slash_separated`].
    fn from_entry(literal: &str, rest: &str) -> Self {
        let mut prefix = literal.as_bytes().to_vec();
        while prefix.len() > 1 && prefix.last() == Some(&b'/') {
            prefix.pop();
        }
        let tail = if rest.is_empty() {
            PatternTail::Exact
        } else if rest == "**/*" || rest == "**" {
            PatternTail::AnyUnder
        } else {
            let raw_segs: Vec<&str> = rest.split('/').collect();
            let last_idx = raw_segs.len().saturating_sub(1);
            let segments = raw_segs
                .into_iter()
                .enumerate()
                .map(|(i, seg)| {
                    if seg == "**" {
                        if i == last_idx {
                            PatternSegment::GlobStarTail
                        } else {
                            PatternSegment::GlobStar
                        }
                    } else if seg.contains('*') {
                        PatternSegment::Wildcard(seg.as_bytes().to_vec())
                    } else {
                        PatternSegment::Literal(seg.as_bytes().to_vec())
                    }
                })
                .collect();
            PatternTail::Segments(segments)
        };
        Self { prefix, tail }
    }

    fn is_match(&self, candidate: &[u8]) -> bool {
        match &self.tail {
            PatternTail::Exact => candidate == self.prefix.as_slice(),
            PatternTail::AnyUnder => self
                .strip_prefix_dir(candidate)
                .is_some_and(|rem| !rem.is_empty()),
            PatternTail::Segments(segments) => {
                let Some(remainder) = self.strip_prefix_dir(candidate) else {
                    return false;
                };
                match_segments(segments, remainder)
            }
        }
    }

    fn strip_prefix_dir<'a>(&self, candidate: &'a [u8]) -> Option<&'a [u8]> {
        if self.prefix.as_slice() == b"/" {
            candidate.strip_prefix(b"/")
        } else {
            candidate
                .strip_prefix(self.prefix.as_slice())?
                .strip_prefix(b"/")
        }
    }
}

fn match_segments(pattern: &[PatternSegment], remainder: &[u8]) -> bool {
    let mut pi = 0usize;
    let mut si = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_si = 0usize;
    let segs: Vec<&[u8]> = remainder.split(|&b| b == b'/').collect();

    while si < segs.len() {
        if pi < pattern.len() {
            match &pattern[pi] {
                PatternSegment::GlobStar => {
                    star_pi = Some(pi);
                    star_si = si;
                    pi += 1;
                    continue;
                }
                PatternSegment::GlobStarTail => {
                    // Trailing `**` must consume at least one remaining segment.
                    return true;
                }
                PatternSegment::Literal(lit) if segs[si] == lit.as_slice() => {
                    pi += 1;
                    si += 1;
                    continue;
                }
                PatternSegment::Wildcard(pat) if match_wildcard_bytes(pat, segs[si]) => {
                    pi += 1;
                    si += 1;
                    continue;
                }
                _ => {}
            }
        }
        if let Some(sp) = star_pi {
            star_si += 1;
            si = star_si;
            pi = sp + 1;
        } else {
            return false;
        }
    }

    while pi < pattern.len() && matches!(pattern[pi], PatternSegment::GlobStar) {
        pi += 1;
    }
    pi == pattern.len()
}

/// Match a single path segment against an ASCII pattern with `*` (0+ bytes).
/// Tests `*` before literal equality so a literal `*` in a file name still
/// establishes a wildcard backtrack point.
fn match_wildcard_bytes(p: &[u8], t: &[u8]) -> bool {
    let mut pi = 0usize;
    let mut ti = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            star_ti += 1;
            ti = star_ti;
            pi = sp + 1;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

impl CompiledTsconfigScope {
    fn from_merged(merged: &MergedTsconfig, tsconfig_dir: PathBuf) -> Self {
        let files_entry = merged.file_set(TsconfigFileSet::Files);
        let files = files_entry.as_ref().map_or_else(Vec::new, |entry| {
            let base_dir = normalize_path_lexically(entry.origin());
            entry
                .strings()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|file| merged.resolve_path(file, &base_dir))
                .collect()
        });

        let include = match merged.file_set_patterns(TsconfigFileSet::Include) {
            Some(patterns) => compile_patterns_with_prefix(&patterns)
                .map_or(IncludeScope::Never, |(common_prefix, set)| {
                    IncludeScope::Patterns { common_prefix, set }
                }),
            None if files_entry.is_none() => IncludeScope::DefaultDir(tsconfig_dir),
            None => IncludeScope::Never,
        };

        let exclude_patterns = merged.file_set_patterns(TsconfigFileSet::Exclude);

        Self {
            files,
            include,
            exclude_patterns,
            exclude_set: OnceLock::new(),
        }
    }

    fn matches(&self, from_file: &Path, cache: &CanonicalizeCache) -> bool {
        // `files` and `include` add up, as in TypeScript. An `exclude` does not
        // remove a listed file.
        if self
            .files
            .iter()
            .any(|file| same_path(cache, file, from_file))
        {
            return true;
        }

        let include_matches = match &self.include {
            IncludeScope::Never => false,
            IncludeScope::DefaultDir(dir) => from_file.starts_with(dir),
            IncludeScope::Patterns { common_prefix, set } => {
                common_prefix
                    .as_ref()
                    .is_none_or(|prefix| from_file.starts_with(prefix))
                    && set.is_match(from_file)
            }
        };
        if !include_matches {
            return false;
        }

        !self.exclude_matches(from_file)
    }

    fn exclude_matches(&self, from_file: &Path) -> bool {
        let Some(patterns) = self.exclude_patterns.as_deref() else {
            return false;
        };
        let compiled = self
            .exclude_set
            .get_or_init(|| compile_patterns_with_prefix(patterns).map(|(_, set)| set));
        compiled.as_ref().is_some_and(|set| set.is_match(from_file))
    }
}

fn build_fallback_glob_str(literal: &Path, rest: &str) -> String {
    let mut glob = globset::escape(&literal.to_string_lossy().replace('\\', "/"));
    if !rest.is_empty() && !glob.ends_with('/') {
        glob.push('/');
    }
    for symbol in rest.chars() {
        if matches!(symbol, '[' | ']' | '{' | '}') {
            glob.extend(['[', symbol, ']']);
        } else {
            glob.push(symbol);
        }
    }
    glob
}

fn compile_patterns_with_prefix(
    patterns: &[TsconfigPattern],
) -> Option<(Option<PathBuf>, CompiledPatternSet)> {
    let mut direct = Vec::new();
    let mut fallback_builder = GlobSetBuilder::new();
    let mut has_fallback = false;
    let mut common_prefix: Option<PathBuf> = None;
    let mut prefix_valid = true;

    for pattern in patterns {
        let base_dir = normalize_path_lexically(&pattern.base);
        let (literal, rest) = tsconfig_entry_parts(&base_dir, &pattern.pattern);
        let direct_literal = literal
            .to_str()
            .map(|text| slash_separated(Cow::Borrowed(text)))
            .filter(|text| is_direct_eligible(text, rest));
        if let Some(text) = direct_literal {
            direct.push(CompiledTsconfigPattern::from_entry(&text, rest));
        } else {
            let glob_str = build_fallback_glob_str(&literal, rest);
            let Ok(glob) = fallow_config::compile_path_glob(&glob_str) else {
                continue;
            };
            fallback_builder.add(glob);
            has_fallback = true;
        }

        if prefix_valid {
            if rest.contains("..") {
                prefix_valid = false;
                common_prefix = None;
            } else {
                common_prefix = match common_prefix {
                    None => Some(literal),
                    Some(existing) => common_path_prefix(&existing, &literal),
                };
                if common_prefix.is_none() {
                    prefix_valid = false;
                }
            }
        }
    }

    if direct.is_empty() && !has_fallback {
        return None;
    }
    let fallback = if has_fallback {
        Some(fallback_builder.build().ok()?)
    } else {
        None
    };
    Some((common_prefix, CompiledPatternSet { direct, fallback }))
}

fn common_path_prefix(a: &Path, b: &Path) -> Option<PathBuf> {
    let mut prefix = PathBuf::new();
    let mut matched = false;
    for (left, right) in a.components().zip(b.components()) {
        if left == right {
            prefix.push(left.as_os_str());
            matched = true;
        } else {
            break;
        }
    }
    matched.then_some(prefix)
}

/// Split one `include` or `exclude` entry into its normalized literal prefix
/// and its wildcard tail. tsc reads only `*` and `?` as wildcards, so the
/// tsconfig directory, the entry segments before the first wildcard and any
/// bracket or brace are literal path text. A directory such as `app/[id]` then
/// matches only itself. tsc keeps `*` and `?` inside one path segment, and only
/// `**/` crosses directories.
fn tsconfig_entry_parts<'a>(base_dir: &Path, value: &'a str) -> (PathBuf, &'a str) {
    let glob_start = value
        .find(['*', '?'])
        .map(|wildcard| value[..wildcard].rfind('/').map_or(0, |slash| slash + 1));
    let (literal, rest) = value.split_at(glob_start.unwrap_or(value.len()));
    let literal = resolve_tsconfig_relative_path(base_dir, literal);
    let rest = if glob_start.is_none() && literal.traced_is_dir() {
        "**/*"
    } else {
        rest
    };
    (literal, rest)
}

/// Join a tsconfig `files`, `include` or `exclude` entry to its directory
/// without `./` and `..`, as the globs match path text (issue #3946).
fn resolve_tsconfig_relative_path(base_dir: &Path, path: &str) -> PathBuf {
    normalize_path_lexically(&base_dir.join(path))
}

/// True when the tsconfig at `tsconfig_path`, after its `extends` chain,
/// contains `from_file` through `files`, `include` and `exclude`.
pub(super) fn tsconfig_applies_to_file(
    ctx: &ResolveContext<'_>,
    tsconfig_path: &Path,
    from_file: &Path,
) -> bool {
    let normalized = normalize_path_lexically(tsconfig_path);
    let Some(scope) = ctx.tsconfig_cache.scope(&normalized, || {
        let merged = merged_tsconfig_cached(ctx, tsconfig_path)?;
        // `references` paths are joined verbatim, so a folder can carry `./`
        // and `..` segments that a normalized file path never has.
        let tsconfig_dir = normalize_path_lexically(tsconfig_path.parent().unwrap_or(ctx.root));
        Some(Arc::new(CompiledTsconfigScope::from_merged(
            &merged,
            tsconfig_dir,
        )))
    }) else {
        return false;
    };
    scope.matches(from_file, ctx.canonicalize_cache)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_path_prefix_finds_shared_ancestor() {
        let a = Path::new("/repo/packages/editor/src");
        let b = Path::new("/repo/packages/tldraw/src");
        assert_eq!(
            common_path_prefix(a, b),
            Some(PathBuf::from("/repo/packages"))
        );
    }

    #[test]
    fn common_path_prefix_returns_none_for_disjoint_relative_paths() {
        let a = Path::new("packages/editor");
        let b = Path::new("apps/web");
        assert_eq!(common_path_prefix(a, b), None);
    }

    #[test]
    fn compile_patterns_with_prefix_handles_multiple_bases_and_parent_globs() {
        let patterns = vec![
            TsconfigPattern {
                base: PathBuf::from("/repo/packages/app"),
                pattern: "src/**/*.ts".to_owned(),
            },
            TsconfigPattern {
                base: PathBuf::from("/repo/packages/app"),
                pattern: "../shared/**/*.ts".to_owned(),
            },
        ];
        let (prefix, set) =
            compile_patterns_with_prefix(&patterns).expect("patterns should compile");
        assert_eq!(prefix, Some(PathBuf::from("/repo/packages")));
        assert!(set.is_match("/repo/packages/app/src/index.ts"));
        assert!(set.is_match("/repo/packages/shared/util.ts"));
        assert!(!set.is_match("/repo/other/file.ts"));
    }

    #[test]
    fn compile_patterns_with_prefix_drops_prefix_when_wildcard_tail_has_parent_segment() {
        let patterns = vec![TsconfigPattern {
            base: PathBuf::from("/repo/packages/app"),
            pattern: "*/../shared/*.ts".to_owned(),
        }];
        let (prefix, _set) =
            compile_patterns_with_prefix(&patterns).expect("pattern should compile");
        assert_eq!(prefix, None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn compiled_scope_matches_files_even_when_excluded_and_caches_exclude_set() {
        let include = vec![TsconfigPattern {
            base: PathBuf::from("/repo/pkg"),
            pattern: "src/**/*.ts".to_owned(),
        }];
        let exclude = vec![TsconfigPattern {
            base: PathBuf::from("/repo/pkg"),
            pattern: "src/generated/**/*.ts".to_owned(),
        }];
        let (common_prefix, set) =
            compile_patterns_with_prefix(&include).expect("include should compile");
        let scope = CompiledTsconfigScope {
            files: vec![PathBuf::from("/repo/pkg/src/generated/keep.ts")],
            include: IncludeScope::Patterns { common_prefix, set },
            exclude_patterns: Some(exclude),
            exclude_set: OnceLock::new(),
        };

        let cache = CanonicalizeCache::default();
        assert!(scope.exclude_set.get().is_none());
        assert!(!scope.matches(Path::new("/repo/other/file.ts"), &cache));
        assert!(
            scope.exclude_set.get().is_none(),
            "exclude stays uncompiled until include matches"
        );
        assert!(scope.matches(Path::new("/repo/pkg/src/generated/keep.ts"), &cache));
        assert!(
            scope.exclude_set.get().is_none(),
            "explicit files bypass exclude"
        );
        assert!(scope.matches(Path::new("/repo/pkg/src/index.ts"), &cache));
        assert!(scope.exclude_set.get().is_some());
        assert!(!scope.matches(Path::new("/repo/pkg/src/generated/skip.ts"), &cache));
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn listed_symlink_follows_its_target_in_each_analysis() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.ts");
        let alias = dir.path().join("alias.ts");
        let scope = CompiledTsconfigScope {
            files: vec![alias.clone()],
            include: IncludeScope::Never,
            exclude_patterns: None,
            exclude_set: OnceLock::new(),
        };
        assert!(!scope.matches(&source, &CanonicalizeCache::default()));

        std::fs::write(&source, "").unwrap();
        std::os::unix::fs::symlink(&source, &alias).unwrap();
        let cache = CanonicalizeCache::default();
        assert!(scope.matches(&source, &cache));
        assert!(scope.matches(&source, &cache));
        assert_eq!(cache.distinct_paths(), 2);
    }

    fn reference_globset_compile(
        patterns: &[TsconfigPattern],
    ) -> Option<(Option<PathBuf>, GlobSet)> {
        let mut builder = GlobSetBuilder::new();
        let mut has_patterns = false;
        let mut common_prefix: Option<PathBuf> = None;
        let mut prefix_valid = true;
        for pattern in patterns {
            let base_dir = normalize_path_lexically(&pattern.base);
            let (literal, rest) = tsconfig_entry_parts(&base_dir, &pattern.pattern);
            let glob_str = build_fallback_glob_str(&literal, rest);
            let Ok(glob) = fallow_config::compile_path_glob(&glob_str) else {
                continue;
            };
            builder.add(glob);
            has_patterns = true;
            if prefix_valid {
                if rest.contains("..") {
                    prefix_valid = false;
                    common_prefix = None;
                } else {
                    common_prefix = match common_prefix {
                        None => Some(literal),
                        Some(existing) => common_path_prefix(&existing, &literal),
                    };
                    if common_prefix.is_none() {
                        prefix_valid = false;
                    }
                }
            }
        }
        if !has_patterns {
            return None;
        }
        let set = builder.build().ok()?;
        Some((common_prefix, set))
    }

    #[test]
    fn trailing_globstar_after_wildcard_requires_at_least_one_segment() {
        let base = Path::new("/repo");
        let patterns = vec![TsconfigPattern {
            base: base.to_path_buf(),
            pattern: "src/test*/**".to_owned(),
        }];
        let (_, set) = compile_patterns_with_prefix(&patterns).expect("pattern should compile");
        assert!(set.fallback.is_none(), "ASCII pattern stays on direct path");
        assert!(!set.is_match("/repo/src/testStyles.scss"));
        assert!(!set.is_match("/repo/src/testUtils.ts"));
        assert!(set.is_match("/repo/src/test/a.ts"));
        assert!(set.is_match("/repo/src/tests/nested/b.ts"));
    }

    // Each pattern has a wildcard. An entry without one reads the file system,
    // and the UNC base would then contact a server.
    #[test]
    #[cfg(windows)]
    fn windows_drive_verbatim_and_unc_bases_stay_on_the_direct_path() {
        for base in [r"C:\", r"C:\repo", r"\\?\C:\repo", r"\\server\share\repo"] {
            let base = Path::new(base);
            for (pattern, inside, outside) in [
                ("src/**/*.ts", r"src\nested\a.ts", r"lib\a.ts"),
                ("src/*.ts", r"src\a.ts", r"src\nested\a.ts"),
                ("**/*", r"src\a.ts", r"..\other\a.ts"),
            ] {
                let patterns = vec![TsconfigPattern {
                    base: base.to_path_buf(),
                    pattern: pattern.to_owned(),
                }];
                let (_, old) = reference_globset_compile(&patterns).expect("reference compiles");
                let (_, new) = compile_patterns_with_prefix(&patterns).expect("new compiles");
                assert!(new.fallback.is_none(), "base={base:?} pat={pattern}");
                let inside = base.join(inside);
                assert!(new.is_match(&inside), "pat={pattern} path={inside:?}");
                assert!(old.is_match(&inside), "pat={pattern} path={inside:?}");
                let outside = normalize_path_lexically(&base.join(outside));
                assert_eq!(
                    old.is_match(&outside),
                    new.is_match(&outside),
                    "pat={pattern} path={outside:?}"
                );
            }
        }
    }

    #[test]
    fn literal_star_in_file_name_still_matches_wildcard() {
        let base = Path::new("/repo");
        for (pat, path) in [("*b", "/repo/*xb"), ("**/*?*", "/repo/*")] {
            let patterns = vec![TsconfigPattern {
                base: base.to_path_buf(),
                pattern: pat.to_owned(),
            }];
            let (_, old) = reference_globset_compile(&patterns).expect("reference compiles");
            let (_, new) = compile_patterns_with_prefix(&patterns).expect("new compiles");
            assert_eq!(
                old.is_match(path),
                new.is_match(path),
                "pat={pat} path={path}"
            );
            assert!(new.is_match(path), "pat={pat} path={path}");
        }
    }

    #[test]
    fn question_mark_on_multibyte_char_matches_globset_parity() {
        let base = Path::new("/repo");
        for (pat, path) in [("?", "/repo/é"), ("??", "/repo/é")] {
            let patterns = vec![TsconfigPattern {
                base: base.to_path_buf(),
                pattern: pat.to_owned(),
            }];
            let (_, old) = reference_globset_compile(&patterns).expect("reference compiles");
            let (_, new) = compile_patterns_with_prefix(&patterns).expect("new compiles");
            assert_eq!(
                old.is_match(path),
                new.is_match(path),
                "pat={pat} path={path}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn unix_backslashes_match_globset_parity() {
        let base = Path::new("/repo");
        let cases = [
            ("*", "/repo/a\\b.ts"),
            ("a", "/repo/a\\b.ts/c.ts"),
            ("src/*/\\", "/repo/src/x/y.ts"),
            ("\\/*", "/repo/x.ts"),
        ];
        for (pat, path) in cases {
            let patterns = vec![TsconfigPattern {
                base: base.to_path_buf(),
                pattern: pat.to_owned(),
            }];
            let old = reference_globset_compile(&patterns);
            let new = compile_patterns_with_prefix(&patterns);
            assert_eq!(old.is_some(), new.is_some(), "pat={pat}");
            if let (Some((op, os)), Some((np, ns))) = (&old, &new) {
                assert_eq!(op, np, "prefix pat={pat}");
                assert_eq!(
                    os.is_match(path),
                    ns.is_match(path),
                    "pat={pat} path={path}"
                );
            }
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn compiled_pattern_set_matches_globset_differentially() {
        struct Rng(u64);
        impl Rng {
            fn next(&mut self) -> u64 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                self.0
            }
            fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
                items[(self.next() % items.len() as u64) as usize]
            }
        }

        const PAT_SEGS: &[&str] = &[
            "a", "b", "src", "*", "?", "**", "*.ts", "a*", "?.ts", "[ab]", "[!a]", "{a,b}", "\\*",
            "\\", ".", "..", "", ".hidden", "é", "?b", "a**", "**.ts", "*?*", "A", "*.TS", "a\\b",
            "é?", "??", "*.d.ts", "[a-z]", "!a", "a,b", "**a", "x.ts", "ab", "a?",
        ];
        const PATH_SEGS: &[&str] = &[
            "a", "b", "src", "x.ts", "a.ts", "é.ts", "ab", "[ab]", "{a,b}", ".hidden", "a\\b.ts",
            "*", "?", "aé", "A", "X.TS", "b.d.ts", "é", "!a", "a,b", "aa", "éé", "😀", "😀.ts",
        ];

        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(tmp.path().join("src/a")).expect("mkdir src/a");
        std::fs::create_dir_all(tmp.path().join("a")).expect("mkdir a");
        let bases = [
            PathBuf::from("/r6924/base"),
            tmp.path().to_path_buf(),
            PathBuf::from("/"),
        ];
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for round in 0..5_000 {
            let base = &bases[round % bases.len()];
            let npats = 1 + (rng.next() % 2) as usize;
            let mut pats = Vec::with_capacity(npats);
            for _ in 0..npats {
                let nseg = 1 + (rng.next() % 3) as usize;
                let mut segs: Vec<&str> = std::iter::repeat_with(|| rng.pick(PAT_SEGS))
                    .take(nseg)
                    .collect();
                match rng.next() % 6 {
                    0 => segs.insert(0, "."),
                    1 => segs.insert(0, ".."),
                    _ => {}
                }
                let mut p = segs.join("/");
                if rng.next().is_multiple_of(8) {
                    p.push('/');
                }
                pats.push(TsconfigPattern {
                    base: base.clone(),
                    pattern: p,
                });
            }
            let old = reference_globset_compile(&pats);
            let new = compile_patterns_with_prefix(&pats);
            assert_eq!(old.is_some(), new.is_some(), "round {round} pats={pats:?}");
            if let (Some((op, _)), Some((np, _))) = (&old, &new) {
                assert_eq!(op, np, "round {round} prefix pats={pats:?}");
            }
            let mut paths = Vec::with_capacity(14);
            for _ in 0..12 {
                let nseg = 1 + (rng.next() % 4) as usize;
                let rel: Vec<&str> = std::iter::repeat_with(|| rng.pick(PATH_SEGS))
                    .take(nseg)
                    .collect();
                let root = match rng.next() % 5 {
                    0 => base
                        .parent()
                        .map_or_else(|| base.clone(), Path::to_path_buf),
                    1 => PathBuf::from("/other"),
                    _ => base.clone(),
                };
                paths.push(root.join(rel.join("/")));
            }
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                paths.push(base.join(std::ffi::OsStr::from_bytes(b"\xff.ts")));
                paths.push(
                    base.join("src")
                        .join(std::ffi::OsStr::from_bytes(b"a\xffb.ts")),
                );
            }
            for path in &paths {
                let o = old.as_ref().is_some_and(|(_, s)| s.is_match(path));
                let n = new.as_ref().is_some_and(|(_, s)| s.is_match(path));
                assert_eq!(
                    o, n,
                    "round {round} pats={pats:?} path={path:?}: old={o} new={n}"
                );
            }
        }
    }
}
