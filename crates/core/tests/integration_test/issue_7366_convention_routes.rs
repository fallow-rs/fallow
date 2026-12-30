use std::path::Path;

use super::common::create_config;

fn create_files(root: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(full, content).unwrap();
    }
}

fn unused_file_names(results: &fallow_core::results::AnalysisResults, root: &Path) -> Vec<String> {
    let mut files: Vec<String> = results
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
        .collect();
    files.sort();
    files
}

#[test]
fn react_router_flat_routes_reports_unused_helper_and_keeps_markdown_route() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"rr-app","dependencies":{"@react-router/dev":"^7.9.0","@react-router/fs-routes":"^7.9.0"}}"#,
            ),
            (
                "app/routes.ts",
                r#"import { flatRoutes } from "@react-router/fs-routes";
export default flatRoutes();"#,
            ),
            (
                "app/root.tsx",
                "export default function Root() { return null; }",
            ),
            (
                "app/routes/a/route.tsx",
                "export default function A() { return null; }",
            ),
            ("app/routes/a/unused.ts", "export const unused = 1;"),
            (
                "app/routes/docs/route.mdx",
                "import { Note } from './Note';\n\n# Docs\n\n<Note />\n",
            ),
            (
                "app/routes/docs/Note.tsx",
                "export function Note() { return null; }",
            ),
        ],
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).unwrap();
    let unused = unused_file_names(&results, root);
    assert!(
        unused.contains(&"app/routes/a/unused.ts".to_string()),
        "expected app/routes/a/unused.ts to be unused, got: {unused:?}"
    );
    assert!(
        !unused.contains(&"app/routes/docs/route.mdx".to_string()),
        "expected app/routes/docs/route.mdx to be used, got: {unused:?}"
    );
    assert!(
        !unused.contains(&"app/routes/docs/Note.tsx".to_string()),
        "expected app/routes/docs/Note.tsx to be used, got: {unused:?}"
    );
}

#[test]
fn remix_v2_default_convention_reports_unused_helper_in_route_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"remix-app","dependencies":{"@remix-run/react":"^2.15.0","@remix-run/node":"^2.15.0"}}"#,
            ),
            (
                "app/root.tsx",
                "export default function Root() { return null; }",
            ),
            (
                "app/routes/a/route.tsx",
                "export default function A() { return null; }",
            ),
            ("app/routes/a/unused.ts", "export const unused = 1;"),
            ("app/routes/docs/route.mdx", "# Docs\n"),
        ],
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).unwrap();
    let unused = unused_file_names(&results, root);
    assert!(
        unused.contains(&"app/routes/a/unused.ts".to_string()),
        "expected app/routes/a/unused.ts to be unused in Remix 2, got: {unused:?}"
    );
    assert!(
        !unused.contains(&"app/routes/docs/route.mdx".to_string()),
        "expected app/routes/docs/route.mdx to be used in Remix 2, got: {unused:?}"
    );
}

#[test]
fn remix_with_custom_routes_or_v1_keeps_wide_rule() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"remix-v1","dependencies":{"@remix-run/react":">=1.19.0 <3.0.0"}}"#,
            ),
            (
                "app/root.tsx",
                "export default function Root() { return null; }",
            ),
            (
                "app/routes/a/nested.tsx",
                "export default function Nested() { return null; }",
            ),
        ],
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).unwrap();
    let unused = unused_file_names(&results, root);
    assert!(
        !unused.contains(&"app/routes/a/nested.tsx".to_string()),
        "ambiguous Remix 1/2 range must keep wide rule, got: {unused:?}"
    );
}

#[test]
fn astro_default_convention_reports_ignored_pages_tsx_helpers_and_unused_layouts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"astro-app","dependencies":{"astro":"^5.0.0"}}"#,
            ),
            ("astro.config.mjs", "export default {};"),
            ("src/pages/index.astro", "---\n---\n<h1>Home</h1>\n"),
            ("src/pages/_unused.astro", "---\n---\n<p>ignored</p>\n"),
            ("src/pages/helper.tsx", "export const helper = 1;"),
            ("src/layouts/Unused.astro", "<slot />"),
            ("src/layouts/Post.astro", "<slot />"),
            (
                "src/pages/blog.markdown",
                "---\nlayout: ../layouts/Post.astro\n---\n# Post\n",
            ),
        ],
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).unwrap();
    let unused = unused_file_names(&results, root);
    assert!(
        unused.contains(&"src/pages/_unused.astro".to_string()),
        "expected _unused.astro to be unused, got: {unused:?}"
    );
    assert!(
        unused.contains(&"src/pages/helper.tsx".to_string()),
        "expected helper.tsx to be unused, got: {unused:?}"
    );
    assert!(
        unused.contains(&"src/layouts/Unused.astro".to_string()),
        "expected Unused.astro to be unused, got: {unused:?}"
    );
    assert!(
        !unused.contains(&"src/layouts/Post.astro".to_string()),
        "expected Post.astro (referenced by blog.markdown) to be used, got: {unused:?}"
    );
}

