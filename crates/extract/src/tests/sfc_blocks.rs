//! The `<script>` and `<style>` block scans of Vue and Svelte files must cost
//! linear time on input with many unclosed attribute quotes.

use std::time::{Duration, Instant};

use crate::sfc::{extract_sfc_scripts, extract_sfc_styles, extract_sfc_template_regions};

/// Number of repeated units in each input below.
const UNITS: usize = 8_000;

/// Time limit for the scans of one input. A scan that reads the rest of the
/// file again for each block takes many seconds on these inputs.
const BUDGET: Duration = Duration::from_secs(2);

/// Each unit opens a tag whose quoted attribute value closes only in the next
/// unit, so that tag never ends. The inner tag of each unit is a valid block.
/// The leading non-ASCII character makes the input non-ASCII.
fn unclosed_attribute_units(tag: &str) -> String {
    format!("é{}", format!("<{tag} '<{tag}>x</{tag}>'").repeat(UNITS))
}

#[test]
fn repeated_unclosed_script_attributes_remain_fast() {
    let source = unclosed_attribute_units("script");
    let start = Instant::now();
    let scripts = extract_sfc_scripts(&source);
    let regions = extract_sfc_template_regions(&source);
    let elapsed = start.elapsed();
    assert_eq!(scripts.len(), UNITS);
    assert!(scripts.iter().all(|script| script.body == "x"));
    assert_eq!(scripts[0].byte_offset, "é<script '<script>".len());
    assert_eq!(regions[0].body, "é<script '");
    assert!(
        elapsed < BUDGET,
        "the script block scan took {elapsed:?} on {} bytes",
        source.len()
    );
}

#[test]
fn repeated_unclosed_style_attributes_remain_fast() {
    let source = unclosed_attribute_units("style");
    let start = Instant::now();
    let styles = extract_sfc_styles(&source);
    let regions = extract_sfc_template_regions(&source);
    let elapsed = start.elapsed();
    assert_eq!(styles.len(), UNITS);
    assert!(styles.iter().all(|style| style.body == "x"));
    assert_eq!(styles[0].byte_offset, "é<style '<style>".len());
    assert_eq!(regions[0].body, "é<style '");
    assert!(
        elapsed < BUDGET,
        "the style block scan took {elapsed:?} on {} bytes",
        source.len()
    );
}

mod regex_parity {
    use std::sync::LazyLock;

    use proptest::prelude::*;

    use crate::sfc_blocks::{SfcBlock, script_blocks, style_blocks};

    /// The script block regex that the scan replaces. It is quadratic on
    /// some input, so it is safe only on the short input of these tests.
    static SCRIPT_BLOCK_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
        crate::static_regex(
            r#"(?is)<script\b(?P<attrs>(?:[^>"'{]|"[^"]*"|'[^']*'|\{(?:[^{}"'`]|"[^"]*"|'[^']*'|`[^`]*`|\{(?:[^{}"'`]|"[^"]*"|'[^']*'|`[^`]*`|\{[^{}]*\})*\})*\}|\{)*)>(?P<body>[\s\S]*?)</script>"#,
        )
    });

    /// The style block regex that the scan replaces.
    static STYLE_BLOCK_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
        crate::static_regex(
            r#"(?is)<style\b(?P<attrs>(?:[^>"']|"[^"]*"|'[^']*')*)>(?P<body>[\s\S]*?)</style>"#,
        )
    });

    /// Source fragments that change the result of a tag scan.
    const FRAGMENTS: &[&str] = &[
        "<script",
        "<SCRIPT",
        "<scripts",
        "<\u{17f}\x63ript",
        "</script>",
        "</SCRIPT>",
        "</script",
        "<style",
        "<STYLE",
        "<styled",
        "</style>",
        "</STYLE>",
        ">",
        "\"",
        "'",
        "`",
        "{",
        "}",
        "{}",
        "{{{",
        "}}}",
        "`>`",
        " ",
        "a",
        "\n",
        "é",
        "_",
        "<!--",
        "-->",
    ];

    fn regex_blocks(regex: &regex::Regex, source: &str) -> Vec<SfcBlock> {
        regex
            .captures_iter(source)
            .map(|caps| SfcBlock {
                span: caps.get(0).expect("whole match").range(),
                attrs: caps.name("attrs").expect("attrs group").range(),
                body: caps.name("body").expect("body group").range(),
            })
            .collect()
    }

    fn assert_parity(source: &str) {
        assert_eq!(
            script_blocks(source),
            regex_blocks(&SCRIPT_BLOCK_RE, source),
            "script blocks differ for {source:?}"
        );
        assert_eq!(
            style_blocks(source),
            regex_blocks(&STYLE_BLOCK_RE, source),
            "style blocks differ for {source:?}"
        );
    }

    #[test]
    fn the_scan_matches_the_regex_on_known_shapes() {
        for source in [
            "<script>const a = 1;</script>",
            "<script setup lang=\"ts\" generic=\"T extends Record<string, { a: number }>\">x</script>",
            "<script src=\"/x.js\" onload={() => { if (a > 1) {} }}></script>",
            "<script src=\"/y.js\" data-x={`>${'}'}`}></script>",
            "<script data-x={ lang=\"ts\">const a: number = 1;</script>",
            "<script a={b>c}>x</script>y</script>",
            "<script a={{{{b}}}}>x</script>",
            "<script a='>'>x</script><style b=\">\">y</style>",
            "<script '<script>x</script>'<script '<script>y</script>'",
            "<scriptX>no</script><script\u{0300}>no</script>",
            "<script>a</script>b</SCRIPT>",
        ] {
            assert_parity(source);
        }
    }

    proptest! {
        #[test]
        fn the_scan_matches_the_regex_on_generated_input(
            fragments in prop::collection::vec(prop::sample::select(FRAGMENTS), 0..48)
        ) {
            assert_parity(&fragments.concat());
        }
    }
}

