use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::template_usage::TemplateUsage;

use super::scanners::{each_key_start, scan_bracket_section, scan_curly_section, scan_html_tag};
use super::scope_stack::ScopeStack;
use super::shared::{
    HTML_COMMENT_RE, ParsedAttr, merge_component_tag_usage,
    merge_expression_usage_allow_dollar_refs_with_bound_targets, merge_svelte_declaration_usage,
    merge_svelte_pattern_usage, parse_tag_attrs,
};

static SVELTE_EACH_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r"(?is)^#each\s+(?P<iterable>.+?)\s+as\s+(?P<bindings>.+)$")
});

/// Matches a `{#each iterable as bindings}` block opener in raw markup, capturing
/// the iterable and item bindings. Used only by the pre-scan that types each-block
/// loop variables (issue #1707 follow-up); the streaming scan re-parses each block
/// via `SVELTE_EACH_RE`.
static SVELTE_EACH_BLOCK_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r"(?is)\{#each\s+(?P<iterable>[^}]+?)\s+as\s+(?P<bindings>[^}(]+?)\s*(?:\([^})]*\))?\s*\}",
    )
});

static SVELTE_AWAIT_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?is)^#await\s+(?P<expr>.+)$"));

static SVELTE_THEN_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?is)^:then(?:\s+(?P<binding>.+))?$"));

static SVELTE_CATCH_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?is)^:catch(?:\s+(?P<binding>.+))?$"));

const SVELTE_DECLARATION_KEYWORDS: [&str; 2] = ["const", "let"];

static SVELTE_SNIPPET_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r"(?is)^#snippet\s+[A-Za-z_$][\w$]*\s*(?:(?P<generic><.*>\s*\(.*\))|\((?P<params>.*)\))\s*$",
    )
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SvelteBlockKind {
    Root,
    If,
    Each,
    Await,
    Key,
    Snippet,
    Element,
}

const VOID_HTML_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

#[cfg(test)]
pub(super) fn collect_template_usage(
    source: &str,
    imported_bindings: &FxHashSet<String>,
) -> TemplateUsage {
    collect_template_usage_with_bound_targets(
        source,
        imported_bindings,
        &FxHashMap::default(),
        &FxHashMap::default(),
    )
}

#[cfg(test)]
fn collect_template_usage_with_bound_targets(
    source: &str,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    iterable_types: &FxHashMap<String, String>,
) -> TemplateUsage {
    collect_template_usage_seeded(
        source,
        imported_bindings,
        bound_targets,
        iterable_types,
        TemplateUsage::default(),
    )
}

/// Scan the markup into `seed`. A seed with a markup sink merges the facts
/// of each markup expression into the component module.
pub(super) fn collect_template_usage_seeded(
    source: &str,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    iterable_types: &FxHashMap<String, String>,
    seed: TemplateUsage,
) -> TemplateUsage {
    let markup = strip_non_template_content(source);
    if markup.is_empty() {
        return seed;
    }

    // Type each `{#each src as item}` loop item to its source iterable's element
    // class up front (issue #1707 follow-up), so member accesses on the item
    // (`{item.getter}`) remap onto the class via the effective bound targets. The
    // pre-scan runs over `markup` (already `<script>`/`<style>`-stripped).
    let augmented = augment_bound_targets_with_each(&markup, iterable_types, bound_targets);
    let effective_bound_targets = augmented.as_ref().unwrap_or(bound_targets);

    SvelteTemplateUsageScanner::new(
        &markup,
        imported_bindings,
        effective_bound_targets,
        iterable_types,
        seed,
    )
    .scan()
}

struct SvelteTemplateUsageScanner<'a> {
    markup: &'a str,
    imported_bindings: &'a FxHashSet<String>,
    bound_targets: &'a FxHashMap<String, String>,
    iterable_types: &'a FxHashMap<String, String>,
    usage: TemplateUsage,
    scopes: ScopeStack<SvelteBlockKind>,
}

impl<'a> SvelteTemplateUsageScanner<'a> {
    fn new(
        markup: &'a str,
        imported_bindings: &'a FxHashSet<String>,
        bound_targets: &'a FxHashMap<String, String>,
        iterable_types: &'a FxHashMap<String, String>,
        usage: TemplateUsage,
    ) -> Self {
        Self {
            markup,
            imported_bindings,
            bound_targets,
            iterable_types,
            usage,
            scopes: ScopeStack::new(SvelteBlockKind::Root),
        }
    }

    fn scan(mut self) -> TemplateUsage {
        let mut index = 0;
        while index < self.markup.len() {
            index = self.scan_next(index);
        }
        self.usage
    }

    fn scan_next(&mut self, index: usize) -> usize {
        match self.markup.as_bytes()[index] {
            b'{' => self.scan_svelte_tag(index),
            b'<' => self.scan_markup_tag(index),
            _ => index + 1,
        }
    }

    fn scan_svelte_tag(&mut self, index: usize) -> usize {
        let Some((tag, next_index)) = scan_curly_section(self.markup, index, 1, 1) else {
            return self.markup.len();
        };
        self.usage.set_markup_anchor(index);
        self.usage.set_markup_snippet_anchor(Some(index + 1));
        apply_tag(&mut SvelteTagInput {
            tag: tag.trim(),
            tag_start: index,
            tag_end: next_index,
            imported_bindings: self.imported_bindings,
            bound_targets: self.bound_targets,
            iterable_types: self.iterable_types,
            scopes: &mut self.scopes,
            usage: &mut self.usage,
        });
        next_index
    }

    fn scan_markup_tag(&mut self, index: usize) -> usize {
        let Some((tag, next_index)) = scan_html_tag(self.markup, index) else {
            return self.markup.len();
        };
        self.usage.set_markup_anchor(index);
        collect_srcdoc_sink(tag, index, next_index, &mut self.usage);
        apply_markup_tag(
            tag,
            index,
            self.imported_bindings,
            self.bound_targets,
            &mut self.scopes,
            &mut self.usage,
        );
        next_index
    }
}

pub(super) fn strip_non_template_content(source: &str) -> String {
    let mut hidden_ranges: Vec<(usize, usize)> = Vec::new();
    hidden_ranges.extend(
        HTML_COMMENT_RE
            .find_iter(source)
            .map(|m| (m.start(), m.end())),
    );
    // Only the script body is hidden. The opening tag stays visible, because a
    // `<script>` element in markup can read component state in its attribute
    // expressions, for example `onload={handleLoad}`.
    hidden_ranges.extend(
        crate::sfc_blocks::script_blocks(source)
            .into_iter()
            .map(|block| (block.body.start, block.span.end)),
    );
    hidden_ranges.extend(
        crate::sfc_blocks::style_blocks(source)
            .into_iter()
            .map(|block| (block.span.start, block.span.end)),
    );
    hidden_ranges.sort_unstable_by_key(|range| range.0);

    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(hidden_ranges.len());
    for (start, end) in hidden_ranges {
        if let Some((_, last_end)) = merged.last_mut()
            && start <= *last_end
        {
            *last_end = (*last_end).max(end);
            continue;
        }
        merged.push((start, end));
    }

    let mut visible = String::with_capacity(source.len());
    let mut cursor = 0;
    for (start, end) in merged {
        if cursor < start {
            visible.push_str(&source[cursor..start]);
        }
        visible.extend(std::iter::repeat_n(' ', end - start));
        cursor = end;
    }
    if cursor < source.len() {
        visible.push_str(&source[cursor..]);
    }
    visible
}

struct SvelteTagInput<'a> {
    tag: &'a str,
    tag_start: usize,
    tag_end: usize,
    imported_bindings: &'a FxHashSet<String>,
    bound_targets: &'a FxHashMap<String, String>,
    iterable_types: &'a FxHashMap<String, String>,
    scopes: &'a mut ScopeStack<SvelteBlockKind>,
    usage: &'a mut TemplateUsage,
}

