//! Caller facts from the shared quote-aware markup scanner.

use super::component_slots::SlotScan;
use super::recovery::RecoveryScanner;
use super::scanners::is_html_tag_start;
use super::shared::{ParsedAttr, ParsedTag, kebab_to_camel_case, parse_tag_attrs, uppercase_first};
use crate::js_text::JsText;
use fallow_types::extract::{
    ComponentContractFacts, ComponentFramework, ComponentInvocation, ComponentReference,
    ImportInfo, normalized_event_name,
};

pub fn collect(
    source: &str,
    imports: &[ImportInfo],
    framework: ComponentFramework,
    offset: u32,
    bindings: &[fallow_types::extract::ComponentSpreadBinding],
    aliases: &[fallow_types::extract::ComponentAliasBinding],
) -> ComponentContractFacts {
    let names = ScriptNames { imports, aliases };
    let mut facts = ComponentContractFacts::default();
    let mut scanner = RecoveryScanner::new(source);
    let interpolation = interpolation_brace_len(framework);
    let mut vue_binding_exprs: Vec<String> = Vec::new();
    let mut slots = SlotScan::default();
    let mut cursor = 0;
    while cursor < source.len() {
        let Some(relative) = source[cursor..]
            .find(|character| character == '<' || (character == '{' && interpolation.is_some()))
        else {
            break;
        };
        let start = cursor + relative;
        if source.as_bytes()[start] == b'{' && slots.is_in_pre() {
            cursor = start + 1;
            continue;
        }
        if let Some(next) = skip_non_tag(source, start, interpolation, framework, &mut scanner) {
            collect_svelte_tag_escapes(&source[start..next], framework, names, &mut facts);
            cursor = next;
            continue;
        }
        let Some((tag, end)) = scanner.html_tag(start) else {
            facts.incomplete_frameworks.push(framework);
            facts.has_unreadable_vue_markup |= framework == ComponentFramework::Vue;
            break;
        };
        cursor = end;
        if let Some(name) = tag.strip_prefix("</") {
            if framework == ComponentFramework::Vue {
                slots.close_tag(name.trim_end_matches('>').trim(), start, source, &mut facts);
            }
            continue;
        }
        if tag.starts_with("<!") {
            continue;
        }
        let parsed = parse_tag_attrs(tag, true);
        let name = parsed.name.as_str();
        if matches!(name, "script" | "style") {
            let closing = format!("</{name}");
            cursor = source[cursor..]
                .find(&closing)
                .map_or(source.len(), |end| cursor + end + closing.len());
            continue;
        }
        if framework == ComponentFramework::Vue {
            collect_vue_tag_bindings(&parsed.attrs, &mut vue_binding_exprs);
            if slots.is_outside_root_tags() && is_unreadable_vue_template(&parsed) {
                facts.has_unreadable_vue_markup = true;
                facts.incomplete_frameworks.push(framework);
            }
        }
        collect_attribute_escapes(&parsed.attrs, names, framework, &mut facts);
        if framework == ComponentFramework::Vue && slots.is_text_tag(&parsed) {
            slots.open_tag(&parsed, start, cursor, None, &mut facts);
            continue;
        }
        let dynamic = is_dynamic_tag(name, &parsed.attrs, framework);
        if dynamic {
            collect_dynamic_tag(&parsed, framework, start as u32 + offset, &mut facts);
        }
        let Some(target) = resolve_tag(
            name,
            imports,
            aliases,
            framework,
            start as u32 + offset,
            &mut facts,
        ) else {
            if framework == ComponentFramework::Vue {
                slots.open_tag(&parsed, start, cursor, None, &mut facts);
                if name == "textarea" && !parsed.self_closing {
                    cursor = textarea_end(source, cursor);
                }
            }
            continue;
        };
        let markup = Markup {
            source,
            framework,
            bindings,
            vue_binding_exprs: &vue_binding_exprs,
        };
        let span = (start as u32 + offset, cursor);
        facts
            .invocations
            .push(read_invocation(&markup, &parsed, span, target, dynamic));
        if framework == ComponentFramework::Vue {
            let invocation = facts.invocations.len() - 1;
            slots.open_tag(&parsed, start, cursor, Some(invocation), &mut facts);
        }
    }
    if framework == ComponentFramework::Vue {
        facts.slots = Some(slots.finish(offset, &mut facts.invocations));
    }
    facts
}

/// The position of the closing tag after `start`. Vue reads the content of a
/// `<textarea>` as text.
fn textarea_end(source: &str, start: usize) -> usize {
    source[start..]
        .find("</textarea")
        .map_or(source.len(), |end| start + end)
}

/// The names of the script that can hold a component.
#[derive(Clone, Copy)]
struct ScriptNames<'a> {
    imports: &'a [ImportInfo],
    aliases: &'a [fallow_types::extract::ComponentAliasBinding],
}

/// The template facts that decide which props a tag supplies.
struct Markup<'a> {
    source: &'a str,
    framework: ComponentFramework,
    bindings: &'a [fallow_types::extract::ComponentSpreadBinding],
    vue_binding_exprs: &'a [String],
}