#[test]
fn svelte_data_script_blocks_are_excluded_without_parse_degradation() {
    let source = concat!(
        "<script>export let foo;</script>\n",
        "<svelte:head>\n",
        "  <script type=\"application/ld+json\">{\"name\":\"x\"}</script>\n",
        "  <script type=\"application/json\">{\"a\":1}</script>\n",
        "  <script type=\"importmap\">{\"imports\":{}}</script>\n",
        "  <script type=\"speculationrules\">{\"prerender\":[]}</script>\n",
        "  <script type=\"text/plain\">not js {{</script>\n",
        "  <script type=\"text/html\"><div>hi</div></script>\n",
        "</svelte:head>\n",
        "<p>{foo}</p>\n",
    );

    let scripts = extract_sfc_scripts(source);
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].body, "export let foo;");
    assert_eq!(scripts[0].byte_offset, "<script>".len());

    let template_regions = extract_sfc_template_regions(source);
    assert!(
        template_regions
            .iter()
            .all(|region| !region.body.contains("application/ld+json")
                && !region.body.contains("\"name\"")),
        "data scripts must stay masked from template regions"
    );

    let module = crate::sfc::parse_sfc_to_module_with_mode(
        fallow_types::discover::FileId(0),
        std::path::Path::new("Plain.svelte"),
        source,
        0,
        false,
        crate::module_parse::ExtractionGates::STANDARD,
    );
    assert_eq!(
        module.parse_error_count, 0,
        "data script must not trigger parse errors"
    );
    assert!(
        !module
            .module_flags
            .contains(fallow_types::extract::ModuleFlags::PARSE_PANICKED),
        "data script must not trigger parse panic flag"
    );
}

#[test]
fn executable_script_type_variants_are_preserved() {
    let source = concat!(
        "<script module lang=\"ts\">export const a: number = 1;</script>\n",
        "<script type=\"module\">export const b = 2;</script>\n",
        "<script type=\"text/javascript; charset=utf-8\">const c = 3;</script>\n",
        "<script data-type=\"application/ld+json\">const d = 4;</script>\n",
        "<script type=\"application/ld+json\">{\"ignored\":true}</script>\n",
    );
    let scripts = extract_sfc_scripts(source);
    assert_eq!(scripts.len(), 4);
    assert!(
        scripts[0]
            .flags
            .contains(crate::sfc::SfcScriptFlags::IS_CONTEXT_MODULE)
    );
    assert!(
        scripts[0]
            .flags
            .contains(crate::sfc::SfcScriptFlags::IS_TYPESCRIPT)
    );
    assert_eq!(scripts[1].body, "export const b = 2;");
    assert_eq!(scripts[2].body, "const c = 3;");
    assert_eq!(scripts[3].body, "const d = 4;");
}