fn apply_tag(input: &mut SvelteTagInput<'_>) {
    if input.tag.is_empty() {
        return;
    }

    if apply_svelte_block_tag(input) {
        return;
    }

    if apply_svelte_expression_directive(&mut SvelteExpressionDirectiveInput {
        tag: input.tag,
        tag_start: input.tag_start,
        tag_end: input.tag_end,
        imported_bindings: input.imported_bindings,
        bound_targets: input.bound_targets,
        scopes: input.scopes,
        usage: input.usage,
    }) {
        return;
    }

    merge_expression_usage_allow_dollar_refs_with_bound_targets(
        input.usage,
        input.tag,
        input.imported_bindings,
        input.bound_targets,
        input.scopes.locals(),
    );
}

fn apply_svelte_block_tag(input: &mut SvelteTagInput<'_>) -> bool {
    if let Some(rest) = input.tag.strip_prefix('/') {
        pop_scope(input.scopes, rest.trim());
        return true;
    }

    if let Some(expr) = input.tag.strip_prefix("#if") {
        merge_expr_and_open_block(
            expr,
            SvelteBlockKind::If,
            input.imported_bindings,
            input.bound_targets,
            input.scopes,
            input.usage,
        );
        return true;
    }

    if let Some(captures) = SVELTE_EACH_RE.captures(input.tag) {
        apply_each_tag(
            &captures,
            input.imported_bindings,
            input.bound_targets,
            input.iterable_types,
            input.scopes,
            input.usage,
        );
        return true;
    }

    if let Some(captures) = SVELTE_AWAIT_RE.captures(input.tag) {
        apply_await_tag(
            &captures,
            input.imported_bindings,
            input.bound_targets,
            input.scopes,
            input.usage,
        );
        return true;
    }

    // `{:then binding}` / `{:catch binding}` both rebind the await frame's locals.
    if let Some(captures) = SVELTE_THEN_RE
        .captures(input.tag)
        .or_else(|| SVELTE_CATCH_RE.captures(input.tag))
    {
        update_await_branch_locals(&captures, input);
        return true;
    }

    if let Some(expr) = input.tag.strip_prefix("#key") {
        merge_expr_and_open_block(
            expr,
            SvelteBlockKind::Key,
            input.imported_bindings,
            input.bound_targets,
            input.scopes,
            input.usage,
        );
        return true;
    }

    apply_svelte_snippet_tag(input)
}

fn apply_svelte_snippet_tag(input: &mut SvelteTagInput<'_>) -> bool {
    let Some(captures) = SVELTE_SNIPPET_RE.captures(input.tag) else {
        return false;
    };
    // A generic snippet keeps its type parameters, `<T extends Row>(item: T)`.
    let params = captures
        .name("generic")
        .or_else(|| captures.name("params"))
        .map_or("", |m| m.as_str());
    let locals = merge_svelte_pattern_usage(
        input.usage,
        params,
        input.imported_bindings,
        input.bound_targets,
        input.scopes.locals(),
    );
    input.scopes.push(SvelteBlockKind::Snippet, locals);
    true
}

/// Merge a block opener's condition expression, then push a new scope frame of
/// the given kind (`{#if expr}`, `{#key expr}`).
fn merge_expr_and_open_block(
    expr: &str,
    kind: SvelteBlockKind,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    scopes: &mut ScopeStack<SvelteBlockKind>,
    usage: &mut TemplateUsage,
) {
    merge_expression_usage_allow_dollar_refs_with_bound_targets(
        usage,
        expr.trim(),
        imported_bindings,
        bound_targets,
        scopes.locals(),
    );
    scopes.push(kind, Vec::new());
}

struct SvelteExpressionDirectiveInput<'a> {
    tag: &'a str,
    tag_start: usize,
    tag_end: usize,
    imported_bindings: &'a FxHashSet<String>,
    bound_targets: &'a FxHashMap<String, String>,
    scopes: &'a mut ScopeStack<SvelteBlockKind>,
    usage: &'a mut TemplateUsage,
}

fn apply_svelte_expression_directive(input: &mut SvelteExpressionDirectiveInput<'_>) -> bool {
    if let Some(expr) = input.tag.strip_prefix("@attach") {
        apply_directive_expression(input, expr);
        return true;
    }

    if let Some(expr) = input.tag.strip_prefix("@html") {
        apply_html_directive(input, expr);
        return true;
    }

    if let Some(expr) = input.tag.strip_prefix("@render") {
        apply_directive_expression(input, expr);
        return true;
    }

    // `{@const x = ...}` and the declaration tags `{const x = ...}` and
    // `{let x = ...}` declare template locals.
    if let Some(declaration) = template_declaration(input.tag) {
        let names = merge_svelte_declaration_usage(
            input.usage,
            declaration,
            input.imported_bindings,
            input.bound_targets,
            input.scopes.locals(),
        );
        input.scopes.extend_innermost(names);
        return true;
    }

    if let Some(expr) = input.tag.strip_prefix("@debug") {
        apply_directive_expression(input, expr);
        return true;
    }

    if let Some(expr) = input.tag.strip_prefix(":else if") {
        apply_directive_expression(input, expr);
        return true;
    }

    input.tag.starts_with(":else")
}

/// The JavaScript declaration of a `{@const ...}`, `{const ...}` or `{let ...}`
/// tag, with its keyword. Svelte reserves both keywords, so only a longer
/// identifier such as `{constant}` or `{letter}` stays an expression.
fn template_declaration(tag: &str) -> Option<&str> {
    if let Some(declaration) = tag.strip_prefix('@') {
        return declaration.starts_with("const").then_some(declaration);
    }
    SVELTE_DECLARATION_KEYWORDS
        .into_iter()
        .filter_map(|keyword| tag.strip_prefix(keyword))
        .any(|rest| !rest.starts_with(|ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '$')))
        .then_some(tag)
}

/// Merge a directive's expression operand into template usage.
fn apply_directive_expression(input: &mut SvelteExpressionDirectiveInput<'_>, expr: &str) {
    apply_expression_tag(
        expr,
        input.imported_bindings,
        input.bound_targets,
        input.scopes,
        input.usage,
    );
}

/// Record a `{@html expr}` security sink, then merge the expression usage.
fn apply_html_directive(input: &mut SvelteExpressionDirectiveInput<'_>, expr: &str) {
    if let Some(sink) =
        crate::template_usage::template_html_sink(expr, input.tag_start, input.tag_end)
    {
        input.usage.security_sinks.push(sink);
    }
    merge_expression_usage_allow_dollar_refs_with_bound_targets(
        input.usage,
        expr.trim(),
        input.imported_bindings,
        input.bound_targets,
        input.scopes.locals(),
    );
}

/// Only a parenthesis after the pattern can start the key.
/// A default inside the pattern can contain a function call.
fn split_each_key(bindings: &str) -> (&str, Option<&str>) {
    let Some(body) = bindings.strip_suffix(')') else {
        return (bindings, None);
    };
    let start = match body.as_bytes().first() {
        Some(b'{') => scan_curly_section(body, 0, 1, 1),
        Some(b'[') => scan_bracket_section(body, 0),
        _ => None,
    }
    .map_or(0, |(_, end)| end);
    let Some(key) = each_key_start(body, start) else {
        return (bindings, None);
    };
    (body[..key].trim_end(), Some(body[key + 1..].trim()))
}

