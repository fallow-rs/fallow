use fallow_extract::sfc::SfcScriptFlags;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::{SourceType, Span};

mod fragment;
mod lexical;

pub(crate) use fragment::{
    FragmentTokenizationKind, FragmentTokenizationStrategy, fragment_tokenization_kind,
    tokenize_fragment,
};

pub use super::token_stream::{DetailKind, TokenKindRef, TokenRef, TokenStream};
#[cfg(test)]
pub use super::token_types::KeywordType;
pub use super::token_types::{
    FileTokens, IdentifierRole, OperatorType, ParseStatus, PunctuationType, SourceToken, TokenKind,
    TypeStripping,
};
use super::token_visitor::TokenExtractor;

/// Tokenize a source file into a sequence of normalized tokens.
///
/// For Vue/Svelte SFC files, extracts `<script>` blocks first and tokenizes
/// their content, mirroring the main analysis pipeline's SFC handling.
/// For Astro files, extracts frontmatter. For MDX files, extracts import/export statements.
///
/// When `strip_types` is true, TypeScript type annotations, interfaces, and type
/// aliases are stripped from the token stream. This enables cross-language clone
/// detection between `.ts` and `.js` files.
///
/// When `skip_imports` is true, module-wiring declarations are excluded from the
/// token stream to reduce noise from import, re-export, and top-level static
/// require binding blocks.
#[must_use]
pub fn tokenize_file(path: &Path, source: &str, skip_imports: bool) -> FileTokens {
    tokenize_file_cross_language(path, source, false, skip_imports)
}

/// Tokenize a fragment that the parser cannot read on its own.
///
/// The token stream serves content identity only. It ignores whitespace and
/// comments, like the parser-based stream does. Identifiers are lowercase, so
/// two fragments that differ only in identifier case share a fingerprint.
#[must_use]
pub(crate) fn tokenize_unparsed_fragment(fragment: &str) -> TokenStream {
    lexical::tokenize_lexical_region(fragment, 0, false).into()
}

/// Tokenize a source file with optional type stripping for cross-language detection.
#[must_use]
pub(crate) fn tokenize_file_cross_language(
    path: &Path,
    source: &str,
    strip_types: bool,
    skip_imports: bool,
) -> FileTokens {
    tokenize_file_with_options(
        path,
        source,
        TypeStripping::from_cross_language(strip_types),
        skip_imports,
    )
}

/// Tokenize a source file with explicit type-stripping and import-skipping options.
#[must_use]
pub fn tokenize_file_with_options(
    path: &Path,
    source: &str,
    type_stripping: TypeStripping,
    skip_imports: bool,
) -> FileTokens {
    tokenize_file_with_role_tracking(path, source, type_stripping, skip_imports, true)
}

/// Like [`tokenize_file_with_options`], allowing callers whose normalization
/// plan does not inspect [`IdentifierRole`] (and that do not populate the token
/// cache) to skip lexical scope tracking during AST extraction.
#[must_use]
pub(crate) fn tokenize_file_with_role_tracking(
    path: &Path,
    source: &str,
    type_stripping: TypeStripping,
    skip_imports: bool,
    track_roles: bool,
) -> FileTokens {
    let mut file_tokens = tokenize_file_without_source(
        path,
        source,
        type_stripping,
        skip_imports,
        track_roles,
        |_| {},
    );
    file_tokens.source = source.to_string();
    file_tokens
}

/// Tokenize an owned source string without copying it into [`FileTokens::source`].
///
/// Strips a single leading UTF-8 byte order mark in place so spans, lines, and
/// columns match [`tokenize_file_with_options`] on BOM-stripped slices.
///
/// `on_parse` gets the parse of a standard JS/TS file.
#[must_use]
pub(super) fn tokenize_owned_with_options(
    path: &Path,
    mut source: String,
    ctx: &super::DuplicationTokenizeContext<'_>,
    on_parse: impl Fn(&ParsedScript<'_, '_>) + Send,
) -> FileTokens {
    if source.starts_with('\u{feff}') {
        source.drain(..'\u{feff}'.len_utf8());
    }
    let dialect = ctx.config.markdown_sources.dialect(path);
    let mut file_tokens =
        fallow_extract::with_markdown_source(path, &source, dialect, |host, body, _| {
            tokenize_file_without_source(
                host,
                body,
                ctx.type_stripping,
                ctx.skip_imports,
                ctx.normalization.identifiers == super::IdentifierBlinding::LocalsOnly,
                on_parse,
            )
        });
    file_tokens.source = source;
    file_tokens
}

