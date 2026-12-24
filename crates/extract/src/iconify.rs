//! Static Iconify icon-string extraction (issues #608, #955 and #7238).
//!
//! Iconify-based icon components consume icon sets through a build-time string
//! name (`<Icon name="jam:github" />`, `<List icon="ic:round-home" />`) rather
//! than a JavaScript `import`, so the `@iconify-json/<prefix>` package that
//! supplies the `jam:` / `ic:` collection is invisible to import-graph analysis
//! and gets flagged as an unused dependency.
//!
//! This module scans raw markup for icon-prop string values shaped
//! `<prefix>:<name>`. It also reads icon class names shaped
//! `i-<collection>-<name>` from the markup, from the stylesheets, and from the
//! string and template literals of each script. Nuxt UI, UnoCSS and the
//! Tailwind icon plugins use the class form. A template literal such as
//! `` `i-<collection>-${name}` `` names the collection too. The analysis layer
//! maps those values to declared `@iconify-json/<prefix>` packages, gated on
//! the project actually declaring an Iconify-ecosystem dependency. Crediting
//! can only ever exempt a declared dependency from "unused"; it never produces
//! a finding.

use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use memchr::memmem;
use oxc_ast::ast::{
    Expression, ImportDeclaration, ObjectProperty, Program, StringLiteral, TemplateLiteral,
};
use oxc_ast_visit::{Visit, walk};
use regex::Regex;

use fallow_types::extract::ModuleInfo;

use crate::JsText;

static ICON_FINDER: LazyLock<memmem::Finder<'static>> =
    LazyLock::new(|| memmem::Finder::new(b"icon"));
static NAME_FINDER: LazyLock<memmem::Finder<'static>> =
    LazyLock::new(|| memmem::Finder::new(b"name"));
static HTML_COMMENT_FINDER: LazyLock<memmem::Finder<'static>> =
    LazyLock::new(|| memmem::Finder::new(b"<!--"));
static ICON_CLASS_FINDER: LazyLock<memmem::Finder<'static>> =
    LazyLock::new(|| memmem::Finder::new(b"i-"));

/// Matches an icon prop (`icon` or `name`) whose value starts with an Iconify
/// collection prefix followed by a colon and an icon name. The value can be a
/// string or a template literal in a binding, such as
/// `` :name="`jam:${icon}`" `` or `` icon={`jam:${icon}`} ``.
///
/// The leading `[\s"'/:]` requires whitespace, a quote, a slash, or the colon of
/// a Vue binding before the attribute name so attribute names that merely end
/// in `icon`/`name` (`data-name`, `filename`) do not match; the `regex` crate
/// has no lookbehind.
/// Capture group 1 is the collection prefix (`jam`, `ic`, `simple-icons`,
/// `fa6-solid`). The end of the pattern guarantees a real `prefix:name`, not a
/// bare `prefix:`.
static ICON_PROP: LazyLock<Regex> = LazyLock::new(|| {
    crate::static_regex(
        r#"[\s"'/:](?:icon|name)\s*=\s*(?:["']['`]?|\{\s*["'`])([a-z0-9]+(?:-[a-z0-9]+)*):(?:[a-z0-9]|\$\{)"#,
    )
});

/// Matches HTML markup comments so a commented-out icon usage does not credit
/// its package. Mirrors the comment-strip-before-scan approach in `css.rs` /
/// `html.rs`. JS/JSX comment forms (`//`, `/* */`, `{/* */}`) are not stripped:
/// icon props rarely appear inside them and stripping risks mangling real
/// attribute lines (e.g. a `//` inside a URL).
static HTML_COMMENT: LazyLock<Regex> = LazyLock::new(|| crate::static_regex(r"(?s)<!--.*?-->"));

/// File extensions whose source is markup that can carry icon-component props.
/// Plain `.js`/`.ts`/`.mjs`/`.cjs` are excluded: they have no template markup,
/// so scanning them would add a regex pass per file on large repos for no gain.
/// `.js`-with-JSX is a documented limitation.
const MARKUP_EXTENSIONS: &[&str] = &["astro", "jsx", "tsx", "svelte", "vue", "html", "htm", "mdx"];

fn is_markup_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| MARKUP_EXTENSIONS.contains(&ext))
}