fn apply_each_tag(
    captures: &regex::Captures<'_>,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    iterable_types: &FxHashMap<String, String>,
    scopes: &mut ScopeStack<SvelteBlockKind>,
    usage: &mut TemplateUsage,
) {
    let iterable = captures.name("iterable").map_or("", |m| m.as_str()).trim();
    let bindings = captures.name("bindings").map_or("", |m| m.as_str()).trim();
    let (bindings, key) = split_each_key(bindings);
    let mut each_locals = merge_svelte_pattern_usage(
        usage,
        bindings,
        imported_bindings,
        bound_targets,
        scopes.locals(),
    );
    // When the item is typed to an element class (issue #1707 follow-up), drop it
    // from the block locals so it stays an unresolved reference that remaps onto
    // the class via the pre-augmented `bound_targets` (crediting `item.member`).
    // The index alias and destructured items are unaffected.
    if let Some((item, _)) = svelte_each_element_binding(iterable, bindings, iterable_types) {
        each_locals.retain(|name| name != &item);
    }
    merge_expression_usage_allow_dollar_refs_with_bound_targets(
        usage,
        iterable,
        imported_bindings,
        bound_targets,
        scopes.locals(),
    );
    // The key expression sees the item names of the block.
    scopes.push(SvelteBlockKind::Each, each_locals);
    if let Some(key) = key
        && !key.is_empty()
    {
        merge_expression_usage_allow_dollar_refs_with_bound_targets(
            usage,
            key,
            imported_bindings,
            bound_targets,
            scopes.locals(),
        );
    }
}

/// Pre-scan the markup for `{#each src as item}` blocks and, for each whose source
/// iterable resolves to a known element class in `iterable_types`, bind the item
/// to that class. Returns an augmented copy of `bound_targets` only when at least
/// one typed item was found. First-write-wins on a repeated item name. The markup
/// is already `<script>`/`<style>`-stripped, so this only sees template each-blocks.
fn augment_bound_targets_with_each(
    markup: &str,
    iterable_types: &FxHashMap<String, String>,
    bound_targets: &FxHashMap<String, String>,
) -> Option<FxHashMap<String, String>> {
    if iterable_types.is_empty() {
        return None;
    }
    let mut augmented: Option<FxHashMap<String, String>> = None;
    for caps in SVELTE_EACH_BLOCK_RE.captures_iter(markup) {
        let iterable = caps.name("iterable").map_or("", |m| m.as_str());
        let bindings = caps.name("bindings").map_or("", |m| m.as_str());
        let Some((item, class)) = svelte_each_element_binding(iterable, bindings, iterable_types)
        else {
            continue;
        };
        augmented
            .get_or_insert_with(|| bound_targets.clone())
            .entry(item)
            .or_insert(class);
    }
    augmented
}

/// Resolve a Svelte `{#each}` iterable + item bindings to `(item_name, class)`
/// when the source iterable has a known element class and the item is a bare
/// identifier. Destructured items (`{ id }`) and unknown sources yield `None`.
fn svelte_each_element_binding(
    iterable: &str,
    bindings: &str,
    iterable_types: &FxHashMap<String, String>,
) -> Option<(String, String)> {
    let class = iterable_types.get(iterable.trim())?;
    let item = svelte_each_item_identifier(bindings)?;
    Some((item, class.clone()))
}

/// Extract the loop ITEM identifier from a `{#each}` binding clause (`item`,
/// `item, index`). A destructured or non-identifier item yields `None` (a naive
/// first-element split leaves an invalid identifier that fails the check).
fn svelte_each_item_identifier(bindings: &str) -> Option<String> {
    let first = bindings.trim().split(',').next()?.trim();
    is_each_identifier(first).then(|| first.to_string())
}

fn is_each_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    matches!(first, 'A'..='Z' | 'a'..='z' | '_' | '$')
        && chars.all(|ch| matches!(ch, 'A'..='Z' | 'a'..='z' | '0'..='9' | '_' | '$'))
}

fn apply_await_tag(
    captures: &regex::Captures<'_>,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    scopes: &mut ScopeStack<SvelteBlockKind>,
    usage: &mut TemplateUsage,
) {
    let body = captures.name("expr").map_or("", |m| m.as_str()).trim();
    // The shorthand `{#await promise then value}` and `{#await promise catch error}`
    // put the branch binding in the opening tag, after the promise expression.
    let (expr, binding) =
        crate::template_complexity::split_svelte_await(body).unwrap_or((body, ""));
    merge_expression_usage_allow_dollar_refs_with_bound_targets(
        usage,
        expr,
        imported_bindings,
        bound_targets,
        scopes.locals(),
    );
    let locals = merge_svelte_pattern_usage(
        usage,
        binding,
        imported_bindings,
        bound_targets,
        scopes.locals(),
    );
    scopes.push(SvelteBlockKind::Await, locals);
}

fn update_await_branch_locals(captures: &regex::Captures<'_>, input: &mut SvelteTagInput<'_>) {
    if let Some(index) = input.scopes.innermost_index_of(SvelteBlockKind::Await) {
        let binding = captures.name("binding").map_or("", |m| m.as_str());
        let locals = merge_svelte_pattern_usage(
            input.usage,
            binding,
            input.imported_bindings,
            input.bound_targets,
            input.scopes.outer_locals(index),
        );
        input.scopes.replace_locals(index, locals);
    }
}

fn apply_expression_tag(
    expr: &str,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    scopes: &ScopeStack<SvelteBlockKind>,
    usage: &mut TemplateUsage,
) {
    merge_expression_usage_allow_dollar_refs_with_bound_targets(
        usage,
        expr.trim(),
        imported_bindings,
        bound_targets,
        scopes.locals(),
    );
}

/// Record an iframe `srcdoc` binding (`srcdoc={html}`, `{srcdoc}`, or an
/// interpolated `srcdoc="<p>{html}</p>"`) as a `template.srcdoc` sink. A
/// static `srcdoc="..."` value has no expression and is not captured.
fn collect_srcdoc_sink(tag: &str, tag_start: usize, tag_end: usize, usage: &mut TemplateUsage) {
    let trimmed = tag.trim();
    if trimmed.starts_with("</")
        || trimmed.starts_with("<!")
        || trimmed.starts_with("<?")
        || !trimmed
            .as_bytes()
            .windows("srcdoc".len())
            .any(|window| window.eq_ignore_ascii_case(b"srcdoc"))
    {
        return;
    }
    let parsed = parse_tag_attrs(trimmed, true);
    let snippet = parsed.attrs.iter().find_map(|attr| {
        if shorthand_attribute_expression(&attr.name)
            .is_some_and(|name| name.eq_ignore_ascii_case("srcdoc"))
        {
            return Some(attr.name[1..attr.name.len() - 1].trim().to_string());
        }
        if !attr.name.eq_ignore_ascii_case("srcdoc") {
            return None;
        }
        svelte_attr_value_expression(attr.value.as_deref()?)
    });
    if let Some(snippet) = snippet
        && let Some(sink) =
            crate::template_usage::template_srcdoc_sink(&snippet, tag_start, tag_end)
    {
        usage.security_sinks.push(sink);
    }
}

/// The JS expression behind a Svelte attribute value: the inner expression of
/// a single `{expr}`, or a template literal for text with `{expr}` parts.
/// Static text yields `None`.
fn svelte_attr_value_expression(value: &str) -> Option<String> {
    if !value.contains('{') {
        return None;
    }
    if value.starts_with('{')
        && let Some((expr, end)) = scan_curly_section(value, 0, 1, 1)
        && end == value.len()
    {
        return Some(expr.to_string());
    }
    Some(format!(
        "`{}`",
        value
            .replace('\\', "\\\\")
            .replace('`', "\\`")
            .replace('{', "${")
    ))
}

