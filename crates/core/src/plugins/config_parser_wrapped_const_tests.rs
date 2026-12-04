//! Tests for a config that a local `const` holds as a wrapper call or as a
//! conditional, as in `const config = withSentryConfig(nextConfig, {});
//! export default config`.

use std::path::PathBuf;

use super::extract_config_string_array;

fn page_extensions(source: &str) -> Vec<String> {
    extract_config_string_array(
        source,
        &PathBuf::from("next.config.js"),
        &["pageExtensions"],
    )
}

#[test]
fn const_with_wrapper_call_reads_the_wrapped_config() {
    let source = r#"
        const nextConfig = { pageExtensions: ["page.tsx"] };
        const config = withSentryConfig(nextConfig, { pageExtensions: ["options.tsx"] });
        export default config;
    "#;
    assert_eq!(page_extensions(source), vec!["page.tsx"]);
}

#[test]
fn const_with_conditional_reads_the_first_branch_that_resolves() {
    let source = r#"
        import base from "./base";
        const nextConfig = { pageExtensions: ["page.tsx"] };
        const config = process.env.CI ? base : withSentryConfig(nextConfig, {});
        export default config;
    "#;
    assert_eq!(page_extensions(source), vec!["page.tsx"]);
}

#[test]
fn module_exports_of_a_const_with_wrapper_call_reads_the_wrapped_config() {
    let source = r#"
        const nextConfig = { pageExtensions: ["page.tsx"] };
        const config = withSentryConfig(nextConfig, {});
        module.exports = config;
    "#;
    assert_eq!(page_extensions(source), vec!["page.tsx"]);
}

#[test]
fn wrapper_argument_that_names_a_wrapped_const_reads_the_config() {
    let source = r#"
        const nextConfig = { pageExtensions: ["page.tsx"] };
        const withSentry = withSentryConfig(nextConfig, {});
        export default withBundleAnalyzer({ enabled: false })(withVanillaExtract(withSentry));
    "#;
    assert_eq!(page_extensions(source), vec!["page.tsx"]);
}

/// The wrapper depth of the use site must not limit the init of the const.
#[test]
fn const_deep_in_a_wrapper_chain_wins_over_the_options_object() {
    let source = r#"
        const nextConfig = defineConfig({ pageExtensions: ["page.tsx"] });
        export default withA(withB(withC(nextConfig)), { pageExtensions: ["options.tsx"] });
    "#;
    assert_eq!(page_extensions(source), vec!["page.tsx"]);
}

#[test]
fn chain_of_const_aliases_reads_the_config() {
    let source = r#"
        const nextConfig = { pageExtensions: ["page.tsx"] };
        const a = nextConfig;
        const b = a;
        const c = b;
        export default c;
    "#;
    assert_eq!(page_extensions(source), vec!["page.tsx"]);
}

/// Without a hop budget the lookup of `a` and `b` recurses with no end.
#[test]
fn const_alias_cycle_resolves_to_no_config() {
    let source = r"
        const a = isDev ? b : withSentryConfig(b);
        const b = a;
        export default a;
    ";
    assert!(page_extensions(source).is_empty());
}