/// The caller for a component tag. `span_start` is its position in the
/// original source, and `content_start` is the end of the tag in the markup.
fn read_invocation(
    markup: &Markup<'_>,
    tag: &ParsedTag,
    (span_start, content_start): (u32, usize),
    TagTarget { target, binding }: TagTarget<'_>,
    dynamic: bool,
) -> ComponentInvocation {
    let Markup {
        source,
        framework,
        bindings,
        ..
    } = *markup;
    let mut supplied = Vec::new();
    let mut supplied_properties = Vec::new();
    let mut unknown_props = dynamic;
    for attr in &tag.attrs {
        if framework == ComponentFramework::Lit && attr.name.starts_with('.') {
            supplied_properties.push(attr.name[1..].to_string());
            continue;
        }
        unknown_props |= attribute_supply(attr, framework, &mut supplied, bindings, source);
    }
    // Template scope and dynamic aliases require the framework's compiler.
    // Retaining caller uncertainty prevents a shadowed tag from proving absence.
    let shadowed = binding.is_some_and(|binding| {
        template_binding_may_shadow(framework, source, binding, markup.vue_binding_exprs)
    });
    unknown_props |= shadowed;
    if framework == ComponentFramework::Svelte && !tag.self_closing {
        let closing = format!("</{}>", tag.name);
        if let Some(end) = source[content_start..].find(&closing) {
            if !source[content_start..content_start + end].trim().is_empty() {
                supplied.push("children".to_string());
            }
        } else {
            unknown_props = true;
        }
    }
    supplied.sort_unstable();
    supplied.dedup();
    ComponentInvocation {
        target,
        span_start,
        supplied,
        supplied_properties,
        unknown_props,
        fallthrough_root: false,
        framework,
        filled_slots: (framework == ComponentFramework::Vue && !dynamic && !shadowed)
            .then(Vec::new),
        listened_events: (framework == ComponentFramework::Vue && !dynamic && !shadowed)
            .then(|| listened_events(&tag.attrs))
            .flatten(),
        slot_host: None,
    }
}

/// The cursor after the text at `start` when it is not a tag to read: a text
/// expression, a comment, or a `<` that HTML reads as text. A text expression
/// is skipped as a unit, so a `<` inside it (`{{ a<b }}`, `{a<b}`) cannot hide
/// a later tag.
fn skip_non_tag(
    source: &str,
    start: usize,
    interpolation: Option<usize>,
    framework: ComponentFramework,
    scanner: &mut RecoveryScanner<'_>,
) -> Option<usize> {
    if source.as_bytes()[start] == b'{' {
        let len = interpolation?;
        // A Handlebars comment is prose, so the expression scanner must not
        // read an apostrophe or `//` in it as code.
        for (open, close) in [("{{!--", "--}}"), ("{{!", "}}")] {
            if len == 2 && source[start..].starts_with(open) {
                return Some(
                    source[start + open.len()..]
                        .find(close)
                        .map_or(start + 1, |end| start + open.len() + end + close.len()),
                );
            }
        }
        return Some(
            source[start..]
                .starts_with(&"{{"[..len])
                .then(|| scanner.curly_section(start, len))
                .flatten()
                .map_or(start + 1, |(_, end)| end),
        );
    }
    if source[start..].starts_with("<!--") {
        return Some(
            source[start + 4..]
                .find("-->")
                .map_or(source.len(), |end| start + 4 + end + 3),
        );
    }
    // Glimmer also opens tags with `<@arg>` and named blocks with `<:name>`.
    let glimmer_tag = framework == ComponentFramework::Ember
        && matches!(source.as_bytes().get(start + 1), Some(b'@' | b':'));
    (!glimmer_tag && !is_html_tag_start(source, start)).then_some(start + 1)
}

/// The brace count that opens a text expression in this framework's markup.
/// Astro is absent because its `{ }` expressions can hold markup.
fn interpolation_brace_len(framework: ComponentFramework) -> Option<usize> {
    match framework {
        ComponentFramework::Vue | ComponentFramework::Angular | ComponentFramework::Ember => {
            Some(2)
        }
        ComponentFramework::Svelte => Some(1),
        _ => None,
    }
}

fn collect_attribute_escapes(
    attrs: &[ParsedAttr],
    names: ScriptNames<'_>,
    framework: ComponentFramework,
    facts: &mut ComponentContractFacts,
) {
    for attr in attrs {
        let value = attr.value.as_deref().unwrap_or(&attr.name);
        let expression = value.contains('{')
            || (framework == ComponentFramework::Angular && attr.name.starts_with(['[', '(', '*']))
            || (framework == ComponentFramework::Vue
                && (attr.name.starts_with([':', '@']) || attr.name.starts_with("v-")));
        if !expression {
            continue;
        }
        collect_expression_escapes(value, names, facts);
    }
}