fn apply_markup_tag(
    tag: &str,
    tag_start: usize,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    scopes: &mut ScopeStack<SvelteBlockKind>,
    usage: &mut TemplateUsage,
) {
    let trimmed = tag.trim();
    if trimmed.starts_with("</") {
        if scopes.innermost_kind() == Some(SvelteBlockKind::Element) {
            scopes.pop();
        }
        return;
    }

    if trimmed.starts_with("<!") || trimmed.starts_with("<?") {
        return;
    }

    let trimmed_offset = tag_start + (trimmed.as_ptr() as usize - tag.as_ptr() as usize);
    let parsed = parse_tag_attrs(trimmed, true);
    if parsed.name.is_empty() {
        return;
    }

    let current = scopes.locals();
    merge_markup_brace_usage(
        trimmed,
        trimmed_offset,
        usage,
        imported_bindings,
        bound_targets,
        current,
    );
    if parsed.name.contains('.')
        || parsed
            .name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_uppercase())
    {
        merge_component_tag_usage(usage, &parsed.name, imported_bindings, current, false);
    }

    let element_locals = merge_markup_attr_usage(
        &parsed.attrs,
        trimmed_offset,
        imported_bindings,
        bound_targets,
        current,
        usage,
    );

    if !parsed.self_closing && !is_void_html_tag(&parsed.name) {
        scopes.push(SvelteBlockKind::Element, element_locals);
    }
}

/// Merge usage from each markup attribute (directive bindings, shorthand
/// expressions, attribute values), returning the `let:` locals the element scope
/// introduces.
fn merge_markup_attr_usage(
    attrs: &[ParsedAttr],
    tag_start: usize,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    current: &[String],
    usage: &mut TemplateUsage,
) -> Vec<String> {
    let mut element_locals = Vec::new();
    for attr in attrs {
        if let Some(binding) = directive_binding_name(&attr.name) {
            merge_expression_usage_allow_dollar_refs_with_bound_targets(
                usage,
                binding,
                imported_bindings,
                bound_targets,
                current,
            );
        }
        if attr.value.is_none()
            && let Some(binding) = directive_shorthand_binding_name(&attr.name)
        {
            merge_expression_usage_allow_dollar_refs_with_bound_targets(
                usage,
                binding,
                imported_bindings,
                bound_targets,
                current,
            );
        }
        if let Some(local) = attr.name.strip_prefix("let:")
            && !local.is_empty()
        {
            let pattern = attr
                .value
                .as_deref()
                .and_then(shorthand_attribute_expression)
                .unwrap_or(local);
            element_locals.extend(merge_svelte_pattern_usage(
                usage,
                pattern,
                imported_bindings,
                bound_targets,
                current,
            ));
            continue;
        }
        if let Some(expr) = shorthand_attribute_expression(&attr.name) {
            merge_expression_usage_allow_dollar_refs_with_bound_targets(
                usage,
                expr,
                imported_bindings,
                bound_targets,
                current,
            );
        }
        if let Some(value) = attr.value.as_deref() {
            usage.set_markup_snippet_anchor(attr.value_offset.map(|offset| tag_start + offset));
            merge_attribute_value_usage(usage, value, imported_bindings, bound_targets, current);
        }
    }
    element_locals
}

fn merge_markup_brace_usage(
    tag: &str,
    tag_start: usize,
    usage: &mut TemplateUsage,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    locals: &[String],
) {
    let mut index = 0;
    let bytes = tag.as_bytes();
    while index < bytes.len() {
        if bytes[index] == b'{' {
            let Some((section, next_index)) = scan_curly_section(tag, index, 1, 1) else {
                break;
            };
            let section_trimmed = section.trim();
            let expr = section_trimmed
                .strip_prefix("@attach")
                .or_else(|| section_trimmed.strip_prefix("..."))
                .map_or(section_trimmed, str::trim);
            // The attribute parser handles the binding in `let:item={alias}`.
            let is_slot_binding = tag[..index]
                .trim_end()
                .strip_suffix('=')
                .and_then(|lhs| lhs.split_whitespace().next_back())
                .is_some_and(|name| name.starts_with("let:"));
            if !expr.is_empty() && !is_slot_binding {
                let expr_offset = expr.as_ptr() as usize - tag.as_ptr() as usize;
                usage.set_markup_snippet_anchor(Some(tag_start + expr_offset));
                merge_expression_usage_allow_dollar_refs_with_bound_targets(
                    usage,
                    expr,
                    imported_bindings,
                    bound_targets,
                    locals,
                );
            }
            index = next_index;
            continue;
        }
        index += 1;
    }
}

fn directive_binding_name(attr_name: &str) -> Option<&str> {
    for prefix in ["use:", "animate:", "in:", "out:", "transition:"] {
        if let Some(rest) = attr_name.strip_prefix(prefix) {
            let binding = rest
                .split('|')
                .next()
                .map(str::trim)
                .filter(|name| !name.is_empty());
            if binding.is_some() {
                return binding;
            }
        }
    }
    None
}

/// Directive shorthands whose *name* is itself a reference to a local binding
/// when written without an explicit value: `bind:open` (= `bind:open={open}`),
/// `style:height` (= `style:height={height}`), `class:active`
/// (= `class:active={active}`). With an explicit `={…}` value the name is a
/// target (child prop, CSS property, or class name), not a local reference, so
/// the caller only consults this for value-less attributes and the value path
/// credits the binding instead. The leading-character guard rejects CSS custom
/// properties (`style:--accent`) that would otherwise parse as a `--foo`
/// pre-decrement expression.
fn directive_shorthand_binding_name(attr_name: &str) -> Option<&str> {
    for prefix in ["bind:", "style:", "class:"] {
        if let Some(rest) = attr_name.strip_prefix(prefix) {
            let binding = rest.split('|').next().map(str::trim).filter(|name| {
                name.chars()
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
            });
            if binding.is_some() {
                return binding;
            }
        }
    }
    None
}

fn shorthand_attribute_expression(attr_name: &str) -> Option<&str> {
    attr_name
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .map(str::trim)
        .filter(|expr| !expr.is_empty())
}

fn merge_attribute_value_usage(
    usage: &mut TemplateUsage,
    value: &str,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    locals: &[String],
) {
    let mut index = 0;
    let mut found_expression = false;
    let bytes = value.as_bytes();

    while index < bytes.len() {
        if bytes[index] == b'{' {
            let Some((expr, next_index)) = scan_curly_section(value, index, 1, 1) else {
                break;
            };
            merge_expression_usage_allow_dollar_refs_with_bound_targets(
                usage,
                expr,
                imported_bindings,
                bound_targets,
                locals,
            );
            found_expression = true;
            index = next_index;
            continue;
        }
        index += 1;
    }

    if !found_expression && value.starts_with('{') && value.ends_with('}') && value.len() >= 2 {
        merge_expression_usage_allow_dollar_refs_with_bound_targets(
            usage,
            &value[1..value.len() - 1],
            imported_bindings,
            bound_targets,
            locals,
        );
    }
}

fn is_void_html_tag(tag_name: &str) -> bool {
    VOID_HTML_TAGS.contains(&tag_name)
}

