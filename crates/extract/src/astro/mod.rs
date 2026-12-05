//! Astro component frontmatter extraction.
//!
//! Extracts the TypeScript code between `---` delimiters in `.astro` files,
//! plus `<script src="...">` references and inline `<script>` import
//! statements from the template body. Astro bundles per-component client
//! scripts at build time when the script tag opts into Astro processing, so
//! both processed reference shapes must keep their targets reachable.

use std::path::Path;
use std::sync::LazyLock;

use oxc_allocator::Allocator;
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::{SourceType, Span};
use rustc_hash::FxHashSet;

use crate::asset_url::normalize_asset_url;
use crate::html::is_remote_url;
use crate::sfc::{SfcScript, SourceRegion, ranges_to_gaps};
use crate::source_map::ExtractionResult;
use crate::suppress_literals::{ScriptHost, parse_host_suppressions};
use crate::template_expression_scan::{
    TemplateScanMode, guarded_import_locals, import_declaration_ranges, merge_ranges,
    narrowable_import_locals, pos_in_ranges, record_unexplained_mentions,
    record_unexplained_script_mentions, recorded_member_pairs, scan_template_usage,
};
use crate::visitor::{
    ModuleInfoExtractor, extend_member_accesses, extend_whole_object_uses, push_member_tag_accesses,
};
use crate::{ImportInfo, ImportedName, MemberAccess, ModuleInfo};
use fallow_types::discover::FileId;

/// Regex to extract Astro frontmatter (content between `---` delimiters at file start).
static ASTRO_FRONTMATTER_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?s)\A\s*---[ \t]*\r?\n(?P<body>.*?\r?\n)---"));

mod blocks;
mod scripts;

static SCRIPT_PREFIX_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?i)<script\b"));
static SCRIPT_CLOSE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?i)</script>"));
static STYLE_PREFIX_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?i)<style\b"));
static STYLE_CLOSE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?i)</style>"));

/// Regex detecting and capturing a `src` attribute on a script tag.
static SRC_ATTR_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"(?i)(?:^|\s)src\s*=\s*["'](?P<src>[^"']+)["']"#));

/// Regex matching HTML comments for stripping before template scanning.
static HTML_COMMENT_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?s)<!--.*?-->"));

/// Regex matching JavaScript identifier tokens for template-usage scanning.
static TEMPLATE_IDENT_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"[A-Za-z_$][A-Za-z0-9_$]*"));

/// Regex matching the root identifier of an opening/closing markup tag
/// (`<Header`, `</Header`, `<ui.Card` -> `ui`). The capture stops at the first
/// non-identifier byte, so a dotted namespace tag yields its root binding.
static TEMPLATE_TAG_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"</?\s*([A-Za-z_$][A-Za-z0-9_$]*)"));

/// Regex matching an opening member-expression component tag (`<SC.Card`,
/// `<A.B.C`) and capturing its full dotted name. Opening tags only, so a paired
/// closing tag does not double-record. The whitespace allowance after `<`
/// mirrors `TEMPLATE_TAG_RE`, so every dotted tag whose root the used-name scan
/// credits also feeds the member-access stream (issue #2355).
static TEMPLATE_MEMBER_TAG_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r"<\s*([A-Za-z_$][A-Za-z0-9_$]*(?:\.[A-Za-z_$][A-Za-z0-9_$]*)+)")
});

/// Build the disjoint, ascending list of byte ranges to mask when scanning the
/// Astro template: whole `<script>` / `<style>` blocks (opening tag included)
/// and HTML comments. The three `find_iter` passes are concatenated (not
/// globally sorted, and their ranges overlap when e.g. an HTML comment wraps a
/// `<script>`), then merged into a non-overlapping ascending list so membership
/// can be tested by binary search (`pos_in_ranges`) instead of a linear scan
/// over every range per position. The merged union covers exactly the same byte
/// positions as the raw ranges, so masking decisions are byte-identical.
fn build_masked_ranges(template: &str) -> Vec<(usize, usize)> {
    let mut masked: Vec<(usize, usize)> = Vec::new();
    masked.extend(
        blocks::scan(template, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE))
            .into_iter()
            .map(|block| (block.start, block.end)),
    );
    masked.extend(
        blocks::scan(template, &STYLE_PREFIX_RE, Some(&STYLE_CLOSE_RE))
            .into_iter()
            .map(|block| (block.start, block.end)),
    );
    masked.extend(
        HTML_COMMENT_RE
            .find_iter(template)
            .map(|m| (m.start(), m.end())),
    );
    merge_ranges(masked)
}

/// Collect the set of identifier names that appear USED in the Astro template
/// markup, so the frontmatter semantic pass does not mark a template-only-used
/// import (a rendered `<Header/>` component, or a `{fmt(x)}` expression binding)
/// as unused. Only two genuine usage positions are credited: component tag roots
/// (`<Header>`, `<ui.Card>`) and identifiers inside `{ ... }` expression regions
/// (attribute values and text expressions). Raw text content is deliberately NOT
/// scanned, so prose that happens to spell a component name (`references Header`)
/// does not credit the import. `<script>` / `<style>` blocks and HTML comments
/// are masked first so their identifiers (client-script locals, CSS) never
/// credit a frontmatter import. The complement (a frontmatter import referenced
/// in NEITHER the frontmatter script NOR a tag/expression position) is the
/// genuinely-dead case the `unused-import` / `unrendered-component` arms surface.
/// `masked` is the template's `build_masked_ranges` result: positions inside it
/// are skipped rather than mutating the source (mutation would corrupt
/// multibyte UTF-8 inside a masked range).
fn collect_astro_template_used_names(
    template: &str,
    masked: &[(usize, usize)],
) -> FxHashSet<String> {
    let mut used = FxHashSet::default();
    if template.is_empty() {
        return used;
    }
    let is_masked = |pos: usize| pos_in_ranges(masked, pos);

    // Component tag roots.
    for cap in TEMPLATE_TAG_RE.captures_iter(template) {
        if let Some(root) = cap.get(1)
            && !is_masked(root.start())
        {
            used.insert(root.as_str().to_string());
        }
    }

    // Identifiers inside `{ ... }` expression regions.
    collect_brace_expression_idents(template, &is_masked, &mut used);

    // Identifiers inside `{ ... }` expressions in `<style>` and `<script>`
    // opening tag attributes (such as `set:html={CSS}` or `define:vars={{ a }}`).
    // Their opening tags are part of the masked block range above, so they are
    // scanned separately over `block.attrs` while keeping block bodies masked.
    collect_masked_tag_attr_expression_idents(template, &mut used);

    used
}

/// Given `open` = the index of a `{` byte in `bytes`, return the index of the
/// matching `}` (exclusive region end), or `bytes.len()` if unterminated. The
/// scan is string-aware so braces inside quoted strings do not shift the depth.
/// All boundary bytes (`{`, `}`, quotes, backslash) are ASCII, so the returned
/// index always lands on a char boundary.
fn brace_body_end(bytes: &[u8], open: usize) -> usize {
    let len = bytes.len();
    let mut depth = 1usize;
    let mut j = open + 1;
    let mut quote: Option<u8> = None;
    while j < len && depth > 0 {
        let c = bytes[j];
        if let Some(q) = quote {
            if c == b'\\' {
                j += 1; // skip the escaped byte
            } else if c == q {
                quote = None;
            }
        } else {
            match c {
                b'"' | b'\'' | b'`' => quote = Some(c),
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
        }
        j += 1;
    }
    // `j` is one past the matching `}` (or `len` if unterminated); the region body
    // excludes the closing brace.
    if depth == 0 { j - 1 } else { len }
}

/// Credit identifiers inside `{ ... }` expressions on `<style>` and `<script>`
/// opening tag attributes (e.g. `set:html={CSS}`, `is:inline src={URL}`,
/// `define:vars={{ a, b: c }}`, or `data-*={VAL}`). Those opening tags fall
/// within `(block.start, block.end)` masked by [`build_masked_ranges`] so
/// their CSS/JS bodies stay hidden from `extend_template_expression_usage`.
/// Scanning each non-commented, non-nested block's `attrs` slice separately
/// credits genuine frontmatter imports/props without exposing `<style>` or
/// `<script>` tag names as rendered components or bypassing #2355 guards.
fn collect_masked_tag_attr_expression_idents(template: &str, used: &mut FxHashSet<String>) {
    let comment_ranges: Vec<(usize, usize)> = HTML_COMMENT_RE
        .find_iter(template)
        .map(|m| (m.start(), m.end()))
        .collect();

    let mut candidate_blocks: Vec<blocks::Block> =
        blocks::scan(template, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE))
            .into_iter()
            .chain(blocks::scan(
                template,
                &STYLE_PREFIX_RE,
                Some(&STYLE_CLOSE_RE),
            ))
            .filter(|b| !pos_in_ranges(&comment_ranges, b.start))
            .collect();
    candidate_blocks.sort_unstable_by_key(|b| b.start);

    let mut covered_end = 0;
    for block in candidate_blocks {
        // Ignore a `<style>` inside a `<script>` body (or vice versa).
        if block.start < covered_end {
            continue;
        }
        covered_end = block.end;
        scan_tag_attr_brace_idents(template, block.attrs.start, block.attrs.end, used);
    }
}

