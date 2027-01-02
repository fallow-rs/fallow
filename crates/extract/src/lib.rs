//! Parsing and extraction engine for fallow.
//!
//! This crate handles all file parsing: JS/TS via Oxc, Vue/Svelte SFC extraction,
//! Astro frontmatter, MDX import/export extraction, CSS Module class name extraction,
//! HTML asset reference extraction, and incremental caching of parse results.
//!
//! User documentation for the supported file types is on [fallow.tools](https://fallow.tools/docs/analysis/file-types/):
//!
//! - [Supported file types](https://fallow.tools/docs/analysis/file-types/)
//! - [CSS analysis](https://fallow.tools/docs/analysis/css-analysis/)
//! - [Framework plugins](https://fallow.tools/docs/frameworks/built-in/)

#![warn(missing_docs)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

pub mod alchemy;
mod angular_value_uses;
mod asset_url;
pub mod astro;
mod babel;
mod binding_references;
pub mod cache;
pub(crate) mod complexity;
mod complexity_names;
mod component_contracts;
pub(crate) mod cost;
pub mod css;
pub mod css_classes;
mod css_composes;
mod css_container_style;
mod css_imports;
pub mod css_in_js;
mod css_mask;
mod css_masked_bytes;
pub mod css_metrics;
mod css_module_classes;
mod css_property_reads;
mod css_url;
pub mod dom_classes;
pub mod effect_facts;
mod effect_schema;
mod enum_type_uses;
pub mod federation_runtime;
pub mod flags;
mod frozen_objects;
mod function_body;
mod function_contracts;
mod function_hash;
use fallow_types::generated_file;
pub mod glimmer;
pub(crate) mod graphql;
pub(crate) mod html;
mod iconify;
mod import_type_uses;
pub mod inventory;
pub mod js_text;
mod jsdoc_attach;
mod jsdoc_deprecated;
mod jsdoc_imports;
mod literal_membership;
mod markdown;
pub use markdown::with_markdown_source;
mod checked_creates;
pub mod mdx;
mod module_info;
mod module_parse;
mod namespace_member_uses;
mod nesting;
mod node_modules_path;
pub mod og_image;
mod opaque_loads;
pub mod orm_schema;
mod outer_client_writes;
mod parse;
mod parse_degradation;
mod parse_options;
mod program_observer;
mod route_loader_uses;
pub mod sfc;
mod sfc_blocks;
pub mod sfc_css;
mod sfc_props;
mod sfc_slots;
mod sfc_store;
mod sfc_template;
mod sfc_use_vmodel;
mod shared_state;
pub mod similar_code;
mod sink_identity;
mod source_map;
mod split_facts;
mod stack;
pub mod style_preprocessor;
mod style_tokens;
pub mod suppress;
mod suppress_literals;
mod suppress_markers;
/// Tailwind CSS arbitrary-value detection.
pub mod tailwind;
pub(crate) mod template_complexity;
mod template_expression_scan;
mod template_usage;
mod test_signals;
/// Visitor utilities for AST extraction.
pub mod visitor;

use fallow_types::discover::MarkdownDialect;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use cache::CacheStore;
use fallow_types::discover::{DiscoveredFile, FileId};