fn tokenize_file_without_source(
    path: &Path,
    source: &str,
    type_stripping: TypeStripping,
    skip_imports: bool,
    track_roles: bool,
    on_parse: impl Fn(&ParsedScript<'_, '_>) + Send,
) -> FileTokens {
    use fallow_extract::{extract_astro_frontmatter, is_sfc_file};

    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

    fallow_extract::parse_bounded_for_file(path, source, || {
        if is_sfc_file(path) {
            return tokenize_sfc(source, type_stripping, skip_imports, track_roles);
        }
        if ext == "astro" {
            return tokenize_astro(
                source,
                type_stripping,
                skip_imports,
                track_roles,
                extract_astro_frontmatter,
            );
        }
        if ext == "mdx" {
            return tokenize_mdx(source, type_stripping, skip_imports, track_roles);
        }
        if matches!(ext, "css" | "scss" | "sass" | "less") {
            return tokenize_style_source(source);
        }
        tokenize_js_ts_without_source(
            path,
            source,
            type_stripping,
            skip_imports,
            track_roles,
            on_parse,
        )
    })
    .unwrap_or_else(|| FileTokens {
        tokens: TokenStream::default(),
        function_spans: Vec::new(),
        atomic_invocation_spans: Vec::new(),
        literal_argument_spans: Vec::new(),
        source: String::new(),
        line_count: count_lines(source),
        parse_status: ParseStatus::TooDeep,
    })
}

/// Tokenize Vue/Svelte SFC `<script>` blocks.
fn tokenize_sfc(
    source: &str,
    type_stripping: TypeStripping,
    skip_imports: bool,
    track_roles: bool,
) -> FileTokens {
    let scripts = fallow_extract::extract_sfc_scripts(source);
    let mut sections = Vec::new();

    for script in &scripts {
        let source_type = match (
            script.flags.contains(SfcScriptFlags::IS_TYPESCRIPT),
            script.flags.contains(SfcScriptFlags::IS_JSX),
        ) {
            (true, true) => SourceType::tsx(),
            (true, false) => SourceType::ts(),
            (false, true) => SourceType::jsx(),
            (false, false) => SourceType::mjs(),
        };
        sections.push(tokenize_js_section(
            "js",
            &script.body,
            script.byte_offset,
            source_type,
            JsSectionOptions {
                type_stripping,
                skip_imports,
                track_roles,
            },
        ));
    }

    for region in fallow_extract::extract_sfc_template_regions(source) {
        sections.push(tokenize_lexical_section(
            "markup",
            &region.body,
            region.byte_offset,
        ));
    }

    for style in fallow_extract::extract_sfc_styles(source) {
        if style.src.is_none() {
            sections.push(tokenize_lexical_section(
                "style",
                &style.body,
                style.byte_offset,
            ));
        }
    }

    let parse_status = sections_status(&sections);
    let (all_tokens, function_spans, atomic_invocation_spans, literal_argument_spans) =
        merge_sections(sections);

    FileTokens {
        tokens: all_tokens,
        function_spans,
        atomic_invocation_spans,
        literal_argument_spans,
        source: String::new(),
        line_count: count_lines(source),
        parse_status,
    }
}

/// Tokenize Astro frontmatter between `---` delimiters.
fn tokenize_astro(
    source: &str,
    type_stripping: TypeStripping,
    skip_imports: bool,
    track_roles: bool,
    extract_fn: fn(&str) -> Option<fallow_extract::sfc::SfcScript>,
) -> FileTokens {
    if let Some(script) = extract_fn(source) {
        let mut sections = vec![tokenize_js_section(
            "js",
            &script.body,
            script.byte_offset,
            SourceType::ts(),
            JsSectionOptions {
                type_stripping,
                skip_imports,
                track_roles,
            },
        )];
        for region in fallow_extract::extract_astro_template_regions(source) {
            sections.push(tokenize_lexical_section(
                "markup",
                &region.body,
                region.byte_offset,
            ));
        }
        for region in fallow_extract::extract_astro_style_regions(source) {
            sections.push(tokenize_lexical_section(
                "style",
                &region.body,
                region.byte_offset,
            ));
        }
        let parse_status = sections_status(&sections);
        let (tokens, function_spans, atomic_invocation_spans, literal_argument_spans) =
            merge_sections(sections);
        return FileTokens {
            tokens,
            function_spans,
            atomic_invocation_spans,
            literal_argument_spans,
            source: String::new(),
            line_count: count_lines(source),
            parse_status,
        };
    }
    let mut sections = Vec::new();
    for region in fallow_extract::extract_astro_template_regions(source) {
        sections.push(tokenize_lexical_section(
            "markup",
            &region.body,
            region.byte_offset,
        ));
    }
    for region in fallow_extract::extract_astro_style_regions(source) {
        sections.push(tokenize_lexical_section(
            "style",
            &region.body,
            region.byte_offset,
        ));
    }
    let (tokens, function_spans, atomic_invocation_spans, literal_argument_spans) =
        merge_sections(sections);
    FileTokens {
        tokens,
        function_spans,
        atomic_invocation_spans,
        literal_argument_spans,
        source: String::new(),
        line_count: count_lines(source),
        parse_status: ParseStatus::Clean,
    }
}

