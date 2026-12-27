use super::common::{create_config, fixture_path};

fn analyze(fixture: &str) -> fallow_core::results::AnalysisResults {
    let config = create_config(fixture_path(fixture));
    crate::run(&config).expect("analysis should succeed")
}

fn unused_export_names(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    let mut names: Vec<String> = results
        .unused_exports
        .iter()
        .map(|export| export.export.export_name.clone())
        .collect();
    names.sort_unstable();
    names
}

/// Issue #4714: a Svelte declaration tag (`{const x = ...}`) reads a prop and
/// an import in the same way as `{@const x = ...}`.
#[test]
fn svelte_declaration_tag_credits_props_and_imports() {
    let results = analyze("issue-4714-svelte-declaration-tag");
    let props: Vec<&str> = results
        .unused_component_props
        .iter()
        .map(|prop| prop.prop.prop_name.as_str())
        .collect();
    assert!(props.is_empty(), "no prop is unused: {props:?}");
    assert_eq!(unused_export_names(&results), ["unusedHelper"]);
}

/// Issue #4715: the `{#await expr then}` and `{#await expr catch}` shorthand
/// forms read `expr` in the same way as the long form.
#[test]
fn svelte_await_shorthand_credits_the_await_expression() {
    let results = analyze("issue-4715-svelte-await-shorthand");
    assert_eq!(unused_export_names(&results), ["neverAwaited"]);
}

/// A `<script>` string inside `{@html ...}` is template text, not a script
/// block, so the real `<script>` imports and the `{@html}` expression stay
/// visible to analysis.
#[test]
fn svelte_html_tag_with_a_script_string_credits_its_expression() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).expect("create src");
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"repro-svelte-html-tag","private":true,"version":"1.0.0","type":"module","main":"src/index.ts","dependencies":{"svelte":"^5.0.0"}}"#,
    )
    .expect("write package.json");
    std::fs::write(
        src.join("index.ts"),
        "import Page from './Page.svelte';\nexport default Page;\n",
    )
    .expect("write index.ts");
    std::fs::write(
        src.join("schema.ts"),
        "export const schema = { '@type': 'WebPage' };\nexport const dead = 1;\n",
    )
    .expect("write schema.ts");
    std::fs::write(
        src.join("Page.svelte"),
        concat!(
            "<svelte:head>\n",
            "  {@html `<script type=\"application/ld+json\">${JSON.stringify(NS.schema)}</script>`}\n",
            "</svelte:head>\n",
            "<script lang=\"ts\">\n",
            "  import * as NS from './schema';\n",
            "</script>\n",
        ),
    )
    .expect("write Page.svelte");

    let config = create_config(dir.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.unused_files.is_empty(),
        "unexpected unused files: {:?}",
        results.unused_files
    );
    assert_eq!(unused_export_names(&results), ["dead"]);
}