/// Scan a `<style>` / `<script>` opening tag's `attrs` byte range for unquoted
/// `{ ... }` JSX expressions and insert identifier tokens into `used`. Static
/// quoted attribute literals (`title="{Literal}"`) are skipped.
fn scan_tag_attr_brace_idents(
    template: &str,
    start: usize,
    end: usize,
    used: &mut FxHashSet<String>,
) {
    let Some(bytes) = template.as_bytes().get(..end) else {
        return;
    };
    let mut i = start;
    let mut quote: Option<u8> = None;

    while let Some(&b) = bytes.get(i) {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if matches!(b, b'"' | b'\'') {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b != b'{' {
            i += 1;
            continue;
        }
        let brace_end = brace_body_end(bytes, i);
        if let Some(region) = template.get(i + 1..brace_end) {
            for token in TEMPLATE_IDENT_RE.find_iter(region) {
                used.insert(token.as_str().to_string());
            }
        }
        i = brace_end + 1;
    }
}

/// Collect every identifier inside each top-level `{ ... }` expression region of
/// the Astro markup. The scan is depth-counted and string-aware so object
/// literals (`{ class: x }`) and strings containing braces do not break region
/// boundaries. Region boundaries (`{`, `}`, and quote bytes) are ASCII, so the
/// `template.get(..)` slice always lands on char boundaries even when the region
/// body contains multibyte text.
fn collect_brace_expression_idents(
    template: &str,
    is_masked: &impl Fn(usize) -> bool,
    used: &mut FxHashSet<String>,
) {
    let bytes = template.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] != b'{' || is_masked(i) {
            i += 1;
            continue;
        }
        let start = i + 1;
        let region_end = brace_body_end(bytes, i);
        if let Some(region) = template.get(start..region_end) {
            for token in TEMPLATE_IDENT_RE.find_iter(region) {
                used.insert(token.as_str().to_string());
            }
        }
        i = region_end.max(start);
    }
}

/// Collect the body byte range (`{` exclusive, `}` exclusive) of every
/// top-level `{ ... }` expression region in the Astro markup, skipping
/// `<script>` / `<style>` / HTML-comment ranges. Mirrors
/// `collect_brace_expression_idents`'s scan but returns each region's position
/// (for re-parsing and for the completeness guard) instead of tokenizing
/// identifiers. See issues #1713 and #2355.
fn collect_template_expression_regions(
    template: &str,
    masked: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let mut regions = Vec::new();
    if template.is_empty() {
        return regions;
    }
    let bytes = template.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] != b'{' || pos_in_ranges(masked, i) {
            i += 1;
            continue;
        }
        let start = i + 1;
        let region_end = brace_body_end(bytes, i);
        if region_end > start {
            regions.push((start, region_end));
        }
        i = region_end.max(start);
    }
    regions
}

/// Collect the member accesses implied by member-expression component tags in
/// the Astro markup (`<SC.Card />` records `SC.Card`, `<A.B.C />` one access
/// per nesting level), skipping the same `<script>` / `<style>` / HTML-comment
/// ranges the used-name scan masks. The root credit from
/// `collect_astro_template_used_names` keeps the import binding alive; this
/// adds the member-level stream the JSX visitor records for `.tsx` (issue
/// #2348), so a namespace import rendered only through dotted tags narrows to
/// the members actually used instead of crediting nothing (entry files) or
/// everything (non-entry files). See issue #2355.
fn collect_template_member_tag_accesses(
    template: &str,
    masked: &[(usize, usize)],
) -> Vec<MemberAccess> {
    let mut accesses = Vec::new();
    if template.is_empty() {
        return accesses;
    }
    for cap in TEMPLATE_MEMBER_TAG_RE.captures_iter(template) {
        if let Some(name) = cap.get(1)
            && !pos_in_ranges(masked, name.start())
        {
            push_member_tag_accesses(&mut accesses, name.as_str());
        }
    }
    accesses
}

/// The frontmatter facts that a template region can read.
struct TemplateRegionContext {
    /// The element class of each frontmatter array binding, so a region can
    /// type a `{utils.map((util) => util.getter)}` callback param to the
    /// `const utils: Util[]` element class (issue #1713).
    array_element_types: rustc_hash::FxHashMap<String, String>,
    /// The frontmatter bindings that a template region can read.
    script: std::sync::Arc<crate::template_usage::ScriptBindingContext>,
}

impl TemplateRegionContext {
    fn from_frontmatter(extractor: &ModuleInfoExtractor) -> Self {
        let mut script = crate::template_usage::ScriptBindingContext::default();
        extractor.extend_script_binding_context(&mut script);
        Self {
            array_element_types: extractor.array_binding_element_types().clone(),
            script: std::sync::Arc::new(script),
        }
    }
}

/// Run the member-recording visitor over every Astro template `{ ... }`
/// expression region and append what it records to `info`: the member accesses
/// (`icon={SC.Moon}`, `{SC.helper()}`) and whole-object uses (`{...SC}`,
/// `Object.keys(SC)`) the visitor records for `.tsx`, plus the class-qualified
/// iteration credits (`{utils.map((util) => util.getter)}` resolves to
/// `Util.getter` through the seeded frontmatter element types, issue #1713).
/// Each region is parsed as a standalone TSX expression (Astro template
/// expressions contain JSX) and visited by its own extractor. The other facts
/// of the region (calls, dynamic imports, security sinks) merge into `info`
/// through `merge_into`, the same merge that SFC scripts use, with each span
/// at the region start. A bare mention of a frontmatter import binding inside a
/// parsed region (`all={SC}`) is the one shape the visitor does not record as
/// a whole-object use, so the text scan adds it.
///
/// Returns the byte ranges of the regions the parser accepted. Inside those,
/// every mention of an import binding is either a member access the visitor
/// recorded or a whole-object use the text scan recorded, so they count as
/// structurally understood for the completeness guard
/// (`extend_unexplained_template_mentions`). A region the parser rejects is
/// left out: its mentions stay unexplained and keep their bindings on the
/// mark-all path. See issue #2355.
fn extend_template_expression_usage(
    info: &mut ModuleInfo,
    template: &str,
    template_offset: usize,
    regions: &[(usize, usize)],
    context: &TemplateRegionContext,
    html_template_assets: &mut Vec<(String, crate::html::AssetRefKind)>,
) -> Vec<(usize, usize)> {
    let mut parsed_regions = Vec::with_capacity(regions.len());
    if regions.is_empty() {
        return parsed_regions;
    }
    let import_locals: FxHashSet<&str> = info
        .imports
        .iter()
        .map(|import| import.local_name.as_str())
        .collect();
    let mut accesses = Vec::new();
    let mut whole_object_uses = Vec::new();
    let mut region_extractors = Vec::new();
    for &(start, end) in regions {
        let Some(region) = template.get(start..end) else {
            continue;
        };
        let region = region.trim();
        if region.is_empty() {
            continue;
        }
        // Wrap as a parenthesized expression statement so the region parses as a
        // valid TSX program. Spans are irrelevant: only span-less name pairs are
        // drained.
        let wrapped = format!("({region});");
        if !crate::nesting::fragment_within_limits(&wrapped) {
            continue;
        }
        let allocator = Allocator::default();
        let parser_return = Parser::new(&allocator, &wrapped, SourceType::tsx()).parse();
        if parser_return.fatal_error || !parser_return.diagnostics.is_empty() {
            continue;
        }
        let mut extractor = ModuleInfoExtractor::new();
        extractor.seed_array_binding_element_types(&context.array_element_types);
        extractor.use_script_binding_context(std::sync::Arc::clone(&context.script), &[]);
        extractor.visit_program(&parser_return.program);
        scan_template_usage(
            region,
            &import_locals,
            TemplateScanMode::AstroParsedRegion,
            &mut accesses,
            &mut whole_object_uses,
        );
        let (visited_accesses, visited_whole_object_uses) =
            extractor.take_template_expression_usage();
        accesses.extend(visited_accesses);
        whole_object_uses.extend(visited_whole_object_uses);
        extractor.clear_script_only_facts();
        let anchor = u32::try_from(template_offset + start).unwrap_or(u32::MAX);
        extractor.remap_spans_with(|_| Span::new(anchor, anchor));
        region_extractors.push(extractor);
        parsed_regions.push((start, end));
    }
    for mut extractor in region_extractors {
        html_template_assets.append(&mut extractor.take_html_template_assets());
        extractor.merge_into(info);
    }
    extend_member_accesses(info, accesses);
    extend_whole_object_uses(info, whole_object_uses);
    parsed_regions
}