pub use babel::{
    collect_babel_options_packages, resolve_babel_plugin_name, resolve_babel_preset_name,
};
pub use fallow_types::extract::{
    AngularComponentFieldArrayTypeFact, AngularTemplateMemberAccessFact, AngularThisSpreadFact,
    ClassHeritageInfo, ClassThisMemberAccessFact, ClassThisWholeObjectUseFact,
    ComputedEnumKeyUseFact, DefaultImportWholeObjectUseFact, DynamicCustomElementRenderFact,
    DynamicImportInfo, DynamicImportPattern, ExportInfo, ExportName,
    ExportedObjectInstancePropertyFact, FactoryCallMemberAccessFact, FactoryFnMemberAccessFact,
    FactoryFnWholeObjectFact, FactoryPropertySource, FactoryReturnExport,
    FactoryReturnObjectPropertyAccessFact, FactoryReturnObjectPropertySourceFact,
    FactoryReturnObjectShapeExport, FlagPatterns, FluentChainMemberAccessFact,
    FluentChainNewMemberAccessFact, ImportInfo, ImportedName, InstanceExportBindingFact,
    LocalTypeDeclaration, MemberAccess, MemberInfo, MemberKind, ModuleInfo, ModuleLoadMechanism,
    ParseResult, PlaywrightConditionalFixtureDefinitionFact, PlaywrightFixtureAliasFact,
    PlaywrightFixtureDefinitionFact, PlaywrightFixtureTypeFact, PlaywrightFixtureUseFact,
    PlaywrightTestBindingFact, PublicSignatureTypeReference, QualifiedClassMemberAccessFact,
    ReExportInfo, RequireCallInfo, RequiredTypeMemberFact, SemanticFact, SourceParseDegradation,
    SourceReadFailure, StringEnumMemberValueFact, TypeAliasSurfaceTargetFact, TypeMemberTypeEntry,
    TypedPropertyMemberAccessFact, VisibilityTag, VitestModuleMockAction,
    VitestModuleMockOperationFact, compute_line_offsets,
};

pub use astro::{
    extract_astro_frontmatter, extract_astro_style_regions, extract_astro_template_regions,
};
pub use css::{
    StylesheetTokens, ThemeScan, ThemeTokenDef, extract_apply_tokens, extract_apply_tokens_located,
    extract_css_module_exports, extract_css_var_reads_located, scan_stylesheet_tokens,
    scan_theme_blocks,
};
pub use css_classes::{
    MarkupClassScan, MarkupClassToken, is_edit_distance_one, is_typo_edit, scan_markup_class_tokens,
};
pub use css_in_js::{
    ConsumerQuery, CssInJsObjectSheets, CssInJsToken, CssInJsTokenDef, CssInJsTokenOrigin,
    TokenConsumerHit, css_in_js_all_token_defs, css_in_js_consumer_scan, css_in_js_object_sheets,
    css_in_js_theme_token_defs, css_in_js_token_defs, css_in_js_virtual_stylesheet,
};
pub use css_metrics::{compute_css_analytics, parse_css_color_rgb};
pub use dom_classes::{DomClassScan, scan_dom_class_values};
pub use function_contracts::{ParameterCondition, parameter_conditions};
pub use generated_file::is_generated_file;
pub use glimmer::{is_glimmer_file, strip_glimmer_templates};
pub use html::html_has_local_references;
pub use js_text::JsText;
pub use mdx::{extract_mdx_statements, extract_mdx_statements_mapped};
pub(crate) use nesting::parse_style_bounded;
pub use nesting::{
    MAX_NESTING_DEPTH, fragment_within_limits, parse_bounded, parse_bounded_for_file,
    parse_bounded_or_default,
};
pub use program_observer::{ObservedProgram, ProgramObserver};
pub use sfc::{
    SourceRegion, extract_sfc_scripts, extract_sfc_styles, extract_sfc_template_regions,
    is_sfc_file, sfc_merged_script_source,
};
pub use sfc_css::{
    scoped_unused_classes, sfc_preprocessor_virtual_stylesheet, sfc_virtual_stylesheet,
};
pub use similar_code::extract_similar_code_functions;
pub use sink_identity::sink_identity_text;
pub use source_map::{ExtractionResult, ScriptSection, embedded_script_sections};
pub use stack::{holds_pool_worker, register_thread_stack};
pub use suppress_literals::parse_suppressions_for_file;
pub use suppress_markers::{SuppressionMarker, suppression_markers_for_file};
pub use tailwind::{TailwindArbitraryUse, scan_tailwind_arbitrary_values};
pub use template_usage::TEMPLATE_SINK_CALLEE_PREFIX;

#[expect(
    clippy::expect_used,
    reason = "static regex patterns are hard-coded analyzer invariants covered by extraction tests"
)]
fn static_regex(pattern: &str) -> regex::Regex {
    regex::Regex::new(pattern).expect("static regex pattern should compile")
}

