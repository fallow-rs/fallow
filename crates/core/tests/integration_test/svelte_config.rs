use super::common::create_config;

/// `@sveltejs/vite-plugin-svelte` and `svelte-check` load `svelte.config.*` by
/// name, also without SvelteKit. A package without Svelte has no such loader.
#[test]
fn svelte_config_is_used_in_a_svelte_package_without_sveltekit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    for (path, contents) in [
        (
            "package.json",
            r#"{ "name": "root", "private": true, "workspaces": ["apps/*"] }"#,
        ),
        (
            "apps/svelte/package.json",
            r#"{ "name": "svelte-app", "private": true, "main": "main.js",
                "devDependencies": { "svelte": "5.0.0", "svelte-preprocess": "6.0.0" } }"#,
        ),
        ("apps/svelte/main.js", "console.log(1);\n"),
        (
            "apps/svelte/svelte.config.js",
            "import { sveltePreprocess } from 'svelte-preprocess';\n\
             import { options } from './preprocess-options.js';\n\
             export default { preprocess: sveltePreprocess(options) };\n",
        ),
        (
            "apps/svelte/preprocess-options.js",
            "export const options = {};\n",
        ),
        (
            "apps/plain/package.json",
            r#"{ "name": "plain-app", "private": true, "main": "main.js" }"#,
        ),
        ("apps/plain/main.js", "console.log(1);\n"),
        ("apps/plain/svelte.config.js", "export default {};\n"),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");

    let unused_files: Vec<_> = results
        .unused_files
        .iter()
        .map(|finding| finding.file.path.strip_prefix(root).expect("project path"))
        .collect();
    assert_eq!(
        unused_files,
        [std::path::Path::new("apps/plain/svelte.config.js")]
    );
    assert!(results.unused_exports.is_empty());
    assert!(
        results
            .unused_dev_dependencies
            .iter()
            .all(|finding| finding.dep.package_name != "svelte-preprocess")
    );
}
