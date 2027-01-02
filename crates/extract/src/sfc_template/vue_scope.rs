//! Scoped Vue `v-for` / `v-slot` binding extraction and Vue native tag tables.

use super::component_contracts::parse_ts_program;
use super::html_entities::decode_html_attribute;
use super::shared::{ParsedAttr, ParsedTag};

/// HTML void elements without a closing tag (matches `@vue/shared` `isVoidTag`).
const VOID_HTML_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Sorted union of Vue's `isHTMLTag`, `isSVGTag`, and `isMathMLTag` lists
/// from `@vue/shared` (`domTagConfig.ts`).
const VUE_NATIVE_TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "animate",
    "animateMotion",
    "animateTransform",
    "annotation",
    "annotation-xml",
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
    "circle",
    "cite",
    "clipPath",
    "code",
    "col",
    "colgroup",
    "color-profile",
    "data",
    "datalist",
    "dd",
    "defs",
    "del",
    "desc",
    "details",
    "dfn",
    "dialog",
    "discard",
    "div",
    "dl",
    "dt",
    "ellipse",
    "em",
    "embed",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDistantLight",
    "feDropShadow",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "fePointLight",
    "feSpecularLighting",
    "feSpotLight",
    "feTile",
    "feTurbulence",
    "fieldset",
    "figcaption",
    "figure",
    "filter",
    "footer",
    "foreignObject",
    "form",
    "g",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hatch",
    "hatchpath",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "image",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "line",
    "linearGradient",
    "link",
    "maction",
    "main",
    "maligngroup",
    "malignmark",
    "map",
    "mark",
    "marker",
    "mask",
    "math",
    "menclose",
    "menu",
    "merror",
    "mesh",
    "meshgradient",
    "meshpatch",
    "meshrow",
    "meta",
    "metadata",
    "meter",
    "mfenced",
    "mfrac",
    "mfraction",
    "mglyph",
    "mi",
    "mlabeledtr",
    "mlongdiv",
    "mmultiscripts",
    "mn",
    "mo",
    "mover",
    "mpadded",
    "mpath",
    "mphantom",
    "mprescripts",
    "mroot",
    "mrow",
    "ms",
    "mscarries",
    "mscarry",
    "msgroup",
    "msline",
    "mspace",
    "msqrt",
    "msrow",
    "mstack",
    "mstyle",
    "msub",
    "msubsup",
    "msup",
    "mtable",
    "mtd",
    "mtext",
    "mtr",
    "munder",
    "munderover",
    "nav",
    "none",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "param",
    "path",
    "pattern",
    "picture",
    "polygon",
    "polyline",
    "pre",
    "progress",
    "q",
    "radialGradient",
    "rect",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "section",
    "select",
    "semantics",
    "set",
    "small",
    "solidcolor",
    "source",
    "span",
    "stop",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "svg",
    "switch",
    "symbol",
    "table",
    "tbody",
    "td",
    "template",
    "text",
    "textPath",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "tspan",
    "u",
    "ul",
    "unknown",
    "use",
    "var",
    "video",
    "view",
    "wbr",
];

pub(super) fn is_vue_native_tag(tag: &str) -> bool {
    VUE_NATIVE_TAGS.binary_search(&tag).is_ok()
}

/// Open-tag stack tracking scoped `v-for` and `v-slot` bindings in a Vue template.
#[derive(Default)]
pub(super) struct VueScopeStack {
    bindings: Vec<String>,
    open: Vec<(String, usize)>,
}

impl VueScopeStack {
    pub(super) fn active_bindings(&self) -> &[String] {
        &self.bindings
    }

    pub(super) fn open_tag(&mut self, tag: &ParsedTag, bindings: impl IntoIterator<Item = String>) {
        if tag.self_closing || VOID_HTML_TAGS.binary_search(&tag.name.as_str()).is_ok() {
            return;
        }
        self.open.push((tag.name.clone(), self.bindings.len()));
        self.bindings.extend(bindings);
    }

    pub(super) fn close_tag(&mut self, name: &str) {
        let Some(index) = self
            .open
            .iter()
            .rposition(|(open_name, _)| open_name == name)
        else {
            return;
        };
        let bindings_len = self.open[index].1;
        self.bindings.truncate(bindings_len);
        self.open.truncate(index);
    }
}

/// Bindings declared on one Vue opening tag.
#[derive(Default)]
pub(super) struct VueTagBindings {
    /// Names bound by `v-for` (in scope on this tag's attributes other than
    /// `v-if`/`v-else-if`, on this tag's component name, and on its subtree).
    pub(super) v_for: Vec<String>,
    /// Names bound by Vue 2 `slot-scope` (in scope on this tag's attributes,
    /// on this tag's component name, and on its subtree).
    pub(super) slot_scope: Vec<String>,
    /// Names bound by `v-slot` / `#` (in scope on this tag's subtree only).
    pub(super) v_slot: Vec<String>,
}