/// The components that a Svelte template tag names. A tag such as
/// `{@const Row = Card}` can pass a component to the dynamic tag of another
/// file.
fn collect_svelte_tag_escapes(
    markup: &str,
    framework: ComponentFramework,
    names: ScriptNames<'_>,
    facts: &mut ComponentContractFacts,
) {
    if framework == ComponentFramework::Svelte && markup.starts_with('{') {
        collect_expression_escapes(markup, names, facts);
    }
}

/// An escape for each import or component alias that `expression` names.
fn collect_expression_escapes(
    expression: &str,
    names: ScriptNames<'_>,
    facts: &mut ComponentContractFacts,
) {
    let words: Vec<_> = expression
        .split(|character: char| {
            !character.is_ascii_alphanumeric() && character != '_' && character != '$'
        })
        .collect();
    for alias in names.aliases {
        if words.contains(&alias.local.as_str()) {
            facts.escapes.push(alias.target.clone());
        }
    }
    for import in names.imports {
        if !import.local_name().is_empty() && words.contains(&import.local_name()) {
            facts.escapes.push(ComponentReference::Import {
                local: import.local_name().to_owned(),
                span_start: import.span.start,
            });
        }
    }
}

/// Record the components that a dynamic tag can render.
fn collect_dynamic_tag(
    tag: &ParsedTag,
    framework: ComponentFramework,
    span_start: u32,
    facts: &mut ComponentContractFacts,
) {
    facts
        .incomplete_frameworks
        .push(dynamic_tag_reach(framework));
    facts
        .invocations
        .extend(named_dynamic_component(tag, span_start));
}

/// The caller for `<component is="Name">` or `<component :is="'Name'">`. Vue
/// finds the component by this name.
fn named_dynamic_component(tag: &ParsedTag, span_start: u32) -> Option<ComponentInvocation> {
    let attr = tag
        .attrs
        .iter()
        .find(|attr| matches!(attr.name.as_str(), "is" | ":is" | "v-bind:is"))?;
    let value = attr.value.as_deref()?.trim();
    let quoted = value.trim_matches(['\'', '"', '`']);
    // A native element needs the prefix: `<tr is="vue:Notice">`.
    let name = quoted.strip_prefix("vue:").unwrap_or(quoted);
    let is_name = !name.is_empty()
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'));
    ((attr.name == "is" || quoted != value) && is_name).then(|| ComponentInvocation {
        target: ComponentReference::Import {
            local: name.to_string(),
            span_start,
        },
        span_start,
        supplied: Vec::new(),
        supplied_properties: Vec::new(),
        unknown_props: true,
        fallthrough_root: false,
        framework: ComponentFramework::Vue,
        filled_slots: None,
        listened_events: None,
        slot_host: None,
    })
}

/// Whether a root `<template>` of a Vue component has markup that this scan
/// cannot read: another language (`lang="pug"`) or another file (`src`).
fn is_unreadable_vue_template(tag: &ParsedTag) -> bool {
    tag.name == "template"
        && tag.attrs.iter().any(|attr| match attr.name.as_str() {
            "src" => true,
            "lang" => attr.value.as_deref().is_some_and(|lang| {
                let lang = lang.trim();
                !lang.is_empty() && !lang.eq_ignore_ascii_case("html")
            }),
            _ => false,
        })
}

fn collect_vue_tag_bindings(attrs: &[ParsedAttr], bindings: &mut Vec<String>) {
    for attr in attrs {
        let Some(value) = attr.value.as_deref() else {
            continue;
        };
        let name = attr.name.as_str();
        if name == "v-for" {
            if let Some(lhs) = vue_for_binding_lhs(value) {
                bindings.push(lhs.to_string());
            }
        } else if name == "v-slot" || name.starts_with("v-slot:") || name.starts_with('#') {
            bindings.push(value.to_string());
        }
    }
}

/// Extract the binding pattern on the left side of `in` or `of` in a Vue `v-for` value.
fn vue_for_binding_lhs(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b' ' | b'\t' | b'\n' | b'\r' if depth == 0 => {
                let mut kw_start = index;
                while bytes.get(kw_start).is_some_and(u8::is_ascii_whitespace) {
                    kw_start += 1;
                }
                let rest = &value[kw_start..];
                for kw in ["in", "of"] {
                    if let Some(after) = rest.strip_prefix(kw)
                        && after
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_whitespace)
                    {
                        return Some(value[..index].trim());
                    }
                }
                index = kw_start;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    None
}

fn contains_identifier_token(source: &str, ident: &str) -> bool {
    if ident.is_empty() {
        return false;
    }
    source
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
        .any(|token| token == ident)
}

fn template_binding_may_shadow(
    framework: ComponentFramework,
    source: &str,
    local: &str,
    vue_binding_exprs: &[String],
) -> bool {
    if local.is_empty() {
        return false;
    }
    match framework {
        ComponentFramework::Vue => vue_binding_exprs
            .iter()
            .any(|expr| contains_identifier_token(expr, local)),
        ComponentFramework::Svelte => {
            source.contains("{#snippet")
                || svelte_tag_declares(source, local)
                || source.contains("#each")
                || source.contains("#await")
                || source.contains("let:")
        }
        ComponentFramework::Ember => source.contains(" as ") && source.contains('|'),
        ComponentFramework::Astro => source.contains("=>") || source.contains("function"),
        _ => false,
    }
}

