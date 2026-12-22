//! Nitro server entry, scan directories and config selection.

use super::common::{create_config, create_production_config};

const NITRO: &str =
    r#"{ "name": "app", "private": true, "devDependencies": { "nitro": "^3.0.0" } }"#;
const NITROPACK: &str =
    r#"{ "name": "app", "private": true, "devDependencies": { "nitropack": "^2.0.0" } }"#;
const HANDLER: &str = "export default () => 'ok';";

fn write_project(files: &[(&str, &str)]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("create tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonicalize tempdir");
    for (name, content) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create parent dir");
        std::fs::write(path, content).expect("write file");
    }
    (dir, root)
}

/// The sorted unused files. The result must be the same with `--production`,
/// which finds config files in a different way.
fn unused_files(files: &[(&str, &str)]) -> Vec<String> {
    let (_dir, root) = write_project(files);
    let [default, production] = [
        create_config(root.clone()),
        create_production_config(root.clone()),
    ]
    .map(|config| {
        let mut unused: Vec<String> = crate::run(&config)
            .expect("analysis should succeed")
            .unused_files
            .iter()
            .map(|finding| {
                let path = &finding.file.path;
                let relative = path.strip_prefix(&root).unwrap_or(path);
                relative.to_string_lossy().replace('\\', "/")
            })
            .collect();
        unused.sort();
        unused
    });
    let production_sources: Vec<_> = default
        .iter()
        .filter(|path| !path.contains(".test."))
        .cloned()
        .collect();
    assert_eq!(production, production_sources, "production run");
    default
}

fn unused_with_config(config: (&str, &str), sources: &[&str]) -> Vec<String> {
    let mut files = vec![("package.json", NITRO), config];
    files.extend(sources.iter().map(|source| (*source, HANDLER)));
    unused_files(&files)
}

/// Issue #6821: a project with only a root server entry.
#[test]
fn root_server_entry_is_used_without_a_config() {
    let sources = ["server.ts", "server.js", "server.cjs", "orphan.ts"];
    let mut files = vec![("package.json", NITRO)];
    files.extend(sources.map(|source| (source, HANDLER)));
    assert_eq!(
        unused_files(&files),
        ["orphan.ts", "server.cjs", "server.js"]
    );
}