#[cfg(test)]
use module_parse::parse_source_to_module_with_mode;
pub use module_parse::{
    parse_source_to_module, parse_source_to_module_with_flags, parse_source_without_optional_facts,
};

/// Leading UTF-8 byte order mark codepoint.
///
/// Windows editors (Notepad, older VS settings, some IDE plugins) emit a UTF-8
/// BOM at the start of source files. fallow's contract is "UTF-8 with or
/// without BOM; line offsets are computed against the post-BOM view; the BOM,
/// if present on input, is preserved on output by `fallow fix`."
const BOM_CHAR: char = '\u{FEFF}';
// Small, cache-hot inputs are faster on one thread than through Rayon setup.
// Larger file sets still use parallel parsing where parse work dominates.
const PARALLEL_PARSE_FILE_THRESHOLD: usize = 32;

/// Strip the leading UTF-8 BOM if present.
///
/// Called at every file-read entry point in this crate so the rest of the
/// pipeline (content hash, `compute_line_offsets`, oxc parser, downstream
/// analyses) sees a consistent post-BOM view. Mirrors the
/// `fallow_config` layer (`config_writer.rs::BOM`) so config-shaped sources
/// and source-code-shaped sources are processed symmetrically. See issue #475.
///
/// Call it once for each source. Only the first U+FEFF of a file is the
/// mark, so a second call removes a U+FEFF that is source text.
#[must_use]
fn strip_bom(source: &str) -> &str {
    source.strip_prefix(BOM_CHAR).unwrap_or(source)
}

/// The value of [`ModuleInfo::content_hash`] for a file with the content
/// `raw_source`: the hash of the source without its leading byte order mark.
///
/// A caller that holds another copy of a file, such as an editor buffer,
/// compares this value with the hash of a parsed module to learn whether the
/// parse read the same content.
#[must_use]
pub fn source_content_hash(raw_source: &str) -> u64 {
    xxhash_rust::xxh3::xxh3_64(strip_bom(raw_source).as_bytes())
}

fallow_types::flag_set! {
    /// The optional facts that a parse run must give for each module.
    pub struct ParseNeeds {
        /// Per-function complexity, for the `health` command.
        COMPLEXITY,
        /// The call facts (`ModuleInfo::function_contracts`), for the rules that
        /// read them.
        CALL_FACTS,
        /// The feature flag facts (`ModuleInfo::flag_uses` and
        /// `ModuleInfo::flag_registry_facts`), for the feature flag report.
        FLAGS,
        /// The component contract facts (`ModuleInfo::component_contracts`), for
        /// the `absent-component-prop` rule.
        COMPONENT_CONTRACTS,
        /// The low-signal test facts (`ModuleInfo::test_signals`), for the
        /// `low-signal-test` rule.
        TEST_SIGNALS,
        /// The checked creates (`ModuleInfo::checked_creates`), for the
        /// `missing-unique-constraint` rule.
        CHECKED_CREATES,
        /// The security facts (`ModuleInfo::security_sinks` and the related
        /// fields), for the security rules.
        SECURITY,
    }
}

impl ParseNeeds {
    /// Every optional fact. A caller without a resolved config uses this to
    /// get a full module.
    pub const ALL: Self = fallow_types::flag_set!(ParseNeeds {
        COMPLEXITY: true,
        CALL_FACTS: true,
        FLAGS: true,
        COMPONENT_CONTRACTS: true,
        TEST_SIGNALS: true,
        CHECKED_CREATES: true,
        SECURITY: true,
    });

    /// Whether a parse that collected the facts of `self` gives every fact
    /// that `needs` asks for.
    #[must_use]
    pub const fn covers(self, needs: Self) -> bool {
        self.contains(needs)
    }
}

