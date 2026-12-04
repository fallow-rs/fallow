//! Markup CSS-class reference scanning and class-name similarity.
//!
//! Supports the `fallow health --css` class-reach candidates (the CSS analogue
//! of `unresolved-import`). [`scan_markup_class_tokens`] pulls the STATIC class
//! tokens out of `class` / `className` attributes across every markup surface
//! fallow visits (JSX/TSX, HTML, Vue/Svelte/Astro), and flags whether the file
//! also constructs classes DYNAMICALLY (`clsx(...)`, `` `btn-${x}` ``,
//! `:class`, spread props), which downstream consumers use to abstain.
//!
//! The scanner is intentionally regex-based and conservative: it only collects
//! tokens from a fully-static quoted attribute value, and treats anything that
//! could be an interpolation as a dynamic signal rather than a token. It never
//! tries to evaluate a dynamic expression.

use std::sync::LazyLock;

/// A static class token referenced in markup, with the 1-based line it sits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkupClassToken {
    /// The bare class name (no dot), e.g. `card-title`.
    pub value: String,
    /// 1-based line of the attribute in the source.
    pub line: u32,
}

/// The result of scanning one markup source for class references.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarkupClassScan {
    /// Class tokens from fully-static `class` / `className` attribute values.
    pub static_tokens: Vec<MarkupClassToken>,
    /// True when the file constructs classes dynamically anywhere (`clsx(...)`,
    /// template literals, `:class`, spread/computed props). Consumers that need
    /// to prove a class unused must abstain on dynamic files; a typo check on a
    /// static token can still fire.
    pub has_dynamic: bool,
}

/// Matches `class="..."` or `className="..."` (double or single quoted) and
/// captures the raw value. The caller requires start-of-input or ASCII
/// whitespace before `class` or `className`. It skips bound attributes
/// (`:class`, `v-bind:class`, `x-bind:class`, `:root-class`), hyphenated
/// attributes (`root-class`, `data-class`), and dotted properties
/// (`el.className =`) without tokenizing them. A value containing `{`, `}`,
/// `$`, or a backtick counts as dynamic interpolation (Svelte `class="a-{b}"`,
/// Vue mustache) and yields no tokens.
static STATIC_CLASS_ATTR_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r#"(?:\bclass|\bclassName)\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
});

/// Substrings that prove a markup file constructs class names dynamically. Any
/// hit sets [`MarkupClassScan::has_dynamic`].
const DYNAMIC_CLASS_MARKERS: &[&str] = &[
    "className={", // JSX expression container
    "className ={",
    "class={",      // Svelte / JSX
    "class ={",     // tolerate whitespace
    ":class",       // Vue v-bind shorthand
    "v-bind:class", // Vue v-bind long form
    "[class]",      // Angular property binding
    "[ngClass]",    // Angular ngClass
    "class:",       // Svelte class directive `class:active`
    "clsx(",        // common class-combiner libraries
    "classnames(",
    "classNames(",
    "cx(",
    "cva(",
    "twMerge(",
    "tw`",       // tailwind tagged template
    "classList", // DOM classList manipulation
];

/// True when a static class value carries an interpolation and must not be
/// tokenized (the tokens would be partial / wrong). Such a value also implies
/// the file is dynamic.
fn value_is_interpolated(value: &str) -> bool {
    value.contains('{') || value.contains('}') || value.contains('$') || value.contains('`')
}

/// A token is a usable class name only if it looks like an authored class: it is
/// non-empty, contains no whitespace (already split), and carries no markup /
/// interpolation punctuation. Tailwind variant (`hover:`) and opacity (`/50`)
/// shapes are left in (they simply never match an authored CSS class or a near
/// miss downstream), but obvious non-class noise is dropped.
fn is_plausible_class_token(token: &str) -> bool {
    !token.is_empty() && !token.contains(['{', '}', '$', '`', '"', '\'', '(', ')', '<', '>', '='])
}