/// Whether a `{@const}`, `{const}` or `{let}` tag declares `local`. A
/// destructuring pattern can hold default values, so the whole tag line counts
/// for it.
fn svelte_tag_declares(source: &str, local: &str) -> bool {
    let tags = ["{@const", "{const", "{let"];
    tags.into_iter()
        .flat_map(|tag| source.split(tag).skip(1))
        .any(|rest| {
            let line = rest.trim_start().lines().next().unwrap_or_default();
            let declared = if line.starts_with(['{', '[']) {
                line
            } else {
                line.split('=').next().unwrap_or_default()
            };
            contains_identifier_token(declared, local)
        })
}

/// The framework whose components a dynamic tag can render without a visible
/// reference.
///
/// The value of a Svelte or Astro dynamic tag is a component object or a tag
/// name. The code that supplies a component object names the component, and the
/// review excludes that component. A tag name can only reach a custom element,
/// as a DOM query does, so the tag has the same effect as a DOM query.
fn dynamic_tag_reach(framework: ComponentFramework) -> ComponentFramework {
    match framework {
        ComponentFramework::Svelte | ComponentFramework::Astro => ComponentFramework::Lit,
        _ => framework,
    }
}

fn is_dynamic_tag(name: &str, attrs: &[ParsedAttr], framework: ComponentFramework) -> bool {
    if framework == ComponentFramework::Vue {
        let is_attr = attrs
            .iter()
            .find(|attr| matches!(attr.name.as_str(), "is" | ":is" | "v-bind:is"));
        if name == "component" {
            // A bare `v-bind` spread on `<component>` can supply `is` dynamically.
            if attrs.iter().any(|attr| binds_object(&attr.name)) {
                return true;
            }
            let Some(attr) = is_attr else {
                return true;
            };
            let Some(value) = attr.value.as_deref() else {
                return true;
            };
            return !vue_is_attr_is_native_only(attr.name.as_str(), value);
        }
        if let Some(attr) = is_attr {
            // On a native HTML/SVG element, Vue 3 only treats `is="vue:..."`
            // as a component; ordinary `is` / `:is` attributes stay native.
            if is_native_html_or_svg_tag(name) {
                return attr.value.as_deref().is_some_and(|value| {
                    vue_is_attr_targets_vue_component(attr.name.as_str(), value)
                });
            }
            return attr
                .value
                .as_deref()
                .is_none_or(|value| !vue_is_attr_is_native_only(attr.name.as_str(), value));
        }
        return false;
    }
    matches!(name, "component" | "svelte:component" | "svelte:element")
        || attrs.iter().any(|attr| {
            matches!(
                attr.name.as_str(),
                "[ngComponentOutlet]" | "*ngComponentOutlet" | "is" | ":is" | "v-bind:is"
            )
        })
}

fn parse_ts_expression<T>(
    source: &str,
    inspect: impl FnOnce(&oxc_ast::ast::Expression<'_>) -> Option<T>,
) -> Option<T> {
    let wrapped = format!("({source});");
    if !crate::nesting::fragment_within_limits(&wrapped) {
        return None;
    }
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, &wrapped, oxc_span::SourceType::ts()).parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        return None;
    }
    let oxc_ast::ast::Statement::ExpressionStatement(statement) = parsed.program.body.first()?
    else {
        return None;
    };
    inspect(&statement.expression)
}

fn vue_is_attr_is_native_only(attr_name: &str, value: &str) -> bool {
    if attr_name == "is" {
        return is_native_html_or_svg_tag(value.trim());
    }
    parse_ts_expression(value, |expr| Some(expr_is_native_tag_only(expr))).unwrap_or(false)
}

fn vue_is_attr_targets_vue_component(attr_name: &str, value: &str) -> bool {
    if attr_name == "is" {
        return value.trim().starts_with("vue:");
    }
    parse_ts_expression(value, |expr| {
        use oxc_ast::ast::Expression;
        Some(match expr.without_parentheses() {
            Expression::StringLiteral(lit) => {
                lit.value.as_str().is_some_and(|s| s.starts_with("vue:"))
            }
            Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => tpl
                .quasis
                .first()
                .and_then(|quasi| quasi.value.cooked.as_ref())
                .and_then(|cooked| cooked.as_str())
                .is_some_and(|s| s.starts_with("vue:")),
            _ => false,
        })
    })
    .unwrap_or(false)
}

