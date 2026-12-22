//! Nitro server entry, scan directories and config selection.

use super::common::{create_config, create_production_config};

const NITRO: &str =
    r#"{ "name": "app", "private": true, "devDependencies": { "nitro": "^3.0.0" } }"#;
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
    let cases: [(&str, &str, &[&str]); 6] = [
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
            &["routes/drop.mjs"],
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
        for file in ["plugins/wrong.ts", "zzz/lib/orphan.ts"] {
            assert!(unused.contains(&file.to_owned()), "{nested}: {unused:?}");
        }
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