/// True when the attribute ending with `class` or `className` at `attr_start`
/// is a framework binding such as `:class`, `v-bind:class`, `x-bind:class`,
/// `:root-class`, or `v-bind:root-class`.
fn is_bound_class_attr(bytes: &[u8], attr_start: usize) -> bool {
    let mut i = attr_start;
    while i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'-' | b'_')) {
        i -= 1;
    }
    i > 0 && bytes[i - 1] == b':'
}

/// Scan a markup source for static class tokens and a dynamic-construction flag.
///
/// `class="a b c"` yields three tokens; `className={clsx(...)}` and
/// `class="a-{x}"` yield no tokens but set `has_dynamic`.
#[must_use]
pub fn scan_markup_class_tokens(source: &str) -> MarkupClassScan {
    let has_dynamic = DYNAMIC_CLASS_MARKERS.iter().any(|m| source.contains(m));
    let mut static_tokens = Vec::new();
    let mut any_dynamic_attr = false;
    let bytes = source.as_bytes();

    // Incremental line counter: `captures_iter` yields matches in source order, so
    // count only the newlines between the previous match and this one instead of
    // rescanning the whole prefix per match (issue #1843 follow-up: the naive
    // `source[..m.start()]` rescan is O(matches * source_len), worst on a single
    // long line with no newlines).
    let mut last_pos = 0usize;
    let mut last_line = 1usize;
    for caps in STATIC_CLASS_ATTR_RE.captures_iter(source) {
        let Some(m) = caps.get(0) else { continue };
        // Reject bound (`:class`, `v-bind:class`, `:root-class`), hyphenated
        // (`root-class`), and dotted (`el.className =`) prefixes so their
        // expressions are not split as static class lists (issue #5757).
        if m.start() > 0 && !bytes[m.start() - 1].is_ascii_whitespace() {
            if is_bound_class_attr(bytes, m.start()) {
                any_dynamic_attr = true;
            }
            continue;
        }
        let value = caps
            .get(1)
            .or_else(|| caps.get(2))
            .map_or("", |g| g.as_str());
        if value_is_interpolated(value) {
            any_dynamic_attr = true;
            continue;
        }
        last_line += source
            .get(last_pos..m.start())
            .map_or(0, |s| s.bytes().filter(|&b| b == b'\n').count());
        last_pos = m.start();
        let line = u32::try_from(last_line).unwrap_or(u32::MAX);
        for token in value.split_whitespace() {
            if is_plausible_class_token(token) {
                static_tokens.push(MarkupClassToken {
                    value: token.to_owned(),
                    line,
                });
            }
        }
    }

    MarkupClassScan {
        static_tokens,
        has_dynamic: has_dynamic || any_dynamic_attr,
    }
}

/// True when `a` and `b` differ by exactly one single-character edit (one
/// substitution, insertion, or deletion). Equal strings return false. Runs in
/// O(min(len)) without building a full edit-distance matrix.
///
/// Used to surface a likely className typo: a markup token that matches no
/// defined class but is one edit from a class that IS defined (`card-tite` vs
/// `card-title`). Restricting to distance one keeps the suggestion near-zero
/// false-positive.
#[must_use]
pub fn is_edit_distance_one(a: &str, b: &str) -> bool {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (la, lb) = (ab.len(), bb.len());
    if la == lb {
        // Same length: exactly one substitution.
        let mut diffs = 0;
        for i in 0..la {
            if ab[i] != bb[i] {
                diffs += 1;
                if diffs > 1 {
                    return false;
                }
            }
        }
        return diffs == 1;
    }
    // Differ by one in length: exactly one insertion/deletion. Walk both,
    // allowing a single skip in the longer string.
    if la.abs_diff(lb) != 1 {
        return false;
    }
    let (short, long) = if la < lb { (ab, bb) } else { (bb, ab) };
    let (mut i, mut j, mut skipped) = (0usize, 0usize, false);
    while i < short.len() && j < long.len() {
        if short[i] == long[j] {
            i += 1;
        } else {
            if skipped {
                return false;
            }
            skipped = true; // skip one char in the longer string
        }
        j += 1;
    }
    true
}