fn expr_is_native_tag_only(expr: &oxc_ast::ast::Expression<'_>) -> bool {
    use oxc_ast::ast::Expression;
    match expr.without_parentheses() {
        Expression::StringLiteral(lit) => lit.value.as_str().is_some_and(is_native_html_or_svg_tag),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => tpl
            .quasis
            .first()
            .and_then(|quasi| quasi.value.cooked.as_ref())
            .and_then(|cooked| cooked.as_str())
            .is_some_and(is_native_html_or_svg_tag),
        Expression::ConditionalExpression(cond) => {
            expr_is_native_tag_only(&cond.consequent) && expr_is_native_tag_only(&cond.alternate)
        }
        Expression::TSAsExpression(cast) => expr_is_native_tag_only(&cast.expression),
        Expression::TSTypeAssertion(cast) => expr_is_native_tag_only(&cast.expression),
        Expression::TSSatisfiesExpression(cast) => expr_is_native_tag_only(&cast.expression),
        Expression::TSNonNullExpression(cast) => expr_is_native_tag_only(&cast.expression),
        _ => false,
    }
}

const NATIVE_HTML_OR_SVG_TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "menu",
    "meta",
    "meter",
    "nav",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "small",
    "source",
    "span",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
    "svg",
    "g",
    "path",
    "circle",
    "rect",
    "line",
    "polyline",
    "polygon",
    "ellipse",
    "text",
    "tspan",
    "defs",
    "use",
    "symbol",
    "clipPath",
    "mask",
    "linearGradient",
    "radialGradient",
    "stop",
    "filter",
    "foreignObject",
];

pub(super) fn is_native_html_or_svg_tag(tag: &str) -> bool {
    NATIVE_HTML_OR_SVG_TAGS.contains(&tag)
}

pub(super) fn is_vue_builtin_component(name: &str) -> bool {
    matches!(
        name,
        "Transition"
            | "transition"
            | "TransitionGroup"
            | "transition-group"
            | "KeepAlive"
            | "keep-alive"
            | "Teleport"
            | "teleport"
            | "Suspense"
            | "suspense"
    )
}

fn literal_keys(source: &str) -> Option<Vec<String>> {
    use oxc_ast::ast::Expression;
    parse_ts_expression(source, |expr| {
        let Expression::ObjectExpression(object) = expr.without_parentheses() else {
            return None;
        };
        literal_object_keys(object)
    })
}

fn literal_object_keys(object: &oxc_ast::ast::ObjectExpression<'_>) -> Option<Vec<String>> {
    use oxc_ast::ast::{Expression, ObjectPropertyKind, PropertyKey};
    let mut keys = Vec::new();
    for property in &object.properties {
        match property {
            ObjectPropertyKind::SpreadProperty(spread) => {
                let Expression::ObjectExpression(object) = spread.argument.without_parentheses()
                else {
                    return None;
                };
                keys.extend(literal_object_keys(object)?);
            }
            ObjectPropertyKind::ObjectProperty(property) => match &property.key {
                PropertyKey::StaticIdentifier(name) => keys.push(name.name.to_string()),
                PropertyKey::StaticStringLiteral(name) => keys.push(name.value.text().into_owned()),
                _ => return None,
            },
            ObjectPropertyKind::MethodProperty(_) => return None,
        }
    }
    Some(keys)
}

fn spread_keys(
    expression: &str,
    bindings: &[fallow_types::extract::ComponentSpreadBinding],
    source: &str,
) -> Option<Vec<String>> {
    if let Some(keys) = literal_keys(expression) {
        return Some(keys);
    }
    let local = expression.trim();
    let binding = bindings.iter().find(|binding| binding.local == local)?;
    if source.contains("v-for=")
        || source.contains("v-slot")
        || source.contains("#each")
        || source.contains("#await")
        || source.contains("{#snippet")
    {
        return None;
    }
    // Template expressions can mutate an otherwise unescaped script object.
    // Only bare spread uses are inspected; any other textual reference abstains.
    for (start, _) in source.match_indices(local) {
        let prefix = &source[..start];
        let suffix = &source[start + local.len()..];
        let bare_vue = is_bare_vue_object_binding(prefix, suffix);
        let bare_brace = prefix.ends_with("{...") && suffix.starts_with('}');
        if !bare_vue && !bare_brace {
            return None;
        }
    }
    Some(binding.keys.clone())
}

fn is_bare_vue_object_binding(prefix: &str, suffix: &str) -> bool {
    let Some(quote) = suffix.as_bytes().first().copied() else {
        return false;
    };
    if !matches!(quote, b'"' | b'\'') {
        return false;
    }
    let Some(before_eq) = prefix
        .strip_suffix(quote as char)
        .and_then(|before_quote| before_quote.strip_suffix('='))
    else {
        return false;
    };
    let before_attr = before_eq
        .strip_suffix("v-bind")
        .or_else(|| before_eq.strip_suffix("v-on"))
        .or_else(|| before_eq.strip_suffix([':', '@']));
    before_attr.is_some_and(|before| before.ends_with(char::is_whitespace))
}

fn vue_object_supply(
    attr: &ParsedAttr,
    bindings: &[fallow_types::extract::ComponentSpreadBinding],
    source: &str,
    supplied: &mut Vec<String>,
    map_key: impl Fn(&str) -> Option<String>,
) -> bool {
    let Some(keys) = attr
        .value
        .as_deref()
        .and_then(|value| spread_keys(value, bindings, source))
    else {
        return true;
    };
    for key in keys {
        if let Some(prop) = map_key(&key) {
            supplied.push(prop);
        }
    }
    false
}

