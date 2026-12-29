//! A deep CSS run scans the whole project but reports only the changed
//! files. These tests check that an unchanged file cannot hide a finding of a
//! changed file.

use super::*;
use fallow_config::{FallowConfig, OutputFormat};
use fallow_types::discover::{DiscoveredFile, FileId};
use std::fmt::Write as _;
use std::path::Path;

fn config_at(root: &Path) -> ResolvedConfig {
    FallowConfig::default().resolve(root.to_path_buf(), OutputFormat::Human, 1, true, true, None)
}

fn write_file(root: &Path, id: u32, relative: &str, body: &str) -> DiscoveredFile {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, body).unwrap();
    DiscoveredFile {
        id: FileId(id),
        size_bytes: u64::try_from(body.len()).unwrap(),
        path,
    }
}

fn tailwind_project(root: &Path) {
    std::fs::write(
        root.join("package.json"),
        r#"{"dependencies":{"tailwindcss":"4.0.0"}}"#,
    )
    .unwrap();
}

/// The CSS report of a deep run with `changed` as the only reported file.
fn deep_report(
    root: &Path,
    files: &[DiscoveredFile],
    changed: &DiscoveredFile,
) -> fallow_output::CssAnalyticsReport {
    let config = config_at(root);
    let modules: Vec<fallow_types::extract::ModuleInfo> = files
        .iter()
        .map(|file| {
            let source = std::fs::read_to_string(&file.path).unwrap();
            fallow_extract::parse_source_to_module(file.id, &file.path, &source, 0, false)
        })
        .collect();
    let mut output_changed = rustc_hash::FxHashSet::default();
    output_changed.insert(changed.path.clone());
    compute_css_analytics_report(
        files,
        &modules,
        HealthScanCtx {
            config: &config,
            ignore_set: &globset::GlobSet::empty(),
            changed_files: None,
            output_changed_files: Some(&output_changed),
            ws_roots: None,
        },
    )
    .unwrap()
    .report
}

#[test]
fn an_arbitrary_value_in_a_changed_file_is_reported_when_an_unchanged_file_has_it_first() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    tailwind_project(root);
    let markup = "export const A = () => <div className=\"p-[13px]\" />;\n";
    let first = write_file(root, 0, "src/a.tsx", markup);
    let changed = write_file(root, 1, "src/b.tsx", markup);

    let report = deep_report(root, &[first, changed.clone()], &changed);
    let values: Vec<(&str, &str, u32)> = report
        .tailwind_arbitrary_values
        .iter()
        .map(|value| (value.value.as_str(), value.path.as_str(), value.count))
        .collect();
    assert_eq!(values, vec![("p-[13px]", "src/b.tsx", 2)]);
}

#[test]
fn raw_style_values_of_unchanged_files_do_not_use_up_the_report_limit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut unchanged_css = String::new();
    for index in 0..=MAX_REPORTED_RAW_STYLE_VALUES {
        writeln!(unchanged_css, ".a{index} {{ color: #10{index:04x}; }}").unwrap();
    }
    let unchanged = write_file(root, 0, "src/a.css", &unchanged_css);
    let changed = write_file(root, 1, "src/b.css", ".b { color: #abcdef; }\n");

    let report = deep_report(root, &[unchanged, changed.clone()], &changed);
    let values: Vec<(&str, &str)> = report
        .raw_style_values
        .iter()
        .map(|raw| (raw.value.as_str(), raw.path.as_str()))
        .collect();
    assert_eq!(values, vec![("#abcdef", "src/b.css")]);
    assert_eq!(report.summary.raw_style_values, 1);
}

#[test]
fn a_plugin_directive_in_a_comment_or_string_is_not_a_plugin() {
    for source in [
        "/* @plugin \"@tailwindcss/typography\"; */\n@theme {\n  --color-brand: #f00;\n}",
        ".a { content: \"@plugin\"; }\n@theme {\n  --color-brand: #f00;\n}",
        ".a { color: red; } /* @plugin \"x\"; */",
        "@plugins \"x\";",
    ] {
        let mut tokens = CssTokenSets::default();
        tokens.record_stylesheet_tokens(
            fallow_extract::css::scan_stylesheet_tokens(source),
            "src/theme.css",
        );
        assert!(!tokens.has_opaque_theme_reader, "{source}");
    }
    for source in [
        "@plugin \"@tailwindcss/typography\";\n@theme {\n  --color-brand: #f00;\n}",
        "@plugin './local.js';",
    ] {
        let mut tokens = CssTokenSets::default();
        tokens.record_stylesheet_tokens(
            fallow_extract::css::scan_stylesheet_tokens(source),
            "src/theme.css",
        );
        assert!(tokens.has_opaque_theme_reader, "{source}");
    }
}