/// Parse all files, extracting imports and exports.
///
/// Small file sets use a sequential fast path to avoid parallel scheduling
/// overhead; larger file sets use parallel extraction.
/// Uses the cache to skip reparsing files whose content hasn't changed.
///
/// When `need_complexity` is true, per-function cyclomatic/cognitive complexity
/// metrics are computed during parsing (needed by the `health` command).
/// Pass `false` for dead-code analysis where complexity data is unused.
///
/// Flag detection uses the built-in patterns only. A caller with a resolved
/// config uses [`parse_all_files_cancellable`] with the config's patterns,
/// because the cache keys on them.
///
/// The modules carry no call facts, as in a run of the default config. A
/// caller that reads them uses [`parse_all_files_with_mode`].
pub fn parse_all_files(
    files: &[DiscoveredFile],
    cache: Option<&CacheStore>,
    need_complexity: bool,
) -> ParseResult {
    parse_all_files_cancellable(
        files,
        cache,
        need_complexity,
        None,
        &FlagPatterns::default(),
    )
}

/// Parse all files, abandoning the remaining ones once `cancellation` is set.
///
/// Rayon's `map`/`collect` cannot short-circuit, so cancellation makes the
/// per-file body a no-op instead of stopping the iteration: the scheduled
/// items still drain, but at one atomic load each. The returned
/// [`ParseResult`] is therefore truncated whenever the token flipped, and
/// callers must treat a set token as a failed run rather than as a project
/// with fewer modules.
///
/// `flag_patterns` are the user flag patterns that detection applies on top
/// of the built-in ones. They must match the patterns the cache was keyed on.
/// The modules carry no call facts, as for [`parse_all_files`].
pub fn parse_all_files_cancellable(
    files: &[DiscoveredFile],
    cache: Option<&CacheStore>,
    need_complexity: bool,
    cancellation: Option<&AtomicBool>,
    flag_patterns: &FlagPatterns,
) -> ParseResult {
    parse_all_files_with_mode(
        files,
        cache,
        fallow_types::flag_set!(ParseNeeds {
            COMPLEXITY: need_complexity,
            FLAGS: true,
            COMPONENT_CONTRACTS: true,
            SECURITY: true,
        }),
        cancellation,
        flag_patterns,
        fallow_types::shared_state::ExtractionMode::Standard,
    )
}

/// Parse files with an explicit optional-fact mode matching the cache identity.
///
/// When `needs.call_facts` is `false`, the returned modules carry no call
/// facts (`function_contracts` is `None`), and a cache hit does not decode
/// them. When it is `true`, a cache entry that did not record call facts is a
/// miss, so each returned module has its call facts.
pub fn parse_all_files_with_mode(
    files: &[DiscoveredFile],
    cache: Option<&CacheStore>,
    needs: ParseNeeds,
    cancellation: Option<&AtomicBool>,
    flag_patterns: &FlagPatterns,
    mode: fallow_types::shared_state::ExtractionMode,
) -> ParseResult {
    parse_all_files_observed(
        files,
        cache,
        &ParseRequest {
            needs,
            cancellation,
            flag_patterns,
            mode,
            observer: None,
        },
    )
}

/// The settings of [`parse_all_files_observed`].
pub struct ParseRequest<'a> {
    /// The optional facts of the parse, as in [`parse_all_files_with_mode`].
    pub needs: ParseNeeds,
    /// The cancellation token, as in [`parse_all_files_cancellable`].
    pub cancellation: Option<&'a AtomicBool>,
    /// The user flag patterns that the cache keys on.
    pub flag_patterns: &'a FlagPatterns,
    /// The extraction mode that the cache keys on.
    pub mode: fallow_types::shared_state::ExtractionMode,
    /// A reader of each JavaScript or TypeScript program that the parse
    /// builds from source.
    pub observer: Option<&'a dyn ProgramObserver>,
}

/// [`parse_all_files_with_mode`] that gives each JavaScript or TypeScript
/// program that it parses from source to `request.observer`.
pub fn parse_all_files_observed(
    files: &[DiscoveredFile],
    cache: Option<&CacheStore>,
    request: &ParseRequest<'_>,
) -> ParseResult {
    parse_all_files_with_markdown(files, cache, request, |_| None)
}