fn attribute_supply(
    attr: &ParsedAttr,
    framework: ComponentFramework,
    supplied: &mut Vec<String>,
    bindings: &[fallow_types::extract::ComponentSpreadBinding],
    source: &str,
) -> bool {
    let name = attr.name.as_str();
    if name.starts_with('{') {
        return brace_attribute_supply(name, supplied, bindings, source);
    }
    if name.contains('[') && framework != ComponentFramework::Angular {
        return true;
    }
    if framework == ComponentFramework::Vue {
        if binds_object(name) {
            return vue_object_supply(attr, bindings, source, supplied, |key| {
                let prop = kebab_to_camel_case(key);
                (!prop.is_empty()).then_some(prop)
            });
        }
        if binds_listener_object(name) {
            return vue_object_supply(attr, bindings, source, supplied, vue_handler_key);
        }
    }
    named_attribute_supply(attr, framework, supplied)
}

fn brace_attribute_supply(
    name: &str,
    supplied: &mut Vec<String>,
    bindings: &[fallow_types::extract::ComponentSpreadBinding],
    source: &str,
) -> bool {
    let inner = name
        .strip_prefix('{')
        .and_then(|name| name.strip_suffix('}'))
        .unwrap_or(name);
    if let Some(spread) = inner.strip_prefix("...") {
        if let Some(keys) = spread_keys(spread, bindings, source) {
            supplied.extend(keys);
            return false;
        }
        return true;
    }
    if !inner.is_empty()
        && inner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
    {
        supplied.push(inner.to_string());
        return false;
    }
    true
}

/// Whether the attribute binds all keys of an object: `v-bind="x"`, `v-bind:="x"`,
/// its short form `:="x"`, or Vue 2 `v-bind.sync="x"`.
fn binds_object(name: &str) -> bool {
    directive_argument(name, "v-bind")
        .or_else(|| name.strip_prefix(':'))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Whether the attribute binds all listeners of an object: `v-on="x"`, `v-on:="x"`,
/// its short form `@="x"`, or a modified form such as `v-on.once="x"`.
fn binds_listener_object(name: &str) -> bool {
    directive_argument(name, "v-on")
        .or_else(|| name.strip_prefix('@'))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Vue `toHandlerKey(camelize(event))` prop key for a non-empty event name.
fn vue_handler_key(event: &str) -> Option<String> {
    let camel = kebab_to_camel_case(event);
    if camel.is_empty() {
        return None;
    }
    Some(format!("on{}", uppercase_first(&camel)))
}

/// The Vue component event and handler prop key for a static `@` or `v-on:`
/// listener argument.
struct VueListener {
    event: String,
    prop: String,
}

/// Parse a static Vue listener argument (`retry`, `my-event.once`,
/// `click.right`) into the component event name and handler prop key.
fn parse_vue_listener(listener: &str) -> Option<VueListener> {
    let mut parts = listener.split('.');
    let raw_event = parts.next()?;
    if raw_event.is_empty() {
        return None;
    }
    let rewritten;
    let base_event = if let Some(hook) = raw_event.strip_prefix("vue:") {
        rewritten = format!("vnode-{hook}");
        rewritten.as_str()
    } else {
        raw_event
    };
    let modifiers: Vec<&str> = parts.collect();
    let camel = kebab_to_camel_case(base_event);
    if camel.is_empty() {
        return None;
    }
    let event = if camel.eq_ignore_ascii_case("click") {
        if modifiers.contains(&"right") {
            "contextmenu".to_string()
        } else if modifiers.contains(&"middle") {
            "mouseup".to_string()
        } else {
            camel
        }
    } else {
        camel
    };
    let mut prop = format!("on{}", uppercase_first(&event));
    for modifier in modifiers {
        match modifier {
            "once" => prop.push_str("Once"),
            "capture" => prop.push_str("Capture"),
            "passive" => prop.push_str("Passive"),
            _ => {}
        }
    }
    Some(VueListener { event, prop })
}

/// The argument and the modifiers of a directive: `save.once` for
/// `v-on:save.once`, and `.trim` for `v-model.trim`. `None` for another
/// directive, such as `v-once` or `v-on-click-outside`.
fn directive_argument<'a>(name: &'a str, directive: &str) -> Option<&'a str> {
    let rest = name.strip_prefix(directive)?;
    rest.strip_prefix(':')
        .or_else(|| (rest.is_empty() || rest.starts_with('.')).then_some(rest))
}

fn has_sync_modifier(name: &str) -> bool {
    name.split('.').skip(1).any(|modifier| modifier == "sync")
}

/// The events that the directives of a Vue component tag listen to. `None`
/// when an object or a dynamic argument can add an event. An `onEvent` prop is
/// also a listener. It is a supplied input, or makes the inputs of the tag
/// unknown.
fn listened_events(attrs: &[ParsedAttr]) -> Option<Vec<String>> {
    let mut events = Vec::new();
    for attr in attrs {
        collect_directive_listened_events(attr.name.as_str(), &mut events)?;
    }
    events.sort_unstable();
    events.dedup();
    Some(events)
}