/// Issue #6821: `serverDir: "."` scans the directories of the package root.
#[test]
fn scan_directories_load_the_files_that_nitro_loads() {
    let unused = unused_with_config(
        ("nitro.config.ts", r#"export default { serverDir: "." };"#),
        &[
            "routes/hello.mts",
            "routes/about.tsx",
            "routes/about.test.tsx",
            "plugins/initialize.ts",
            "modules/sample.ts",
            "modules/foo/index.ts",
            "modules/foo/helper.ts",
            "server/routes/other.ts",
        ],
    );
    assert_eq!(
        unused,
        [
            "modules/foo/helper.ts",
            "routes/about.test.tsx",
            "server/routes/other.ts",
        ]
    );
}

#[test]
fn server_options_select_the_entry_and_the_scan_directory() {
    let sources = [
        "server.ts",
        "routes/drop.mjs",
        "src/backend/server.ts",
        "src/backend/plugins/live.ts",
        "outside/plugins/unused.ts",
    ];
    let cases: [(&str, &str, &[&str]); 7] = [
        ("nitro.config.ts", "export default {};", &["server.ts"]),
        (
            "nitro.config.ts",
            r#"export default { serverDir: "src/backend" };"#,
            &["src/backend/server.ts", "src/backend/plugins/live.ts"],
        ),
        (
            "nitro.config.json",
            r#"{ "serverDir": "src/backend" }"#,
            &["src/backend/server.ts", "src/backend/plugins/live.ts"],
        ),
        (
            "nitro.config.ts",
            "export default { serverEntry: false };",
            &[],
        ),
        (
            "nitro.config.ts",
            "export default { serverDir: false };",
            &["server.ts"],
        ),
        (
            "nitro.config.ts",
            "export default { serverDir: false, serverEntry: false };",
            &[],
        ),
        (
            "nitro.config.ts",
            r#"export default { serverDir: "/outside" };"#,
            &["server.ts"],
        ),
    ];
    for (name, source, used) in cases {
        let mut expected: Vec<&str> = sources
            .into_iter()
            .filter(|path| !used.contains(path))
            .collect();
        expected.sort_unstable();
        assert_eq!(
            unused_with_config((name, source), &sources),
            expected,
            "{source}"
        );
    }
}

#[test]
fn nested_config_applies_only_below_its_own_directory() {
    let root_config = (
        "nitro.config.js",
        r#"export default { serverDir: "src/backend" };"#,
    );
    let sources = [
        "src/backend/plugins/live.ts",
        "plugins/wrong.ts",
        "zzz/plugins/nested.ts",
        "zzz/lib/orphan.ts",
    ];
    for nested in ["zzz/nitro.config.js", "zzz/nitro.config.json"] {
        let source = if nested.ends_with("json") {
            r#"{ "serverDir": "." }"#
        } else {
            r#"export default { serverDir: "." };"#
        };
        let mut files = vec![("package.json", NITRO), root_config, (nested, source)];
        files.extend(sources.map(|source| (source, HANDLER)));
        let unused = unused_files(&files);
        assert!(
            !unused.contains(&"src/backend/plugins/live.ts".to_owned()),
            "{nested}: {unused:?}"
        );
        assert!(
            !unused.contains(&"zzz/plugins/nested.ts".to_owned()),
            "{nested}: {unused:?}"
        );
        for file in ["plugins/wrong.ts", "zzz/lib/orphan.ts"] {
            assert!(unused.contains(&file.to_owned()), "{nested}: {unused:?}");
        }
    }
}

/// Nitro detects the server entry of a nested app whose config sets no option.
#[test]
fn nested_config_without_options_detects_its_server_entry() {
    let unused = unused_files(&[
        ("package.json", NITRO),
        ("zzz/nitro.config.ts", "export default {};"),
        ("zzz/server.ts", HANDLER),
        ("zzz/server.js", HANDLER),
    ]);
    assert!(!unused.contains(&"zzz/server.ts".to_owned()), "{unused:?}");
    assert!(unused.contains(&"zzz/server.js".to_owned()), "{unused:?}");
}

/// `nitropack` 2 scans the package root and has no server entry. Nitro 3 scans
/// nothing unless an option names a directory.
#[test]
fn each_nitro_version_has_its_own_defaults() {
    let sources = ["server.ts", "routes/drop.ts", "server/view.tsx"];
    let config = ("nitro.config.ts", "export default {};");
    let vite = (
        "vite.config.ts",
        "import { nitro } from 'nitro/vite'; export default { plugins: [nitro({ serverDir: '.' })] };",
    );
    type Files<'a> = &'a [(&'a str, &'a str)];
    let cases: [(&str, Files, &[&str]); 5] = [
        (NITRO, &[], &["routes/drop.ts", "server/view.tsx"]),
        (NITRO, &[config], &["routes/drop.ts", "server/view.tsx"]),
        (NITRO, &[vite], &["server/view.tsx"]),
        (NITROPACK, &[], &["server.ts", "server/view.tsx"]),
        (NITROPACK, &[config], &["server.ts", "server/view.tsx"]),
    ];
    for (manifest, configs, expected) in cases {
        let mut files = vec![("package.json", manifest)];
        files.extend(configs);
        files.extend(sources.map(|source| (source, HANDLER)));
        let mut unused = unused_files(&files);
        unused.retain(|path| sources.contains(&path.as_str()));
        assert_eq!(unused, expected, "{manifest} {configs:?}");
    }
}

/// Nitro matches each `ignore` glob against the path below the scan directory.
#[test]
fn ignored_files_in_a_scan_directory_are_unused() {
    let sources = [
        "app/api/skipped.ts",
        "app/modules/sample.ts",
        "app/plugins/initialize.ts",
        "app/routes/deep/a.ts",
        "app/routes/live.ts",
    ];
    for (ignore, expected) in [
        (
            r#"["plugins/**", "./modules/", "**/deep", "@(api)/**"]"#,
            &sources[..4],
        ),
        (r#"["app/plugins/**", "*.ts", "../app/routes/**"]"#, &[]),
    ] {
        let config = format!(r#"{{ "serverDir": "app", "ignore": {ignore} }}"#);
        assert_eq!(
            unused_with_config(("nitro.config.json", &config), &sources),
            expected,
            "{ignore}"
        );
    }
}

/// A workspace package named like one of its own directories, below a root
/// that also runs Nitro.
#[test]
fn workspace_config_replaces_the_defaults_of_its_package() {
    let root_manifest = r#"{
        "name": "root", "private": true, "workspaces": ["server"],
        "devDependencies": { "nitro": "^3.0.0" }
    }"#;
    let unused = unused_files(&[
        ("package.json", root_manifest),
        ("nitro.config.ts", "export default { serverDir: false };"),
        ("server/package.json", NITRO),
        (
            "server/nitro.config.ts",
            r#"export default { serverDir: "server" };"#,
        ),
        ("server/server/routes/live.ts", HANDLER),
        ("server/routes/dead.ts", HANDLER),
    ]);
    assert_eq!(unused, ["server/routes/dead.ts"]);
}

/// The root server entry proves that the package builds a Nitro app, so the
/// bundled devDependency needs no warning. Nitro does not load `server.cjs`,
/// and `nitropack` 2 has no server entry.
#[test]
fn only_a_nitro_server_entry_is_evidence_of_bundled_output() {
    let manifest = |package: &str| {
        format!(
            r#"{{
                "name": "app", "private": true,
                "devDependencies": {{ "{package}": "*", "yaml": "^2.5.0" }}
            }}"#
        )
    };
    for (package, server, is_app) in [
        ("nitro", "server.ts", true),
        ("nitro", "server.node.ts", true),
        ("nitro", "server.jsx", true),
        ("nitro", "server.cjs", false),
        ("nitro", "src/server.ts", false),
        ("nitropack", "server.ts", false),
    ] {
        let manifest = manifest(package);
        let (_dir, root) = write_project(&[
            ("package.json", &manifest),
            (
                "index.ts",
                "import { parse } from 'yaml'; export const data = parse('ok: true');",
            ),
            (server, HANDLER),
        ]);
        let results = crate::run(&create_config(root)).expect("analysis should succeed");
        let flagged: Vec<_> = results
            .dev_dependencies_in_production
            .iter()
            .map(|finding| finding.dep.package_name.as_str())
            .collect();
        let expected: &[&str] = if is_app { &[] } else { &["yaml"] };
        assert_eq!(flagged, expected, "{package} with {server}");
    }
}

