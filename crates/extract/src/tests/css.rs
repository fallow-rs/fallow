use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::{ExportName, ImportedName, ModuleInfo};

use crate::parse_source_to_module;

fn parse_css(source: &str, filename: &str) -> ModuleInfo {
    parse_source_to_module(FileId(0), Path::new(filename), source, 0, false)
}

fn parse_css_module(source: &str) -> ModuleInfo {
    parse_source_to_module(
        FileId(0),
        Path::new("Component.module.css"),
        source,
        0,
        false,
    )
}

fn parse_css_non_module(source: &str) -> ModuleInfo {
    parse_source_to_module(FileId(0), Path::new("styles.css"), source, 0, false)
}

#[test]
fn multiline_apply_tokens_keep_the_directive_line() {
    let tokens = crate::extract_apply_tokens_located(
        ".panel {\n  @apply flex\n    rounded-card;\n  @apply font-bold\n}",
    );
    assert_eq!(
        tokens,
        [
            ("flex".into(), 2),
            ("rounded-card".into(), 2),
            ("font-bold".into(), 4),
        ]
    );
}

#[test]
fn indented_sass_apply_stops_at_the_next_declaration() {
    let sheet = ".row\n  @apply flex\n  font-family: font-brand\n.next\n  @apply rounded-card\n";
    assert_eq!(
        crate::css::scan_stylesheet_tokens(sheet).apply_tokens_located,
        [("flex".into(), 2), ("rounded-card".into(), 5)]
    );
}

#[test]
fn indented_sass_apply_ends_before_a_terminated_declaration() {
    let sass = ".row\n  @apply flex\n  color: red;\n";
    assert_eq!(
        crate::extract_apply_tokens_located(sass),
        [("flex".into(), 2)]
    );

    let css = ".panel {\n  @apply grid\n  items-center;\n}";
    assert_eq!(
        crate::extract_apply_tokens_located(css),
        [("grid".into(), 2), ("items-center".into(), 2)]
    );
}

#[test]
fn indented_sass_apply_reads_its_first_argument_on_the_next_line() {
    let source = "@apply\n  flex";
    assert_eq!(
        crate::extract_apply_tokens_located(source),
        [("flex".into(), 1)]
    );
}

#[test]
fn indented_sass_apply_ignores_a_brace_in_a_silent_comment() {
    let sass = "// .old {\n.row\n  @apply flex\n  color: red;\n";
    assert_eq!(
        crate::extract_apply_tokens_located(sass),
        [("flex".into(), 3)]
    );
}

#[test]
fn css_apply_after_double_slashes_keeps_continuation_lines() {
    for opener in [
        "@import url(http://example.test/base.css); .panel {",
        "@import URL(http://example.test/base.css); .panel {",
        ".panel[data-kind='//'] {",
    ] {
        let source = format!("{opener}\n  @apply flex\n  items-center;\n}}");
        assert_eq!(
            crate::extract_apply_tokens_located(&source),
            [("flex".into(), 2), ("items-center".into(), 2)],
            "{opener}",
        );
    }
}

#[test]
fn extracts_css_import_quoted() {
    let info = parse_css(r#"@import "./reset.css";"#, "styles.css");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "./reset.css");
    assert_eq!(info.imports[0].imported_name(), ImportedName::SideEffect);
}

#[test]
fn css_import_spans_point_at_source_specifier() {
    let source = "\n\n@import \"./reset.css\";\n";
    let info = parse_css(source, "styles.css");
    let import = &info.imports[0];
    let (line, _col) = fallow_types::extract::byte_offset_to_line_col(
        &info.line_offsets,
        import.source_span.start,
    );
    assert_eq!(line, 3);
    assert_eq!(
        &source[import.source_span.start as usize..import.source_span.end as usize],
        "./reset.css"
    );
}

#[test]
fn extracts_css_import_url() {
    let info = parse_css(r#"@import url("./base.css");"#, "styles.css");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "./base.css");
}

#[test]
fn extracts_css_import_url_unquoted() {
    let info = parse_css("@import url(./base.css);", "styles.css");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "./base.css");
}

#[test]
fn extracts_multiple_css_imports() {
    let info = parse_css(
        r#"
@import "./reset.css";
@import "./variables.css";
@import url("./base.css");
"#,
        "styles.css",
    );
    assert_eq!(info.imports.len(), 3);
    assert_eq!(info.imports[0].source, "./reset.css");
    assert_eq!(info.imports[1].source, "./variables.css");
    assert_eq!(info.imports[2].source, "./base.css");
}

#[test]
fn extracts_css_import_tailwind_package() {
    let info = parse_css(r#"@import "tailwindcss";"#, "styles.css");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "tailwindcss");
}

#[test]
fn extracts_css_package_subpath_import_as_bare() {
    let info = parse_css(
        r#"@import "tailwindcss/theme.css" layer(theme);"#,
        "styles.css",
    );
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "tailwindcss/theme.css");
}

#[test]
fn scss_import_without_dot_slash_normalized() {
    let info = parse_css("@import 'app.scss';", "index.scss");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "./app.scss");
}