fn collect_directive_listened_events(name: &str, events: &mut Vec<String>) -> Option<()> {
    if binds_object(name) && has_sync_modifier(name) {
        // Vue 2 listens to `update:key` for each key of the object.
        return None;
    }
    if let Some(event) = directive_argument(name, "v-on").or_else(|| name.strip_prefix('@')) {
        if event.is_empty() || event.starts_with(['.', '[']) {
            return None;
        }
        if let Some(listener) = parse_vue_listener(event) {
            events.push(normalized_event_name(&listener.event));
        }
        return Some(());
    }
    if let Some(argument) = directive_argument(name, "v-model") {
        return collect_model_listened_events(argument, events);
    }
    if let Some((prop, _)) = name
        .strip_prefix("v-bind:")
        .or_else(|| name.strip_prefix(':'))
        .and_then(|bound| bound.split_once('.'))
        && has_sync_modifier(name)
    {
        events.push(normalized_event_name(&format!("update:{prop}")));
    }
    Some(())
}

fn collect_model_listened_events(argument: &str, events: &mut Vec<String>) -> Option<()> {
    if argument.starts_with('[') {
        return None;
    }
    let argument = if argument.is_empty() || argument.starts_with('.') {
        "modelValue"
    } else {
        argument.split('.').next().unwrap_or(argument)
    };
    if argument.is_empty() {
        return None;
    }
    events.push(normalized_event_name(&format!("update:{argument}")));
    if argument == "modelValue" {
        // The default event of a plain `v-model` in Vue 2.
        events.push("input".to_string());
    }
    Some(())
}

fn vue_named_attribute_supply(name: &str, supplied: &mut Vec<String>) {
    if let Some(argument) = directive_argument(name, "v-model") {
        vue_model_prop_supply(argument, supplied);
    } else if let Some(listener) = name
        .strip_prefix('@')
        .or_else(|| name.strip_prefix("v-on:"))
    {
        if let Some(parsed) = parse_vue_listener(listener) {
            supplied.push(parsed.prop);
        }
    } else if let Some(bound) = name
        .strip_prefix(':')
        .or_else(|| name.strip_prefix("v-bind:"))
    {
        let prop = kebab_to_camel_case(bound.split('.').next().unwrap_or(bound));
        if !prop.is_empty() {
            supplied.push(prop);
        }
    } else if !name.starts_with('#') && !name.starts_with("v-") {
        supplied.push(kebab_to_camel_case(name));
    }
}

fn vue_model_prop_supply(argument: &str, supplied: &mut Vec<String>) {
    if argument.is_empty() || argument.starts_with('.') {
        supplied.push("modelValue".to_string());
        supplied.push("onUpdate:modelValue".to_string());
        if argument.starts_with('.') {
            supplied.push("modelModifiers".to_string());
        }
        return;
    }
    let (raw_arg, has_modifiers) = match argument.split_once('.') {
        Some((arg, _)) => (arg, true),
        None => (argument, false),
    };
    let prop = kebab_to_camel_case(raw_arg);
    if !prop.is_empty() {
        supplied.push(format!("onUpdate:{prop}"));
        if has_modifiers {
            supplied.push(format!("{prop}Modifiers"));
        }
        supplied.push(prop);
    }
}

fn named_attribute_supply(
    attr: &ParsedAttr,
    framework: ComponentFramework,
    supplied: &mut Vec<String>,
) -> bool {
    let name = attr.name.as_str();
    let mut unknown_props = false;
    match framework {
        ComponentFramework::Vue => vue_named_attribute_supply(name, supplied),
        ComponentFramework::Svelte => {
            if let Some(name) = name.strip_prefix("bind:") {
                supplied.push(name.to_string());
            } else if !name.contains(':') {
                supplied.push(name.to_string());
            }
        }
        ComponentFramework::Astro => {
            if !name.contains(':') {
                supplied.push(name.to_string());
            }
        }
        ComponentFramework::Angular => {
            if name.starts_with("[(") && name.ends_with(")]") {
                supplied.push(name[2..name.len() - 2].to_string());
            } else if name.starts_with('[') && name.ends_with(']') {
                supplied.push(name[1..name.len() - 1].to_string());
            } else if !name.starts_with(['(', '*', '#']) {
                supplied.push(name.to_string());
            }
        }
        ComponentFramework::Lit => {
            supplied.push(name.trim_start_matches('?').to_ascii_lowercase());
        }
        ComponentFramework::Ember => {
            if let Some(name) = name.strip_prefix('@') {
                supplied.push(name.to_string());
            } else if name == "...attributes" {
                unknown_props = true;
            }
        }
        _ => {
            supplied.push(name.to_string());
        }
    }
    unknown_props
}

/// The component that a tag renders, and the script binding that the tag
/// reads when it has one.
struct TagTarget<'a> {
    target: ComponentReference,
    binding: Option<&'a str>,
}