/// Tokenize MDX import/export statements.
fn tokenize_mdx(
    source: &str,
    type_stripping: TypeStripping,
    skip_imports: bool,
    track_roles: bool,
) -> FileTokens {
    let statements = fallow_extract::extract_mdx_statements_mapped(source);
    if !statements.body.is_empty() {
        if !fallow_extract::fragment_within_limits(&statements.body) {
            return FileTokens {
                parse_status: ParseStatus::TooDeep,
                ..empty_tokens(source)
            };
        }
        let allocator = Allocator::default();
        let parser_return = Parser::new(&allocator, &statements.body, SourceType::tsx()).parse();

        let mut extractor = TokenExtractor::new_with_roles(
            &statements.body,
            type_stripping,
            skip_imports,
            track_roles,
        );
        extractor.visit_program(&parser_return.program);
        extractor
            .tokens
            .map_spans(|span| statements.remap_span(span));
        for span in &mut extractor.function_spans {
            *span = statements.remap_span(*span);
        }
        for span in &mut extractor.atomic_invocation_spans {
            *span = statements.remap_span(*span);
        }
        for span in &mut extractor.literal_argument_spans {
            *span = statements.remap_span(*span);
        }

        return FileTokens {
            tokens: extractor.tokens,
            function_spans: extractor.function_spans,
            atomic_invocation_spans: extractor.atomic_invocation_spans,
            literal_argument_spans: extractor.literal_argument_spans,
            source: String::new(),
            line_count: count_lines(source),
            parse_status: ParseStatus::of(&parser_return),
        };
    }
    empty_tokens(source)
}

/// Return empty tokens for a source file that has no tokenized regions.
fn empty_tokens(source: &str) -> FileTokens {
    FileTokens {
        tokens: TokenStream::default(),
        function_spans: Vec::new(),
        atomic_invocation_spans: Vec::new(),
        literal_argument_spans: Vec::new(),
        source: String::new(),
        line_count: count_lines(source),
        parse_status: ParseStatus::Clean,
    }
}

fn tokenize_style_source(source: &str) -> FileTokens {
    let mut tokens = Vec::with_capacity(source.len().min(64));
    tokens.push(lexical::boundary_token("style", 0));
    tokens.extend(lexical::tokenize_lexical_region(source, 0, true));
    FileTokens {
        tokens: tokens.into(),
        function_spans: Vec::new(),
        atomic_invocation_spans: Vec::new(),
        literal_argument_spans: Vec::new(),
        source: String::new(),
        line_count: count_lines(source),
        parse_status: ParseStatus::Clean,
    }
}

struct TokenSection {
    name: &'static str,
    start: usize,
    tokens: TokenStream,
    function_spans: Vec<Span>,
    atomic_invocation_spans: Vec<Span>,
    literal_argument_spans: Vec<Span>,
    parse_status: ParseStatus,
}

#[derive(Clone, Copy)]
struct JsSectionOptions {
    type_stripping: TypeStripping,
    skip_imports: bool,
    track_roles: bool,
}