/// The Vue and Svelte compilers compile a component script for each `type`. If
/// extraction skips an unknown `type`, the files and exports that the
/// component imports are reported as unused.
#[test]
fn component_scripts_with_a_non_standard_type_are_code() {
    for script_type in [
        "text/ecmascript-6",
        "ecmascript-6",
        "text/babel",
        "text/jsx",
        "text/typescript",
        "custom/json",
    ] {
        let source = format!("<script type=\"{script_type}\">import {{ a }} from './a';</script>");
        let scripts = extract_sfc_scripts(&source);
        assert_eq!(scripts.len(), 1, "{script_type} holds code");
        assert_eq!(scripts[0].body, "import { a } from './a';");
    }
}

/// Each form that Svelte accepts for a data type. A data block that extraction
/// reads as code gives a parse error.
#[test]
fn component_data_script_types_match_in_each_written_form() {
    for data_type in [
        "application/ld+json",
        "Application/JSON; charset=utf-8",
        "importmap",
        "text/x-template",
    ] {
        let mut values = vec![
            format!("\"{data_type}\""),
            format!("'{data_type}'"),
            format!("\\\"{data_type}\\\""),
        ];
        if !data_type.contains(' ') {
            values.push(data_type.to_string());
        }
        for inner in ['"', '\'', '`'] {
            for space in ["", " ", "\n"] {
                let expression = format!("{{{space}{inner}{data_type}{inner}{space}}}");
                for outer in ["", "\"", "'"] {
                    if !outer.contains(inner) {
                        values.push(format!("{outer}{expression}{outer}"));
                    }
                }
            }
        }
        for value in values {
            let source = format!("<script type={value}>{{\"a\":1}}</script>");
            assert!(extract_sfc_scripts(&source).is_empty(), "{source} is data");
        }
    }
}

#[test]
fn a_script_string_in_an_html_tag_is_not_a_block() {
    let real = "<script lang=\"ts\">import { data } from './data';</script>";
    let tags = [
        "{@html `<script type=\"application/ld+json\">${JSON.stringify(data)}</script>`}",
        "{@html '<script type=\"application/ld+json\">' + JSON.stringify(data) + '</script>'}",
        r"{@html `<script type='application/ld+json'>${JSON.stringify(data)}<\/script>`}",
        r"{@html `<script type='application/ld+json'>${JSON.stringify({title: `What's new`, data})}<\/script>`}",
    ];

    for tag in tags {
        for source in [
            format!("<svelte:head>{tag}</svelte:head>\n{real}"),
            format!("{real}\n<svelte:head>{tag}</svelte:head>"),
        ] {
            let scripts = extract_sfc_scripts(&source);
            assert_eq!(scripts.len(), 1, "only the real script for {source:?}");
            assert_eq!(scripts[0].body, "import { data } from './data';");
            assert_eq!(
                scripts[0].byte_offset,
                source.find("import { data }").expect("body offset")
            );
            let template_text: String = extract_sfc_template_regions(&source)
                .into_iter()
                .map(|region| region.body)
                .collect();
            assert!(
                template_text.contains("JSON.stringify("),
                "template regions must keep the html tag expression for {source:?}"
            );
        }
    }
}

#[test]
fn a_style_string_in_an_html_tag_is_not_a_block() {
    let real = "<style>.card { color: red; }</style>";
    let tags = [
        "{@html `<style>.injected { color: ${tone}; }</style>`}",
        "{@html '<style>.injected { color: ' + tone + '; }</style>'}",
        r"{@html `<style>.injected { color: ${tone}; }<\/style>`}",
    ];

    for tag in tags {
        for source in [format!("{tag}\n{real}"), format!("{real}\n{tag}")] {
            let styles = extract_sfc_styles(&source);
            assert_eq!(styles.len(), 1, "only the real style for {source:?}");
            assert_eq!(styles[0].body, ".card { color: red; }");
        }
    }
}