/// Completeness guard for the template-sourced access stream (issue #2355).
///
/// Namespace-import (and CSS-module, enum, class member) narrowing trusts the
/// member-access stream: one recorded access from a non-entry consumer narrows
/// the target to the accessed members, so every mention of a binding the
/// structured passes did not see would turn a used sibling into a finding. The
/// structured passes cover exactly two kinds of span: component tag roots
/// outside the masked ranges (the tag scans) and `{ ... }` regions the parser
/// accepted (the region visitor plus the bare-mention scan). Every other
/// mention of a frontmatter import binding in the raw template text, including
/// the masked `<script>` / `<style>` blocks and their opening-tag directives
/// (`define:vars={{ accent: NS.accent }}`, `set:html={NS.code}`), HTML
/// comments, attribute strings, text content, and regions the parser rejected,
/// records a whole-object use so the graph keeps mark-all crediting for that
/// binding. Together with `extend_unexplained_frontmatter_mentions` this
/// covers the whole file, so narrowing applies only when every mention was
/// structurally understood; any unmodelled shape degrades to over-credit.
fn extend_unexplained_template_mentions(
    info: &mut ModuleInfo,
    template: &str,
    masked: &[(usize, usize)],
    parsed_regions: Vec<(usize, usize)>,
) {
    let guarded = guarded_import_locals(&info.imports);
    if guarded.is_empty() || template.is_empty() {
        return;
    }
    let mut explained = parsed_regions;
    explained.extend(
        TEMPLATE_TAG_RE
            .captures_iter(template)
            .filter_map(|cap| cap.get(1))
            .filter(|root| !pos_in_ranges(masked, root.start()))
            .map(|root| (root.start(), root.end())),
    );
    let explained = merge_ranges(explained);
    let mut whole_object_uses = Vec::new();
    record_unexplained_mentions(template, &guarded, &explained, &mut whole_object_uses);
    extend_whole_object_uses(info, whole_object_uses);
}

/// Script-side completeness guard (issue #2355), the frontmatter half of
/// `extend_unexplained_template_mentions`. The visitor parsed the frontmatter,
/// but it records a bare import binding as a whole-object use only for an
/// allow-list of positions, so an alias (`const N = NS`), a cast (`NS as T`),
/// a call argument (`pick(NS)`), `Object.assign({}, NS)`, an array literal
/// (`[NS]`), or a props object (`{ all: NS }`) would leave the binding free to
/// narrow to its dotted accesses and report the members reached through the
/// copy. Every mention of a namespace or CSS-module binding (the bindings the
/// graph narrows exports for) in the frontmatter outside its own import
/// declaration that is not a dotted access the visitor recorded therefore
/// records a whole-object use; class and enum bindings keep the visitor's
/// member crediting, since a type annotation or `new` expression names them
/// bare in ordinary code. Runs after the template passes so the recorded pairs
/// cover the whole file.
fn extend_unexplained_frontmatter_mentions(info: &mut ModuleInfo, frontmatter: Option<&SfcScript>) {
    let Some(script) = frontmatter else {
        return;
    };
    let mut whole_object_uses = Vec::new();
    {
        let guarded = narrowable_import_locals(&info.imports);
        if guarded.is_empty() || script.body.is_empty() {
            return;
        }
        let recorded = recorded_member_pairs(&info.member_accesses, &guarded);
        let excluded = import_declaration_ranges(&info.imports);
        record_unexplained_script_mentions(
            &script.body,
            script.byte_offset,
            &guarded,
            &excluded,
            &recorded,
            &mut whole_object_uses,
        );
    }
    extend_whole_object_uses(info, whole_object_uses);
}

/// Extract frontmatter from an Astro component.
pub fn extract_astro_frontmatter(source: &str) -> Option<SfcScript> {
    ASTRO_FRONTMATTER_RE.captures(source).map(|cap| {
        let body_match = cap.name("body");
        SfcScript {
            body: body_match.map_or("", |m| m.as_str()).to_string(),
            is_typescript: true, // Astro frontmatter is always TS-compatible
            is_jsx: false,
            byte_offset: body_match.map_or(0, |m| m.start()),
            src: None,
            src_span: None,
            is_setup: false,
            is_context_module: false,
            generic_attr: None,
        }
    })
}

/// Extract Astro template markup regions while preserving original byte offsets.
///
/// Frontmatter, `<script>` blocks, `<style>` blocks, and HTML comments are
/// excluded. Inline scripts are deliberately not tokenized as markup; script
/// handling stays with the Astro extraction path that understands processed
/// Astro client scripts.
#[must_use]
pub fn extract_astro_template_regions(source: &str) -> Vec<SourceRegion> {
    let mut ranges = Vec::new();
    if let Some(frontmatter) = ASTRO_FRONTMATTER_RE.find(source) {
        ranges.push((frontmatter.start(), frontmatter.end()));
    }
    ranges.extend(
        blocks::scan(source, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE))
            .into_iter()
            .map(|block| (block.start, block.end)),
    );
    ranges.extend(
        blocks::scan(source, &STYLE_PREFIX_RE, Some(&STYLE_CLOSE_RE))
            .into_iter()
            .map(|block| (block.start, block.end)),
    );
    ranges.extend(
        HTML_COMMENT_RE
            .find_iter(source)
            .map(|m| (m.start(), m.end())),
    );
    ranges.sort_unstable_by_key(|(start, _)| *start);
    ranges_to_gaps(source, &ranges)
}

/// Extract Astro `<style>` block bodies while preserving original byte offsets.
#[must_use]
pub fn extract_astro_style_regions(source: &str) -> Vec<SourceRegion> {
    let comment_ranges: Vec<(usize, usize)> = HTML_COMMENT_RE
        .find_iter(source)
        .map(|m| (m.start(), m.end()))
        .collect();

    blocks::scan(source, &STYLE_PREFIX_RE, Some(&STYLE_CLOSE_RE))
        .into_iter()
        .filter(|block| !pos_in_ranges(&comment_ranges, block.start))
        .filter_map(|block| {
            let text = &source[block.body.clone()];
            if text.trim().is_empty() {
                return None;
            }
            Some(SourceRegion {
                body: text.to_string(),
                byte_offset: block.body.start,
            })
        })
        .collect()
}

pub(crate) fn is_astro_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext == "astro")
}

struct AstroFrontmatterAnalysis {
    degradation: crate::parse_degradation::ParseDegradation,
    extractor: ModuleInfoExtractor,
    semantic_usage: crate::parse::SemanticUsage,
    props_harvest: crate::sfc_props::DefinePropsHarvest,
    complexity: Vec<fallow_types::extract::FunctionComplexity>,
}

/// Parse an Astro file by extracting the frontmatter section, plus any
/// `<script src="...">` references and inline `<script>` import statements
/// in the template body.
#[cfg(test)]
fn parse_astro_to_module(
    file_id: FileId,
    source: &str,
    content_hash: u64,
    need_complexity: bool,
) -> ModuleInfo {
    parse_astro_to_module_with_mode(
        file_id,
        source,
        content_hash,
        need_complexity,
        crate::module_parse::ExtractionGates::STANDARD,
    )
}

/// Merge the contracts of the frontmatter script and of the template callers
/// into the module.
fn apply_component_contracts(
    info: &mut ModuleInfo,
    frontmatter_contracts: fallow_types::extract::ComponentContractFacts,
    template: &str,
    masked: &[(usize, usize)],
    (frontmatter_offset, template_offset): (usize, usize),
) {
    crate::component_contracts::merge(
        &mut info.component_contracts,
        frontmatter_contracts,
        frontmatter_offset as u32,
        Some(fallow_types::extract::ComponentFramework::Astro),
    );
    let mut caller_source = template.as_bytes().to_vec();
    for &(start, end) in masked {
        caller_source[start..end].fill(b' ');
    }
    let Ok(caller_source) = std::str::from_utf8(&caller_source) else {
        return;
    };
    let callers = crate::sfc_template::component_contracts::collect(
        caller_source,
        &info.imports,
        fallow_types::extract::ComponentFramework::Astro,
        template_offset as u32,
        info.component_contracts
            .as_deref()
            .map_or(&[], |facts| facts.spread_bindings.as_slice()),
        info.component_contracts
            .as_deref()
            .map_or(&[], |facts| facts.aliases.as_slice()),
    );
    crate::component_contracts::merge(&mut info.component_contracts, callers, 0, None);
}