fn tokenize_js_section(
    name: &'static str,
    source: &str,
    byte_offset: usize,
    source_type: SourceType,
    opts: JsSectionOptions,
) -> TokenSection {
    // The scan of the whole host file does not see every fragment as the
    // parser reads it, so each fragment gets its own scan.
    if !fallow_extract::fragment_within_limits(source) {
        return TokenSection {
            name,
            start: byte_offset,
            tokens: TokenStream::default(),
            function_spans: Vec::new(),
            atomic_invocation_spans: Vec::new(),
            literal_argument_spans: Vec::new(),
            parse_status: ParseStatus::TooDeep,
        };
    }
    let allocator = Allocator::default();
    let parser_return = Parser::new(&allocator, source, source_type).parse();

    let mut extractor = TokenExtractor::new_with_roles(
        source,
        opts.type_stripping,
        opts.skip_imports,
        opts.track_roles,
    );
    extractor.visit_program(&parser_return.program);

    let offset = byte_offset as u32;
    extractor
        .tokens
        .map_spans(|span| Span::new(span.start + offset, span.end + offset));
    for span in &mut extractor.function_spans {
        *span = Span::new(span.start + offset, span.end + offset);
    }
    for span in &mut extractor.atomic_invocation_spans {
        *span = Span::new(span.start + offset, span.end + offset);
    }
    for span in &mut extractor.literal_argument_spans {
        *span = Span::new(span.start + offset, span.end + offset);
    }

    TokenSection {
        name,
        start: byte_offset,
        tokens: extractor.tokens,
        function_spans: extractor.function_spans,
        atomic_invocation_spans: extractor.atomic_invocation_spans,
        literal_argument_spans: extractor.literal_argument_spans,
        parse_status: ParseStatus::of(&parser_return),
    }
}

fn tokenize_lexical_section(name: &'static str, source: &str, byte_offset: usize) -> TokenSection {
    // CSS value canonicalization is scoped to the `"style"` section so markup
    // tokens (and, transitively, JS) are provably untouched.
    let css = name == "style";
    TokenSection {
        name,
        start: byte_offset,
        tokens: lexical::tokenize_lexical_region(source, byte_offset, css).into(),
        function_spans: Vec::new(),
        atomic_invocation_spans: Vec::new(),
        literal_argument_spans: Vec::new(),
        parse_status: ParseStatus::Clean,
    }
}

type MergedSections = (TokenStream, Vec<Span>, Vec<Span>, Vec<Span>);

/// The worst status of the sections. It includes the sections without tokens,
/// which [`merge_sections`] drops.
fn sections_status(sections: &[TokenSection]) -> ParseStatus {
    sections
        .iter()
        .map(|section| section.parse_status)
        .max()
        .unwrap_or_default()
}

fn merge_sections(mut sections: Vec<TokenSection>) -> MergedSections {
    sections.retain(|section| !section.tokens.is_empty());
    sections.sort_by_key(|section| section.start);

    let mut tokens = TokenStream::default();
    let mut function_spans = Vec::new();
    let mut atomic_invocation_spans = Vec::new();
    let mut literal_argument_spans = Vec::new();

    for section in sections {
        tokens.push(&lexical::boundary_token(section.name, section.start));
        tokens.append(&section.tokens);
        function_spans.extend(section.function_spans);
        atomic_invocation_spans.extend(section.atomic_invocation_spans);
        literal_argument_spans.extend(section.literal_argument_spans);
    }

    (
        tokens,
        function_spans,
        atomic_invocation_spans,
        literal_argument_spans,
    )
}

/// The source type of the parse of `path` when [`tokenize_file`] tokenizes
/// it as a standard JS/TS file, or `None` for a markup or style file.
pub(crate) fn standard_script_source_type(path: &Path) -> Option<SourceType> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let markup_or_style = fallow_extract::is_sfc_file(path)
        || matches!(ext, "astro" | "mdx" | "css" | "scss" | "sass" | "less");
    (!markup_or_style).then(|| js_ts_source_type(path))
}

fn js_ts_source_type(path: &Path) -> SourceType {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("gts") => SourceType::ts(),
        Some("gjs") => SourceType::mjs(),
        _ => SourceType::from_path(path).unwrap_or_default(),
    }
}

/// Tokenize a standard JS/TS file, with JSX fallback for parse errors, leaving
/// [`FileTokens::source`] empty for the caller to populate.
fn tokenize_js_ts_without_source(
    path: &Path,
    source: &str,
    type_stripping: TypeStripping,
    skip_imports: bool,
    track_roles: bool,
    on_parse: impl Fn(&ParsedScript<'_, '_>) + Send,
) -> FileTokens {
    let source_type = js_ts_source_type(path);
    let stripped_glimmer_source = fallow_extract::is_glimmer_file(path)
        .then(|| fallow_extract::strip_glimmer_templates(source))
        .flatten();
    let parser_source = stripped_glimmer_source.as_deref().unwrap_or(source);
    let allocator = Allocator::default();
    let parser_return = Parser::new(&allocator, parser_source, source_type).parse();
    let parsed = ParsedScript {
        source,
        parser_source,
        source_type,
        program: &parser_return.program,
    };
    on_parse(&parsed);
    let tokens =
        tokenize_js_ts_program_inner(&parsed, type_stripping, skip_imports, false, track_roles);
    FileTokens {
        parse_status: ParseStatus::of(&parser_return),
        ..tokens
    }
}

