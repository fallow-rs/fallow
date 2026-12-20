use std::fs;
use std::path::Path;

use super::common::create_config;
use fallow_types::results::AnalysisResults;

#[test]
fn analog_convention_pages_and_server_routes_are_reachable() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();
    write_file(
        root,
        "package.json",
        r#"{ "dependencies": { "@analogjs/platform": "^1.10.0", "@analogjs/router": "^1.10.0" } }"#,
    );
    write_file(
        root,
        "vite.config.ts",
        r#"
            import { defineConfig } from "vite";
            import analog from "@analogjs/platform";
            export default defineConfig({ plugins: [analog()] });
        "#,
    );
    write_file(
        root,
        "src/app/pages/index.page.ts",
        r#"
            export const routeMeta = { title: "Home" };
            export default class HomePage {}
            export function unusedPageHelper() { return 1; }
        "#,
    );
    write_file(
        root,
        "src/app/pages/index.server.ts",
        "export const load = async () => ({ ok: true });\n",
    );
    write_file(
        root,
        "src/server/routes/v1/hello.ts",
        "export default () => ({ hello: 'world' });\n",
    );
    write_file(
        root,
        "src/server/middleware/auth.ts",
        "export default () => {};\n",
    );
    write_file(
        root,
        "src/server/api/ping.ts",
        "export default () => 'pong';\n",
    );
    write_file(
        root,
        "src/server/plugins/log.ts",
        "export default () => {};\n",
    );
    write_file(root, "src/orphan.ts", "export const orphan = 1;\n");

    let mut config = create_config(root.to_path_buf());
    config.runtime = config
        .runtime
        .with(fallow_config::ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
    let results = crate::run(&config).expect("analysis should succeed");
    let unused_files = unused_file_paths(&results, root);
    let unused_exports = unused_export_names(&results, root);

    for reachable in [
        "src/app/pages/index.page.ts",
        "src/app/pages/index.server.ts",
        "src/server/routes/v1/hello.ts",
        "src/server/middleware/auth.ts",
        "src/server/api/ping.ts",
        "src/server/plugins/log.ts",
    ] {
        assert!(
            !unused_files.contains(&reachable.to_string()),
            "{reachable} should be reachable, unused: {unused_files:?}"
        );
    }
    assert!(
        unused_files.contains(&"src/orphan.ts".to_string()),
        "unrelated file should remain unused: {unused_files:?}"
    );

    for credited in [
        "src/app/pages/index.page.ts:default",
        "src/app/pages/index.page.ts:routeMeta",
        "src/app/pages/index.server.ts:load",
        "src/server/routes/v1/hello.ts:default",
        "src/server/middleware/auth.ts:default",
    ] {
        assert!(
            !unused_exports.contains(&credited.to_string()),
            "{credited} should be credited by AnalogJS, unused: {unused_exports:?}"
        );
    }
    assert!(
        unused_exports.contains(&"src/app/pages/index.page.ts:unusedPageHelper".to_string()),
        "non-conventional page export stays reportable: {unused_exports:?}"
    );
}

#[test]
fn analog_vite_config_options_add_pages_api_and_custom_nitro_dir() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();
    write_file(
        root,
        "package.json",
        r#"{ "dependencies": { "@analogjs/platform": "^1.10.0" } }"#,
    );
    write_file(
        root,
        "vite.config.ts",
        r#"
            import { defineConfig } from "vite";
            import analog from "@analogjs/platform";
            export default defineConfig({
                plugins: [
                    analog({
                        additionalPagesDirs: ["/libs/blog/pages"],
                        additionalAPIDirs: ["/libs/blog/api"],
                        nitro: { srcDir: "server" },
                    }),
                ],
            });
        "#,
    );
    write_file(
        root,
        "libs/blog/pages/post.page.ts",
        "export default class PostPage {}\n",
    );
    write_file(
        root,
        "libs/blog/api/routes/posts.ts",
        "export default () => [];\n",
    );
    write_file(
        root,
        "libs/blog/api/helper.ts",
        "export const helper = 1;\n",
    );
    write_file(
        root,
        "server/routes/health.ts",
        "export default () => 'ok';\n",
    );
    write_file(
        root,
        "server/src/server/api/ping.mts",
        "export default () => 'pong';\n",
    );
    write_file(
        root,
        "src/server/routes/stale.ts",
        "export default () => 'stale';\n",
    );

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    let unused_files = unused_file_paths(&results, root);

    for reachable in [
        "libs/blog/pages/post.page.ts",
        "libs/blog/api/routes/posts.ts",
        "server/routes/health.ts",
        "server/src/server/api/ping.mts",
    ] {
        assert!(
            !unused_files.contains(&reachable.to_string()),
            "{reachable} should be reachable, unused: {unused_files:?}"
        );
    }
    // Nitro scans only its route subdirectories of an API dir, and resolves
    // the `src/server` scan dir of Analog against a custom `srcDir`.
    for unused in ["libs/blog/api/helper.ts", "src/server/routes/stale.ts"] {
        assert!(
            unused_files.contains(&unused.to_string()),
            "{unused} should stay unused: {unused_files:?}"
        );
    }
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write test file");
}

fn unused_file_paths(results: &AnalysisResults, root: &Path) -> Vec<String> {
    results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

fn unused_export_names(results: &AnalysisResults, root: &Path) -> Vec<String> {
    results
        .unused_exports
        .iter()
        .map(|e| {
            let rel = e
                .export
                .path
                .strip_prefix(root)
                .unwrap_or(&e.export.path)
                .to_string_lossy()
                .replace('\\', "/");
            format!("{rel}:{}", e.export.export_name)
        })
        .collect()
}