pub(crate) fn parse_astro_to_module_with_mode(
    file_id: FileId,
    source: &str,
    content_hash: u64,
    need_complexity: bool,
    gates: crate::module_parse::ExtractionGates,
) -> ModuleInfo {
    let parsed_suppressions = parse_host_suppressions(ScriptHost::Astro, source);
    let line_offsets = fallow_types::extract::compute_line_offsets(source);

    let frontmatter = extract_astro_frontmatter(source);
    let template_offset = frontmatter
        .as_ref()
        .map_or(0, |script| script.byte_offset + script.body.len());
    let template = source.get(template_offset..).unwrap_or("");
    // `<script>` / `<style>` blocks and HTML comments, shared by every template
    // scan below.
    let masked = build_masked_ranges(template);

    // Names used in the template markup (rendered components, expression
    // bindings). Passed to the frontmatter semantic pass so a template-only-used
    // import is not falsely classified as an unused binding.
    let template_used = collect_astro_template_used_names(template, &masked);

    let frontmatter_offset = frontmatter.as_ref().map_or(0, |script| script.byte_offset);

    let AstroFrontmatterAnalysis {
        mut degradation,
        mut extractor,
        mut semantic_usage,
        props_harvest,
        complexity: frontmatter_complexity,
    } = analyze_astro_frontmatter(
        frontmatter.as_ref(),
        &template_used,
        need_complexity,
        &line_offsets,
        gates,
    );

    degradation.merge(extend_imports_from_template(
        &mut extractor,
        template,
        template_offset,
        gates,
    ));

    // Capture the frontmatter facts that the template regions read before
    // `into_module_info` consumes the extractor (issue #1713).
    let region_context = TemplateRegionContext::from_frontmatter(&extractor);
    // The list needs the imports of the markup expressions too, so it is
    // computed after the expression pass below.
    let mut html_template_assets = extractor.take_html_template_assets();

    let mut info = extractor.into_module_info(file_id, content_hash, parsed_suppressions);
    degradation.apply_to(&mut info);
    crate::visitor::mark_template_callers(&mut info);
    if gates.component_contracts {
        apply_component_contracts(
            &mut info,
            std::mem::take(&mut semantic_usage.component_contracts),
            template,
            &masked,
            (frontmatter_offset, template_offset),
        );
    }

    // Member-expression component tags (`<SC.Card />`) feed the same
    // member-access stream namespace narrowing reads for `.tsx` (issue #2355).
    extend_member_accesses(
        &mut info,
        collect_template_member_tag_accesses(template, &masked),
    );
    // The `{ ... }` expression regions add the expression accesses (issue #2355)
    // and carry the iteration credits of issue #1713; the pass is unconditional
    // because narrowing on a partial stream turns used members into findings.
    let parsed_regions = extend_template_expression_usage(
        &mut info,
        template,
        template_offset,
        &collect_template_expression_regions(template, &masked),
        &region_context,
        &mut html_template_assets,
    );
    info.runtime_stylesheet_urls =
        crate::html::runtime_stylesheet_urls_of_links(&html_template_assets, &info.imports);
    // Every mention the two passes above did not classify keeps its binding on
    // the mark-all path (issue #2355), in the markup and in the frontmatter.
    extend_unexplained_template_mentions(&mut info, template, &masked, parsed_regions);
    extend_unexplained_frontmatter_mentions(&mut info, frontmatter.as_ref());
    // Astro-only: thread the frontmatter binding usage onto the module so
    // `referenced_import_bindings` (derived from `imports` minus
    // `unused_import_bindings` in `release_resolution_payload`) reflects ACTUAL
    // use. `auto_import_candidates` is intentionally left empty: Astro has no
    // Nuxt-style convention auto-import, so seeding it would be inert at best.
    info.unused_import_bindings = semantic_usage.import_binding_usage.unused;
    info.type_referenced_import_bindings = semantic_usage.import_binding_usage.type_referenced;
    info.value_referenced_import_bindings = semantic_usage.import_binding_usage.value_referenced;
    crate::parse::append_declaration_merge_facts(
        &mut info.semantic_facts,
        semantic_usage.declaration_merges,
        frontmatter_offset as u32,
    );
    apply_astro_props(
        &mut info,
        props_harvest,
        &template_used,
        template,
        frontmatter_offset,
    );
    // Health complexity (only when requested): the frontmatter functions (scored
    // above), the functions of each inline `<script>` block, plus a synthetic
    // `<template>` entry for the markup `{ ... }` expression / iteration
    // complexity, mirroring the Vue/Svelte synthetic template entry. Folds into
    // the existing complexity aggregate; no new rule.
    info.complexity.extend(frontmatter_complexity);
    if need_complexity {
        info.complexity
            .extend(scripts::compute_script_block_complexity(
                template,
                template_offset,
                &line_offsets,
            ));
        info.complexity
            .extend(crate::template_complexity::compute_astro_template_complexity(source));
    }
    info.line_offsets = line_offsets;
    crate::component_contracts::attach_sfc_default_export(&mut info);
    info
}

fn analyze_astro_frontmatter(
    frontmatter: Option<&SfcScript>,
    template_used: &FxHashSet<String>,
    need_complexity: bool,
    line_offsets: &[u32],
    gates: crate::module_parse::ExtractionGates,
) -> AstroFrontmatterAnalysis {
    let Some(script) =
        frontmatter.filter(|script| crate::nesting::fragment_within_limits(&script.body))
    else {
        return empty_astro_frontmatter_analysis();
    };
    let source_type = SourceType::ts();
    let allocator = Allocator::default();
    let parser_return = Parser::new(&allocator, &script.body, source_type)
        .with_options(crate::parse_options::astro_frontmatter_parse_options())
        .parse();
    let mut extractor = ModuleInfoExtractor::new();
    extractor.skip_security = !gates.security;
    extractor.set_top_level_is_component_body(true);
    extractor.set_template_reads_root(true);
    extractor.visit_program(&parser_return.program);
    let semantic_usage = crate::parse::compute_semantic_usage_for_extractor_with_mode(
        &parser_return.program,
        &mut extractor,
        template_used,
        gates,
    );
    let extraction = ExtractionResult::contiguous(&script.body, script.byte_offset);
    extractor.remap_spans_with(|span| extraction.remap_span(span));
    let props_harvest = crate::sfc_props::harvest_astro_props(&parser_return.program);
    let complexity = if need_complexity {
        crate::sfc::translate_script_complexity(script, &parser_return.program, line_offsets)
    } else {
        Vec::new()
    };
    AstroFrontmatterAnalysis {
        degradation: crate::parse_degradation::ParseDegradation::from_parser(&parser_return),
        extractor,
        semantic_usage,
        props_harvest,
        complexity,
    }
}

fn empty_astro_frontmatter_analysis() -> AstroFrontmatterAnalysis {
    AstroFrontmatterAnalysis {
        degradation: crate::parse_degradation::ParseDegradation::default(),
        extractor: ModuleInfoExtractor::new(),
        semantic_usage: crate::parse::SemanticUsage::default(),
        props_harvest: crate::sfc_props::DefinePropsHarvest::default(),
        complexity: Vec::new(),
    }
}

/// Thread the harvested Astro `Props` declaration + `Astro.props` usage onto the
/// module: copy the abstain flags, remap each prop span onto the `.astro` source,
/// and set `used_in_template` from the template-usage scan. A template spread
/// `{...Astro.props}` forwards every prop opaquely, so it sets the whole-file
/// fallthrough abstain (the markup analog of a script-side whole-object use).
fn apply_astro_props(
    info: &mut ModuleInfo,
    harvest: crate::sfc_props::DefinePropsHarvest,
    template_used: &FxHashSet<String>,
    template: &str,
    frontmatter_offset: usize,
) {
    if harvest.has_unharvestable_props {
        info.has_unharvestable_props = true;
    }
    if harvest.has_props_attrs_fallthrough || template.contains("...Astro.props") {
        info.has_props_attrs_fallthrough = true;
    }
    for mut prop in harvest.props {
        prop.span_start = prop
            .span_start
            .saturating_add(u32::try_from(frontmatter_offset).unwrap_or(u32::MAX));
        prop.used_in_template =
            template_used.contains(&prop.local) || template_used.contains(&prop.name);
        if let Some(facts) = &mut info.component_contracts {
            for declaration in facts
                .declarations
                .iter_mut()
                .filter(|declaration| declaration.name == prop.name)
            {
                declaration.is_used |= prop.used_in_script || prop.used_in_template;
                declaration.incomplete |= info.has_props_attrs_fallthrough;
            }
        }
        info.component_props.push(prop);
    }
}

/// Append imports discovered in the Astro template body: `<script src="...">`
/// references and ESM `import` statements inside inline `<script>` blocks.
fn extend_imports_from_template(
    extractor: &mut ModuleInfoExtractor,
    template: &str,
    template_offset: usize,
    gates: crate::module_parse::ExtractionGates,
) -> crate::parse_degradation::ParseDegradation {
    if template.is_empty() {
        return crate::parse_degradation::ParseDegradation::default();
    }

    let comment_ranges: Vec<(usize, usize)> = HTML_COMMENT_RE
        .find_iter(template)
        .map(|m| (m.start(), m.end()))
        .collect();

    extend_processed_script_src_imports(
        &mut extractor.imports,
        template,
        template_offset,
        &comment_ranges,
    );
    extend_inline_script_imports(extractor, template, template_offset, &comment_ranges, gates)
}