impl VueTagBindings {
    pub(super) fn into_subtree_locals(self) -> impl Iterator<Item = String> {
        self.v_for
            .into_iter()
            .chain(self.slot_scope)
            .chain(self.v_slot)
    }
}

pub(super) fn is_vue_slot_directive(name: &str) -> bool {
    name == "v-slot" || name.starts_with("v-slot:") || name.starts_with('#') || name == "slot-scope"
}

pub(super) fn dynamic_directive_arg(name: &str) -> Option<&str> {
    let start = name.find('[')?;
    let end = name[start + 1..].find(']')?;
    Some(&name[start + 1..start + 1 + end])
}

pub(super) struct ParsedVuePattern {
    pub(super) bound: Vec<String>,
    pub(super) expr_refs: Vec<String>,
}

pub(super) fn parse_vue_for_attr(attr: &ParsedAttr) -> Option<(ParsedVuePattern, Option<String>)> {
    let raw_value = attr.value.as_deref()?;
    let value = decode_html_attribute(raw_value);
    if let Some((lhs, rhs)) = vue_for_binding_lhs_rhs(&value) {
        Some((parse_vue_binding_pattern(lhs), Some(rhs.to_string())))
    } else {
        let tokens = identifier_tokens(&value);
        Some((
            ParsedVuePattern {
                bound: tokens.clone(),
                expr_refs: tokens,
            },
            None,
        ))
    }
}

pub(super) fn parse_vue_slot_attr(attr: &ParsedAttr) -> Option<ParsedVuePattern> {
    let raw_value = attr.value.as_deref()?;
    let value = decode_html_attribute(raw_value);
    Some(parse_vue_binding_pattern(&value))
}