#[test]
fn astro_with_integrations_keeps_wide_rule() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"astro-int","dependencies":{"astro":"^5.0.0"}}"#,
            ),
            (
                "astro.config.mjs",
                "import custom from './custom.mjs';\nexport default { integrations: [custom()] };",
            ),
            (
                "custom.mjs",
                "export default function custom() { return {}; }",
            ),
            ("src/pages/index.astro", "---\n---\n<h1>Home</h1>\n"),
            (
                "src/pages/extra.tsx",
                "export default function Extra() { return null; }",
            ),
        ],
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).unwrap();
    let unused = unused_file_names(&results, root);
    assert!(
        !unused.contains(&"src/pages/extra.tsx".to_string()),
        "Astro with integrations must keep wide rule, got: {unused:?}"
    );
}

#[test]
fn react_router_custom_app_dir_with_unproven_route_config_keeps_wide_routes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"rr-custom-app","dependencies":{"@react-router/dev":"^7.9.0","@react-router/fs-routes":"^7.9.0"}}"#,
            ),
            (
                "react-router.config.ts",
                r#"export default { appDirectory: "web" };"#,
            ),
            (
                "web/routes.ts",
                r#"import { customRoutes } from "./custom";
export default customRoutes();"#,
            ),
            (
                "web/custom.ts",
                "export function customRoutes() { return []; }",
            ),
            (
                "web/root.tsx",
                "export default function Root() { return null; }",
            ),
            (
                "web/routes/a/nested.tsx",
                "export default function Nested() { return null; }",
            ),
        ],
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).unwrap();
    let unused = unused_file_names(&results, root);
    assert!(
        !unused.contains(&"web/routes/a/nested.tsx".to_string()),
        "custom appDirectory with unproven route config must keep wide routes pattern, got: {unused:?}"
    );
}

#[test]
fn react_router_dynamic_or_spread_flat_routes_options_stays_unproven() {
    for (name, routes_source) in [
        (
            "dynamic-rootDirectory",
            r#"import { flatRoutes } from "@react-router/fs-routes";
const dir = process.env.ROUTES_DIR ?? "routes";
export default flatRoutes({ rootDirectory: dir });"#,
        ),
        (
            "spread-options",
            r#"import { flatRoutes } from "@react-router/fs-routes";
const opts = { rootDirectory: "routes" };
export default flatRoutes({ ...opts });"#,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        create_files(
            root,
            &[
                (
                    "package.json",
                    r#"{"name":"rr-dyn","dependencies":{"@react-router/dev":"^7.9.0","@react-router/fs-routes":"^7.9.0"}}"#,
                ),
                ("app/routes.ts", routes_source),
                (
                    "app/root.tsx",
                    "export default function Root() { return null; }",
                ),
                (
                    "app/routes/a/nested.tsx",
                    "export default function Nested() { return null; }",
                ),
            ],
        );

        let config = create_config(root.to_path_buf());
        let results = crate::run(&config).unwrap();
        let unused = unused_file_names(&results, root);
        assert!(
            !unused.contains(&"app/routes/a/nested.tsx".to_string()),
            "{name} must stay unproven and keep wide rule, got: {unused:?}"
        );
    }
}

#[test]
fn remix_v2_unproven_vite_options_route_config_or_dual_config_keeps_wide_rule() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "spread-options",
            &[(
                "vite.config.ts",
                r#"import { vitePlugin as remix } from "@remix-run/dev";
const base = {};
export default { plugins: [remix({ ...base })] };"#,
            )],
        ),
        (
            "presets",
            &[(
                "vite.config.ts",
                r#"import { vitePlugin as remix } from "@remix-run/dev";
const p = () => ({});
export default { plugins: [remix({ presets: [p()] })] };"#,
            )],
        ),
        (
            "v3_routeConfig",
            &[(
                "vite.config.ts",
                r#"import { vitePlugin as remix } from "@remix-run/dev";
export default { plugins: [remix({ future: { v3_routeConfig: true } })] };"#,
            )],
        ),
        (
            "app-routes-ts-present",
            &[
                (
                    "vite.config.ts",
                    r#"import { vitePlugin as remix } from "@remix-run/dev";
export default { plugins: [remix()] };"#,
                ),
                ("app/routes.ts", "export default [];"),
            ],
        ),
        (
            "leftover-remix-config-next-to-vite",
            &[
                (
                    "vite.config.ts",
                    r#"import { vitePlugin as remix } from "@remix-run/dev";
export default { plugins: [remix({ routes: () => ({}) })] };"#,
                ),
                ("remix.config.js", "module.exports = {};"),
            ],
        ),
    ];

    for (name, extra_files) in cases {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut files = vec![
            (
                "package.json",
                r#"{"name":"remix-neg","dependencies":{"@remix-run/react":"^2.15.0","@remix-run/dev":"^2.15.0"}}"#,
            ),
            (
                "app/root.tsx",
                "export default function Root() { return null; }",
            ),
            (
                "app/routes/a/nested.tsx",
                "export default function Nested() { return null; }",
            ),
        ];
        files.extend_from_slice(extra_files);
        create_files(root, &files);

        let config = create_config(root.to_path_buf());
        let results = crate::run(&config).unwrap();
        let unused = unused_file_names(&results, root);
        assert!(
            !unused.contains(&"app/routes/a/nested.tsx".to_string()),
            "Remix case `{name}` must keep wide rule, got: {unused:?}"
        );
    }
}