fn pop_scope(scopes: &mut ScopeStack<SvelteBlockKind>, closing: &str) {
    let kind = match closing {
        "if" => Some(SvelteBlockKind::If),
        "each" => Some(SvelteBlockKind::Each),
        "await" => Some(SvelteBlockKind::Await),
        "key" => Some(SvelteBlockKind::Key),
        "snippet" => Some(SvelteBlockKind::Snippet),
        _ => None,
    };

    let Some(kind) = kind else {
        return;
    };

    if let Some(index) = scopes.innermost_index_of(kind) {
        scopes.truncate(index);
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::{collect_template_usage, collect_template_usage_with_bound_targets};
    use rustc_hash::{FxHashMap, FxHashSet};

    fn imported(names: &[&str]) -> FxHashSet<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    fn bound_targets(pairs: &[(&str, &str)]) -> FxHashMap<String, String> {
        pairs
            .iter()
            .map(|(local, target)| ((*local).to_string(), (*target).to_string()))
            .collect()
    }

    #[test]
    fn plain_expression_marks_binding_used() {
        let usage = collect_template_usage(
            "<script>import { formatDate } from './utils';</script><p>{formatDate(value)}</p>",
            &imported(&["formatDate"]),
        );

        assert!(usage.used_bindings.contains("formatDate"));
    }

    #[test]
    fn each_defaults_read_outer_values_and_keep_aliases_local() {
        let usage = collect_template_usage(
            "{#each items as { name = DEFAULT_NAME, data: [id = getId(name)] }, i (id)}{name}{id}{i}{/each}",
            &imported(&["DEFAULT_NAME", "getId", "name", "data", "id", "i"]),
        );
        assert_eq!(usage.used_bindings, imported(&["DEFAULT_NAME", "getId"]));
    }

    #[test]
    fn each_comments_keep_keys_separate_from_defaults() {
        let usage = collect_template_usage(
            "{#each items as { label = fallback } /* (note) */ (label)}{label}{/each}\
             {#each items as { [KEY]: value }}{value}{/each}",
            &imported(&["label", "fallback", "KEY", "value"]),
        );
        assert_eq!(usage.used_bindings, imported(&["fallback", "KEY"]));
    }

    #[test]
    fn each_defaults_see_slot_aliases_only_inside_the_slot() {
        let usage = collect_template_usage(
            "<Slot let:item={alias}>{#each rows as { value = alias, other = item }}{value}{/each}</Slot>",
            &imported(&["alias", "item", "value"]),
        );
        assert_eq!(usage.used_bindings, imported(&["item"]));
    }

    #[test]
    fn await_defaults_see_outer_locals_but_not_the_previous_branch() {
        let usage = collect_template_usage(
            "{#each rows as row}{#await p then { count = fallbackCount, message = row.text }}{count}\
             {:catch { reason = message }}{reason}{/await}{/each}\
             {#await q}{:then [value = $store]}{value}{/await}",
            &imported(&[
                "fallbackCount",
                "count",
                "row",
                "message",
                "reason",
                "store",
                "value",
            ]),
        );
        assert_eq!(
            usage.used_bindings,
            imported(&["fallbackCount", "message", "store"])
        );
    }

    #[test]
    fn each_alias_shadows_import_name() {
        let usage = collect_template_usage(
            "<script>import { item } from './utils';</script>{#each items as item}<p>{item}</p>{/each}",
            &imported(&["item"]),
        );

        assert!(usage.is_empty());
    }

    #[test]
    fn await_then_alias_shadows_import_name() {
        let usage = collect_template_usage(
            "<script>import { value } from './utils';</script>{#await promise}{:then value}<p>{value}</p>{/await}",
            &imported(&["value"]),
        );

        assert!(usage.is_empty());
    }

    #[test]
    fn namespace_member_accesses_are_retained() {
        let usage = collect_template_usage(
            "<script>import * as utils from './utils';</script><p>{utils.formatDate(value)}</p>",
            &imported(&["utils"]),
        );

        assert!(usage.used_bindings.contains("utils"));
        assert_eq!(usage.member_accesses.len(), 1);
        assert_eq!(usage.member_accesses[0].object, "utils");
        assert_eq!(usage.member_accesses[0].member, "formatDate");
    }

    #[test]
    fn styles_are_ignored() {
        let usage = collect_template_usage(
            "<style>.button { color: red; }</style><script>import { button } from './utils';</script>",
            &imported(&["button"]),
        );

        assert!(usage.is_empty());
    }

    #[test]
    fn component_tags_mark_imported_components_used() {
        let usage = collect_template_usage(
            "<script>import FancyButton from './FancyButton.svelte';</script><FancyButton />",
            &imported(&["FancyButton"]),
        );

        assert!(usage.used_bindings.contains("FancyButton"));
    }

    #[test]
    fn namespaced_component_tags_record_member_usage() {
        let usage = collect_template_usage(
            "<script>import * as Icons from './icons';</script><Icons.Alert />",
            &imported(&["Icons"]),
        );

        assert!(usage.used_bindings.contains("Icons"));
        assert_eq!(usage.member_accesses.len(), 1);
        assert_eq!(usage.member_accesses[0].object, "Icons");
        assert_eq!(usage.member_accesses[0].member, "Alert");
    }

    #[test]
    fn directive_names_mark_imported_actions_used() {
        let usage = collect_template_usage(
            "<script>import { tooltip } from './actions';</script><button use:tooltip>Hi</button>",
            &imported(&["tooltip"]),
        );

        assert!(usage.used_bindings.contains("tooltip"));
    }

    #[test]
    fn attribute_value_expressions_mark_imported_bindings_used() {
        let usage = collect_template_usage(
            "<script>import { isActive } from './state';</script><button class:active={isActive}>Hi</button>",
            &imported(&["isActive"]),
        );

        assert!(usage.used_bindings.contains("isActive"));
    }

    #[test]
    fn inline_spread_object_marks_nested_expression_used() {
        let usage = collect_template_usage(
            r#"<button {...{ "data-x": inSpread() }}>x</button>"#,
            &imported(&["inSpread"]),
        );

        assert!(usage.used_bindings.contains("inSpread"));
    }

    #[test]
    fn shorthand_attributes_mark_imported_bindings_used() {
        let usage = collect_template_usage(
            "<script>import { page } from './stores';</script><Component {page} />",
            &imported(&["page"]),
        );

        assert!(usage.used_bindings.contains("page"));
    }

    #[test]
    fn shadowed_shorthand_attribute_records_no_whole_object_use() {
        let usage = collect_template_usage(
            "{#each rows as { data }}<Row {data} />{/each}\
             {#snippet cell(data)}<Cell {data} />{/snippet}",
            &imported(&["data"]),
        );

        assert!(usage.whole_object_uses.is_empty(), "{usage:?}");
    }

    #[test]
    fn dollar_store_refs_mark_imported_store_used() {
        let usage = collect_template_usage(
            "<script>import { page } from './stores';</script><p>{$page.url.pathname}</p>",
            &imported(&["page"]),
        );

        assert!(usage.used_bindings.contains("page"));
    }

    #[test]
    fn let_directives_shadow_imported_names() {
        let usage = collect_template_usage(
            "<script>import { item } from './utils';</script><Slot let:item><p>{item}</p></Slot>",
            &imported(&["item"]),
        );

        assert!(usage.used_bindings.is_empty());
        assert!(usage.member_accesses.is_empty());
    }

    #[test]
    fn local_let_bindings_shadow_imported_component_tags() {
        let usage = collect_template_usage(
            "<script>import Item from './Item.svelte';</script><Slot let:Item><Item /></Slot>",
            &imported(&["Item"]),
        );

        assert!(usage.used_bindings.is_empty());
        assert!(usage.member_accesses.is_empty());
    }

    #[test]
    fn empty_imported_bindings_returns_empty_usage() {
        let usage = collect_template_usage("<p>{formatDate(value)}</p>", &imported(&[]));

        assert!(usage.is_empty());
    }

    #[test]
    fn html_comments_are_stripped() {
        let usage = collect_template_usage(
            "<!-- {hidden(value)} --><p>{visible(value)}</p>",
            &imported(&["hidden", "visible"]),
        );

        assert!(usage.used_bindings.contains("visible"));
        assert!(!usage.used_bindings.contains("hidden"));
    }

    #[test]
    fn overlapping_ranges_are_merged_during_stripping() {
        let usage = collect_template_usage(
            "<script>let x;</script><!-- comment --><style>p{}</style><p>{fmt(v)}</p>",
            &imported(&["fmt"]),
        );

        assert!(usage.used_bindings.contains("fmt"));
    }

    #[test]
    fn snippet_body_uses_outer_imported_bindings() {
        let usage = collect_template_usage(
            "{#snippet row(local)}<p>{format(local)}</p>{/snippet}",
            &imported(&["format"]),
        );

        assert!(usage.used_bindings.contains("format"));
    }

    #[test]
    fn snippet_typed_params_do_not_stack_overflow() {
        let usage = collect_template_usage(
            "{#snippet Link({ href, content }: Props)}<a {href}>{content}</a>{/snippet}",
            &imported(&["href", "content"]),
        );

        assert!(usage.is_empty());
    }

    #[test]
    fn at_html_marks_expression_used() {
        let usage = collect_template_usage("{@html sanitize(content)}", &imported(&["sanitize"]));

        assert!(usage.used_bindings.contains("sanitize"));
    }

    #[test]
    fn srcdoc_bindings_are_captured_and_static_srcdoc_is_not() {
        let sink_paths = |source: &str| -> Vec<String> {
            collect_template_usage(source, &imported(&[]))
                .security_sinks
                .into_iter()
                .map(|sink| sink.callee_path)
                .collect()
        };
        for source in [
            "<iframe srcdoc={html}></iframe>",
            "<iframe {srcdoc}></iframe>",
            "<iframe srcdoc=\"<p>{html}</p>\"></iframe>",
        ] {
            assert_eq!(sink_paths(source), vec!["template.srcdoc"], "{source}");
        }
        assert!(sink_paths("<iframe srcdoc=\"<p>static</p>\"></iframe>").is_empty());
    }

    #[test]
    fn at_render_marks_expression_used() {
        let usage = collect_template_usage("{@render header()}", &imported(&["header"]));

        assert!(usage.used_bindings.contains("header"));
    }

    #[test]
    fn at_attach_marks_expression_used() {
        let usage = collect_template_usage(
            "<div {@attach myAttach}>Attached</div>",
            &imported(&["myAttach"]),
        );

        assert!(usage.used_bindings.contains("myAttach"));
    }

    #[test]
    fn event_handler_arrow_member_access_maps_script_instance_to_class() {
        let usage = collect_template_usage_with_bound_targets(
            "<button onclick={() => counter.bump()}>{counter.value}</button>",
            &imported(&[]),
            &bound_targets(&[("counter", "Counter")]),
            &FxHashMap::default(),
        );

        assert!(
            usage
                .member_accesses
                .iter()
                .any(|access| access.object == "Counter" && access.member == "bump"),
            "counter.bump() should map to Counter.bump, found: {:?}",
            usage.member_accesses
        );
        assert!(
            usage
                .member_accesses
                .iter()
                .any(|access| access.object == "Counter" && access.member == "value"),
            "counter.value should map to Counter.value, found: {:?}",
            usage.member_accesses
        );
    }

    #[test]
    fn template_locals_shadow_script_instance_bindings() {
        let usage = collect_template_usage_with_bound_targets(
            "{#each rows as counter}<button onclick={() => { other.go(); counter.bump(); }} />{/each}",
            &imported(&[]),
            &bound_targets(&[("counter", "Counter"), ("other", "Other")]),
            &FxHashMap::default(),
        );

        assert!(
            usage
                .member_accesses
                .iter()
                .any(|access| access.object == "Other" && access.member == "go"),
            "other.go() should still map to Other.go, found: {:?}",
            usage.member_accesses
        );
        assert!(
            !usage
                .member_accesses
                .iter()
                .any(|access| access.object == "Counter" && access.member == "bump"),
            "shadowed counter.bump() must not map to Counter.bump, found: {:?}",
            usage.member_accesses
        );
    }

    fn iterable_types(pairs: &[(&str, &str)]) -> FxHashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn each_item_typed_to_element_class_credits_member_access() {
        // `{#each utils as util}` where `utils` is `Util[]`: member accesses on
        // the item credit the `Util` class (issue #1707 follow-up).
        let usage = collect_template_usage_with_bound_targets(
            "{#each utils as util, i (i)}<p>{util.getter} {util.property} {util.hello()}</p>{/each}",
            &imported(&[]),
            &FxHashMap::default(),
            &iterable_types(&[("utils", "Util")]),
        );

        for member in ["getter", "property", "hello"] {
            assert!(
                usage
                    .member_accesses
                    .iter()
                    .any(|access| access.object == "Util" && access.member == member),
                "util.{member} should map to Util.{member}, found: {:?}",
                usage.member_accesses
            );
        }
    }

    #[test]
    fn each_index_alias_is_not_typed_as_element_class() {
        let usage = collect_template_usage_with_bound_targets(
            "{#each utils as util, index}<p>{index.toFixed()}</p>{/each}",
            &imported(&[]),
            &FxHashMap::default(),
            &iterable_types(&[("utils", "Util")]),
        );

        assert!(
            !usage
                .member_accesses
                .iter()
                .any(|access| access.object == "Util"),
            "index member access must not map to the element class, found: {:?}",
            usage.member_accesses
        );
    }

    #[test]
    fn each_destructured_item_is_not_typed() {
        let usage = collect_template_usage_with_bound_targets(
            "{#each utils as { id }}<p>{id}</p>{/each}",
            &imported(&[]),
            &FxHashMap::default(),
            &iterable_types(&[("utils", "Util")]),
        );

        assert!(
            !usage
                .member_accesses
                .iter()
                .any(|access| access.object == "Util"),
            "destructured item must not credit the element class, found: {:?}",
            usage.member_accesses
        );
    }

    #[test]
    fn each_untyped_source_leaves_item_unmapped() {
        // Neuter check: no known element type for the source, the item stays a
        // local and its member accesses are not credited.
        let usage = collect_template_usage_with_bound_targets(
            "{#each utils as util}<p>{util.getter}</p>{/each}",
            &imported(&[]),
            &FxHashMap::default(),
            &FxHashMap::default(),
        );

        assert!(
            !usage
                .member_accesses
                .iter()
                .any(|access| access.object == "Util"),
            "untyped each item must not credit any class, found: {:?}",
            usage.member_accesses
        );
    }

    #[test]
    fn at_const_marks_rhs_expression_used() {
        let usage = collect_template_usage(
            "{#each items as item}{@const label = format(item)}<p>{label}</p>{/each}",
            &imported(&["format"]),
        );

        assert!(usage.used_bindings.contains("format"));
    }

    #[test]
    fn at_const_shadows_subsequent_usages() {
        let usage = collect_template_usage(
            "{#each items as item}{@const myVal = item.name}<p>{myVal}</p>{/each}",
            &imported(&["myVal"]),
        );

        assert!(!usage.used_bindings.contains("myVal"));
    }

    #[test]
    fn at_debug_marks_expression_used() {
        let usage = collect_template_usage("{@debug count}", &imported(&["count"]));

        assert!(usage.used_bindings.contains("count"));
    }

    #[test]
    fn else_if_marks_condition_used() {
        let usage = collect_template_usage(
            "{#if a}<p>a</p>{:else if isReady}<p>b</p>{/if}",
            &imported(&["isReady"]),
        );

        assert!(usage.used_bindings.contains("isReady"));
    }

    #[test]
    fn else_branch_does_not_generate_usage() {
        let usage = collect_template_usage(
            "{#if cond}<p>a</p>{:else}<p>{fallback(x)}</p>{/if}",
            &imported(&["fallback"]),
        );

        assert!(usage.used_bindings.contains("fallback"));
    }

    #[test]
    fn if_block_marks_condition_expression_used() {
        let usage = collect_template_usage(
            "{#if isVisible}<p>Hello</p>{/if}",
            &imported(&["isVisible"]),
        );

        assert!(usage.used_bindings.contains("isVisible"));
    }

    #[test]
    fn closing_unknown_block_kind_is_no_op() {
        let usage = collect_template_usage("{/unknownblock}<p>{fmt(x)}</p>", &imported(&["fmt"]));

        assert!(usage.used_bindings.contains("fmt"));
    }

    #[test]
    fn each_key_expression_marks_binding_used() {
        let usage = collect_template_usage(
            "{#each items as item (getId(item))}<p>{item}</p>{/each}",
            &imported(&["getId"]),
        );

        assert!(usage.used_bindings.contains("getId"));
    }

    #[test]
    fn each_key_expression_has_access_to_each_locals() {
        let usage = collect_template_usage(
            "{#each items as item (item.id)}<p>{item}</p>{/each}",
            &imported(&["item"]),
        );

        assert!(usage.is_empty());
    }

    #[test]
    fn catch_binding_shadows_import_name() {
        let usage = collect_template_usage(
            "{#await promise}{:catch error}<p>{error}</p>{/await}",
            &imported(&["error"]),
        );

        assert!(usage.is_empty());
    }

    #[test]
    fn catch_without_binding_does_not_crash() {
        let usage = collect_template_usage(
            "{#await loadData()}{:catch}<p>Error</p>{/await}",
            &imported(&["loadData"]),
        );

        assert!(usage.used_bindings.contains("loadData"));
    }

    #[test]
    fn await_then_shorthand_without_binding_credits_expression() {
        let usage = collect_template_usage(
            "{#await delay(1) then}<p>Done</p>{/await}",
            &imported(&["delay"]),
        );

        assert!(usage.used_bindings.contains("delay"));
    }

    #[test]
    fn await_then_shorthand_binding_shadows_import_name() {
        let usage = collect_template_usage(
            "{#await load() then value}<p>{value}</p>{/await}",
            &imported(&["load", "value"]),
        );

        assert!(usage.used_bindings.contains("load"));
        assert!(!usage.used_bindings.contains("value"));
    }

    #[test]
    fn await_shorthand_keyword_inside_expression_is_not_a_branch() {
        let usage = collect_template_usage(
            "{#await load(\"a then b\").then((x) => x) then value}<p>{value}</p>{/await}",
            &imported(&["load"]),
        );

        assert!(usage.used_bindings.contains("load"));
    }

    #[test]
    fn declaration_tag_credits_expression() {
        let usage = collect_template_usage(
            "{#if true}{const label = $derived(format(item))}<p>{label}</p>{/if}",
            &imported(&["format", "item"]),
        );

        assert!(usage.used_bindings.contains("format"));
        assert!(usage.used_bindings.contains("item"));
    }

    #[test]
    fn destructuring_declaration_tag_credits_expression() {
        for template in [
            "{#if true}{const { Del } = getX(p)}<b>{Del}</b>{/if}",
            "{const { Del, nested: [Other = fallback] } = getX(p)}<b>{Del}{Other}</b>",
            "{#if true}{const [Del] = getX(p)}<b>{Del}</b>{/if}",
            "{const { Del } = $derived(getX(p))}",
            "{const [Del] = $derived(getX(p))}",
            "{@const { Del } = getX(p)}",
        ] {
            let usage = collect_template_usage(
                template,
                &imported(&["getX", "p", "fallback", "unusedHelper"]),
            );
            assert!(
                usage.used_bindings.contains("getX"),
                "{template}: {:?}",
                usage.used_bindings
            );
            assert!(
                usage.used_bindings.contains("p"),
                "{template}: {:?}",
                usage.used_bindings
            );
            assert!(!usage.used_bindings.contains("unusedHelper"), "{template}");
        }
        let usage = collect_template_usage(
            "{const { Del = fallback } = getX(p)}",
            &imported(&["getX", "p", "fallback"]),
        );
        assert!(usage.used_bindings.contains("fallback"));
    }

    #[test]
    fn destructuring_declaration_tag_binding_shadows_later_import_use() {
        let usage = collect_template_usage(
            "{const { Del = defaultValue } = load()}<p>{Del}</p>",
            &imported(&["Del", "defaultValue", "load"]),
        );
        assert!(usage.used_bindings.contains("load"));
        assert!(usage.used_bindings.contains("defaultValue"));
        assert!(
            !usage.used_bindings.contains("Del"),
            "{:?}",
            usage.used_bindings
        );
    }

    #[test]
    fn destructuring_declaration_tag_ternary_default_binds_the_declared_name() {
        for template in [
            "{const { Del = flag ? null : service } = load()}<p>{Del}{service.run()}</p>",
            "{const { prop: Del = flag ? null : service } = load()}<p>{Del}{service.run()}</p>",
            "{const { nested: { Del = flag ? null : service } = fallback } = load()}<p>{Del}{service.run()}</p>",
        ] {
            let usage = collect_template_usage_with_bound_targets(
                template,
                &imported(&["Del", "flag", "load", "fallback"]),
                &bound_targets(&[("service", "Service")]),
                &FxHashMap::default(),
            );
            assert!(
                usage
                    .member_accesses
                    .iter()
                    .any(|access| access.object == "Service" && access.member == "run"),
                "{template}: {:?}",
                usage.member_accesses
            );
            assert!(
                !usage.used_bindings.contains("Del"),
                "{template}: {:?}",
                usage.used_bindings
            );
        }
    }

    #[test]
    fn let_declaration_tag_credits_expression_and_binds_locals() {
        for template in [
            "{#if p}{let q = letX(p)}<b>{q}</b>{/if}",
            "{#if p}{let q = $state(letX(p))}<b>{q}</b>{/if}",
            "{#if p}{let { q = fallback } = letX(p)}<b>{q}</b>{/if}",
            "{#if p}{let [q] = letX(p)}<b>{q}</b>{/if}",
        ] {
            let usage = collect_template_usage(
                template,
                &imported(&["letX", "p", "q", "fallback", "unusedHelper"]),
            );
            assert!(
                usage.used_bindings.contains("letX"),
                "{template}: {:?}",
                usage.used_bindings
            );
            assert!(
                usage.used_bindings.contains("p"),
                "{template}: {:?}",
                usage.used_bindings
            );
            assert!(
                !usage.used_bindings.contains("unusedHelper"),
                "{template}: {:?}",
                usage.used_bindings
            );
        }

        let shadowed = collect_template_usage(
            "{#if true}{let { Del = defaultValue } = load()}<p>{Del}</p>{/if}",
            &imported(&["Del", "defaultValue", "load"]),
        );
        assert!(shadowed.used_bindings.contains("load"));
        assert!(shadowed.used_bindings.contains("defaultValue"));
        assert!(!shadowed.used_bindings.contains("Del"));

        let uninitialized = collect_template_usage(
            "{#if true}{let count}<input bind:value={count} />{/if}",
            &imported(&["count"]),
        );
        assert!(!uninitialized.used_bindings.contains("count"));
    }

    #[test]
    fn declaration_tags_credit_reads_and_bind_locals() {
        let imports = imported(&["q", "r", "f", "d", "y", "Row"]);
        for (declaration, values, types) in [
            ("let q", &[][..], &[][..]),
            ("let q: Row", &[], &["Row"]),
            ("let q = f()", &["f"], &[]),
            ("let q: Row[] = f()", &["f"], &["Row"]),
            ("const q: Row | null = f()", &["f"], &["Row"]),
            ("@const q: Map<string, Row> = f()", &["f"], &["Row"]),
            ("let q, r = d", &["d"], &[]),
            ("let r = d, { q } = f()", &["d", "f"], &[]),
            ("let { q = d } = f()", &["d", "f"], &[]),
            ("let[q] = f()", &["f"], &[]),
            ("let/* note */q = f()", &["f"], &[]),
            ("const q = f() /* x, y, z */", &["f"], &[]),
        ] {
            let usage = collect_template_usage(
                &format!("{{#if ok}}{{{declaration}}}<b>{{q}}</b>{{/if}}{{y}}"),
                &imports,
            );
            let mut expected = imported(values);
            expected.insert("y".to_string());
            assert_eq!(usage.used_bindings, expected, "{declaration}");
            assert_eq!(usage.type_bindings, imported(types), "{declaration}");
        }

        let commented =
            collect_template_usage("{#if ok}{let q = f() /* x, y, z */}{y}{/if}{q}", &imports);
        assert_eq!(commented.used_bindings, imported(&["f", "y", "q"]));
    }

    #[test]
    fn expression_starting_with_const_prefix_is_not_a_declaration_tag() {
        let usage = collect_template_usage(
            "<p>{constant}{letter}</p>",
            &imported(&["constant", "letter"]),
        );

        assert!(usage.used_bindings.contains("constant"));
        assert!(usage.used_bindings.contains("letter"));
    }

    #[test]
    fn html_doctype_and_processing_instructions_are_ignored() {
        let usage = collect_template_usage(
            "<!DOCTYPE html><?xml version=\"1.0\"?><p>{fmt(x)}</p>",
            &imported(&["fmt"]),
        );

        assert!(usage.used_bindings.contains("fmt"));
    }

    #[test]
    fn void_html_tags_do_not_push_element_scope() {
        let usage = collect_template_usage(
            "<div><input value={val} /><p>{handler(x)}</p></div>",
            &imported(&["val", "handler"]),
        );

        assert!(usage.used_bindings.contains("val"));
        assert!(usage.used_bindings.contains("handler"));
    }

    #[test]
    fn closing_markup_tag_pops_element_scope() {
        let usage = collect_template_usage(
            "<div let:item><p>{item}</p></div><p>{helper(x)}</p>",
            &imported(&["item", "helper"]),
        );

        assert!(usage.used_bindings.contains("helper"));
    }

    #[test]
    fn directive_with_modifier_strips_pipe() {
        let usage = collect_template_usage(
            "<div transition:fade|local>content</div>",
            &imported(&["fade"]),
        );

        assert!(usage.used_bindings.contains("fade"));
    }

    #[test]
    fn unquoted_attribute_value_is_parsed() {
        let usage =
            collect_template_usage("<div data-value=hello>content</div>", &imported(&["hello"]));

        assert!(usage.is_empty());
    }

    #[test]
    fn attribute_without_value_is_handled() {
        let usage = collect_template_usage(
            "<button disabled><p>{action(x)}</p></button>",
            &imported(&["action"]),
        );

        assert!(usage.used_bindings.contains("action"));
    }

    #[test]
    fn interpolated_attribute_value_marks_binding_used() {
        let usage = collect_template_usage(
            "<div class=\"prefix-{cls}-suffix\">content</div>",
            &imported(&["cls"]),
        );

        assert!(usage.used_bindings.contains("cls"));
    }

    #[test]
    fn empty_curly_braces_produce_no_usage() {
        let usage = collect_template_usage("{ }<p>{fmt(x)}</p>", &imported(&["fmt"]));

        assert!(usage.used_bindings.contains("fmt"));
    }

    #[test]
    fn self_closing_tag_does_not_push_scope() {
        let usage = collect_template_usage("<br /><p>{fmt(x)}</p>", &imported(&["fmt"]));

        assert!(usage.used_bindings.contains("fmt"));
    }

    #[test]
    fn nested_each_and_if_scoping_works_correctly() {
        let usage = collect_template_usage(
            "{#each rows as row}{#if row.visible}<p>{format(row.name)}</p>{/if}{/each}",
            &imported(&["format", "row"]),
        );

        assert!(usage.used_bindings.contains("format"));
        assert!(!usage.used_bindings.contains("row"));
    }

    #[test]
    fn closing_tag_without_element_scope_is_safe() {
        let usage = collect_template_usage("</div><p>{fmt(x)}</p>", &imported(&["fmt"]));

        assert!(usage.used_bindings.contains("fmt"));
    }

    #[test]
    fn snippet_closing_pops_scope_correctly() {
        let usage = collect_template_usage(
            "{#snippet cell(item)}<p>{item}</p>{/snippet}<p>{outer(x)}</p>",
            &imported(&["item", "outer"]),
        );

        assert!(!usage.used_bindings.contains("item"));
        assert!(usage.used_bindings.contains("outer"));
    }

    #[test]
    fn key_block_closing_pops_scope() {
        let usage = collect_template_usage(
            "{#key id}<Child />{/key}<p>{helper(x)}</p>",
            &imported(&["id", "Child", "helper"]),
        );

        assert!(usage.used_bindings.contains("id"));
        assert!(usage.used_bindings.contains("Child"));
        assert!(usage.used_bindings.contains("helper"));
    }

    #[test]
    fn single_quoted_attribute_value_expressions_are_parsed() {
        let usage = collect_template_usage(
            "<div title='{getName()}'>content</div>",
            &imported(&["getName"]),
        );

        assert!(usage.used_bindings.contains("getName"));
    }

    // The `<svelte:component this={X}>` / `<svelte:element this={tag}>` bound
    // target is already credited by the generic attribute-value scan in
    // `apply_markup_tag` (`this` is an ordinary attr whose `{...}` value flows
    // through `merge_attribute_value_usage`), so no special-element dispatch is
    // needed. These tests pin that behavior, including for `<svelte:self>`.
    #[test]
    fn svelte_component_this_credits_target() {
        let usage = collect_template_usage(
            "<script>import Foo from './Foo.svelte';</script><svelte:component this={Foo} />",
            &imported(&["Foo"]),
        );
        assert!(
            usage.used_bindings.contains("Foo"),
            "Foo should be credited via the existing attr-value scan, got: {usage:?}"
        );
    }

    #[test]
    fn svelte_element_this_credits_tag_binding() {
        let usage = collect_template_usage(
            "<script>let tag = 'div';</script><svelte:element this={tag}>x</svelte:element>",
            &imported(&["tag"]),
        );
        assert!(
            usage.used_bindings.contains("tag"),
            "tag should be credited via the existing attr-value scan, got: {usage:?}"
        );
    }

    #[test]
    fn markup_script_attribute_credits_binding() {
        let usage = collect_template_usage(
            "<script>import { handleLoad } from './x';</script>\n\
             <script src=\"/embed.js\" onload={handleLoad}></script>",
            &imported(&["handleLoad"]),
        );
        assert!(usage.used_bindings.contains("handleLoad"), "{usage:?}");
    }

    #[test]
    fn snippet_parameter_defaults_credit_reads_and_keep_parameters_local() {
        for params in [
            "{ item = flag ? x : y }",
            "{ item = flag ? x : y }: Props",
            "item = flag ? x : y",
            "[item = flag ? x : y]",
            "item, other = item ?? (flag ? x : y)",
        ] {
            let template = format!("{{#snippet row({params})}}<p>{{item}}</p>{{/snippet}}");
            let usage = collect_template_usage(&template, &imported(&["flag", "x", "y", "item"]));
            for name in ["flag", "x", "y"] {
                assert!(
                    usage.used_bindings.contains(name),
                    "{template}: missing {name}: {:?}",
                    usage.used_bindings
                );
            }
            assert!(
                !usage.used_bindings.contains("item"),
                "{template}: {:?}",
                usage.used_bindings
            );
        }
    }

    #[test]
    fn nested_patterns_with_defaults_shadow_imported_names() {
        for template in [
            "{const [{ Del } = {}] = load()}<p>{Del}</p>",
            "{const [[Del] = []] = load()}<p>{Del}</p>",
            "{const [[{ Del } = {}]] = load()}<p>{Del}</p>",
            "{const [[Del] = other ? [a] : [b]] = load()}<p>{Del}</p>",
            "{const { outer: { Del } = {} } = load()}<p>{Del}</p>",
            "{@const [{ Del } = {}] = load()}<p>{Del}</p>",
        ] {
            let usage =
                collect_template_usage(template, &imported(&["Del", "load", "other", "a", "b"]));
            assert!(
                !usage.used_bindings.contains("Del"),
                "{template}: {:?}",
                usage.used_bindings
            );
        }
    }
}