/// Append `<script src="...">` processed-script references from the template.
fn extend_processed_script_src_imports(
    imports: &mut Vec<ImportInfo>,
    template: &str,
    template_offset: usize,
    comment_ranges: &[(usize, usize)],
) {
    for open in blocks::scan(template, &SCRIPT_PREFIX_RE, None) {
        if pos_in_ranges(comment_ranges, open.start) {
            continue;
        }
        let attrs = &template[open.attrs.clone()];
        if let Some((raw, source_span)) = processed_script_src_with_span(attrs, open.attrs.start) {
            let tag_span = Span::new(
                (template_offset + open.start) as u32,
                (template_offset + open.end) as u32,
            );
            imports.push(ImportInfo {
                source: normalize_asset_url(raw),
                imported_name: ImportedName::SideEffect,
                local_name: String::new(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: tag_span,
                source_span: Span::new(
                    template_offset as u32 + source_span.start,
                    template_offset as u32 + source_span.end,
                ),
                statement_span: Span::default(),
            });
        }
    }
}

/// Append ESM `import` statements found in attribute-free inline `<script>`
/// blocks of the template, remapping spans onto the SFC source.
fn extend_inline_script_imports(
    extractor: &mut ModuleInfoExtractor,
    template: &str,
    template_offset: usize,
    comment_ranges: &[(usize, usize)],
    gates: crate::module_parse::ExtractionGates,
) -> crate::parse_degradation::ParseDegradation {
    let mut degradation = crate::parse_degradation::ParseDegradation::default();
    for open in blocks::scan(template, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE)) {
        if pos_in_ranges(comment_ranges, open.start) {
            continue;
        }
        let attrs = &template[open.attrs.clone()];
        if !attrs.trim().is_empty() {
            continue;
        }
        let body = &template[open.body.clone()];
        if body.trim().is_empty() || !crate::nesting::fragment_within_limits(body) {
            continue;
        }

        let allocator = Allocator::default();
        let parser_return = Parser::new(&allocator, body, SourceType::ts()).parse();
        degradation.merge(crate::parse_degradation::ParseDegradation::from_parser(
            &parser_return,
        ));
        let mut inline_extractor = ModuleInfoExtractor::new();
        inline_extractor.visit_program(&parser_return.program);
        if gates.mode == fallow_types::shared_state::ExtractionMode::SharedState {
            crate::parse::compute_semantic_usage_for_extractor_with_mode(
                &parser_return.program,
                &mut inline_extractor,
                &FxHashSet::default(),
                gates,
            );
        }
        let extraction = ExtractionResult::contiguous(body, template_offset + open.body.start);
        inline_extractor.remap_spans_with(|span| extraction.remap_span(span));
        extractor.append_shared_state_imports(inline_extractor);
    }
    degradation
}

fn processed_script_src_with_span(attrs: &str, attrs_start: usize) -> Option<(&str, Span)> {
    let cap = SRC_ATTR_RE.captures(attrs)?;
    let src_match = cap.name("src")?;
    let src = src_match.as_str().trim();
    if src.is_empty() || is_remote_url(src) {
        return None;
    }

    let without_src = SRC_ATTR_RE.replace(attrs, "");
    let extra_attrs = without_src.trim();
    let extra_attrs = extra_attrs.strip_suffix('/').unwrap_or(extra_attrs).trim();
    if !extra_attrs.is_empty() {
        return None;
    }

    Some((
        src,
        Span::new(
            (attrs_start + src_match.start()) as u32,
            (attrs_start + src_match.end()) as u32,
        ),
    ))
}