/// The parse of a standard JS/TS file.
pub(crate) struct ParsedScript<'p, 'a> {
    /// The source of the file, without its byte order mark.
    pub source: &'p str,
    /// The text that the parser read. It differs from `source` only for a
    /// Glimmer file, whose templates are blanked out.
    pub parser_source: &'p str,
    /// The source type of the parse.
    pub source_type: SourceType,
    /// The program that the parser built from `parser_source`.
    pub program: &'p Program<'a>,
}

/// Tokenize the program of a standard JS/TS file. A file with fewer than 5
/// tokens and more than 100 bytes gets a JSX parse too, and the parse with
/// more tokens wins. The caller knows the errors of the parse, so
/// [`FileTokens::parse_status`] stays clean.
pub(crate) fn tokenize_js_ts_program(
    parsed: &ParsedScript<'_, '_>,
    type_stripping: TypeStripping,
    skip_imports: bool,
) -> FileTokens {
    tokenize_js_ts_program_inner(parsed, type_stripping, skip_imports, true, true)
}

/// Like [`tokenize_js_ts_program`], leaving [`FileTokens::source`] empty when
/// the caller only needs token hashes and line counts.
pub(crate) fn tokenize_js_ts_program_without_source(
    parsed: &ParsedScript<'_, '_>,
    type_stripping: TypeStripping,
    skip_imports: bool,
) -> FileTokens {
    tokenize_js_ts_program_inner(parsed, type_stripping, skip_imports, false, true)
}

fn tokenize_js_ts_program_inner(
    parsed: &ParsedScript<'_, '_>,
    type_stripping: TypeStripping,
    skip_imports: bool,
    keep_source: bool,
    track_roles: bool,
) -> FileTokens {
    let ParsedScript {
        source,
        parser_source,
        source_type,
        program,
    } = *parsed;
    let mut extracted = extract_program_tokens(
        parser_source,
        program,
        type_stripping,
        skip_imports,
        track_roles,
    );

    if extracted.tokens.len() < 5 && source.len() > 100 && !source_type.is_jsx() {
        let jsx_type = if source_type.is_typescript() {
            SourceType::tsx()
        } else {
            SourceType::jsx()
        };
        let allocator = Allocator::default();
        let retry_return = Parser::new(&allocator, parser_source, jsx_type).parse();
        let retry_extracted = extract_program_tokens(
            parser_source,
            &retry_return.program,
            type_stripping,
            skip_imports,
            track_roles,
        );
        if retry_extracted.tokens.len() > extracted.tokens.len() {
            extracted = retry_extracted;
        }
    }

    FileTokens {
        tokens: extracted.tokens,
        function_spans: extracted.function_spans,
        atomic_invocation_spans: extracted.atomic_invocation_spans,
        literal_argument_spans: extracted.literal_argument_spans,
        source: if keep_source {
            source.to_string()
        } else {
            String::new()
        },
        line_count: count_lines(source),
        parse_status: ParseStatus::Clean,
    }
}

/// Count lines matching `source.lines().count().max(1)` without splitting slices.
fn count_lines(source: &str) -> usize {
    let bytes = source.as_bytes();
    if bytes.is_empty() {
        return 1;
    }
    let newlines = memchr::memchr_iter(b'\n', bytes).count();
    let lines = if bytes.last() == Some(&b'\n') {
        newlines
    } else {
        newlines + 1
    };
    lines.max(1)
}

struct ExtractedProgramTokens {
    tokens: TokenStream,
    function_spans: Vec<Span>,
    atomic_invocation_spans: Vec<Span>,
    literal_argument_spans: Vec<Span>,
}

fn extract_program_tokens(
    parser_source: &str,
    program: &Program<'_>,
    type_stripping: TypeStripping,
    skip_imports: bool,
    track_roles: bool,
) -> ExtractedProgramTokens {
    let mut extractor =
        TokenExtractor::new_with_roles(parser_source, type_stripping, skip_imports, track_roles);
    extractor.visit_program(program);
    ExtractedProgramTokens {
        tokens: extractor.tokens,
        function_spans: extractor.function_spans,
        atomic_invocation_spans: extractor.atomic_invocation_spans,
        literal_argument_spans: extractor.literal_argument_spans,
    }
}

#[cfg(test)]
mod tests;