/// Parse a project with the same Markdown declarations that selected its files.
/// The cache key must include the declarations.
pub fn parse_all_files_with_markdown(
    files: &[DiscoveredFile],
    cache: Option<&CacheStore>,
    request: &ParseRequest<'_>,
    dialect: impl Fn(&Path) -> Option<MarkdownDialect> + Sync,
) -> ParseResult {
    let parse_one = |file: &DiscoveredFile| {
        if request
            .cancellation
            .is_some_and(|cancelled| cancelled.load(Ordering::SeqCst))
        {
            return ParseFileResult::default();
        }
        parse_single_file_cached(file, cache, request, dialect(&file.path))
    };
    let results: Vec<ParseFileResult> = if files.len() <= PARALLEL_PARSE_FILE_THRESHOLD {
        files.iter().map(parse_one).collect()
    } else {
        files.par_iter().map(parse_one).collect()
    };

    let mut modules = Vec::with_capacity(results.len());
    let mut read_failures = Vec::new();
    let mut parse_degradations = Vec::new();
    let mut hits = 0usize;
    let mut misses = 0usize;
    let mut parse_cpu_nanos = 0u64;
    let mut files_read = 0u64;
    let mut source_bytes_read = 0u64;
    let mut css_masked_bytes = 0u64;
    let mut metadata_hits = Vec::new();

    // `results` is a positional map over `files`, so zipping recovers the path
    // for a module without carrying one on `ModuleInfo`.
    for (file, result) in files.iter().zip(results) {
        hits += result.cache_hits;
        misses += result.cache_misses;
        parse_cpu_nanos = parse_cpu_nanos.saturating_add(result.parse_cpu_nanos);
        if let Some(bytes) = result.source_bytes_read {
            files_read += 1;
            source_bytes_read += bytes;
        } else if result.cache_hits == 1 && result.module.is_some() {
            metadata_hits.push(file.id);
        }
        css_masked_bytes += result.css_masked_bytes;
        if let Some(module) = result.module {
            if module.parse_error_count > 0 {
                parse_degradations.push(SourceParseDegradation {
                    file_id: module.file_id,
                    path: file.path.clone(),
                    error_count: module.parse_error_count,
                    panicked: module.parse_panicked(),
                    nesting_limit: module.parse_nesting_too_deep().then_some(MAX_NESTING_DEPTH),
                });
            }
            modules.push(module);
        }
        if let Some(failure) = result.read_failure {
            read_failures.push(failure);
        }
    }

    // A caller can pass the files in any id order, and a cache writer looks
    // the ids up by binary search.
    metadata_hits.sort_unstable_by_key(|id| id.0);

    if hits > 0 || misses > 0 {
        tracing::info!(
            cache_hits = hits,
            cache_misses = misses,
            "incremental cache stats"
        );
    }

    ParseResult {
        modules,
        read_failures,
        parse_degradations,
        cache_hits: hits,
        cache_misses: misses,
        parse_cpu_ms: parse_cpu_nanos as f64 / 1_000_000.0,
        files_read,
        source_bytes_read,
        css_masked_bytes,
        metadata_hits,
    }
}

/// Parse one in-memory source string with the exact request settings of
/// [`parse_all_files_observed`].
#[must_use]
pub fn parse_source_with_request(
    file_id: FileId,
    path: &Path,
    raw_source: &str,
    request: &ParseRequest<'_>,
) -> ModuleInfo {
    let source = strip_bom(raw_source);
    let content_hash = xxhash_rust::xxh3::xxh3_64(source.as_bytes());
    css_masked_bytes::take();
    let module = parse_input(file_id, path, source, content_hash, request, None);
    let _ = css_masked_bytes::take();
    module
}

fn parse_input(
    file_id: FileId,
    path: &Path,
    source: &str,
    content_hash: u64,
    request: &ParseRequest<'_>,
    dialect: Option<MarkdownDialect>,
) -> ModuleInfo {
    let mut module = with_markdown_source(path, source, dialect, |host, body, markup| {
        let mut module = module_parse::parse_source_without_bom(
            file_id,
            host,
            body,
            content_hash,
            request.needs.contains(ParseNeeds::COMPLEXITY),
            &module_parse::ExtractionOptions {
                flag_patterns: request.flag_patterns,
                mode: request.mode,
                needs: request.needs,
                observer: request.observer,
            },
        );
        if let Some(markup) = markup {
            markdown::credit_markup(&mut module, markup);
        }
        module
    });
    if dialect.is_some() {
        // The page can use each import in markup outside the script.
        module.unused_import_bindings.clear();
    }
    module
}