/// Extract deduped Iconify collection prefixes from static icon props in
/// `source`. Returns an empty `Vec` for non-markup file kinds. See issue #608.
fn extract_iconify_prefixes(path: &Path, source: &str) -> Vec<String> {
    if !is_markup_path(path) {
        return Vec::new();
    }

    let bytes = source.as_bytes();
    if memchr::memchr(b':', bytes).is_none()
        || memchr::memchr(b'=', bytes).is_none()
        || (ICON_FINDER.find(bytes).is_none() && NAME_FINDER.find(bytes).is_none())
    {
        return Vec::new();
    }

    let scanned = without_html_comments(source);
    let mut prefixes: Vec<String> = ICON_PROP
        .captures_iter(&scanned)
        .map(|caps| caps[1].to_string())
        .collect();
    prefixes.sort_unstable();
    prefixes.dedup();
    prefixes
}

/// Record on `module` the icon collections that the markup of a file names, in
/// an icon prop or in a class name.
pub fn add_markup_icons(path: &Path, source: &str, module: &mut ModuleInfo) {
    let mut icons = IconClassNames::of_markup(path, source);
    icons
        .prefixes
        .extend(extract_iconify_prefixes(path, source));
    icons.add_to(module);
}

fn without_html_comments(source: &str) -> Cow<'_, str> {
    if HTML_COMMENT_FINDER.find(source.as_bytes()).is_some() {
        HTML_COMMENT.replace_all(source, "")
    } else {
        Cow::Borrowed(source)
    }
}

/// Matches a comment in a markup expression, `{/* ... */}`.
static EXPRESSION_COMMENT: LazyLock<Regex> =
    LazyLock::new(|| crate::static_regex(r"(?s)\{\s*/\*.*?\*/\s*\}"));

/// Object keys whose value is a text for the reader, not a class name.
const TEXT_KEYS: &[&str] = &["label", "title", "description", "text", "placeholder"];

/// The icon class names of one file, without the leading `i-`.
#[derive(Debug, Default)]
pub struct IconClassNames {
    /// The collection of each `i-<collection>:<name>` class. The colon ends the
    /// collection, so the name is exact.
    prefixes: Vec<String>,
    /// The rest of each `i-<collection>-<name>` class, such as
    /// `simple-icons-github`, or `circle-flags-` for a class name that continues
    /// with a dynamic part. Only the declared packages tell where the
    /// collection ends, so core matches the longest declared collection.
    names: Vec<String>,
}

impl IconClassNames {
    /// The class names in the string and template literals of a script. A class
    /// name with a dynamic icon part such as `` `i-circle-flags-${code}` ``
    /// counts too.
    pub fn of_script(program: &Program<'_>) -> Self {
        let mut found = Self::default();
        // Ordinary text such as `api-` or `multi-` contains `i-` too. The walk
        // of the tree is slow, so only a file with a possible class name gets it.
        if may_name_icon_class(program.source_text) {
            found.visit_program(program);
        }
        found
    }

    /// The class names in the markup of a component, an HTML page or an MDX
    /// document, and in a stylesheet. The scripts of a component are not read:
    /// [`Self::of_script`] reads them.
    fn of_markup(path: &Path, source: &str) -> Self {
        let mut found = Self::default();
        found.scan(source, false);
        if found.is_empty() {
            return found;
        }
        // A second scan leaves out the comments and the scripts. Few files
        // have a class name, so most files need the first scan only.
        found = Self::default();
        if crate::css::is_css_file(path) {
            let has_line_comments = path.extension().is_some_and(|ext| ext != "css");
            let text = crate::css::mask_css_comments(source, has_line_comments);
            found.scan(&text, false);
            return found;
        }
        let scripts: Vec<Range<usize>> = match path.extension().and_then(|ext| ext.to_str()) {
            Some("vue" | "svelte") => crate::sfc::extract_sfc_scripts(source)
                .iter()
                .map(|script| script.byte_offset..script.byte_offset + script.body.len())
                .collect(),
            Some("astro") => crate::astro::extract_astro_frontmatter(source)
                .iter()
                .map(|script| script.byte_offset..script.byte_offset + script.body.len())
                .collect(),
            Some("html" | "htm" | "mdx") => Vec::new(),
            _ => return found,
        };
        let mut start = 0;
        for script in scripts {
            found.scan_markup(&source[start..script.start]);
            start = script.end;
        }
        found.scan_markup(&source[start..]);
        found
    }