#[test]
fn scss_import_bare_extensionless_normalized_to_relative() {
    let info = parse_css(r#"@import "some-package";"#, "styles.scss");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "./some-package");
}

#[test]
fn scss_builtin_module_stays_bare() {
    let info = parse_css(r#"@use "sass:math";"#, "styles.scss");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "sass:math");
}

#[test]
fn css_apply_creates_tailwind_dependency() {
    let info = parse_css(
        r"
.btn {
    @apply px-4 py-2 bg-blue-500 text-white;
}
",
        "styles.css",
    );
    assert!(
        info.imports.iter().any(|i| i.source == "tailwindcss"),
        "should create synthetic tailwindcss import"
    );
}

#[test]
fn css_tailwind_directive_creates_dependency() {
    let info = parse_css(
        r"
@tailwind base;
@tailwind components;
@tailwind utilities;
",
        "styles.css",
    );
    assert!(
        info.imports.iter().any(|i| i.source == "tailwindcss"),
        "should create synthetic tailwindcss import"
    );
}

#[test]
fn css_plugin_directive_creates_plugin_dependency() {
    let info = parse_css(
        r#"
@import "tailwindcss";
@plugin "@tailwindcss/typography";
@plugin "daisyui" {
    themes: light --default;
}
"#,
        "styles.css",
    );

    let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
    assert!(sources.contains(&"tailwindcss"));
    assert!(sources.contains(&"@tailwindcss/typography"));
    assert!(sources.contains(&"daisyui"));

    let build_time_spans: Vec<u32> = info
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            fallow_types::extract::SemanticFact::ImportLoadKindOverride(override_fact)
                if override_fact.kind == fallow_types::extract::ImportLoadKind::BuildTime =>
            {
                Some(override_fact.span_start)
            }
            _ => None,
        })
        .collect();
    let build_time_sources: Vec<&str> = info
        .imports
        .iter()
        .filter(|import| build_time_spans.contains(&import.span.start))
        .map(|import| import.source.as_str())
        .collect();
    assert_eq!(
        build_time_sources,
        vec!["@tailwindcss/typography", "daisyui"],
        "@plugin imports must carry BuildTime load-kind overrides, while @import stays static"
    );
}