/// True when `defined` is a likely TYPO target for `token`: exactly one edit
/// apart AND that edit is a believable mistake, not a deliberate naming
/// variation. This is stricter than [`is_edit_distance_one`] because real
/// codebases are full of one-edit class pairs that are NOT typos:
///
/// - **Numeric-scale families** (`col-lg-6` vs `col-lg-4`, `display-4` vs
///   `display-5`, `gap-2` vs `gap-3`): adjacent members of a Bootstrap /
///   utility scale differ by one digit but are distinct intentional classes.
///   Any edit whose changed / inserted / deleted character is an ASCII digit is
///   rejected.
/// - **Singular/plural pairs** (`button` vs `buttons`): a single trailing `s`
///   is a morphological variant, not a typo. Rejected.
///
/// Real typos (`card-tite` vs `card-title`, `sidebar-nev` vs `sidebar-nav`) are
/// alphabetic edits and pass. Caught by real-world smoke on Bootstrap, where the
/// bare near-miss produced 117 false positives, all numeric-scale or plural.
#[must_use]
pub fn is_typo_edit(token: &str, defined: &str) -> bool {
    let (tb, db) = (token.as_bytes(), defined.as_bytes());
    let (lt, ld) = (tb.len(), db.len());
    if lt == ld {
        // Substitution: find the single differing index; reject if a digit is on
        // either side (a numeric-scale value, not a typo).
        let mut diff = None;
        for i in 0..lt {
            if tb[i] != db[i] {
                if diff.is_some() {
                    return false;
                }
                diff = Some(i);
            }
        }
        return diff.is_some_and(|i| !tb[i].is_ascii_digit() && !db[i].is_ascii_digit());
    }
    if lt.abs_diff(ld) != 1 {
        return false;
    }
    let (short, long) = if lt < ld { (tb, db) } else { (db, tb) };
    // Singular/plural: the longer is the shorter plus a trailing `s`.
    if long.last() == Some(&b's') && short == &long[..long.len() - 1] {
        return false;
    }
    // Locate the single inserted / deleted character.
    let (mut i, mut j, mut skipped) = (0usize, 0usize, false);
    let mut edit_byte = *long.last().unwrap_or(&0);
    while i < short.len() && j < long.len() {
        if short[i] == long[j] {
            i += 1;
        } else {
            if skipped {
                return false;
            }
            skipped = true;
            edit_byte = long[j];
        }
        j += 1;
    }
    // Reject a digit insertion/deletion (numeric-scale variant, not a typo).
    !edit_byte.is_ascii_digit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(source: &str) -> Vec<String> {
        scan_markup_class_tokens(source)
            .static_tokens
            .into_iter()
            .map(|t| t.value)
            .collect()
    }

    #[test]
    fn extracts_static_class_and_classname_tokens() {
        assert_eq!(
            tokens(r#"<div class="card card-title">x</div>"#),
            vec!["card", "card-title"]
        );
        assert_eq!(
            tokens(r#"<div className="btn btn-primary">x</div>"#),
            vec!["btn", "btn-primary"]
        );
        assert_eq!(tokens(r"<i class='solo'></i>"), vec!["solo"]);
    }

    #[test]
    fn reports_one_based_line() {
        let scan = scan_markup_class_tokens("\n\n<i class=\"on-line-three\"></i>");
        assert_eq!(scan.static_tokens.len(), 1);
        assert_eq!(scan.static_tokens[0].line, 3);
    }

    #[test]
    fn flags_dynamic_construction_and_skips_its_tokens() {
        for src in [
            r#"<div className={clsx("a", x)}>y</div>"#,
            r"<div className={`btn-${size}`}>y</div>",
            r#"<div :class="{ active: isOn }">y</div>"#,
            r#"<div class="a-{cls}">y</div>"#, // Svelte interpolation
            r#"el.classList.add("toggled")"#,
        ] {
            let scan = scan_markup_class_tokens(src);
            assert!(scan.has_dynamic, "expected dynamic for {src:?}");
            assert!(
                scan.static_tokens.is_empty(),
                "expected no static tokens for {src:?}, got {:?}",
                scan.static_tokens
            );
        }
    }

    #[test]
    fn skips_bound_and_prefixed_class_attributes() {
        // Vue, Alpine, and custom bound class props carry expressions, not static
        // class lists (issue #5757).
        for src in [
            r#"<button :class="!disabled && 'clickable'" />"#,
            r#"<button :class='!disabled && "clickable"' />"#,
            r#"<button v-bind:class="!disabled && 'clickable'" />"#,
            r#"<button x-bind:class="!disabled && 'clickable'" />"#,
            r#"<MyComp :root-class="!disabled && 'clickable'" />"#,
            r#"<MyComp v-bind:root-class="!disabled && 'clickable'" />"#,
            r#"<MyComp :className="!disabled && 'clickable'" />"#,
            "<button\n  :class=\"\n    cn(\n      !disabled && 'clickable',\n      active && 'is-active'\n    )\n  \"\n/>",
            r#"<button :class="mode === ' class=\'card-tite\'' ? 'a' : 'b'" />"#,
        ] {
            let scan = scan_markup_class_tokens(src);
            assert!(
                scan.static_tokens.is_empty(),
                "expected no static tokens for {src:?}, got {:?}",
                scan.static_tokens
            );
            assert!(scan.has_dynamic, "expected dynamic for {src:?}");
        }

        // Non-class hyphenated attributes, dotted property assignments, and
        // non-whitespace prefixes are not static `class` / `className` attributes.
        for src in [
            r#"<MyComp root-class="card-tite" data-class="card-tite" />"#,
            r#"el.className = "card-tite";"#,
            r#"const s = "class='card-tite'";"#,
            "<div \u{00b7}class=\"card-tite\" />",
        ] {
            let scan = scan_markup_class_tokens(src);
            assert!(
                scan.static_tokens.is_empty(),
                "expected no static tokens for {src:?}, got {:?}",
                scan.static_tokens
            );
            assert!(!scan.has_dynamic, "expected non-dynamic for {src:?}");
        }
    }

    #[test]
    fn keeps_static_class_alongside_bound_class_and_preserves_lines() {
        let src = concat!(
            "<template>\n",
            "  <button :class=\"!disabled && 'clickable'\" class=\"card-tite\" />\n",
            "  <button\n",
            "    :class=\"\n",
            "      !disabled && 'clickable'\n",
            "    \"\n",
            "  />\n",
            "  <div\n",
            "class=\"on-line-nine\"\n",
            "  />\n",
            "</template>",
        );
        let scan = scan_markup_class_tokens(src);
        assert!(scan.has_dynamic);
        let got: Vec<(&str, u32)> = scan
            .static_tokens
            .iter()
            .map(|t| (t.value.as_str(), t.line))
            .collect();
        assert_eq!(got, vec![("card-tite", 2), ("on-line-nine", 9)]);
        assert_eq!(tokens(r#"class="at-start""#), vec!["at-start"]);
    }

    #[test]
    fn static_attr_in_dynamic_file_still_yields_its_tokens() {
        // A static class attribute is tokenized even when the file is dynamic;
        // the typo check needs the static token.
        let scan = scan_markup_class_tokens(
            r#"<div className={clsx(x)}>a</div><span class="card-tite">b</span>"#,
        );
        assert!(scan.has_dynamic);
        assert_eq!(
            scan.static_tokens
                .iter()
                .map(|t| t.value.as_str())
                .collect::<Vec<_>>(),
            vec!["card-tite"]
        );
    }

    #[test]
    fn edit_distance_one_substitution() {
        assert!(is_edit_distance_one("card-tite", "card-tit=")); // sanity, one sub
        assert!(is_edit_distance_one("btn-primary", "btn-primery"));
        assert!(!is_edit_distance_one("btn", "btn")); // equal is not distance one
        assert!(!is_edit_distance_one("btn-primary", "btn-secondary"));
    }

    #[test]
    fn edit_distance_one_insertion_deletion() {
        assert!(is_edit_distance_one("card-title", "card-titl")); // deletion
        assert!(is_edit_distance_one("card-titl", "card-title")); // insertion
        assert!(is_edit_distance_one("nav", "navs")); // append
        assert!(!is_edit_distance_one("nav", "navxs")); // distance two
        assert!(!is_edit_distance_one("nav", "xyz")); // unrelated
    }

    #[test]
    fn typo_edit_accepts_real_alphabetic_typos() {
        assert!(is_typo_edit("card-tite", "card-title")); // missing letter
        assert!(is_typo_edit("sidebar-nev", "sidebar-nav")); // wrong letter
        assert!(is_typo_edit("widget-labl", "widget-label")); // dropped letter (not plural)
        assert!(is_typo_edit("headar", "header")); // one letter substitution
    }

    #[test]
    fn typo_edit_rejects_numeric_scale_families() {
        // Adjacent Bootstrap / utility scale members are one digit apart but are
        // distinct intentional classes, never typos.
        assert!(!is_typo_edit("col-lg-6", "col-lg-4")); // digit substitution
        assert!(!is_typo_edit("display-4", "display-5"));
        assert!(!is_typo_edit("gap-2", "gap-3"));
        assert!(!is_typo_edit("display-4", "display-")); // digit deletion
        assert!(!is_typo_edit("z-10", "z-50")); // digit substitution
    }

    #[test]
    fn typo_edit_rejects_singular_plural() {
        assert!(!is_typo_edit("button", "buttons"));
        assert!(!is_typo_edit("buttons", "button"));
        assert!(!is_typo_edit("card", "cards"));
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "too slow under Miri: a dense-line comparison with the naive reference in safe code"
    )]
    fn class_token_lines_match_naive_reference_on_dense_line() {
        // Many static class attributes packed onto a single long line (the
        // pathological zero-newline prefix) plus one on the next line: the
        // incremental line counter must agree byte-for-byte with the naive
        // per-match prefix rescan.
        use std::fmt::Write as _;
        let mut src = String::from("<div>");
        for i in 0..500 {
            let _ = write!(src, "<i class=\"c{i}\"></i>");
        }
        src.push_str("</div>\n<span class=\"tail\"></span>");

        let got: Vec<(String, u32)> = scan_markup_class_tokens(&src)
            .static_tokens
            .into_iter()
            .map(|t| (t.value, t.line))
            .collect();

        // Reference: recompute each attribute's line via a full prefix rescan,
        // tokenizing the captured value exactly as the scanner does.
        let mut want: Vec<(String, u32)> = Vec::new();
        for caps in STATIC_CLASS_ATTR_RE.captures_iter(&src) {
            let Some(m) = caps.get(0) else { continue };
            let value = caps
                .get(1)
                .or_else(|| caps.get(2))
                .map_or("", |g| g.as_str());
            if value_is_interpolated(value) {
                continue;
            }
            let line = u32::try_from(1 + src[..m.start()].bytes().filter(|&b| b == b'\n').count())
                .unwrap_or(u32::MAX);
            for token in value.split_whitespace() {
                if is_plausible_class_token(token) {
                    want.push((token.to_owned(), line));
                }
            }
        }

        assert_eq!(got, want);
        assert!(got.len() > 500, "expected the dense line plus the trailer");
        // The trailer sits on line 2; the packed tokens all sit on line 1.
        assert_eq!(got.last().map(|(_, l)| *l), Some(2));
        assert!(got[..got.len() - 1].iter().all(|(_, l)| *l == 1));
    }
}