/// The unused `@theme` tokens of a project whose stylesheet loads `config`. The
/// configuration file is not in the scanned files.
fn unused_tokens_with_config(file: &str, config: &str, at_rule: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    tailwind_project(root);
    std::fs::write(root.join(file), config).unwrap();
    let css = format!("{at_rule}\n@theme {{\n  --color-brand: #f00;\n}}\n");
    let sheet = write_file(root, 0, "src/a.css", &css);
    deep_report(root, std::slice::from_ref(&sheet), &sheet)
        .unused_theme_tokens
        .into_iter()
        .map(|unused| unused.token)
        .collect()
}

#[test]
fn panda_postcss_requires_one_complete_layer_statement() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"@pandacss/dev":"2.8.0","postcss":"8.5.35"}}"#,
    )
    .unwrap();
    let app = write_file(root, 0, "index.ts", "import './app.css';");
    let config = write_file(
        root,
        1,
        "panda.config.ts",
        "export default { preflight: true, include: ['./index.ts'] };",
    );
    let postcss = write_file(
        root,
        2,
        "postcss.config.cjs",
        "module.exports = { plugins: { '@pandacss/dev/postcss': {} } };",
    );
    let unused = |css: &str| {
        let sheet = write_file(root, 3, "app.css", css);
        let files = [app.clone(), config.clone(), postcss.clone(), sheet.clone()];
        deep_report(root, &files, &sheet)
            .unused_at_rules
            .into_iter()
            .map(|rule| rule.name)
            .collect::<Vec<_>>()
    };
    let css =
        "@layer reset, base, tokens, recipes, utilities;\n@layer base { body { margin: 0; } }";
    assert_eq!(unused(css), Vec::<String>::new());
    assert_eq!(
        unused("@layer reset, base, legacy, tokens, recipes.slots, utilities;"),
        ["legacy"]
    );
    assert_eq!(
        unused(
            "/* @layer reset, base, tokens, recipes, utilities; */\n\
                @layer reset, base; @layer tokens, recipes, utilities;"
        ),
        ["base", "recipes", "reset", "tokens", "utilities"]
    );
    std::fs::write(
        &config.path,
        "export default defineConfig({ layers: { utilities: 'atomic' } });",
    )
    .unwrap();
    assert_eq!(
        unused("@layer reset, base, tokens, recipes, atomic, utilities;"),
        ["utilities"]
    );
    std::fs::write(&postcss.path, "module.exports = { plugins: {} };").unwrap();
    assert_eq!(
        unused("@layer reset, base, tokens, recipes, atomic;"),
        ["atomic", "base", "recipes", "reset", "tokens"]
    );
}