/// The unused devDependencies of each manifest, as `<manifest>:<package>`.
fn unused_dev_dependencies(files: &[(&str, &str)]) -> Vec<String> {
    let (_dir, root) = write_project(files);
    let results = crate::run(&create_config(root.clone())).expect("analysis should succeed");
    let mut unused: Vec<String> = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| {
            let path = &finding.dep.path;
            let relative = path.strip_prefix(&root).unwrap_or(path);
            let manifest = relative.to_string_lossy().replace('\\', "/");
            format!("{manifest}:{}", finding.dep.package_name)
        })
        .collect();
    unused.sort();
    unused
}

/// Issue #6819: Nitro 3 loads its builder by name, so no module imports it.
/// `unused-control` proves that the rule still reports in each project.
#[test]
fn only_the_builder_that_nitro_selects_is_used() {
    const BUILD: &str = "nitro build";
    let starter = (
        "nitro.config.ts",
        "import { defineConfig } from 'nitro'; export default defineConfig({ serverDir: './server' });",
    );
    let vite = (
        "vite.config.ts",
        "import { nitro } from 'nitro/vite'; export default { plugins: [nitro()] };",
    );
    let cases: [BuilderCase; 8] = [
        ("nitro", BUILD, &[starter], &["rollup"]),
        ("nitro", BUILD, &[], &["rollup"]),
        (
            "nitro",
            BUILD,
            &[("nitro.config.ts", "export default { builder: 'rollup' };")],
            &["rolldown"],
        ),
        (
            "nitro",
            "nitro dev",
            &[("nitro.config.ts", "export default { builder: false };")],
            &["rolldown", "rollup"],
        ),
        ("nitro", "vite build", &[vite], &["rolldown", "rollup"]),
        (
            "nitro",
            "NITRO_BUILDER=rollup nitro build",
            &[],
            &["rolldown"],
        ),
        (
            "nitro",
            BUILD,
            &[(
                "nitro.config.ts",
                "export default { builder: process.env.B };",
            )],
            &[],
        ),
        ("nitropack", "nitropack build", &[], &["rolldown", "rollup"]),
    ];
    assert_unused_builders(&cases);
}