#[test]
fn a_quote_in_a_regex_does_not_hide_the_real_script() {
    let unclosed = concat!(
        "{@html text.replace(/'/g, '')}\n",
        "<script>const a = 1;</script>\n",
    );
    let scripts = extract_sfc_scripts(unclosed);
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].body, "const a = 1;");

    // A quote in a regex leaves the curly scan inside a single-quoted string
    // until an apostrophe inside the real script exits it and a brace closes
    // the scan past `<script>`. The expression parse check rejects that span.
    let closed_inside_script = concat!(
        "{@html text.replace(/'/g, '')}\n",
        "<script>\n",
        "  const obj = {\n",
        "    // don't\n",
        "    a: 1\n",
        "  };\n",
        "</script>\n",
    );
    let scripts = extract_sfc_scripts(closed_inside_script);
    assert_eq!(scripts.len(), 1);
    assert!(scripts[0].body.contains("const obj"));

    // A regex literal with a quote must close cleanly so a later `{@html}` tag
    // still hides its `<script>` string from the real component script.
    let followed_by_script_string = concat!(
        "{@html text.replace(/'/g, \"\")}\n",
        r#"{@html "<script>fake<\/script>"}"#,
        "\n",
        "<script>const text = \"é\";</script>\n",
    );
    let scripts = extract_sfc_scripts(followed_by_script_string);
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].body, "const text = \"é\";");

    // Character classes, division, and postfix updates must not confuse the scan.
    let regex_and_division = concat!(
        "{@html text.replace(/[/'\"]/g, \"\") + (a / b / c) + (i++ / 2)}\n",
        r#"{@html "<script>fake<\/script>"}"#,
        "\n",
        "<script>const ok = 1;</script>\n",
    );
    let scripts = extract_sfc_scripts(regex_and_division);
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].body, "const ok = 1;");
}

#[test]
fn an_html_tag_in_script_text_changes_nothing() {
    let source = concat!(
        "<script>const sample = \"{@html '\";</script>\n",
        "{@html `<script>${x}</script>`}\n",
        "<script>const second = 2;</script>\n",
    );
    let scripts = extract_sfc_scripts(source);
    assert_eq!(scripts.len(), 2);
    assert_eq!(scripts[0].body, "const sample = \"{@html '\";");
    assert_eq!(scripts[1].body, "const second = 2;");
}

#[test]
fn an_html_tag_in_a_comment_does_not_hide_the_real_script() {
    let source = concat!(
        "<!-- {@html ' -->\n",
        "{@html `<script>${x}</script>`}\n",
        "<script>const real = 1;</script>\n",
    );
    let scripts = extract_sfc_scripts(source);
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].body, "const real = 1;");
}

#[test]
fn an_html_tag_in_the_other_block_changes_nothing() {
    let in_style = concat!(
        "<style>/* {@html ' */ .a { color: red; }</style>\n",
        "{@html `<script>${x}</script>`}\n",
        "<script>const real = 1;</script>\n",
    );
    let scripts = extract_sfc_scripts(in_style);
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].body, "const real = 1;");

    let in_script = concat!(
        "<script>const sample = \"{@html '\";</script>\n",
        "{@html `<style>.fake {}</style>`}\n",
        "<style>.real { color: blue; }</style>\n",
    );
    let styles = extract_sfc_styles(in_script);
    assert_eq!(styles.len(), 1);
    assert_eq!(styles[0].body, ".real { color: blue; }");
}

#[test]
fn repeated_unclosed_html_tags_remain_fast() {
    let source = format!(
        "{}<script>const ok = 1;</script>",
        "{@html \"".repeat(UNITS)
    );
    let start = Instant::now();
    let scripts = extract_sfc_scripts(&source);
    let elapsed = start.elapsed();
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].body, "const ok = 1;");
    assert!(
        elapsed < BUDGET,
        "unclosed html tag scan took {elapsed:?} on {} bytes",
        source.len()
    );

    let mixed_comments = format!(
        "{}<script>const ok = 1;</script>",
        "<!-- x -->{@html x}".repeat(UNITS)
    );
    let start = Instant::now();
    let scripts = extract_sfc_scripts(&mixed_comments);
    let elapsed = start.elapsed();
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].body, "const ok = 1;");
    assert!(
        elapsed < BUDGET,
        "mixed comment and html tag scan took {elapsed:?} on {} bytes",
        mixed_comments.len()
    );
}