/// Split a Vue `v-for` value at the top-level `in` or `of` keyword into
/// `(binding_pattern, iterable_expression)`.
fn vue_for_binding_lhs_rhs(value: &str) -> Option<(&str, &str)> {
    let bytes = value.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if escape {
            escape = false;
            index += 1;
            continue;
        }
        if let Some(open) = quote {
            if byte == b'\\' {
                escape = true;
            } else if byte == open {
                quote = None;
            }
            index += 1;
            continue;
        }
        match byte {
            b'\'' | b'"' | b'`' => quote = Some(byte),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'i' | b'o' if depth == 0 => {
                let prev_is_boundary = index > 0 && !is_ident_byte(bytes[index - 1]);
                let rest = &value[index..];
                if prev_is_boundary
                    && let Some(after) = rest.strip_prefix("in").or_else(|| rest.strip_prefix("of"))
                    && after.as_bytes().first().is_some_and(|b| !is_ident_byte(*b))
                {
                    let lhs = value[..index].trim();
                    let rhs = after.trim();
                    if !lhs.is_empty() && !rhs.is_empty() {
                        return Some((lhs, rhs));
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

/// Extract the actual bound identifier names and runtime value references
/// (defaults and computed keys) from a Vue `v-for` LHS or `v-slot` pattern.
fn parse_vue_binding_pattern(pattern: &str) -> ParsedVuePattern {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return ParsedVuePattern {
            bound: Vec::new(),
            expr_refs: Vec::new(),
        };
    }
    let inner = strip_balanced_outer_parens(trimmed).trim();
    if inner.is_empty() {
        return ParsedVuePattern {
            bound: Vec::new(),
            expr_refs: Vec::new(),
        };
    }
    // Fast path for plain identifier lists such as `item` or `(item, index)`.
    if let Some(bound) = parse_plain_identifier_list(inner) {
        return ParsedVuePattern {
            bound,
            expr_refs: Vec::new(),
        };
    }
    if let Some(parsed) = parse_vue_pattern_with_oxc(inner) {
        return parsed;
    }
    // Conservative fallback for malformed patterns: treat every token as both
    // a potential shadowing binding and a potential runtime reference.
    let tokens = identifier_tokens(trimmed);
    ParsedVuePattern {
        bound: tokens.clone(),
        expr_refs: tokens,
    }
}

fn parse_plain_identifier_list(inner: &str) -> Option<Vec<String>> {
    if inner.contains(['{', '[', ':', '=', '.', '(', ')', '\'', '"', '`', '/']) {
        return None;
    }
    let mut bound = Vec::new();
    for part in inner.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !is_plain_ident(part) {
            return None;
        }
        bound.push(part.to_string());
    }
    Some(bound)
}

fn parse_vue_pattern_with_oxc(inner: &str) -> Option<ParsedVuePattern> {
    let mut parts = split_top_level_commas(inner);
    parts.retain(|part| !part.trim().is_empty());
    if parts.is_empty() {
        return Some(ParsedVuePattern {
            bound: Vec::new(),
            expr_refs: Vec::new(),
        });
    }
    let wrapped = format!("({}\n) => {{}};\n", parts.join(", "));
    parse_ts_program(&wrapped, |program| {
        let oxc_ast::ast::Statement::ExpressionStatement(statement) = program.body.first()? else {
            return None;
        };
        let oxc_ast::ast::Expression::ArrowFunctionExpression(arrow) = &statement.expression else {
            return None;
        };
        let bound: Vec<String> = arrow
            .params
            .iter_bindings()
            .flat_map(oxc_ast::ast::BindingPattern::get_binding_identifiers)
            .map(|id| id.name.to_string())
            .collect();
        let semantic = oxc_semantic::SemanticBuilder::new().build(program);
        let scoping = semantic.semantic.scoping();
        let expr_refs: Vec<String> = scoping
            .root_unresolved_references()
            .iter()
            .filter(|(_, ids)| ids.iter().any(|&id| scoping.get_reference(id).is_read()))
            .map(|(name, _)| name.to_string())
            .collect();
        Some(ParsedVuePattern { bound, expr_refs })
    })
}

fn strip_balanced_outer_parens(source: &str) -> &str {
    let bytes = source.as_bytes();
    if bytes.first() != Some(&b'(') || bytes.last() != Some(&b')') {
        return source;
    }
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    for (index, &byte) in bytes.iter().enumerate() {
        if escape {
            escape = false;
            continue;
        }
        if let Some(open) = quote {
            if byte == b'\\' {
                escape = true;
            } else if byte == open {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' | b'`' => quote = Some(byte),
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return if index + 1 == bytes.len() {
                        &source[1..bytes.len() - 1]
                    } else {
                        source
                    };
                }
            }
            _ => {}
        }
    }
    source
}

fn split_top_level_commas(source: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    for (index, byte) in source.bytes().enumerate() {
        if escape {
            escape = false;
            continue;
        }
        if let Some(open) = quote {
            if byte == b'\\' {
                escape = true;
            } else if byte == open {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' | b'`' => quote = Some(byte),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                parts.push(&source[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&source[start..]);
    parts
}

fn is_plain_ident(source: &str) -> bool {
    let mut bytes = source.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || matches!(first, b'_' | b'$')) && bytes.all(is_ident_byte)
}

fn identifier_tokens(source: &str) -> Vec<String> {
    source
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
        .filter(|token| is_plain_ident(token))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_tables_are_strictly_sorted() {
        for pair in VUE_NATIVE_TAGS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "VUE_NATIVE_TAGS out of order: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
        for pair in VOID_HTML_TAGS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "VOID_HTML_TAGS out of order: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn vue_native_tag_table_covers_html_svg_and_mathml() {
        for tag in [
            "button",
            "param",
            "textPath",
            "feGaussianBlur",
            "tspan",
            "math",
            "mfrac",
            "annotation-xml",
        ] {
            assert!(is_vue_native_tag(tag), "missing native tag: {tag}");
        }
        for non_native in ["search", "Notice", "my-button", "slot"] {
            assert!(
                !is_vue_native_tag(non_native),
                "unexpected native tag: {non_native}"
            );
        }
    }

    #[test]
    fn extracts_only_bound_identifiers_from_destructuring_patterns() {
        let renamed = parse_vue_binding_pattern("{ Notice: label }");
        assert_eq!(renamed.bound, ["label"]);
        assert!(renamed.expr_refs.is_empty());

        let shorthand = parse_vue_binding_pattern("{ Notice }");
        assert_eq!(shorthand.bound, ["Notice"]);
        assert!(shorthand.expr_refs.is_empty());

        let with_default = parse_vue_binding_pattern("{ Notice: label = Fallback }");
        assert_eq!(with_default.bound, ["label"]);
        assert_eq!(with_default.expr_refs, ["Fallback"]);

        let computed_key = parse_vue_binding_pattern("{ [Notice]: label }");
        assert_eq!(computed_key.bound, ["label"]);
        assert_eq!(computed_key.expr_refs, ["Notice"]);

        let typed_param = parse_vue_binding_pattern("(row: Notice, , idx: number)");
        assert_eq!(typed_param.bound, ["row", "idx"]);
        assert!(typed_param.expr_refs.is_empty());
    }
}
