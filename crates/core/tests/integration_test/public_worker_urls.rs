//! Worker and service worker URLs that name a file in a public directory
//! (issue #7230).

use std::path::Path;

use super::common::create_config;

fn unused_files(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical root");
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap_or_else(|| Path::new("."))).unwrap();
        std::fs::write(path, content).unwrap();
    }
    let results = crate::run(&create_config(root.clone())).expect("analysis should succeed");
    assert!(results.unresolved_imports.is_empty());
    let mut unused: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            let path = f.file.path.strip_prefix(&root).unwrap_or(&f.file.path);
            path.to_string_lossy().replace('\\', "/")
        })
        .collect();
    unused.sort();
    unused
}

/// No HTML document runs `src/main.ts`, as in a framework that renders the
/// document, so the public directory is the only base of the URLs.
#[test]
fn public_file_of_a_static_worker_url_is_used() {
    let unused = unused_files(&[
        (
            "package.json",
            r#"{ "name": "app", "private": true, "main": "src/main.ts", "dependencies": { "workbox-window": "7" } }"#,
        ),
        (
            "src/main.ts",
            r"
            const url = '/const-sw.js';
            const dev = Math.random() > 1;
            void navigator.serviceWorker.register('/chat-sw.js?v=1', { scope: '/chat' });
            window.navigator.serviceWorker?.register(url);
            new Worker('/task.js');
            navigator.serviceWorker.register(dev ? url : `${import.meta.env.BASE_URL}base-sw.js`);
            const baseUrl = `${import.meta.env.BASE_URL}const-base-sw.js`;
            void navigator.serviceWorker.register(baseUrl);
            const { Workbox: Registration } = await import('workbox-window');
            new Registration('/workbox-sw.js');
            export const mock = (navigator: object) => navigator;
            const router = { register(path: string) { return path; } };
            router.register('/other.js');
            navigator.serviceWorker.register('/build-output.js');
            ",
        ),
        (
            "public/chat-sw.js",
            "self.addEventListener('fetch', () => {});\n",
        ),
        (
            "public/const-sw.js",
            "self.addEventListener('push', () => {});\n",
        ),
        ("public/task.js", "self.onmessage = () => {};\n"),
        ("public/base-sw.js", "self.skipWaiting();\n"),
        ("public/const-base-sw.js", "self.skipWaiting();\n"),
        ("public/workbox-sw.js", "self.skipWaiting();\n"),
        ("public/other.js", "console.log('unused');\n"),
        ("src/chat-sw.js", "console.log('unused');\n"),
    ]);
    assert_eq!(unused, ["public/other.js", "src/chat-sw.js"]);
}

/// A binding of the file with the name of the global gets the URL instead of
/// the browser.
#[test]
fn worker_url_of_a_local_binding_credits_nothing() {
    let unused = unused_files(&[
        (
            "package.json",
            r#"{ "name": "app", "private": true, "main": "src/main.ts" }"#,
        ),
        (
            "src/main.ts",
            "import './pool';\nimport './mock';\nimport { start } from './param';\nstart();\n",
        ),
        (
            "src/param.ts",
            "export const start = (navigator?: any) => navigator?.serviceWorker.register('/param-sw.js');\n",
        ),
        ("public/param-sw.js", "console.log('unused');\n"),
        (
            "src/pool.ts",
            "import { Worker } from 'node:worker_threads';\nnew Worker('./task.js');\n",
        ),
        (
            "src/mock.ts",
            "const navigator = { serviceWorker: { register(url: string) { return url; } } };\nnavigator.serviceWorker.register('/sw.js');\n",
        ),
        ("public/task.js", "console.log('unused');\n"),
        ("public/sw.js", "console.log('unused');\n"),
    ]);
    assert_eq!(
        unused,
        ["public/param-sw.js", "public/sw.js", "public/task.js"]
    );
}