/// Whether the parse served `file_id` from cache metadata, given the sorted
/// [`ParseResult::metadata_hits`] of that parse.
///
/// A cache writer can keep the stored fingerprint of such a file and skip its
/// metadata read. The parse found that the stored fingerprint has a ctime and
/// equals the metadata of the open file, so the entry is current. A write after
/// that check moves the ctime. The next run then compares the content hash, as
/// it does when the writer stores the new metadata.
#[must_use]
pub fn is_metadata_hit(metadata_hits: &[FileId], file_id: FileId) -> bool {
    metadata_hits
        .binary_search_by_key(&file_id.0, |id| id.0)
        .is_ok()
}

#[derive(Default)]
struct ParseFileResult {
    module: Option<ModuleInfo>,
    read_failure: Option<SourceReadFailure>,
    cache_hits: usize,
    cache_misses: usize,
    parse_cpu_nanos: u64,
    /// Source bytes read from disk for this file, or `None` when the file was
    /// served from cache metadata without a read.
    source_bytes_read: Option<u64>,
    /// Source bytes that the CSS comment mask read during the parse.
    css_masked_bytes: u64,
}

impl ParseFileResult {
    /// A hit from metadata alone. A hit that read the source adds
    /// `with_source_bytes_read`, so a hit without read bytes is a metadata hit.
    fn cache_hit(module: ModuleInfo) -> Self {
        Self {
            module: Some(module),
            read_failure: None,
            cache_hits: 1,
            cache_misses: 0,
            parse_cpu_nanos: 0,
            source_bytes_read: None,
            css_masked_bytes: 0,
        }
    }

    fn cache_miss(module: ModuleInfo, parse_cpu_nanos: u64) -> Self {
        Self {
            module: Some(module),
            read_failure: None,
            cache_hits: 0,
            cache_misses: 1,
            parse_cpu_nanos,
            source_bytes_read: None,
            css_masked_bytes: 0,
        }
    }

    const fn with_source_bytes_read(mut self, bytes: usize) -> Self {
        self.source_bytes_read = Some(bytes as u64);
        self
    }

    fn read_failure(file: &DiscoveredFile, error: &std::io::Error) -> Self {
        Self {
            module: None,
            read_failure: Some(SourceReadFailure {
                file_id: file.id,
                path: file.path.clone(),
                error: error.to_string(),
            }),
            cache_hits: 0,
            cache_misses: 0,
            parse_cpu_nanos: 0,
            source_bytes_read: None,
            css_masked_bytes: 0,
        }
    }
}

