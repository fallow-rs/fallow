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
