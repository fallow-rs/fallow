//! Imports of files that Vite serves at `/` (issue #8047).

use std::path::Path;

use super::common::create_config;

fn write(root: &Path, path: &str, source: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    std::fs::write(path, source).expect("fixture file");
}

/// The unresolved imports of a project with `files`, as `path: specifier`.
fn unresolved(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("project");
    let root = dir.path();
    for (path, source) in files {
        write(root, path, source);
    }
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");
    let mut unresolved: Vec<String> = results
        .unresolved_imports
        .iter()
        .map(|finding| {
            let path = finding.import.path.strip_prefix(root).expect("in project");
            let path = path.to_string_lossy().replace('\\', "/");
            format!("{path}: {}", finding.import.specifier)
        })
        .collect();
    unresolved.sort();
    unresolved
}

const VITE: &str = r#"{"name":"app","private":true,"scripts":{"build":"vite build"},"devDependencies":{"vite":"8"}}"#;
const ASTRO: &str = r#"{"name":"app","private":true,"scripts":{"build":"astro build"},"dependencies":{"astro":"6"}}"#;
const HTML: &str = r#"<script type="module" src="/src/main.ts"></script>"#;

/// Astro refuses to import an image of `public` without a query.
#[test]
fn astro_imports_of_public_files_resolve() {
    let imports = "import i from \"/i.svg?url\";\nimport m from \"/missing.svg?url\";\n";
    let found = unresolved(&[
        ("package.json", ASTRO),
        ("public/i.svg", "<svg/>"),
        (
            "src/pages/index.astro",
            &format!(
                "---\n{imports}import {{ p }} from \"../p\";\n---\n<img src={{i + m + p}} />\n"
            ),
        ),
        ("public/f.woff2", ""),
        (
            "src/p.ts",
            &format!(
                "{imports}import f from \"/f.woff2\";\nimport raw from \"/i.svg?raw\";\nimport image from \"/i.svg\";\nexport const p = i + m + f + raw + image;\n"
            ),
        ),
    ]);
    assert_eq!(
        found,
        [
            "src/p.ts: /i.svg",
            "src/p.ts: /missing.svg?url",
            "src/pages/index.astro: /missing.svg?url"
        ]
    );
}

/// Vite refuses to import a script, a stylesheet or a JSON file of `public`
/// without `?url`, and it does not try other extensions or directories.
#[test]
fn vite_imports_of_public_files_follow_the_rules_of_vite() {
    let found = unresolved(&[
        ("package.json", VITE),
        ("index.html", HTML),
        ("public/logo.png", ""),
        ("public/sw.js", "self.skipWaiting();"),
        ("public/reset.css", "a{}"),
        ("public/data.json", "{}"),
        ("public/icons/a.svg", "<svg/>"),
        (
            "src/main.ts",
            "import logo from '/logo.png';\nimport sw from '/sw.js?url';\nimport css from '/reset.css?no-inline&url';\nimport data from '/data.json';\n\
             import '/sw.js';\nimport '/reset.css';\nimport icons from '/icons';\nimport a from '/icons/a';\n\
             console.log(logo, sw, css, data, icons, a);\n",
        ),
    ]);
    assert_eq!(
        found,
        [
            "src/main.ts: /data.json",
            "src/main.ts: /icons",
            "src/main.ts: /icons/a",
            "src/main.ts: /reset.css",
            "src/main.ts: /sw.js",
        ]
    );
}

#[test]
fn configured_public_dir_is_used() {
    let main = "import a from '/a.svg?url';\nimport m from '/m.svg?url';\nconsole.log(a, m);\n";
    let vite = unresolved(&[
        ("package.json", VITE),
        (
            "vite.config.ts",
            "import { defineConfig } from 'vite';\nexport default defineConfig({ root: 'web', publicDir: '../assets' });\n",
        ),
        ("web/index.html", HTML),
        ("web/src/main.ts", main),
        ("assets/a.svg", "<svg/>"),
    ]);
    assert_eq!(vite, ["web/src/main.ts: /m.svg?url"]);

    let astro = unresolved(&[
        ("package.json", ASTRO),
        (
            "astro.config.mjs",
            "import { defineConfig } from 'astro/config';\nexport default defineConfig({ publicDir: './assets' });\n",
        ),
        (
            "src/pages/index.astro",
            "---\nimport a from '/a.svg?url';\nimport m from '/m.svg?url';\n---\n<img src={a + m} />\n",
        ),
        ("assets/a.svg", "<svg/>"),
    ]);
    assert_eq!(astro, ["src/pages/index.astro: /m.svg?url"]);
}

/// An HTML document reads the public directory too. A `#name` import in its
/// script still means the `imports` field of the package.
#[test]
fn package_import_in_html_does_not_match_the_public_dir() {
    let dir = tempfile::tempdir().expect("project");
    let root = dir.path();
    for (path, source) in [
        (
            "package.json",
            r##"{"name":"app","private":true,"imports":{"#util":"./lib/util.js"},"devDependencies":{"vite":"8"}}"##,
        ),
        (
            "vite.config.js",
            "export default { publicDir: 'assets' };\n",
        ),
        (
            "index.html",
            "<script type=\"module\">import { util } from '#util'; util();</script>",
        ),
        ("lib/util.js", "export const util = () => 1;\n"),
        ("assets/a.svg", "<svg/>"),
    ] {
        write(root, path, source);
    }
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");
    assert!(
        results.unused_files.is_empty(),
        "{:?}",
        results.unused_files
    );
}

/// Two apps can share a directory outside both of them.
#[test]
fn configured_public_dir_outside_the_package_is_used() {
    let found = unresolved(&[
        (
            "package.json",
            r#"{"name":"mono","private":true,"workspaces":["apps/*"]}"#,
        ),
        ("shared/a.svg", "<svg/>"),
        ("apps/web/package.json", VITE),
        (
            "apps/web/vite.config.ts",
            "export default { publicDir: '../../shared' };\n",
        ),
        ("apps/web/index.html", HTML),
        (
            "apps/web/src/main.ts",
            "import a from '/a.svg?url';\nimport m from '/m.svg?url';\nconsole.log(a, m);\n",
        ),
    ]);
    assert_eq!(found, ["apps/web/src/main.ts: /m.svg?url"]);
}

/// `SvelteKit` gives its `static` directory to Vite.
#[test]
fn sveltekit_imports_of_static_files_resolve() {
    let found = unresolved(&[
        (
            "package.json",
            r#"{"name":"app","private":true,"devDependencies":{"@sveltejs/kit":"3","svelte":"5","vite":"8"}}"#,
        ),
        ("static/a.svg", "<svg/>"),
        (
            "src/routes/+page.svelte",
            "<script>\nimport a from '/a.svg?url';\nimport m from '/m.svg?url';\n</script>\n<img src={a + m} alt=\"\" />\n",
        ),
    ]);
    assert_eq!(found, ["src/routes/+page.svelte: /m.svg?url"]);
}

/// Next.js serves `public`, but a script cannot import from it.
#[test]
fn public_import_without_vite_stays_unresolved() {
    let found = unresolved(&[
        (
            "package.json",
            r#"{"name":"app","private":true,"dependencies":{"next":"16","react":"19"}}"#,
        ),
        ("public/a.svg", "<svg/>"),
        (
            "app/page.tsx",
            "import a from '/a.svg';\nexport default function Page() { return a; }\n",
        ),
    ]);
    assert_eq!(found, ["app/page.tsx: /a.svg"]);
}
