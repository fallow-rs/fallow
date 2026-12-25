//! Import edges for CSS Modules `composes` declarations.
//!
//! `composes: base rounded from "./shared.module.css"` makes the bundler load
//! `shared.module.css` and use its `base` and `rounded` classes. The extractor
//! records the declaration as a named import of each class, the same edge as
//! `import { base, rounded } from "./shared.module.css"` in a script. The other
//! file is then reachable, and each named class counts as a used export.
//! `composes: name from global` and `composes: name` without `from` name no
//! file, so they add no import.
//!
//! `composes: base` without `from` uses the class `.base` of the same file, and
//! so does the Sass and Less form `@extend .base`. Another rule needs the class
//! then, so the extractor marks its export as used by the module itself.

use std::sync::LazyLock;

use rustc_hash::FxHashSet;

use crate::css::CSS_NON_SELECTOR_RE;
use crate::css_imports::{is_css_url_import, normalize_css_import_path, trimmed_match_with_span};
use crate::css_mask::mask_with_whitespace;
use crate::{ExportInfo, ExportName, ImportInfo};

/// A `composes` declaration that names another file, with a double-quoted or
/// single-quoted source. The class list cannot hold quotes or block
/// delimiters, so a match stays inside one declaration. A declaration starts
/// after a delimiter or on a new line, so `--composes` does not match.
static CSS_COMPOSES_FROM_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r#"(?:^|[{};\r\n])\s*composes\s*:\s*([^;{}"']+?)\s+from\s+["']([^"']+)["']"#,
    )
});

/// The class list of a `composes` declaration, with its `from` part.
static CSS_COMPOSES_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?:^|[{};\r\n])\s*composes\s*:\s*([^;{}]+)"));

/// The selector of a Sass `@extend` rule, or of a Less `:extend(...)`. A
/// selector list continues on the next line only after or before a comma,
/// because a line end closes the rule in the indented Sass syntax.
static CSS_EXTEND_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r"@extend\s+([^;{},\r\n]+(?:\s*,\s*[^;{},\r\n]+)*)|:extend\(([^)]*)\)")
});

/// A class in the selector of an `@extend` rule.
static CSS_EXTEND_CLASS_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"\.(-?[a-zA-Z_][a-zA-Z0-9_-]*)"));

/// A CSS Modules class name in a `composes` list.
static CSS_COMPOSES_CLASS_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"^-?[a-zA-Z_][a-zA-Z0-9_-]*$"));

/// Add a named import for each class of each `composes ... from "<file>"`
/// declaration in `stripped`, a CSS Modules source with its comments masked.
pub fn push_composes_from_imports(stripped: &str, imports: &mut Vec<ImportInfo>) {
    for cap in CSS_COMPOSES_FROM_RE.captures_iter(stripped) {
        let (Some(classes), Some(source_match)) = (cap.get(1), cap.get(2)) else {
            continue;
        };
        let (source, source_span) = trimmed_match_with_span(source_match);
        if source.is_empty() || is_css_url_import(&source) {
            continue;
        }
        let source = normalize_css_import_path(source, false);
        for class in classes
            .as_str()
            .split_whitespace()
            .filter(|class| CSS_COMPOSES_CLASS_RE.is_match(class))
        {
            imports.push(
                ImportInfo::named(source.clone(), class.to_string()).with_spans(
                    source_span,
                    source_span,
                    oxc_span::Span::default(),
                ),
            );
        }
    }
}

/// Mark the export of each class that a rule of the same file composes or
/// extends. `stripped` is a CSS Modules source with its comments masked. This
/// function masks the strings too, because a string holds no declaration.
pub fn mark_same_file_uses(stripped: &str, exports: &mut [ExportInfo]) {
    if exports.is_empty() || !(stripped.contains("composes") || stripped.contains("extend")) {
        return;
    }
    let code = mask_with_whitespace(stripped, &CSS_NON_SELECTOR_RE);
    let mut used: FxHashSet<&str> = FxHashSet::default();
    for cap in CSS_COMPOSES_RE.captures_iter(&code) {
        let classes = cap.get(1).map_or("", |list| list.as_str());
        if !classes.split_whitespace().any(|word| word == "from") {
            used.extend(
                classes
                    .split([' ', '\t', '\r', '\n', ','])
                    .filter(|class| CSS_COMPOSES_CLASS_RE.is_match(class)),
            );
        }
    }
    for cap in CSS_EXTEND_RE.captures_iter(&code) {
        let selector = cap.get(1).or_else(|| cap.get(2));
        used.extend(
            CSS_EXTEND_CLASS_RE
                .captures_iter(selector.map_or("", |selector| selector.as_str()))
                .filter_map(|class| class.get(1))
                .map(|class| class.as_str()),
        );
    }
    if used.is_empty() {
        return;
    }
    for export in exports {
        if matches!(&export.name, ExportName::Named(name) if used.contains(name.as_str())) {
            export.mark_side_effect_used();
        }
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    use std::path::Path;

    use fallow_types::discover::FileId;

    use crate::ImportedName;
    use crate::css::parse_css_to_module;

    fn composes_imports(path: &str, source: &str) -> Vec<(String, String)> {
        parse_css_to_module(FileId(0), Path::new(path), source, 0)
            .imports
            .into_iter()
            .filter_map(|import| match import.imported_name() {
                ImportedName::Named(name) => Some((import.source.clone(), name.to_owned())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn composes_from_file_imports_each_named_class() {
        let source = ".a { composes: base rounded from \"./shared.module.css\"; }\n\
                      .b { composes: other from './other.module.css' }";
        assert_eq!(
            composes_imports("button.module.css", source),
            vec![
                ("./shared.module.css".to_string(), "base".to_string()),
                ("./shared.module.css".to_string(), "rounded".to_string()),
                ("./other.module.css".to_string(), "other".to_string()),
            ]
        );
    }

    #[test]
    fn composes_from_import_spans_the_source_specifier() {
        let source = ".a { composes: base from \"./shared.module.css\"; }";
        let info = parse_css_to_module(FileId(0), Path::new("a.module.css"), source, 0);
        let import = &info.imports[0];
        assert_eq!(
            &source[import.source_span.start as usize..import.source_span.end as usize],
            "./shared.module.css"
        );
    }

    #[test]
    fn composes_without_file_adds_no_import() {
        let source = ".base { color: red; }\n\
                      .a { composes: base; composes: g from global; }";
        assert!(composes_imports("a.module.css", source).is_empty());
    }

    #[test]
    fn composes_in_comment_or_plain_css_adds_no_import() {
        let commented = "/* .a { composes: base from \"./x.module.css\"; } */";
        assert!(composes_imports("a.module.css", commented).is_empty());
        let plain = ".a { composes: base from \"./x.module.css\"; }";
        assert!(composes_imports("a.css", plain).is_empty());
    }

    #[test]
    fn custom_property_named_composes_adds_no_import() {
        let source = ".a { --composes: base from \"./x.module.css\"; }";
        assert!(composes_imports("a.module.css", source).is_empty());
    }

    #[test]
    fn composes_from_scss_module_file() {
        let source = "// note\n.a { composes: base from \"./shared.module.scss\"; }";
        assert_eq!(
            composes_imports("a.module.scss", source),
            vec![("./shared.module.scss".to_string(), "base".to_string())]
        );
    }
}