/// Parse a single file, consulting the cache first.
///
/// Cache validation strategy (fast path -> slow path):
/// 1. Open the file so unreadable sources cannot use stale cached analysis
/// 2. Read mtime + ctime + size from the open handle
/// 3. If all three match the cached entry -> cache hit, return immediately
/// 4. Otherwise -> read file, compute content hash
/// 5. If content hash matches cached entry -> cache hit (file was rewritten or
///    `touch`ed but its content is unchanged)
/// 6. Otherwise -> cache miss, full parse
///
/// Step 3 requires ctime as well as mtime because mtime is writer-controlled:
/// a same-length rewrite whose mtime is restored (`touch -r`, a codemod, a
/// `git checkout` of an equal-length revision) leaves `(mtime, size)`
/// unchanged, and serving the cached module for it means reporting the OLD
/// file's unused exports with an auto-fixable `remove-export` action. A file
/// whose ctime moved falls through to step 4 and still hits on the content
/// hash, so the cost of the stricter gate is one read, not a reparse.
///
/// Step 3 also needs a stored fingerprint that settled before the run that
/// wrote it read the file. A same-length write in the same timestamp tick as
/// the previous write keeps mtime, ctime and size, so the cache writer stores
/// a recent fingerprint without its ctime
/// (`SourceFingerprint::for_content_read_at`). Such an entry never matches at
/// step 3, and the next run compares the content hash.
fn parse_single_file_cached(
    file: &DiscoveredFile,
    cache: Option<&CacheStore>,
    request: &ParseRequest<'_>,
    dialect: Option<MarkdownDialect>,
) -> ParseFileResult {
    let needs = request.needs;
    let cached_by_path = cache.and_then(|store| store.get_by_path_only(&file.path));

    if let Some(cached) = cached_by_path
        && cached.file_size == file.size_bytes
    {
        let metadata = match fallow_io::read_guard::open_regular_file(&file.path) {
            Ok((_, metadata)) => metadata,
            Err(error) => return ParseFileResult::read_failure(file, &error),
        };
        if metadata.len() == cached.file_size {
            let fingerprint =
                fallow_types::source_fingerprint::SourceFingerprint::from_metadata(&metadata);
            if cached.source_fingerprint() == fingerprint
                && fingerprint.is_trustworthy_without_content()
                && let Some(module) = cache::cached_hit_to_module(cached, file.id, needs)
            {
                return ParseFileResult::cache_hit(module);
            }
        }
    }

    let raw = match fallow_io::read_guard::read_regular_text(&file.path) {
        Ok(raw) => raw,
        Err(error) => return ParseFileResult::read_failure(file, &error),
    };
    let source = strip_bom(&raw);
    let content_hash = xxhash_rust::xxh3::xxh3_64(source.as_bytes());

    if let Some(cached) = cached_by_path
        && cached.content_hash == content_hash
        && let Some(module) = cache::cached_hit_to_module(cached, file.id, needs)
    {
        return ParseFileResult::cache_hit(module).with_source_bytes_read(raw.len());
    }

    let parse_start = std::time::Instant::now();
    // Drop a count that a scan outside a parse left on this thread.
    css_masked_bytes::take();
    let module = parse_input(file.id, &file.path, source, content_hash, request, dialect);
    let parse_cpu_nanos = u64::try_from(parse_start.elapsed().as_nanos()).unwrap_or(u64::MAX);
    let mut result =
        ParseFileResult::cache_miss(module, parse_cpu_nanos).with_source_bytes_read(raw.len());
    result.css_masked_bytes = css_masked_bytes::take();
    result
}

/// Parse a single file and extract module information (without complexity).
#[must_use]
pub fn parse_single_file(file: &DiscoveredFile) -> Option<ModuleInfo> {
    let raw = fallow_io::read_guard::read_regular_text(&file.path).ok()?;
    let source = strip_bom(&raw);
    let content_hash = xxhash_rust::xxh3::xxh3_64(source.as_bytes());
    Some(module_parse::parse_source_without_bom(
        file.id,
        &file.path,
        source,
        content_hash,
        false,
        &module_parse::ExtractionOptions {
            flag_patterns: &FlagPatterns::default(),
            mode: fallow_types::shared_state::ExtractionMode::Standard,
            needs: crate::ParseNeeds::ALL,
            observer: None,
        },
    ))
}

/// Parse from in-memory content (for LSP, includes complexity).
#[must_use]
pub fn parse_from_content(file_id: FileId, path: &Path, content: &str) -> ModuleInfo {
    let content = strip_bom(content);
    let content_hash = xxhash_rust::xxh3::xxh3_64(content.as_bytes());
    module_parse::parse_source_without_bom(
        file_id,
        path,
        content,
        content_hash,
        true,
        &module_parse::ExtractionOptions {
            flag_patterns: &FlagPatterns::default(),
            mode: fallow_types::shared_state::ExtractionMode::Standard,
            needs: crate::ParseNeeds::ALL,
            observer: None,
        },
    )
}

#[cfg(all(test, not(miri)))]
mod tests;
#[cfg(all(test, not(miri)))]
mod unicode_span_oracle;