/// A relative URL of a page in a subdirectory names the file at the same path
/// in the public directory. A URL that goes above a directory shows that the
/// directory is not the root of the site.
#[test]
fn relative_worker_url_resolves_from_the_path_of_the_page() {
    let page = r#"<script type="module" src="./page.js"></script>"#;
    let unused = unused_files(&[
        ("package.json", r#"{ "name": "app", "private": true }"#),
        ("docs/index.html", page),
        ("docs/page.js", "new Worker('./task.js');\n"),
        ("docs/guide/index.html", page),
        ("docs/guide/page.js", "new Worker('../../root.js');\n"),
        ("public/root.js", "self.onmessage = () => {};\n"),
        ("docs/guide/public/root.js", "console.log('unused');\n"),
        ("public/docs/task.js", "self.onmessage = () => {};\n"),
        ("public/task.js", "console.log('unused');\n"),
    ]);
    assert_eq!(unused, ["docs/guide/public/root.js", "public/task.js"]);
}

/// Each app that runs a shared module serves the service worker that the
/// module registers, with or without a known HTML document. The same file name
/// stays unused in an app that does not run the module, and in the library that
/// holds the module.
#[test]
fn service_worker_resolves_in_the_app_that_runs_the_module() {
    let app = |name: &str, dependency: &str| {
        format!(
            r#"{{ "name": "{name}", "private": true, "main": "src/main.ts", "dependencies": {{ {dependency} }} }}"#
        )
    };
    let web = app("web", r#""ui": "workspace:*""#);
    let barrel = app("barrel", r#""ui": "workspace:*""#);
    let types = app("types", r#""ui": "workspace:*""#);
    let docs = app("docs", "");
    let unused = unused_files(&[
        (
            "package.json",
            r#"{ "name": "root", "private": true, "workspaces": ["apps/*", "packages/*"] }"#,
        ),
        ("apps/web/package.json", &web),
        (
            "apps/web/src/main.ts",
            "import { start } from 'ui';\nstart();\n",
        ),
        ("apps/web/public/sw.js", "self.skipWaiting();\n"),
        (
            "apps/web/index.html",
            r#"<script type="module" src="/src/main.ts"></script>"#,
        ),
        ("apps/barrel/package.json", &barrel),
        ("apps/barrel/src/main.ts", "export { start } from 'ui';\n"),
        ("apps/barrel/public/sw.js", "self.skipWaiting();\n"),
        ("apps/types/package.json", &types),
        (
            "apps/types/src/main.ts",
            "import type { start } from 'ui';\nexport const run = (fn: typeof start) => fn();\n",
        ),
        ("apps/types/public/sw.js", "self.skipWaiting();\n"),
        ("apps/docs/package.json", &docs),
        ("apps/docs/src/main.ts", "console.log('docs');\n"),
        ("apps/docs/public/sw.js", "self.skipWaiting();\n"),
        (
            "packages/ui/package.json",
            r#"{ "name": "ui", "main": "src/index.ts" }"#,
        ),
        (
            "packages/ui/src/index.ts",
            "export const start = () => navigator.serviceWorker.register('/sw.js');\n",
        ),
        ("packages/ui/public/sw.js", "self.skipWaiting();\n"),
    ]);
    assert_eq!(
        unused,
        [
            "apps/docs/public/sw.js",
            "apps/types/public/sw.js",
            "packages/ui/public/sw.js"
        ]
    );
}

/// Two SvelteKit apps serve their own directory at `/`. The app that registers
/// the worker decides which file the URL names.
#[test]
fn service_worker_resolves_in_the_static_directory_of_its_own_app() {
    let unused = unused_files(&[
        (
            "package.json",
            r#"{ "name": "app", "private": true, "main": "src/main.ts", "devDependencies": { "@sveltejs/kit": "2" } }"#,
        ),
        (
            "src/main.ts",
            "navigator.serviceWorker.register('/sw.js');\n",
        ),
        ("static/sw.js", "self.skipWaiting();\n"),
        (
            "playground/package.json",
            r#"{ "name": "playground", "private": true, "devDependencies": { "@sveltejs/kit": "2" } }"#,
        ),
        (
            "playground/svelte.config.js",
            "export default { kit: { files: { assets: 'assets' } } };\n",
        ),
        ("playground/assets/sw.js", "self.skipWaiting();\n"),
    ]);
    assert_eq!(unused, ["playground/assets/sw.js"]);
}