    fn is_empty(&self) -> bool {
        self.prefixes.is_empty() && self.names.is_empty()
    }

    /// Record the class names on `module`.
    pub fn add_to(self, module: &mut ModuleInfo) {
        if self.is_empty() {
            return;
        }
        module.update_template_facts(|facts| {
            facts.iconify_prefixes.extend(self.prefixes);
            facts.iconify_icon_names.extend(self.names);
            for values in [&mut facts.iconify_prefixes, &mut facts.iconify_icon_names] {
                values.sort_unstable();
                values.dedup();
            }
        });
    }

    fn scan_markup(&mut self, markup: &str) {
        let markup = without_html_comments(markup);
        self.scan(&EXPRESSION_COMMENT.replace_all(&markup, ""), false);
    }

    /// Record each class name in `text`. `at_start` tells whether a class name
    /// can begin at the first byte.
    fn scan(&mut self, text: &str, at_start: bool) {
        for start in ICON_CLASS_FINDER.find_iter(text.as_bytes()) {
            let begins = match start.checked_sub(1) {
                Some(before) => precedes_class_name(text.as_bytes()[before]),
                None => at_start,
            };
            if !begins {
                continue;
            }
            match icon_class_at(&text[start + 2..]) {
                Some(IconClass::Prefix(prefix)) => self.prefixes.push(prefix.to_string()),
                Some(IconClass::Name(name)) => self.names.push(name.to_string()),
                None => {}
            }
        }
    }
}

impl<'a> Visit<'a> for IconClassNames {
    fn visit_import_declaration(&mut self, _declaration: &ImportDeclaration<'a>) {}

    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        let is_text = matches!(
            property.value.get_inner_expression(),
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
        ) && property
            .key
            .static_name()
            .is_some_and(|key| TEXT_KEYS.contains(&key.text().as_ref()));
        if !is_text {
            walk::walk_object_property(self, property);
        }
    }

    fn visit_string_literal(&mut self, literal: &StringLiteral<'a>) {
        self.scan(&literal.value.text(), true);
    }

    fn visit_template_literal(&mut self, template: &TemplateLiteral<'a>) {
        for (index, quasi) in template.quasis.iter().enumerate() {
            let text = quasi
                .value
                .cooked
                .map_or(Cow::Borrowed(quasi.value.raw.as_str()), JsText::text);
            self.scan(&text, index == 0);
        }
        for expression in &template.expressions {
            self.visit_expression(expression);
        }
    }
}

/// Whether a class name can follow `byte`: a quote, whitespace, a bracket, the
/// `=` of an attribute without quotes, or the `:` or `!` of a variant such as
/// `dark:`.
fn precedes_class_name(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(byte, b'"' | b'\'' | b'`' | b'=' | b':' | b'!' | b'(' | b'[')
}

/// The length of `\u0020`, the longest escape without a closing brace.
const LONGEST_ESCAPE: usize = 6;

/// Whether the literals of the script `source` can hold an icon class name. An
/// escape next to a class name or in it counts as a match. An escape of the
/// leading `i-` itself does not count.
fn may_name_icon_class(source: &str) -> bool {
    let bytes = source.as_bytes();
    ICON_CLASS_FINDER.find_iter(bytes).any(|start| {
        let before = &bytes[start.saturating_sub(LONGEST_ESCAPE)..start];
        let begins = before
            .last()
            .is_none_or(|byte| precedes_class_name(*byte) || *byte == b'}')
            || before.contains(&b'\\');
        let rest = &source[start + 2..];
        begins && (icon_class_at(rest).is_some() || has_escape_in_class(rest))
    })
}

/// Whether an escape interrupts the class name at the start of `rest`.
fn has_escape_in_class(rest: &str) -> bool {
    rest.trim_start_matches(|c: char| matches!(c, 'a'..='z' | '0'..='9' | '-' | ':'))
        .starts_with('\\')
}