/// Resolve a tag through the imports, the script aliases and the selectors. A
/// dotted tag whose member path has no known export makes its root escape.
fn resolve_tag<'a>(
    name: &str,
    imports: &'a [ImportInfo],
    aliases: &'a [fallow_types::extract::ComponentAliasBinding],
    framework: ComponentFramework,
    anchor: u32,
    facts: &mut ComponentContractFacts,
) -> Option<TagTarget<'a>> {
    // Vue renders `<dialog>` as an element, also when the file imports a
    // component with the name `Dialog`. Vue does not know the `search` element.
    if framework == ComponentFramework::Vue && name != "search" && is_native_html_or_svg_tag(name) {
        return None;
    }
    let imported = imports.iter().find(|import| {
        !import.local_name().is_empty()
            && (import.local_name() == name
                || (framework == ComponentFramework::Vue
                    && kebab_to_camel_case(name).eq_ignore_ascii_case(import.local_name())))
    });
    if imported.is_none() {
        if let Some(alias) = alias_for_tag(name, aliases, framework) {
            return Some(TagTarget {
                target: alias.target.clone(),
                binding: Some(&alias.local),
            });
        }
        if let Some((root, member)) = alias_root_for_tag(name, aliases, framework) {
            let ComponentReference::Import { local, span_start } = &root.target else {
                facts.escapes.push(root.target.clone());
                return None;
            };
            if member.contains('.') {
                facts.escapes.push(root.target.clone());
                return None;
            }
            return Some(TagTarget {
                target: ComponentReference::NamespaceMember {
                    local: local.clone(),
                    span_start: *span_start,
                    member: member.to_string(),
                },
                binding: Some(&root.local),
            });
        }
    }
    Some(TagTarget {
        target: target_for_tag(name, imported, imports, framework, anchor)?,
        binding: imported.map(ImportInfo::local_name),
    })
}

/// The script alias that a tag renders. Only Vue matches a tag to a binding
/// with another case. A lowercase tag of the other hosts is an HTML element.
fn alias_for_tag<'a>(
    name: &str,
    aliases: &'a [fallow_types::extract::ComponentAliasBinding],
    framework: ComponentFramework,
) -> Option<&'a fallow_types::extract::ComponentAliasBinding> {
    match framework {
        ComponentFramework::Vue => aliases.iter().find(|alias| {
            alias.local == name || kebab_to_camel_case(name).eq_ignore_ascii_case(&alias.local)
        }),
        ComponentFramework::Svelte | ComponentFramework::Astro | ComponentFramework::Ember
            if name.as_bytes().first().is_some_and(u8::is_ascii_uppercase) =>
        {
            aliases.iter().find(|alias| alias.local == name)
        }
        _ => None,
    }
}

/// The script alias that is the root of a dotted tag, and the member path.
fn alias_root_for_tag<'a, 'n>(
    name: &'n str,
    aliases: &'a [fallow_types::extract::ComponentAliasBinding],
    framework: ComponentFramework,
) -> Option<(&'a fallow_types::extract::ComponentAliasBinding, &'n str)> {
    if !matches!(
        framework,
        ComponentFramework::Vue
            | ComponentFramework::Svelte
            | ComponentFramework::Astro
            | ComponentFramework::Ember
    ) {
        return None;
    }
    let (root, member) = name.split_once('.')?;
    let alias = aliases.iter().find(|alias| alias.local == root)?;
    Some((alias, member))
}

fn target_for_tag(
    name: &str,
    imported: Option<&ImportInfo>,
    imports: &[ImportInfo],
    framework: ComponentFramework,
    anchor: u32,
) -> Option<ComponentReference> {
    Some(if let Some(import) = imported {
        ComponentReference::Import {
            local: import.local_name().to_owned(),
            span_start: import.span.start,
        }
    } else if framework == ComponentFramework::Vue
        && let Some((ns, member)) = name.split_once('.')
        && !member.contains('.')
        && let Some(import) = imports.iter().find(|import| {
            import.local_name() == ns
                && matches!(
                    import.imported_name(),
                    fallow_types::extract::ImportedName::Namespace
                )
        })
    {
        ComponentReference::NamespaceMember {
            local: ns.to_string(),
            span_start: import.span.start,
            member: member.to_string(),
        }
    } else if framework == ComponentFramework::Angular
        || (framework == ComponentFramework::Lit && name.contains('-'))
    {
        ComponentReference::Selector(if framework == ComponentFramework::Lit {
            name.to_ascii_lowercase()
        } else {
            name.to_string()
        })
    } else if framework == ComponentFramework::Vue
        && (name.contains('-') || name.as_bytes().first().is_some_and(u8::is_ascii_uppercase))
    {
        if is_vue_builtin_component(name) {
            return None;
        }
        // Nuxt's synthetic import lane joins this name in the graph.
        ComponentReference::Import {
            local: name.to_string(),
            span_start: anchor,
        }
    } else if framework == ComponentFramework::Ember
        && name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
    {
        ComponentReference::Import {
            local: name.to_string(),
            span_start: anchor,
        }
    } else if name.contains('-') {
        ComponentReference::Selector(name.to_ascii_lowercase())
    } else {
        return None;
    })
}