// Astro tests use regex-based frontmatter extraction.
#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    #[test]
    fn repeated_unclosed_astro_attributes_remain_fast() {
        use std::time::{Duration, Instant};

        let source = "<style'<style>x</style>'".repeat(20_000);
        let start = Instant::now();
        let styles = extract_astro_style_regions(&source);
        let template = extract_astro_template_regions(&source);
        assert_eq!(styles.len(), 20_000);
        assert_eq!(styles[0].body, "x");
        assert_eq!(styles[0].byte_offset, 14);
        assert_eq!(template[0].body, "<style'");
        assert_eq!(template[0].byte_offset, 0);
        assert!(
            start.elapsed() < Duration::from_secs(25),
            "repeated unclosed Astro attributes exceeded the extraction budget"
        );
    }

    #[test]
    fn astro_regions_preserve_quoted_delimiters_and_unicode_tag_boundaries() {
        let source =
            "<styleé>skip</style>é<style media='x > y'>.item{}</style><ſtyle>x{}</ſtyle><style";
        let styles = extract_astro_style_regions(source);
        assert_eq!(
            styles
                .iter()
                .map(|region| (region.body.as_str(), region.byte_offset))
                .collect::<Vec<_>>(),
            vec![(".item{}", 44), ("x{}", 67)]
        );
        let template = extract_astro_template_regions(source);
        assert_eq!(
            template
                .iter()
                .map(|region| (region.body.as_str(), region.byte_offset))
                .collect::<Vec<_>>(),
            vec![("<styleé>skip</style>é", 0), ("<style", 79)]
        );
    }

    #[test]
    fn is_astro_file_positive() {
        assert!(is_astro_file(Path::new("Layout.astro")));
    }

    #[test]
    fn is_astro_file_rejects_vue() {
        assert!(!is_astro_file(Path::new("App.vue")));
    }

    #[test]
    fn is_astro_file_rejects_ts() {
        assert!(!is_astro_file(Path::new("utils.ts")));
    }

    #[test]
    fn is_astro_file_rejects_mdx() {
        assert!(!is_astro_file(Path::new("post.mdx")));
    }

    #[test]
    fn extracts_frontmatter_body() {
        let source = "---\nimport Layout from '../layouts/Layout.astro';\nconst title = 'Hi';\n---\n<Layout />";
        let script = extract_astro_frontmatter(source);
        assert!(script.is_some());
        let script = script.unwrap();
        assert!(script.body.contains("import Layout"));
        assert!(script.body.contains("const title"));
    }

    #[test]
    fn frontmatter_is_always_typescript() {
        let source = "---\nconst x = 1;\n---\n<div />";
        let script = extract_astro_frontmatter(source).unwrap();
        assert!(script.is_typescript);
    }

    #[test]
    fn frontmatter_is_not_jsx() {
        let source = "---\nconst x = 1;\n---\n<div />";
        let script = extract_astro_frontmatter(source).unwrap();
        assert!(!script.is_jsx);
    }

    #[test]
    fn frontmatter_has_no_src() {
        let source = "---\nconst x = 1;\n---\n<div />";
        let script = extract_astro_frontmatter(source).unwrap();
        assert!(script.src.is_none());
    }

    #[test]
    fn no_frontmatter_returns_none() {
        let source = "<div>No frontmatter here</div>";
        assert!(extract_astro_frontmatter(source).is_none());
    }

    #[test]
    fn no_frontmatter_just_html() {
        let source = "<html><body><h1>Hello</h1></body></html>";
        assert!(extract_astro_frontmatter(source).is_none());
    }

    #[test]
    fn empty_frontmatter() {
        let source = "---\n\n---\n<div />";
        let script = extract_astro_frontmatter(source);
        assert!(script.is_some());
        let body = script.unwrap().body;
        assert!(body.trim().is_empty());
    }

    #[test]
    fn only_first_frontmatter_pair() {
        let source = "---\nconst first = true;\n---\n<div />\n---\nconst second = true;\n---\n";
        let script = extract_astro_frontmatter(source);
        assert!(script.is_some());
        let body = script.unwrap().body;
        assert!(body.contains("first"));
        assert!(!body.contains("second"));
    }

    #[test]
    fn byte_offset_points_to_body() {
        let source = "---\nconst x = 1;\n---\n<div />";
        let script = extract_astro_frontmatter(source).unwrap();
        let offset = script.byte_offset;
        assert!(source[offset..].starts_with("const x = 1;"));
    }

    #[test]
    fn leading_whitespace_before_frontmatter() {
        let source = "  \n---\nconst x = 1;\n---\n<div />";
        let script = extract_astro_frontmatter(source);
        assert!(script.is_some());
        assert!(script.unwrap().body.contains("const x = 1;"));
    }

    #[test]
    fn frontmatter_with_type_annotations() {
        let source = "---\ninterface Props { title: string; }\nconst { title } = Astro.props as Props;\n---\n<h1>{title}</h1>";
        let script = extract_astro_frontmatter(source);
        assert!(script.is_some());
        let body = script.unwrap().body;
        assert!(body.contains("interface Props"));
        assert!(body.contains("Astro.props"));
    }

    #[test]
    fn frontmatter_with_multiline_imports() {
        let source = "---\nimport {\n  Component,\n  Fragment\n} from 'react';\n---\n<Component />";
        let script = extract_astro_frontmatter(source).unwrap();
        assert!(script.body.contains("Component"));
        assert!(script.body.contains("Fragment"));
    }

    #[test]
    fn frontmatter_with_crlf_line_endings() {
        let source = "---\r\nexport const x = 1;\r\n---\r\n<div />";
        let script = extract_astro_frontmatter(source);
        assert!(script.is_some());
        assert!(script.unwrap().body.contains("export const x = 1;"));
    }

    #[test]
    fn frontmatter_not_at_start_returns_none() {
        let source = "<div />\n---\nconst x = 1;\n---\n";
        assert!(extract_astro_frontmatter(source).is_none());
    }

    #[test]
    fn frontmatter_dashes_in_body_not_confused() {
        let source = "---\nconst x = '---';\nconst y = 2;\n---\n<div />";
        let script = extract_astro_frontmatter(source);
        assert!(script.is_some());
        let body = script.unwrap().body;
        assert!(body.contains("const x = '---';"));
    }

    #[test]
    fn parse_astro_to_module_no_frontmatter() {
        let info = parse_astro_to_module(FileId(0), "<div>Hello</div>", 42, false);
        assert!(info.imports.is_empty());
        assert!(info.exports.is_empty());
        assert_eq!(info.content_hash, 42);
        assert_eq!(info.file_id, FileId(0));
    }

    #[test]
    fn parse_astro_to_module_with_imports() {
        let source = "---\nimport { ref } from 'vue';\nconst x = ref(0);\n---\n<div />";
        let info = parse_astro_to_module(FileId(1), source, 99, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "vue");
        assert_eq!(info.file_id, FileId(1));
        assert_eq!(info.content_hash, 99);
    }

    #[test]
    fn parse_astro_to_module_has_line_offsets() {
        let source = "---\nconst x = 1;\n---\n<div />";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert!(!info.line_offsets.is_empty());
    }

    #[test]
    fn parse_astro_to_module_has_suppressions() {
        let source = "---\n// fallow-ignore-file\nconst x = 1;\n---\n<div />";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert!(!info.suppressions.is_empty());
        assert_eq!(info.suppressions[0].line, 0);
    }

    #[test]
    fn is_astro_file_rejects_svelte() {
        assert!(!is_astro_file(Path::new("Component.svelte")));
    }

    #[test]
    fn is_astro_file_rejects_no_extension() {
        assert!(!is_astro_file(Path::new("Makefile")));
    }

    #[test]
    fn parse_astro_template_script_src_relative() {
        let source = "---\nconst x = 1;\n---\n<script src=\"./client.ts\"></script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./client.ts");
    }

    #[test]
    fn parse_astro_template_script_src_parent_relative() {
        let source = "---\n---\n<script src=\"../scripts/foo.ts\"></script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "../scripts/foo.ts");
    }

    #[test]
    fn parse_astro_template_script_src_bare_normalized() {
        let source = "---\n---\n<script src=\"client.ts\"></script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./client.ts");
    }

    #[test]
    fn parse_astro_template_script_src_skips_remote() {
        let source = "---\n---\n<script src=\"https://cdn.example.com/lib.js\"></script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert!(info.imports.is_empty());
    }

    #[test]
    fn parse_astro_template_script_src_multiline_attrs() {
        let source = "---\n---\n<script\n  src=\"./client.ts\"\n></script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./client.ts");
    }

    #[test]
    fn parse_astro_template_script_src_with_extra_attrs_is_unprocessed() {
        let source = "---\n---\n<script type=\"module\" src=\"./client.ts\"></script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert!(info.imports.is_empty());
    }

    #[test]
    fn parse_astro_template_inline_script_import() {
        let source = "---\n---\n<script>\n  import '../scripts/bar';\n</script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "../scripts/bar");
        assert!(matches!(
            info.imports[0].imported_name,
            crate::ImportedName::SideEffect
        ));
    }

    #[test]
    fn parse_astro_template_inline_script_named_import() {
        let source = "---\n---\n<script>\n  import { foo } from '../utils';\n  foo();\n</script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "../utils");
    }

    #[test]
    fn parse_astro_template_inline_script_typescript_syntax() {
        let source = "---\n---\n<script>\n  import { foo } from '../utils';\n  const x: number = foo();\n</script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "../utils");
    }

    #[test]
    fn parse_astro_template_inline_script_with_attributes_is_unprocessed() {
        let source = "---\n---\n<script is:inline>\n  import '../scripts/bar';\n</script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert!(info.imports.is_empty());
    }

    #[test]
    fn parse_astro_template_type_module_inline_script_is_unprocessed() {
        let source = "---\n---\n<script type=\"module\">\n  import '../scripts/bar';\n</script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert!(info.imports.is_empty());
    }

    #[test]
    fn parse_astro_template_skips_inline_body_when_src_present() {
        let source = "---\n---\n<script src=\"./client.ts\">import 'should-be-ignored';</script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./client.ts");
    }

    #[test]
    fn parse_astro_template_combined_src_and_inline() {
        let source = "---\nconst title = \"Hi\";\n---\n\
                      <html><body>\n\
                      <h1>{title}</h1>\n\
                      <script src=\"../scripts/foo.ts\"></script>\n\
                      <script>\n  import '../scripts/bar';\n</script>\n\
                      </body></html>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
        assert!(sources.contains(&"../scripts/foo.ts"));
        assert!(sources.contains(&"../scripts/bar"));
    }

    #[test]
    fn parse_astro_template_multiple_inline_scripts() {
        let source = "---\n---\n\
                      <script>\n  import '../a';\n</script>\n\
                      <script>\n  import '../b';\n</script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
        assert!(sources.contains(&"../a"));
        assert!(sources.contains(&"../b"));
    }

    #[test]
    fn parse_astro_template_skips_commented_out_script_src() {
        let source = "---\n---\n<!-- <script src=\"./old.ts\"></script> -->\n<script src=\"./new.ts\"></script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./new.ts");
    }

    #[test]
    fn parse_astro_template_skips_commented_out_inline_script() {
        let source = "---\n---\n<!-- <script>\n  import '../old';\n</script> -->\n<script>\n  import '../new';\n</script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
        assert!(sources.contains(&"../new"));
        assert!(!sources.contains(&"../old"));
    }

    #[test]
    fn parse_astro_template_no_frontmatter_with_script() {
        let source = "<html><body><script src=\"./client.ts\"></script></body></html>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./client.ts");
    }

    #[test]
    fn parse_astro_template_empty_inline_script_is_skipped() {
        let source = "---\n---\n<script></script>";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert!(info.imports.is_empty());
    }

    #[test]
    fn parse_astro_template_does_not_double_count_frontmatter_imports() {
        let source = "---\nimport Layout from '../Layout.astro';\n---\n<Layout />";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "../Layout.astro");
    }

    #[test]
    fn astro_template_map_callback_element_type() {
        // Issue #1713: a `.map()` callback param in the TEMPLATE body (not the
        // frontmatter) whose receiver is a frontmatter `Util[]` binding is typed
        // to the `Util` element class, so `util.getter()` credits `Util.getter`.
        let source = "---\n\
            import { Util } from './Util'\n\
            const utils: Util[] = [new Util()]\n\
            ---\n\
            <div>\n\
              {utils.map((util) => <p>{util.getter()}</p>)}\n\
            </div>\n";
        let info = parse_astro_to_module(FileId(0), source, 0, false);

        let has_util_getter = info
            .member_accesses
            .iter()
            .any(|access| access.object == "Util" && access.member == "getter");
        assert!(
            has_util_getter,
            "expected Util.getter from the template .map callback, found: {:?}",
            info.member_accesses
        );
    }

    #[test]
    fn astro_template_map_does_not_credit_unrelated_member() {
        // Control: a member NOT accessed anywhere (frontmatter or template) must
        // not be synthesized as a Util access. Proves the pass is over-credit-only
        // and does not blanket-credit the class.
        let source = "---\n\
            import { Util } from './Util'\n\
            const utils: Util[] = [new Util()]\n\
            ---\n\
            <div>\n\
              {utils.map((util) => <p>{util.getter()}</p>)}\n\
            </div>\n";
        let info = parse_astro_to_module(FileId(0), source, 0, false);

        let has_unused = info
            .member_accesses
            .iter()
            .any(|access| access.object == "Util" && access.member == "unusedMethod");
        assert!(
            !has_unused,
            "Util.unusedMethod is never accessed and must not be credited, found: {:?}",
            info.member_accesses
        );
    }

    #[test]
    fn astro_template_map_without_typed_array_credits_nothing() {
        // Neuter check: no frontmatter typed array => no element type => the
        // template pass contributes no class-qualified access.
        let source = "---\n\
            import { Util } from './Util'\n\
            const utils = getUtils()\n\
            ---\n\
            <div>\n\
              {utils.map((util) => <p>{util.getter()}</p>)}\n\
            </div>\n";
        let info = parse_astro_to_module(FileId(0), source, 0, false);

        assert!(
            !info
                .member_accesses
                .iter()
                .any(|access| access.object == "Util"),
            "an untyped receiver must not credit any Util member, found: {:?}",
            info.member_accesses
        );
    }

    /// Template that is roughly half HTML comments (masked) and half `{expr}`
    /// braces / tags (credited), with an overlapping masked range (a comment that
    /// wraps a `<script>`). The merged binary-search masking must decide every
    /// byte position identically to the old linear `.any()` over the raw,
    /// unsorted, overlapping ranges. Regression for the masking-cost change
    /// (issue #1843 follow-up): behavior must stay byte-identical.
    const MASKED_MIX_TEMPLATE: &str = concat!(
        "<!-- <Widget/> and {Sidebar} -->\n",
        "<Header title={fmt(x)} />\n",
        "<!-- <script>{Buried}</script> -->\n",
        "<script><Hidden/>{Ghost}</script>\n",
        "<style>a { color: {red}; }</style>\n",
        "<Footer>{items.map((i) => i.label)}</Footer>\n",
    );

    #[test]
    fn astro_masked_ranges_match_linear_reference() {
        let template = MASKED_MIX_TEMPLATE;

        let mut raw: Vec<(usize, usize)> = Vec::new();
        raw.extend(
            blocks::scan(template, &SCRIPT_PREFIX_RE, Some(&SCRIPT_CLOSE_RE))
                .into_iter()
                .map(|block| (block.start, block.end)),
        );
        raw.extend(
            blocks::scan(template, &STYLE_PREFIX_RE, Some(&STYLE_CLOSE_RE))
                .into_iter()
                .map(|block| (block.start, block.end)),
        );
        raw.extend(
            HTML_COMMENT_RE
                .find_iter(template)
                .map(|m| (m.start(), m.end())),
        );
        let linear = |pos: usize| raw.iter().any(|&(s, e)| pos >= s && pos < e);

        let merged = build_masked_ranges(template);
        // The overlapping comment+script pair must collapse during the merge.
        assert!(
            merged.len() < raw.len(),
            "expected overlapping ranges to merge, raw={raw:?} merged={merged:?}"
        );
        for pos in 0..template.len() {
            assert_eq!(
                pos_in_ranges(&merged, pos),
                linear(pos),
                "masking decision differs at byte {pos}"
            );
        }
    }

    #[test]
    fn astro_template_used_names_masks_comments_credits_braces() {
        let masked = build_masked_ranges(MASKED_MIX_TEMPLATE);
        let used = collect_astro_template_used_names(MASKED_MIX_TEMPLATE, &masked);

        // Credited: tag roots + brace-expression identifiers outside masked regions.
        for name in ["Header", "Footer", "fmt", "x", "items", "map", "i", "label"] {
            assert!(
                used.contains(name),
                "expected {name} to be credited, got {used:?}"
            );
        }

        // Masked: identifiers only reachable inside comments / `<script>` / `<style>`
        // (each would be a tag root or brace ident if the range were not masked).
        for name in ["Widget", "Sidebar", "Buried", "Hidden", "Ghost", "red"] {
            assert!(
                !used.contains(name),
                "expected {name} to stay masked, got {used:?}"
            );
        }
    }

    fn template_member_accesses(source: &str) -> Vec<(String, String)> {
        parse_astro_to_module(FileId(0), source, 0, false)
            .member_accesses
            .iter()
            .map(|access| (access.object.clone(), access.member.clone()))
            .collect()
    }

    /// Issue #2355: a member-expression component tag in the markup
    /// (`<SC.Card />`) records the same `SC.Card` access the JSX visitor records
    /// for `.tsx`, while the root credit that keeps `SC` a used import binding
    /// stays in place.
    #[test]
    fn astro_template_member_tag_records_member_access() {
        let source = "---\nimport * as SC from './style';\n---\n<SC.Card />\n";
        let info = parse_astro_to_module(FileId(0), source, 0, false);
        assert!(
            info.member_accesses
                .iter()
                .any(|access| access.object == "SC" && access.member == "Card"),
            "<SC.Card /> should record SC.Card; got {:?}",
            info.member_accesses
        );
        assert!(
            !info.unused_import_bindings.iter().any(|b| b == "SC"),
            "the dotted tag root must still credit the SC import binding; got {:?}",
            info.unused_import_bindings
        );
    }

    /// Issue #2355: `<A.B.C />` records one access per nesting level, matching
    /// the plain-expression walk of `A.B.C` (`{A, B}` and `{A.B, C}`).
    #[test]
    fn astro_template_nested_member_tag_records_each_level() {
        let accesses = template_member_accesses(
            "---\nimport * as A from './widgets';\n---\n<A.B.C label=\"x\" />\n",
        );
        assert!(
            accesses.contains(&("A".to_string(), "B".to_string())),
            "<A.B.C /> should record A.B for namespace crediting; got {accesses:?}"
        );
        assert!(
            accesses.contains(&("A.B".to_string(), "C".to_string())),
            "<A.B.C /> should record the full A.B.C path; got {accesses:?}"
        );
    }

    /// Issue #2355: only the opening tag records, so a paired
    /// `<SC.Layout>..</SC.Layout>` yields exactly one `SC.Layout` access.
    #[test]
    fn astro_template_paired_member_tag_records_single_access() {
        let accesses = template_member_accesses(
            "---\nimport * as SC from './style';\n---\n<SC.Layout>\n  <p>text</p>\n</SC.Layout>\n",
        );
        let count = accesses
            .iter()
            .filter(|(object, member)| object == "SC" && member == "Layout")
            .count();
        assert_eq!(
            count, 1,
            "paired tags should record exactly one SC.Layout access; got {accesses:?}"
        );
    }

    fn template_whole_object_uses(source: &str) -> Vec<String> {
        parse_astro_to_module(FileId(0), source, 0, false)
            .whole_object_uses
            .to_vec()
    }

    /// Issue #2355: member tags inside masked ranges (HTML comments,
    /// `<script>` and `<style>` bodies) never record an access, mirroring the
    /// root-credit masking, but the mention is unexplained, so the binding
    /// keeps its mark-all crediting instead of narrowing to the visible tag.
    #[test]
    fn astro_template_member_tag_in_masked_region_records_no_access_but_keeps_mark_all() {
        let source = "---\nimport * as SC from './style';\n---\n\
             <!-- <SC.Commented /> -->\n\
             <script>const x = '<SC.Scripted />';</script>\n\
             <style>/* <SC.Styled /> */</style>\n\
             <SC.Visible />\n";
        let accesses = template_member_accesses(source);
        assert_eq!(
            accesses,
            vec![("SC".to_string(), "Visible".to_string())],
            "only the unmasked member tag should record; got {accesses:?}"
        );
        assert_eq!(
            template_whole_object_uses(source),
            vec!["SC".to_string()],
            "a masked mention must keep SC on the mark-all path"
        );
    }

    /// Issue #2355: a namespace member read inside a template expression
    /// (attribute value or text expression) records the same access a dotted
    /// tag does, so a component mixing `<NS.Star />` with `icon={NS.Moon}` and
    /// `{NS.Moon()}` narrows to a complete member set.
    #[test]
    fn astro_template_expression_member_access_records() {
        let accesses = template_member_accesses(
            "---\nimport * as NS from './icons';\nimport Callout from './Callout.astro';\n---\n\
             <NS.Star />\n<Callout icon={NS.Moon} />\n<p>{NS.Sun()}</p>\n",
        );
        for member in ["Star", "Moon", "Sun"] {
            assert!(
                accesses.contains(&("NS".to_string(), member.to_string())),
                "NS.{member} should be recorded from the markup; got {accesses:?}"
            );
        }
    }

    /// Issue #2355: passing the namespace object whole through an expression
    /// (`all={NS}`) records a whole-object use so narrowing falls back to
    /// crediting every export, while a bare identifier that is not an import
    /// binding records nothing.
    #[test]
    fn astro_template_whole_namespace_pass_records_whole_object_use() {
        let info = parse_astro_to_module(
            FileId(0),
            "---\nimport * as NS from './icons';\nimport Callout from './Callout.astro';\n\
             const local = 1;\n---\n<NS.Star />\n<Callout all={NS} count={local} />\n",
            0,
            false,
        );
        assert!(
            info.whole_object_uses.iter().any(|name| name == "NS"),
            "all={{NS}} should record a whole-object use; got {:?}",
            info.whole_object_uses
        );
        assert!(
            !info.whole_object_uses.iter().any(|name| name == "local"),
            "a frontmatter local is not an import binding; got {:?}",
            info.whole_object_uses
        );
    }

    /// Issue #2355: a member tag nested inside an expression region
    /// (`{flag && <EX.Cond />}`) is seen by both the masking-aware tag scan and
    /// the region visitor, and still records once.
    #[test]
    fn astro_template_member_tag_inside_expression_records_once() {
        let accesses = template_member_accesses(
            "---\nimport * as EX from './ex';\nconst flag = true;\n---\n{flag && <EX.Cond />}\n",
        );
        let count = accesses
            .iter()
            .filter(|(object, member)| object == "EX" && member == "Cond")
            .count();
        assert_eq!(
            count, 1,
            "a tag inside an expression region should record exactly once; got {accesses:?}"
        );
    }

    /// Issue #2355: a parsed expression region is read with the visitor's
    /// expression semantics, so a dotted name inside a string literal is not an
    /// access, while a reflective whole-object use (`Object.keys(NS)`) records
    /// the same whole-object use it records for `.tsx`.
    #[test]
    fn astro_template_parsed_expression_uses_visitor_semantics() {
        let info = parse_astro_to_module(
            FileId(0),
            "---\nimport * as NS from './icons';\n---\n\
             <NS.Star />\n<p>{\"NS.Ghost\"}</p>\n<p>{Object.keys(NS).length}</p>\n",
            0,
            false,
        );
        assert!(
            !info
                .member_accesses
                .iter()
                .any(|access| access.object == "NS" && access.member == "Ghost"),
            "a string literal is not a member access; got {:?}",
            info.member_accesses
        );
        assert!(
            info.whole_object_uses.iter().any(|name| name == "NS"),
            "Object.keys(NS) should record a whole-object use; got {:?}",
            info.whole_object_uses
        );
    }

    /// Issue #2355: a region the visitor cannot parse cleanly (`{NS.Moon(}`)
    /// is not structurally understood, so its mention keeps the binding on the
    /// mark-all path and narrowing never runs on a partial view.
    #[test]
    fn astro_template_unparsed_expression_region_keeps_binding_on_mark_all() {
        let source = "---\nimport * as NS from './icons';\n---\n<NS.Star />\n<p>{NS.Moon(}</p>\n";
        let accesses = template_member_accesses(source);
        assert!(
            !accesses.contains(&("NS".to_string(), "Moon".to_string())),
            "an unparsed region records no access; got {accesses:?}"
        );
        assert_eq!(
            template_whole_object_uses(source),
            vec!["NS".to_string()],
            "an unparsed region must keep NS on the mark-all path"
        );
    }

    /// Issue #2355 completeness guard: `{ ... }` expressions on the opening tag
    /// of a masked `<style>` / `<script>` block (`define:vars`, `set:html`)
    /// never reach the region visitor, so the binding they mention must keep
    /// its mark-all crediting rather than narrow to the dotted tag. The same
    /// holds for a CSS module default import read through `define:vars`.
    #[test]
    fn astro_template_masked_tag_directive_mention_keeps_binding_on_mark_all() {
        let source = "---\n\
             import * as SV from './sv';\nimport * as SD from './sd';\n\
             import * as SH from './sh';\nimport * as SW from './sw';\n\
             import styles from './card.module.css';\n\
             ---\n\
             <SV.Star /><SD.Star /><SH.Star /><SW.Star />\n\
             <div class={styles.root}></div>\n\
             <style define:vars={{ accent: SV.accent }}>div { color: var(--accent); }</style>\n\
             <script define:vars={{ moon: SD.Moon }}>console.log(moon);</script>\n\
             <script is:inline set:html={SH.code}></script>\n\
             <script define:vars={{ SW }}>console.log(SW);</script>\n\
             <style define:vars={{ spare: styles.spare }}></style>\n";
        let accesses = template_member_accesses(source);
        for root in ["SV", "SD", "SH", "SW"] {
            assert!(
                accesses.contains(&(root.to_string(), "Star".to_string())),
                "{root}.Star should still record from the dotted tag; got {accesses:?}"
            );
        }
        assert!(
            accesses.contains(&("styles".to_string(), "root".to_string())),
            "styles.root should record from the markup expression; got {accesses:?}"
        );
        let mut whole = template_whole_object_uses(source);
        whole.sort();
        assert_eq!(
            whole,
            vec![
                "SD".to_string(),
                "SH".to_string(),
                "SV".to_string(),
                "SW".to_string(),
                "styles".to_string(),
            ],
            "every binding mentioned on a masked opening tag must keep mark-all"
        );
    }

    /// Issue #2355 completeness guard: mentions in an HTML comment, in text
    /// content, in an attribute string, and in a `<script>` body are outside
    /// every structured span, so each keeps its binding on the mark-all path.
    #[test]
    fn astro_template_unstructured_mention_keeps_binding_on_mark_all() {
        let source = "---\n\
             import * as CM from './cm';\nimport * as TX from './tx';\n\
             import * as AT from './at';\nimport * as SB from './sb';\n\
             ---\n\
             <CM.Star /><TX.Star /><AT.Star /><SB.Star />\n\
             <!-- {CM.Moon} -->\n\
             <p>see TX.Moon for details</p>\n\
             <div data-icon=\"AT.Moon\"></div>\n\
             <script>SB.Moon();</script>\n";
        let mut whole = template_whole_object_uses(source);
        whole.sort();
        assert_eq!(
            whole,
            vec![
                "AT".to_string(),
                "CM".to_string(),
                "SB".to_string(),
                "TX".to_string(),
            ],
            "got {whole:?}"
        );
    }

    /// Issue #2355 precision: when every mention of a binding sits in a tag
    /// root or a parsed expression region, no whole-object use is recorded and
    /// narrowing stays precise. Paired tags, a dotted tag nested in an
    /// expression, attribute and text expressions, a template literal inside an
    /// expression, and a rendered default import all count as understood.
    #[test]
    fn astro_template_fully_understood_mentions_record_no_whole_object_use() {
        let source = "---\n\
             import * as NS from './icons';\nimport Card from './Card.astro';\n\
             import styles from './card.module.css';\nconst flag = true;\n\
             ---\n\
             <NS.Star />\n<NS.Moon>\n  <Card icon={NS.Sun} class={styles.root} />\n</NS.Moon>\n\
             {flag && <NS.Cond />}\n<p>{NS.helper()}</p>\n<p class={`x ${styles.spare}`}>{`${NS.Tpl}`}</p>\n";
        let whole = template_whole_object_uses(source);
        assert!(
            whole.is_empty(),
            "fully understood mentions must not record a whole-object use; got {whole:?}"
        );
        let accesses = template_member_accesses(source);
        for member in ["Star", "Moon", "Sun", "Cond", "helper", "Tpl"] {
            assert!(
                accesses.contains(&("NS".to_string(), member.to_string())),
                "NS.{member} should be recorded; got {accesses:?}"
            );
        }
        for class in ["root", "spare"] {
            assert!(
                accesses.contains(&("styles".to_string(), class.to_string())),
                "styles.{class} should be recorded; got {accesses:?}"
            );
        }
    }

    /// Issue #2355 script guard: a frontmatter mention of a namespace (or a
    /// CSS module) the visitor does not record as a whole-object use, such as
    /// an alias, a cast, a call argument, `Object.assign`, an array literal,
    /// or a props object, keeps the binding on the mark-all path, while a
    /// dotted-only frontmatter use (`const moon = FD.Moon`) records no
    /// whole-object use and stays precise. A class named in a type annotation
    /// and a `new` expression is not guarded: its members keep the visitor's
    /// crediting. A binding the visitor already records whole
    /// (`Object.keys(AL)`) is recorded once, not once per guard.
    #[test]
    fn astro_frontmatter_bare_mention_keeps_narrowable_binding_on_mark_all() {
        let source = "---\n\
             import * as AL from './al';\nimport * as AC from './ac';\n\
             import * as CA from './ca';\nimport * as OA from './oa';\n\
             import * as AR from './ar';\nimport * as PP from './pp';\n\
             import * as FD from './fd';\nimport styles from './card.module.css';\n\
             import { Util } from './util';\nimport Callout from './Callout.astro';\n\
             const N = AL;\nconst keys = Object.keys(AL);\n\
             const rec = AC as Record<string, unknown>;\n\
             const pick = (o: object) => o;\nconst picked = pick(CA);\n\
             const merged = Object.assign({}, OA);\n\
             const list = [AR];\n\
             const props = { all: PP, classes: styles };\n\
             const moon = FD.Moon;\n\
             const util: Util = new Util();\nconst value = util.getter;\n\
             ---\n\
             <AL.Star /><AC.Star /><CA.Star /><OA.Star /><AR.Star /><PP.Star /><FD.Star />\n\
             <p class={styles.root}>{N.Moon}{keys.length}{rec.Moon}{picked}{merged.Moon}{list.length}{moon}{value}</p>\n\
             <Callout {...props} />\n";
        let mut whole = template_whole_object_uses(source);
        whole.sort();
        assert_eq!(
            whole,
            vec!["AC", "AL", "AR", "CA", "OA", "PP", "styles"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>(),
            "every bare frontmatter mention of a narrowable binding must keep it on mark-all, once"
        );
        let accesses = template_member_accesses(source);
        assert!(
            accesses.contains(&("FD".to_string(), "Moon".to_string())),
            "the dotted-only frontmatter access should be recorded; got {accesses:?}"
        );
    }

    /// Issue #5098: attribute brace expressions on `<style>` and `<script>` tags
    /// (such as `set:html={CSS}`, `is:inline set:html={JS}`, `data-*={VAL}`, and
    /// `define:vars={{ ... }}`) must credit their referenced frontmatter imports
    /// without unmasking block bodies, quoted static attributes, HTML comments,
    /// cross-nested block strings, or `<style>`/`<script>` tag names.
    #[test]
    fn astro_style_and_script_tag_attr_expressions_credit_imports() {
        let template = "\
<style set:html={CSS} data-theme={STYLE_DATA} data-dir=\"C:\\\" define:vars={{ VarA }}>\n\
  .box { color: red; }\n\
</style>\n\
<script is:inline set:html={JS} nonce={SCRIPT_NONCE}>\n\
  const dummy = '<style set:html={CrossNestedStyle}></style>';\n\
</script>\n\
<style title=\"{StaticQuoted}\" data-single='{SingleQuoted}'>/* <script set:html={CrossNestedScript}></script> */</style>\n\
<!-- <script set:html={CommentedOut}></script> -->\n";
        let masked = build_masked_ranges(template);
        let used = collect_astro_template_used_names(template, &masked);

        for expected in ["CSS", "STYLE_DATA", "VarA", "JS", "SCRIPT_NONCE"] {
            assert!(
                used.contains(expected),
                "expected {expected} from tag attr expression to be credited; got {used:?}"
            );
        }
        for ignored in [
            "StaticQuoted",
            "SingleQuoted",
            "CommentedOut",
            "CrossNestedStyle",
            "CrossNestedScript",
            "style",
            "script",
            "box",
            "color",
            "red",
        ] {
            assert!(
                !used.contains(ignored),
                "expected {ignored} not to be credited; got {used:?}"
            );
        }

        let source = format!(
            "---\n\
             import {{ CSS, JS, STYLE_DATA, SCRIPT_NONCE, VarA, StaticQuoted, CommentedOut, Unused }} from './lib';\n\
             import style from './style';\n\
             import script from './script';\n\
             ---\n{template}"
        );
        let mut unused = parse_astro_to_module(FileId(0), &source, 0, false).unused_import_bindings;
        unused.sort();
        assert_eq!(
            unused,
            vec!["CommentedOut", "StaticQuoted", "Unused", "script", "style"]
        );
    }
}