enum IconClass<'s> {
    Prefix(&'s str),
    Name(&'s str),
}

/// Read the icon class whose text after `i-` is `rest`. The end of `rest` can
/// be the end of a class name or the start of a dynamic part.
fn icon_class_at(rest: &str) -> Option<IconClass<'_>> {
    let end = rest
        .bytes()
        .position(|byte| !matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        .unwrap_or(rest.len());
    let (class, after) = rest.split_at(end);
    if class.starts_with('-') || class.is_empty() {
        return None;
    }
    match after.as_bytes().first() {
        Some(b':') if !class.ends_with('-') => {
            let names_icon = after[1..]
                .bytes()
                .next()
                .is_none_or(|byte| byte.is_ascii_alphanumeric() || b"${\"'`".contains(&byte));
            names_icon.then_some(IconClass::Prefix(class))
        }
        Some(byte) if byte.is_ascii_alphanumeric() || *byte == b'_' => None,
        _ => class.contains('-').then_some(IconClass::Name(class)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::discover::FileId;

    fn prefixes(source: &str) -> Vec<String> {
        extract_iconify_prefixes(Path::new("src/pages/index.astro"), source)
    }

    /// The exact collections and the class names that a parse of the file gives.
    fn class_names(path: &str, source: &str) -> (Vec<String>, Vec<String>) {
        let module = crate::parse_source_to_module(FileId(0), Path::new(path), source, 0, false);
        (
            module.iconify_prefixes().to_vec(),
            module.iconify_icon_names().to_vec(),
        )
    }

    fn icon_names(source: &str) -> Vec<String> {
        class_names("app/layouts/default.vue", source).1
    }

    #[test]
    fn extracts_name_prop_double_quoted() {
        assert_eq!(prefixes(r#"<Icon name="jam:github" />"#), vec!["jam"]);
    }

    #[test]
    fn extracts_icon_prop_single_quoted() {
        assert_eq!(prefixes(r"<List icon='ic:round-home' />"), vec!["ic"]);
    }

    #[test]
    fn dedupes_and_sorts_multiple_icons() {
        let source = r#"
            <Icon name="jam:github" />
            <Icon name="jam:linkedin" />
            <List icon="ic:round-home" />
        "#;
        assert_eq!(prefixes(source), vec!["ic", "jam"]);
    }

    #[test]
    fn handles_hyphenated_collection_prefixes() {
        let source = r#"<Icon name="simple-icons:github" /><Icon icon="fa6-solid:house" />"#;
        assert_eq!(prefixes(source), vec!["fa6-solid", "simple-icons"]);
    }

    #[test]
    fn ignores_attribute_names_that_merely_end_in_name() {
        assert!(prefixes(r#"<div data-name="jam:github" />"#).is_empty());
        assert!(prefixes(r#"<a filename="ic:home" />"#).is_empty());
    }

    #[test]
    fn ignores_values_without_a_colon_prefix() {
        assert!(prefixes(r#"<input name="email" />"#).is_empty());
        assert!(prefixes(r#"<Icon name="github" />"#).is_empty());
    }

    #[test]
    fn ignores_bare_prefix_with_no_icon_name() {
        assert!(prefixes(r#"<Icon name="jam:" />"#).is_empty());
    }

    #[test]
    fn ignores_dynamic_bindings() {
        assert!(prefixes(r#"<Icon :name="iconExpr" />"#).is_empty());
        assert!(prefixes(r"<Icon name={iconExpr} />").is_empty());
    }

    #[test]
    fn ignores_icons_inside_html_comments() {
        assert!(prefixes(r#"<!-- <Icon name="jam:github" /> -->"#).is_empty());
        let source = "<!--\n  <List icon=\"ic:round-home\" />\n-->\n<Icon name=\"mdi:home\" />";
        assert_eq!(prefixes(source), vec!["mdi"]);
    }

    #[test]
    fn returns_empty_for_non_markup_extensions() {
        let prefixes = extract_iconify_prefixes(
            Path::new("src/util.ts"),
            r#"const x = { name: "jam:github" };"#,
        );
        assert!(prefixes.is_empty());
    }

    #[test]
    fn extracts_nuxt_ui_script_icon_property() {
        let source = r#"
            const links = [{
                label: 'View page source',
                icon: 'i-simple-icons-github'
            }, {
                "icon": "i-lucide-house"
            }]
        "#;
        assert_eq!(
            icon_names(source),
            vec!["lucide-house", "simple-icons-github"]
        );
    }

    #[test]
    fn extracts_prefixes_from_template_literals_in_bindings() {
        let source = r#"
            <Icon :name="`jam:${icon}`" /><Icon icon={`ic:${icon}`} /><Icon :name="'mdi:home'" />
        "#;
        assert_eq!(prefixes(source), vec!["ic", "jam", "mdi"]);
    }

    #[test]
    fn extracts_icon_classes_from_scripts_markup_and_stylesheets() {
        let names = |path: &str, source: &str| {
            let (prefixes, names) = class_names(path, source);
            (prefixes.join(" "), names.join(" "))
        };
        let markup = r#"
            <UIcon name="i-lucide-arrow-right" />
            <div class="flex dark:i-carbon-moon hover:(i-ri:home-line)" />
            <i class=i-mdi-home></i>
        "#;
        for path in ["a.vue", "a.svelte", "a.astro", "a.html"] {
            assert_eq!(
                names(path, markup),
                (
                    "ri".to_string(),
                    "carbon-moon lucide-arrow-right mdi-home".to_string()
                ),
                "{path}"
            );
        }
        let script = "
            const flag = (code) => `i-circle-flags-${code}`;
            const logo = 'i-logos-' + name;
            const remix = `i-ri:${name}`;
            const icons = { github: 'i-mdi-github' };
        ";
        let expected = (
            "ri".to_string(),
            "circle-flags- logos- mdi-github".to_string(),
        );
        assert_eq!(names("a.ts", script), expected);
        assert_eq!(
            names("a.vue", &format!("<script>{script}</script>")),
            expected
        );
        assert_eq!(names("a.astro", &format!("---\n{script}\n---\n")), expected);
        assert_eq!(
            names(
                "a.tsx",
                "export const A = () => <i className=\"i-mdi-home\" />;"
            )
            .1,
            "mdi-home"
        );
        assert_eq!(names("a.css", ".a { @apply i-mdi-home; }").1, "mdi-home");
    }

    #[test]
    fn extracts_icon_classes_next_to_an_escape() {
        for literal in [
            r"'\ti-mdi-home'",
            r"'a\ni-mdi-home'",
            r"'\x20i-mdi-home'",
            r"'\u0020i-mdi-home'",
            r"'\u{000020}i-mdi-home'",
            r"'\'i-mdi-home'",
            r"'i-mdi\x2dhome'",
            r"'i-\u006ddi-home'",
            "`i-mdi-home`",
            r"`\ti-mdi-home`",
            "`${size} i-mdi-home`",
        ] {
            let source = format!("export const a = {literal};");
            assert_eq!(class_names("a.ts", &source).1, ["mdi-home"], "{literal}");
        }
        assert_eq!(class_names("a.ts", r"f('i-ri:\x68ome')").0, ["ri"]);
    }

    #[test]
    fn ignores_text_that_is_not_an_icon_class() {
        let source = "
            import x from './i-lucide-house';
            const a = 'ui-lucide-house', b = `i-${set}-home`, c = 'i-lucide', d = 'i-fooBar-x';
            const e = (i, lucide) => i-lucide-1;
            const f = { label: 'i-simple-icons-github' };
        ";
        assert_eq!(class_names("a.ts", source), (vec![], vec![]));
    }

    #[test]
    fn ignores_icon_classes_in_comments() {
        let script = "
            // 'i-lucide-house'
            const n = 0 /* 'i-lucide-house' */;//'i-lucide-house'
            const link = { label: 'Docs // API', icon: 'i-mdi-home' };
        ";
        assert_eq!(class_names("a.ts", script).1, ["mdi-home"]);
        assert_eq!(
            icon_names(&format!("<script>{script}</script>")),
            ["mdi-home"]
        );
        assert!(icon_names("<!-- <UIcon name=\"i-lucide-house\" /> -->").is_empty());
        assert!(
            class_names("a.astro", "{/* <i class=\"i-lucide-house\" /> */}")
                .1
                .is_empty()
        );
        assert!(
            class_names("a.css", "/* .a { @apply i-mdi-home; } */")
                .1
                .is_empty()
        );
    }
}