#[test]
fn panda_postcss_uses_the_nearest_plugin_config_across_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sheet = write_file(
        root,
        0,
        "apps/web/src/app.css",
        "@layer reset, base, tokens, recipes, atomic, utilities;",
    );
    write_file(root, 1, "apps/web/package.json", r#"{"name":"web"}"#);
    write_file(root, 2, "panda.config.ts", "export default {};");
    write_file(
        root,
        3,
        "shared/panda.config.ts",
        "export default { layers: { utilities: 'atomic' } };",
    );
    write_file(
        root,
        4,
        "postcss.config.mjs",
        "import panda from '@pandacss/dev/postcss'; export default { plugins: [panda({ configPath: './shared/panda.config.ts' })] };",
    );
    let unused = || {
        deep_report(root, std::slice::from_ref(&sheet), &sheet)
            .unused_at_rules
            .into_iter()
            .map(|rule| rule.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(unused(), ["utilities"]);
    write_file(
        root,
        5,
        "apps/web/postcss.config.cjs",
        "module.exports = { plugins: { '@pandacss/dev/postcss': false } };",
    );
    assert_eq!(
        unused(),
        ["atomic", "base", "recipes", "reset", "tokens", "utilities"]
    );
}

#[test]
fn a_literal_tailwind_config_keeps_the_unused_theme_token() {
    for (file, config) in [
        (
            "admin.config.cjs",
            "module.exports = { content: ['./src/**/*.html'], plugins: [] };",
        ),
        (
            "admin.config.ts",
            "import type { Config } from 'tailwindcss';\nimport defaultTheme from 'tailwindcss/defaultTheme';\nconst config = { darkMode: 'class', theme: { extend: { fontFamily: { sans: ['Inter', ...defaultTheme.fontFamily.sans] } } } } satisfies Config;\nexport default config;",
        ),
        (
            "admin.config.ts",
            "export default { theme: { extend: { colors: { accent: 'var(--color-accent)' } } } } as Config;",
        ),
        (
            "admin.config.js",
            "const { fontFamily } = require('tailwindcss/defaultTheme');\nconst colors = require('tailwindcss/colors');\nmodule.exports = { theme: { fontFamily, colors: { ...colors, gray: colors.zinc } } };",
        ),
    ] {
        let at_rule = format!("@config \"../{file}\";");
        assert_eq!(
            unused_tokens_with_config(file, config, &at_rule),
            ["--color-brand"],
            "{config}"
        );
    }
    // An `@config` in a comment or a string loads nothing.
    let plugin = "export default { plugins: [plugin] };";
    for at_rule in [
        "/* @config \"../admin.config.js\"; */",
        ".a { content: '@config \"../admin.config.js\"'; }",
    ] {
        assert_eq!(
            unused_tokens_with_config("admin.config.js", plugin, at_rule),
            ["--color-brand"],
            "{at_rule}"
        );
    }
}

#[test]
fn a_tailwind_config_that_can_read_the_theme_token_removes_the_finding() {
    for config in [
        // The file can read any token.
        "import plugin from 'my-plugin'; export default { plugins: [plugin] };",
        "const list = [require('my-plugin')]; module.exports = { plugins: list };",
        "module.exports = { presets: [require('my-preset')] };",
        "module.exports = require('./base.cjs');",
        "import base from './base'; export default { ...base };",
        "export default { theme: { borderColor: ({ theme }) => theme('colors.brand') } };",
        "const config = {}; config.plugins = [plugin]; module.exports = config;",
        "const name = 'color-brand'; export default { theme: { colors: { primary: `var(--${name})` } } };",
        "module.exports = {",
        // The default theme has functions that read the theme.
        "const dt = require('tailwindcss/defaultTheme'); module.exports = { theme: { palette: dt.backgroundColor } };",
        "import dt from 'tailwindcss/defaultTheme'; export default { theme: { ...dt } };",
        // Another value changes the exported object.
        "const config = {}; const all = Object.assign(config, { plugins: [plugin] }); module.exports = config;",
        "const config = {}; module.exports = { content: [(config.a = 1)], theme: config };",
        // The literal theme names the token.
        "export default { theme: { extend: { colors: { primary: 'var(--color-brand)' } } } };",
        "export default { theme: { extend: { colors: { primary: 'var(--tw-color-brand)' } } } };",
        "export default { theme: { extend: { colors: { primary: 'theme(colors.brand)' } } } };",
        "const brand = 'var(--color-brand)'; export default { theme: { colors: { primary: `rgb(${brand})` } } } satisfies Config;",
    ] {
        let unused =
            unused_tokens_with_config("admin.config.ts", config, "@config '../admin.config.ts';");
        assert!(unused.is_empty(), "{config}: {unused:?}");
    }
    // Fallow does not read these files.
    for at_rule in [
        "@config '../missing.js';",
        "@config '@acme/tailwind';",
        "@config '../../outside.js';",
        "@config '../admin.config.js/';",
        "@config '..';",
    ] {
        let unused = unused_tokens_with_config("admin.config.js", "export default {};", at_rule);
        assert!(unused.is_empty(), "{at_rule}: {unused:?}");
    }
}

/// Tailwind 4 does not find `tailwind.config.js` by its name. The Nuxt module
/// for Tailwind does.
#[test]
fn a_root_tailwind_config_reads_tokens_only_when_a_tool_loads_it() {
    for (dependencies, expected) in [
        (r#""tailwindcss":"4.0.0""#, vec!["--color-brand"]),
        (
            r#""tailwindcss":"4.0.0"},"optionalDependencies":{"@nuxtjs/tailwindcss":"7.0.0""#,
            vec![],
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_file(
            root,
            1,
            "package.json",
            &format!(r#"{{"dependencies":{{{dependencies}}}}}"#),
        );
        write_file(
            root,
            2,
            "tailwind.config.js",
            "module.exports = { plugins: [require('my-plugin')] };",
        );
        let css = "@theme {\n  --color-brand: #f00;\n}\n";
        let sheet = write_file(root, 0, "src/a.css", css);
        let unused: Vec<String> = deep_report(root, std::slice::from_ref(&sheet), &sheet)
            .unused_theme_tokens
            .into_iter()
            .map(|unused| unused.token)
            .collect();
        assert_eq!(unused, expected, "{dependencies}");
    }
}

/// Each stylesheet loads a configuration file with a plugin.
#[test]
fn a_config_at_rule_is_found_in_each_stylesheet_language() {
    for (name, start, end) in [
        ("src/a.css", "@config /* note */ '../admin.config.js';", ""),
        (
            "src/a.css",
            ".a { content: \"a\\\"b\"; } @config \"../admin.config.js\";",
            "",
        ),
        (
            "src/a.css",
            ".a { content: '/*'; } @config '../admin.config.js'; /* x */",
            "",
        ),
        (
            "src/a.css",
            ".a { background: url(//cdn/a.png); } @config '../admin.config.js';",
            "",
        ),
        ("src/a.scss", "// don't\n@config '../admin.config.js';", ""),
        (
            "src/a.vue",
            "<template><p /></template>\n<style lang=\"scss\">\n@config '../admin.config.js';",
            "</style>",
        ),
        (
            "src/a.vue",
            "<template><p /></template>\n<style>\n@config '../admin.config.js';",
            "</style>",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        tailwind_project(root);
        std::fs::write(
            root.join("admin.config.js"),
            "module.exports = { plugins: [require('my-plugin')] };",
        )
        .unwrap();
        let loader = write_file(root, 0, name, &format!("{start}\n{end}\n"));
        let theme = write_file(
            root,
            1,
            "src/theme.css",
            "@theme {\n  --color-brand: #f00;\n}\n",
        );
        let report = deep_report(root, &[loader, theme.clone()], &theme);
        assert!(report.unused_theme_tokens.is_empty(), "{name}: {start}");
    }
}

#[test]
fn raw_values_of_unchanged_files_still_name_the_nearest_token() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let unchanged = write_file(
        root,
        0,
        "src/a.css",
        ".a { color: #ff0000; }\n.b { color: #ff0000; }\n",
    );
    let changed = write_file(root, 1, "src/c.css", ".c { color: #ff0001; }\n");

    let report = deep_report(root, &[unchanged, changed.clone()], &changed);
    let nearest: Vec<(&str, Option<&str>)> = report
        .raw_style_values
        .iter()
        .map(|raw| {
            (
                raw.value.as_str(),
                raw.nearest_token.as_ref().map(|token| token.name.as_str()),
            )
        })
        .collect();
    let whole = {
        let config = config_at(root);
        let files = [
            write_file(
                root,
                0,
                "src/a.css",
                ".a { color: #ff0000; }\n.b { color: #ff0000; }\n",
            ),
            changed,
        ];
        compute_css_analytics_report(
            &files,
            &[],
            HealthScanCtx {
                config: &config,
                ignore_set: &globset::GlobSet::empty(),
                changed_files: None,
                output_changed_files: None,
                ws_roots: None,
            },
        )
        .unwrap()
        .report
    };
    let whole_nearest = whole
        .raw_style_values
        .iter()
        .find(|raw| raw.value == "#ff0001")
        .and_then(|raw| raw.nearest_token.as_ref())
        .map(|token| token.name.clone());
    assert!(
        whole_nearest.is_some(),
        "the whole-project run names a token"
    );
    assert_eq!(nearest, vec![("#ff0001", whole_nearest.as_deref())]);
}

#[test]
fn the_first_use_in_a_changed_file_stays_the_location() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    tailwind_project(root);
    let markup = "export const A = () => <div className=\"p-[13px]\" />;\n";
    let unchanged = write_file(root, 0, "src/a.tsx", markup);
    let first = write_file(root, 1, "src/b.tsx", markup);
    let second = write_file(root, 2, "src/c.tsx", markup);
    let config = config_at(root);
    let mut output_changed = rustc_hash::FxHashSet::default();
    output_changed.insert(first.path.clone());
    output_changed.insert(second.path.clone());
    let report = compute_css_analytics_report(
        &[unchanged, first, second],
        &[],
        HealthScanCtx {
            config: &config,
            ignore_set: &globset::GlobSet::empty(),
            changed_files: None,
            output_changed_files: Some(&output_changed),
            ws_roots: None,
        },
    )
    .unwrap()
    .report;
    let paths: Vec<&str> = report
        .tailwind_arbitrary_values
        .iter()
        .map(|value| value.path.as_str())
        .collect();
    assert_eq!(paths, vec!["src/b.tsx"]);
}

#[test]
fn custom_properties_group_theme_lines_after_project_wide_reads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let other = write_file(
        root,
        0,
        "src/a.css",
        "@property --used { syntax: \"*\"; inherits: false; } \
         @property --supported { syntax: \"*\"; inherits: false; } \
         @supports (color: var(--supported)) { .s { color: red; } } \
         :root { --accent: red; --other: 1; color: var(--primary, var(--used)); }",
    );
    let changed = write_file(
        root,
        1,
        "src/b.css",
        ":root {\n --used: red;\n --accent: blue;\n --blank: ;\n --supported: green;\n}\n.dark { --accent: yellow; }",
    );
    let report = deep_report(root, &[other, changed.clone()], &changed);
    // Nested var() fallbacks credit @property registrations; advisory-only
    // @supports reads suppress inventory rows without changing registration metrics.
    assert_eq!(report.summary.unused_property_registrations, 1);
    let properties = report.unreferenced_custom_properties;
    assert_eq!(
        properties
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["--accent", "--blank"]
    );
    let sites: Vec<_> = properties[0]
        .declarations
        .iter()
        .map(|d| (d.path.as_str(), d.line))
        .collect();
    assert_eq!(sites, [("src/b.css", 3), ("src/b.css", 7)]);
    assert_eq!(properties[1].declarations[0].line, 4);
}

#[test]
fn preprocessor_reads_and_lines_come_from_the_sass_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mixins = write_file(
        root,
        0,
        "src/_mixins.scss",
        "@mixin box { width: var(--mixin-read); }\n\
         @function fn() { @return var(--fn-read); }\n\
         $gap: var(--variable-read);\n\
         $map: (k: var(--map-read));\n\
         %holder { padding: var(--placeholder-read); }\n\
         @if true { .ok { margin: var(--if-read); } }\n\
         @mixin unquoted-url { background: url(//example.com/var(--url-var)); }\n\
         // var(--spare)\n\
         /* var(--block-commented) */\n",
    );
    let changed = write_file(
        root,
        1,
        "src/a.scss",
        ".a,\n\
         .b {\n\
           --mixin-read: 1px;\n\
           --fn-read: 1px;\n\
           --variable-read: 2px;\n\
           --map-read: 2px;\n\
           --placeholder-read: 2px;\n\
           --if-read: 2px;\n\
           &:hover { color: red; }\n\
         \n\
           --calc-read: 3px;\n\
           --after-escaped-quote: 4px;\n\
           --after-url-paren: 5px;\n\
           --quoted-var: 6px;\n\
           --url-var: 7px;\n\
           --block-commented: 8px;\n\
           --spare:\n\
             9px;\n\
           width: calc(#{$x} + var(--calc-read));\n\
           content: \"a\\\"b\";\n\
           height: var(--after-escaped-quote);\n\
           background: url(\"https://example.com/a)b\");\n\
           min-height: var(--after-url-paren);\n\
           content: \"var(--quoted-var)\";\n\
           background: url(\"https://example.com/var(--url-var)\");\n\
           --no-semi: 10px\n\
         }\n",
    );
    let report = deep_report(root, &[mixins, changed.clone()], &changed);
    let rows: Vec<_> = report
        .unreferenced_custom_properties
        .iter()
        .map(|p| (p.name.as_str(), p.declarations[0].line))
        .collect();
    assert_eq!(
        rows,
        [
            ("--block-commented", 16),
            ("--no-semi", 26),
            ("--quoted-var", 14),
            ("--spare", 17),
            ("--url-var", 15),
        ]
    );
}

#[test]
fn preprocessor_less_reads_escaped_names_and_nested_lines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let less_vars = write_file(
        root,
        0,
        "src/vars.less",
        "@gap: var(--less-var-read);\n\
         .mix(@v: var(--less-param-read)) {\n\
           color: @v;\n\
           border-color: var(--foo\\:bar);\n\
         }\n",
    );
    let changed = write_file(
        root,
        1,
        "src/a.less",
        ".card {\n\
           --less-var-read: 1px;\n\
           --less-param-read: 2px;\n\
           --less-escaped-read: 3px;\n\
           --foo\\:bar: 4px;\n\
           &[data-x~=\"var(--attr-quoted)\"] { color: red; }\n\
           --attr-quoted: 5px;\n\
           --unreferenced-escaped\\:prop: 6px;\n\
           height: ~\"calc(100% - var(--less-escaped-read))\";\n\
         }\n",
    );
    let report = deep_report(root, &[less_vars, changed.clone()], &changed);
    let rows: Vec<_> = report
        .unreferenced_custom_properties
        .iter()
        .map(|p| (p.name.as_str(), p.declarations[0].line))
        .collect();
    assert_eq!(
        rows,
        [
            ("--attr-quoted", 7),
            // Decoded escape falls back to the enclosing rule line.
            ("--unreferenced-escaped:prop", 1),
        ]
    );
}

#[test]
fn preprocessor_block_comments_and_interpolated_var_prefixes_stay_accurate() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let loops = write_file(
        root,
        0,
        "src/_loops.scss",
        "@each $c in (red, blue) { .t-#{$c} { color: var(--color-#{$c}); } }\n",
    );
    let less_loops = write_file(
        root,
        1,
        "src/loops.less",
        ".sized { width: ~\"var(--size-@{s})\"; }\n",
    );
    let changed = write_file(
        root,
        2,
        "src/theme.scss",
        ":root {\n\
           /* --old: red; */\n\
           --fg: red;\n\
           --color-red: red;\n\
           --size-sm: 4px;\n\
           --spare: 8px;\n\
           /* width: 1px; --ghost: 2px */\n\
         }\n\
         .btn { color: var(--fg); }\n",
    );
    let report = deep_report(root, &[loops, less_loops, changed.clone()], &changed);
    assert_eq!(report.summary.custom_properties_undefined, 0);
    assert_eq!(report.summary.empty_rules, 0);
    let rows: Vec<_> = report
        .unreferenced_custom_properties
        .iter()
        .map(|p| (p.name.as_str(), p.declarations[0].line))
        .collect();
    assert_eq!(rows, [("--spare", 6)]);
}