/// A command or a config with a higher priority replaces the builder that a
/// config names.
#[test]
fn a_replaced_builder_is_unused() {
    const BUILD: &str = "nitro build";
    let vite = (
        "vite.config.ts",
        "import { nitro } from 'nitro/vite'; export default { plugins: [nitro()] };",
    );
    let cases: [BuilderCase; 6] = [
        (
            "nitro",
            "vite build",
            &[
                vite,
                ("nitro.config.ts", "export default { builder: 'rolldown' };"),
            ],
            &["rolldown", "rollup"],
        ),
        (
            "nitro",
            BUILD,
            &[("nitro.config.ts", "export default { builder: 'vite' };")],
            &["rolldown", "rollup"],
        ),
        ("nitro", "nitro serve", &[], &["rolldown", "rollup"]),
        (
            "nitro",
            "NITRO_BUILDER=rollup nitro build && nitro build",
            &[],
            &[],
        ),
        // c12 reads the TypeScript config before the JSON config.
        (
            "nitro",
            BUILD,
            &[
                ("nitro.config.json", r#"{ "builder": "rolldown" }"#),
                ("nitro.config.ts", "export default { builder: 'rollup' };"),
            ],
            &["rolldown"],
        ),
        (
            "nitro",
            BUILD,
            &[("nitro.config.json", r#"{ "builder": "rollup" }"#)],
            &["rolldown"],
        ),
    ];
    assert_unused_builders(&cases);
}

/// The Nitro package, the build script, the config files and the builders that
/// the project does not use.
type BuilderCase<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);

fn assert_unused_builders(cases: &[BuilderCase]) {
    for (package, script, configs, unused_builders) in cases {
        let manifest = format!(
            r#"{{
                "name": "app", "private": true, "scripts": {{ "build": "{script}" }},
                "dependencies": {{ "{package}": "*" }},
                "devDependencies": {{
                    "rolldown": "^1", "rollup": "^4", "unused-control": "^1", "vite": "^8"
                }}
            }}"#
        );
        let mut files = vec![("package.json", manifest.as_str())];
        files.extend(*configs);
        let mut unused = unused_dev_dependencies(&files);
        unused.retain(|name| name != "package.json:vite");
        let expected: Vec<String> = unused_builders
            .iter()
            .chain(&["unused-control"])
            .map(|name| format!("package.json:{name}"))
            .collect();
        assert_eq!(unused, expected, "{package} {script} {configs:?}");
    }
}

/// A Nitro app credits its own manifest and the root manifest. A sibling
/// package that declares the same builder gets no credit.
#[test]
fn the_builder_credit_stays_in_the_manifests_of_the_app() {
    const ROOT: &str = r#"{
        "name": "root", "private": true, "workspaces": ["packages/*"],
        "devDependencies": { "rolldown": "^1" }
    }"#;
    const APP: &str = r#"{
        "name": "app", "private": true, "scripts": { "build": "nitro build" },
        "devDependencies": { "nitro": "^3.0.0", "rolldown": "^1" }
    }"#;
    const LIB: &str =
        r#"{ "name": "lib", "private": true, "devDependencies": { "rolldown": "^1" } }"#;
    let config = ("packages/app/nitro.config.ts", "export default {};");
    let root_config = ("nitro.config.ts", "export default {};");
    let nitro_root = ROOT.replace(
        r#""devDependencies": {"#,
        r#""devDependencies": { "nitro": "^3.0.0","#,
    );
    let packages = [
        ("packages/app/package.json", APP),
        ("packages/lib/package.json", LIB),
    ];
    for (root, configs) in [
        (ROOT, &[][..]),
        (ROOT, &[config]),
        (&nitro_root, &[]),
        (&nitro_root, &[config, root_config]),
    ] {
        let mut files = vec![("package.json", root)];
        files.extend(packages);
        files.extend(configs);
        assert_eq!(
            unused_dev_dependencies(&files),
            ["packages/lib/package.json:rolldown"],
            "{root} {configs:?}"
        );
    }
}

/// A root script can name the directory of the app. The config of that
/// directory selects the builder, for a workspace package and for a directory
/// without a manifest.
#[test]
fn a_root_script_uses_the_config_of_the_app_that_it_names() {
    const APP: (&str, &str) = (
        "packages/app/package.json",
        r#"{ "name": "app", "private": true }"#,
    );
    const ROLLUP: (&str, &str) = (
        "packages/app/nitro.config.ts",
        "export default { builder: 'rollup' };",
    );
    for (script, files, unused) in [
        (
            "nitro build --dir packages/app",
            &[APP, ROLLUP][..],
            "rolldown",
        ),
        ("nitro build packages/app", &[ROLLUP], "rolldown"),
        ("nitro build --dir packages/app", &[APP], "rollup"),
        ("nitro build packages/app", &[], "rollup"),
    ] {
        let manifest = format!(
            r#"{{
                "name": "root", "private": true, "workspaces": ["packages/*"],
                "scripts": {{ "build": "{script}" }},
                "devDependencies": {{ "nitro": "^3.0.0", "rolldown": "^1", "rollup": "^4" }}
            }}"#
        );
        let mut project = vec![("package.json", manifest.as_str())];
        project.extend(files);
        assert_eq!(
            unused_dev_dependencies(&project),
            [format!("package.json:{unused}")],
            "{script} {files:?}"
        );
    }
}