/// Only Less has variables in a path, and Sass and Less leave a root-relative
/// `.css` file for the CSS step of the bundler.
#[test]
fn the_syntax_of_a_stylesheet_decides_the_kind_of_an_import() {
    use fallow_types::extract::StyleImport::{Css, CssName, Less, Sass};
    for (file, rule, source, style) in [
        ("a.css", "@import './@{theme}.css'", "./@{theme}.css", Css),
        ("a.scss", "@import './@{theme}.css'", "./@{theme}.css", Css),
        ("a.css", "@import 'theme.css'", "./theme.css", CssName),
        ("a.scss", "@use 'theme'", "./theme", Sass),
        ("a.scss", "@use './theme'", "./theme", Sass),
        ("a.scss", "@import '/theme.css'", "/theme.css", Css),
        ("a.scss", "@use '/theme.css'", "/theme.css", Sass),
        ("a.less", "@import '/theme.css'", "/theme.css", Css),
        (
            "a.less",
            "@import (inline) '/theme.css'",
            "/theme.css",
            Less,
        ),
        (
            "a.less",
            "@import (css) 'kit/theme.css'",
            "kit/theme.css",
            Css,
        ),
        ("a.less", r#"@import "./o'ne.less""#, "./o'ne.less", Less),
    ] {
        let info = parse_css(&format!("{rule};"), file);
        let [import] = info.imports.as_slice() else {
            panic!("{rule}: {:?}", info.imports);
        };
        assert_eq!(
            (import.source.as_str(), import.style),
            (source, style),
            "{file} {rule}"
        );
        assert!(info.dynamic_import_patterns.is_empty(), "{file} {rule}");
    }
}

#[test]
fn tailwind_directives_import_a_script_or_a_stylesheet() {
    use fallow_types::extract::StyleImport::{Config, Plugin, Reference};
    for (file, directive, source, style) in [
        ("a.css", "@plugin './plugin.js'", "./plugin.js", Plugin),
        ("a.scss", "@plugin 'daisyui'", "daisyui", Plugin),
        ("a.css", "@config '../tw.js'", "../tw.js", Config),
        ("a.css", "@config 'tw.js'", "tw.js", Config),
        ("a.css", "@config 'pkg/tw.js'", "pkg/tw.js", Config),
        ("a.css", "@reference '#app.css'", "#app.css", Reference),
        // The escaped quote does not end the string.
        (
            "a.css",
            r#"a { content: "\" @plugin 'b'" } @plugin 'c'"#,
            "c",
            Plugin,
        ),
        // A string continues after an escaped line end.
        (
            "a.css",
            "a { content: \"\\\r\n @plugin 'b'\" } @plugin 'c'",
            "c",
            Plugin,
        ),
        ("a.css", "@reference './app.css'", "./app.css", Reference),
        ("a.css", "@reference 'app.css'", "app.css", Reference),
        (
            "a.css",
            r#"@reference "./o'ne.css""#,
            "./o'ne.css",
            Reference,
        ),
        // Tailwind reads this one, not Sass.
        (
            "a.scss",
            "@reference 'tailwindcss'",
            "tailwindcss",
            Reference,
        ),
    ] {
        let info = parse_css(&format!("{directive};"), file);
        let [import] = info.imports.as_slice() else {
            panic!("{directive}: {:?}", info.imports);
        };
        let imported = if style == Reference {
            ImportedName::SideEffect
        } else {
            ImportedName::Default
        };
        assert_eq!(import.source, source, "{directive}");
        assert_eq!(import.style, style, "{directive}");
        assert_eq!(import.imported_name(), imported, "{directive}");
        assert_eq!(info.semantic_facts.len(), 1, "{directive} is build-time");
    }
    for source in [
        "/* @config './a.js'; */ @configure 'b.js';",
        r#"a { content: "@config './a.js'; @import './b.css';"; }"#,
    ] {
        let info = parse_css(source, "a.css");
        assert!(info.imports.is_empty(), "{source}: {:?}", info.imports);
    }
}

#[test]
fn css_without_apply_no_tailwind_dependency() {
    let info = parse_css(
        r"
.btn {
    padding: 4px;
    color: blue;
}
",
        "styles.css",
    );
    assert!(
        !info.imports.iter().any(|i| i.source == "tailwindcss"),
        "should NOT create tailwindcss import without @apply"
    );
}

#[test]
fn extracts_scss_use() {
    let info = parse_css(r#"@use "./variables";"#, "styles.scss");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "./variables");
}

#[test]
fn extracts_scss_forward() {
    let info = parse_css(r#"@forward "./mixins";"#, "styles.scss");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "./mixins");
}

/// A `@use` or `@forward` of a blank string names no module. OSS-Fuzz test
/// case 5184338726289408 found an import with the inverted span 7..6 here.
#[test]
fn scss_use_of_a_blank_string_adds_no_import() {
    for source in [r#"@use " ";"#, r#"@forward "  ";"#, r#"@use "";"#] {
        let info = parse_css(source, "styles.scss");
        assert!(info.imports.is_empty(), "{source}: {:?}", info.imports);
    }
}

#[test]
fn trimmed_span_of_a_blank_match_is_not_inverted() {
    let re = regex::Regex::new(r#""([^"]*)""#).expect("valid regex");
    let source = r#"@use "   ";"#;
    let m = re
        .captures(source)
        .and_then(|cap| cap.get(1))
        .expect("the quoted body matches");
    let (text, span) = crate::css_imports::trimmed_match_with_span(m);
    assert_eq!(text, "");
    assert!(span.start <= span.end, "inverted span {span:?}");
    assert!(source.get(span.start as usize..span.end as usize).is_some());
}

#[test]
fn scss_use_not_extracted_from_css() {
    let info = parse_css(r#"@use "./variables";"#, "styles.css");
    assert_eq!(info.imports.len(), 0);
}

#[test]
fn scss_combined_imports_and_apply() {
    let info = parse_css(
        r#"
@use "./variables";
@use "./mixins";
@import "./reset.css";

.btn {
    @apply px-4 py-2;
}
"#,
        "app.scss",
    );
    assert_eq!(info.imports.len(), 4);
    assert!(info.imports.iter().any(|i| i.source == "./variables"));
    assert!(info.imports.iter().any(|i| i.source == "./mixins"));
    assert!(info.imports.iter().any(|i| i.source == "./reset.css"));
    assert!(info.imports.iter().any(|i| i.source == "tailwindcss"));
}

#[test]
fn css_commented_import_not_extracted() {
    let info = parse_css(
        r#"
/* @import "./old-reset.css"; */
.btn { color: red; }
"#,
        "styles.css",
    );
    assert!(info.imports.is_empty());
}

#[test]
fn scss_line_comment_not_extracted() {
    let info = parse_css(
        r#"
// @use "./old-variables";
// @apply px-4;
.btn { color: red; }
"#,
        "styles.scss",
    );
    assert!(info.imports.is_empty());
}

#[test]
fn css_url_import_skipped() {
    let info = parse_css(
        r#"
@import "https://fonts.googleapis.com/css?family=Roboto";
@import url("https://cdn.example.com/reset.css");
@import "./local.css";
"#,
        "styles.css",
    );
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "./local.css");
}

#[test]
fn css_data_uri_import_skipped() {
    let info = parse_css(
        r#"@import url("data:text/css;base64,Ym9keSB7fQ==");"#,
        "styles.css",
    );
    assert!(info.imports.is_empty());
}

#[test]
fn css_mixed_comments_and_real_directives() {
    let info = parse_css(
        r#"
/* @import "./commented-out.css"; */
@import "./real-import.css";
/* @apply hidden; */
.visible {
    @apply block text-lg;
}
"#,
        "styles.css",
    );
    assert_eq!(info.imports.len(), 2);
    assert!(info.imports.iter().any(|i| i.source == "./real-import.css"));
    assert!(info.imports.iter().any(|i| i.source == "tailwindcss"));
}

#[test]
fn css_module_extracts_class_names_as_exports() {
    let info = parse_css_module(".header { color: red; } .footer { color: blue; }");
    let export_names: Vec<&ExportName> = info.exports.iter().map(|e| &e.name).collect();
    assert!(export_names.contains(&&ExportName::Named("header".to_string())));
    assert!(export_names.contains(&&ExportName::Named("footer".to_string())));
    assert!(!export_names.contains(&&ExportName::Default));
}

#[test]
fn css_module_extracts_kebab_case_class_names() {
    let info = parse_css_module(".nav-bar { display: flex; } .main-content { padding: 10px; }");
    let named: Vec<String> = info
        .exports
        .iter()
        .filter_map(|e| match &e.name {
            ExportName::Named(n) => Some(n.clone()),
            ExportName::Default => None,
        })
        .collect();
    assert!(named.contains(&"nav-bar".to_string()));
    assert!(named.contains(&"main-content".to_string()));
}

#[test]
fn css_module_deduplicates_class_names() {
    let info = parse_css_module(".btn { color: red; } .btn { font-size: 14px; }");
    let named_count = info
        .exports
        .iter()
        .filter(|e| matches!(&e.name, ExportName::Named(n) if n == "btn"))
        .count();
    assert_eq!(
        named_count, 1,
        "Duplicate class names should be deduplicated"
    );
}

#[test]
fn non_module_css_has_no_exports() {
    let info = parse_css_non_module(".header { color: red; }");
    assert!(
        info.exports.is_empty(),
        "Non-module CSS should have no exports"
    );
}

#[test]
fn css_module_ignores_classes_in_comments() {
    let info = parse_css_module("/* .commented { color: red; } */ .active { color: green; }");
    let named: Vec<String> = info
        .exports
        .iter()
        .filter_map(|e| match &e.name {
            ExportName::Named(n) => Some(n.clone()),
            ExportName::Default => None,
        })
        .collect();
    assert!(
        !named.contains(&"commented".to_string()),
        "Classes in comments should be ignored"
    );
    assert!(named.contains(&"active".to_string()));
}

#[test]
fn scss_module_extracts_class_names() {
    let info = parse_source_to_module(
        FileId(0),
        Path::new("Component.module.scss"),
        ".wrapper { .inner { color: red; } }",
        0,
        false,
    );
    let named: Vec<String> = info
        .exports
        .iter()
        .filter_map(|e| match &e.name {
            ExportName::Named(n) => Some(n.clone()),
            ExportName::Default => None,
        })
        .collect();
    assert!(named.contains(&"wrapper".to_string()));
    assert!(named.contains(&"inner".to_string()));
}

#[test]
fn css_module_with_complex_selectors() {
    let info =
        parse_css_module(".btn:hover { color: red; } .btn.active { } .container > .child { }");
    let named: Vec<String> = info
        .exports
        .iter()
        .filter_map(|e| match &e.name {
            ExportName::Named(n) => Some(n.clone()),
            ExportName::Default => None,
        })
        .collect();
    assert!(named.contains(&"btn".to_string()));
    assert!(named.contains(&"active".to_string()));
    assert!(named.contains(&"container".to_string()));
    assert!(named.contains(&"child".to_string()));
}

#[test]
fn css_module_ignores_classes_in_strings_and_urls() {
    let info = parse_css_module(
        r#".real { content: ".fake"; background: url(./img/hero.png); } .also-real { color: red; }"#,
    );
    let named: Vec<String> = info
        .exports
        .iter()
        .filter_map(|e| match &e.name {
            ExportName::Named(n) => Some(n.clone()),
            ExportName::Default => None,
        })
        .collect();
    assert!(named.contains(&"real".to_string()));
    assert!(named.contains(&"also-real".to_string()));
    assert!(
        !named.contains(&"fake".to_string()),
        "Classes inside quoted strings should be ignored"
    );
    assert!(
        !named.contains(&"png".to_string()),
        "File extensions inside url() should be ignored"
    );
}

#[test]
fn issue_540_nested_cascade_layers_do_not_export_sub_names() {
    let info = parse_css_module(
        "@layer foo;
@layer foo.bar, foo.baz;

@layer foo.bar {
  .root { color: red; }
}

@layer foo.baz {
  .pressed { color: blue; }
}",
    );
    let named: Vec<String> = info
        .exports
        .iter()
        .filter_map(|e| match &e.name {
            ExportName::Named(n) => Some(n.clone()),
            ExportName::Default => None,
        })
        .collect();
    assert_eq!(named, vec!["root", "pressed"], "phantom exports leaked");
}

fn module_class_names(file: &str, source: &str) -> Vec<String> {
    parse_source_to_module(FileId(0), Path::new(file), source, 0, false)
        .exports
        .iter()
        .filter_map(|e| match &e.name {
            ExportName::Named(n) => Some(n.clone()),
            ExportName::Default => None,
        })
        .collect()
}

fn scss_module_class_names(source: &str) -> Vec<String> {
    module_class_names("Component.module.scss", source)
}

#[test]
fn scss_module_namespaced_calls_are_not_classes() {
    let named = scss_module_class_names(
        "@use './utils';\n@use 'sass:math';\n\n.foo {\n  height: math.div(100px, 10);\n  background: utils.bar();\n  width: map.get($sizes, small);\n\n  @include utils.baz();\n  @include utils.qux;\n  @include my-lib.reset { color: red; }\n}\n",
    );
    assert_eq!(named, vec!["foo".to_string()]);
}

#[test]
fn scss_module_compound_element_class_stays_a_class() {
    let named = scss_module_class_names(
        "button.primary { color: red; }\n.card { &.selected { color: blue; } }\ndiv.wide, a.link:hover { color: green; }\n",
    );
    for class in ["primary", "card", "selected", "wide", "link"] {
        assert!(named.contains(&class.to_string()), "missing {class}");
    }
}

#[test]
fn scss_module_view_transition_class_arguments_are_not_classes() {
    let named = scss_module_class_names(
        ".foo {\n  view-transition-name: demo;\n}\n\n::view-transition-new(.demo) {\n  animation-duration: 200ms;\n}\n::view-transition-group(*.card.big) { }\n::view-transition-old(root) { }\n.after::view-transition-image-pair(.pair) { }\n",
    );
    assert_eq!(named, vec!["foo".to_string(), "after".to_string()]);
}

#[test]
fn sass_module_include_shorthand_is_not_a_class() {
    let named = module_class_names(
        "Component.module.sass",
        "@use 'my-utils'\n.foo\n  +my-utils.mx\n  + my-utils.spaced\n  color: my-utils.fn()\n  &.active\n    color: red\n",
    );
    assert_eq!(named, vec!["foo".to_string(), "active".to_string()]);
}

#[test]
fn scss_module_adjacent_sibling_class_stays_a_class() {
    let named = module_class_names("Component.module.scss", "h1\n+p.intro { color: red; }\n");
    assert_eq!(named, vec!["intro".to_string()]);
}

#[test]
fn apply_tokens_basic() {
    let tokens = crate::extract_apply_tokens(".panel { @apply rounded-card font-bold; }");
    assert_eq!(tokens, vec!["rounded-card", "font-bold"]);
}

#[test]
fn apply_tokens_strips_important() {
    let tokens = crate::extract_apply_tokens(".x { @apply text-brand! font-bold !important; }");
    assert_eq!(tokens, vec!["text-brand", "font-bold"]);
}

#[test]
fn apply_tokens_ignored_in_comments() {
    let tokens = crate::extract_apply_tokens("/* @apply hidden-token; */ .x { color: red; }");
    assert!(tokens.is_empty(), "got {tokens:?}");
}