#[test]
fn astro_non_page_and_underscore_markdown_layouts_stay_used() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"astro-md-layouts","dependencies":{"astro":"^5.0.0"}}"#,
            ),
            ("astro.config.mjs", "export default {};"),
            (
                "src/pages/index.astro",
                r#"---
const posts = import.meta.glob("../posts/*.md");
const local = import.meta.glob("./_posts/*.md");
import * as docsAbout from "../../docs/about.md";
console.log(posts, local, docsAbout);
---
<h1>Home</h1>
"#,
            ),
            (
                "src/posts/hello.md",
                "---\nlayout: ../layouts/PostLayout.astro\n---\n# Hello\n",
            ),
            (
                "docs/about.md",
                "---\nlayout: ../src/layouts/DocsLayout.astro\n---\n# Docs\n",
            ),
            (
                "src/pages/_posts/note.md",
                "---\nlayout: ../../layouts/UnderscoreLayout.astro\n---\n# Note\n",
            ),
            ("src/layouts/PostLayout.astro", "<slot />"),
            ("src/layouts/DocsLayout.astro", "<slot />"),
            ("src/layouts/UnderscoreLayout.astro", "<slot />"),
            ("src/layouts/TrulyUnused.astro", "<slot />"),
        ],
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).unwrap();
    let unused = unused_file_names(&results, root);
    for layout in [
        "src/layouts/PostLayout.astro",
        "src/layouts/DocsLayout.astro",
        "src/layouts/UnderscoreLayout.astro",
    ] {
        assert!(
            !unused.contains(&layout.to_string()),
            "expected {layout} to be used via non-page Markdown frontmatter, got: {unused:?}"
        );
    }
    assert!(
        unused.contains(&"src/layouts/TrulyUnused.astro".to_string()),
        "expected TrulyUnused.astro to remain unused, got: {unused:?}"
    );
}

#[test]
fn astro_unproven_config_forms_keep_wide_rule_and_image_endpoint_is_credited() {
    type AstroCase<'a> = (&'a str, &'a str, Option<(&'a str, &'a str)>);
    let cases: &[AstroCase<'_>] = &[
        (
            "wrapper-call",
            r#"{"name":"astro-wrap","dependencies":{"astro":"^5.0.0"}}"#,
            Some((
                "astro.config.mjs",
                "import { wrap } from \"./wrap.mjs\";\nexport default wrap({});",
            )),
        ),
        (
            "post-init-assignment",
            r#"{"name":"astro-assign","dependencies":{"astro":"^5.0.0"}}"#,
            Some((
                "astro.config.mjs",
                "const cfg = {};\ncfg.integrations = [];\nexport default cfg;",
            )),
        ),
        (
            "local-adapter",
            r#"{"name":"astro-adapter","dependencies":{"astro":"^5.0.0"}}"#,
            Some((
                "astro.config.mjs",
                r#"import { defineConfig } from "astro/config";
const mine = () => ({ name: "mine", hooks: {} });
export default defineConfig({ adapter: mine() });"#,
            )),
        ),
        (
            "cli-config-flag-in-script",
            r#"{"name":"astro-flag","dependencies":{"astro":"^5.0.0"},"scripts":{"build":"astro build --config config/astro.mjs"}}"#,
            None,
        ),
    ];

    for (name, pkg_json, config_file) in cases {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut files = vec![
            ("package.json", *pkg_json),
            ("src/pages/index.astro", "---\n---\n<h1>Home</h1>\n"),
            (
                "src/pages/extra.tsx",
                "export default function Extra() { return null; }",
            ),
        ];
        if let Some(cfg) = config_file {
            files.push(*cfg);
        }
        create_files(root, &files);

        let config = create_config(root.to_path_buf());
        let results = crate::run(&config).unwrap();
        let unused = unused_file_names(&results, root);
        assert!(
            !unused.contains(&"src/pages/extra.tsx".to_string()),
            "Astro case `{name}` must keep wide rule, got: {unused:?}"
        );
    }

    // Positive check for image.endpoint.entrypoint under narrowed config.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"astro-img","dependencies":{"astro":"^5.0.0"}}"#,
            ),
            (
                "astro.config.mjs",
                r#"import { defineConfig } from "astro/config";
export default defineConfig({
  image: { endpoint: { entrypoint: "./src/image-endpoint.ts" } },
});"#,
            ),
            ("src/pages/index.astro", "---\n---\n<h1>Home</h1>\n"),
            (
                "src/image-endpoint.ts",
                "export function GET() { return new Response(); }",
            ),
        ],
    );
    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).unwrap();
    let unused = unused_file_names(&results, root);
    assert!(
        !unused.contains(&"src/image-endpoint.ts".to_string()),
        "image.endpoint.entrypoint must be credited as used, got: {unused:?}"
    );
}