#[test]
fn partial_scans_keep_the_local_count_but_do_not_suggest_removal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = config_at(root);
    let sheet = write_file(root, 0, "tokens/vars.css", ":root { --ink: blue; }");
    let consumer = write_file(root, 1, "app/a.css", "a { color: var(--ink); }");
    let changed = std::iter::once(sheet.path.clone()).collect();
    let scope = crate::workspace_scope::WorkspaceScope::with_root(None, Some(&root.join("tokens")));
    let files = [sheet, consumer];
    for (changed_files, ws_roots) in [(Some(&changed), None), (None, scope.as_ref())] {
        let report = compute_css_analytics_report(
            &files,
            &[],
            HealthScanCtx {
                config: &config,
                ignore_set: &globset::GlobSet::empty(),
                changed_files,
                output_changed_files: None,
                ws_roots,
            },
        )
        .unwrap()
        .report;
        assert_eq!(report.summary.custom_properties_unreferenced, 1);
        assert!(report.unreferenced_custom_properties.is_empty());
    }
}

#[test]
fn literal_reads_survive_preprocessor_lowering_and_style_queries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sheet = write_file(
        root,
        0,
        "src/tokens.css",
        ":root { --Ink: red; --ink: blue; --size: 1px; --gap: 0; --flag: on; --tone: dark;\
                  --check: red; --bg: black; --text: 1rem; --inline: x; --post: 1; }",
    );
    let files = [
        sheet.clone(),
        write_file(
            root,
            1,
            "src/a.scss",
            "$c: vAr(--Ink); .a { @include f(var(--size)); } // var(--ink)",
        ),
        write_file(root, 2, "src/b.less", ".b { .m(var(--gap)); }"),
        write_file(
            root,
            3,
            "src/c.vue",
            "<style lang='postcss'>.c { margin: var(--post); }</style>",
        ),
        write_file(
            root,
            4,
            "src/d.css",
            r#"
          @container style(--flag) { .a { color: red; } }
          @supports (color: var(--check)) { .b { width: auto; } }
          .d { color: if(style(--tone: dark): red; else: blue);
               @apply bg-(--bg) text-(length:--text); content: "var(--ink)"; }
          @container style(--inline: --ink) { .e { width: auto; } }
        "#,
        ),
    ];
    let report = deep_report(root, &files, &sheet);
    let names: Vec<_> = report
        .unreferenced_custom_properties
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["--ink"]);
    assert_eq!(report.summary.custom_properties_unreferenced, 1);
}
