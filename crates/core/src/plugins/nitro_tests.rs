use super::*;

/// The entry patterns of `source` in `config_name`, for a project that holds
/// the empty `files`.
fn entries(config_name: &str, source: &str, files: &[&str]) -> (PluginResult, Vec<String>) {
    let dir = tempfile::tempdir().expect("create tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonicalize tempdir");
    for file in files.iter().chain([&config_name]) {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create parent dir");
        std::fs::write(path, "").expect("write file");
    }
    let result = NitroPlugin.resolve_fixture(&root.join(config_name), source, &root);
    let patterns = result
        .entry_patterns
        .iter()
        .map(|rule| rule.pattern.clone())
        .collect();
    (result, patterns)
}

#[test]
fn server_dir_replaces_the_default_scan_directories() {
    let ext = scan_extensions!();
    for (server_dir, prefix) in [
        (r#"".""#, ""),
        (r#""./""#, ""),
        (r#""""#, ""),
        ("true", "server/"),
        (r#""src/backend/""#, "src/backend/"),
        (r#""app[1]""#, "app[[]1[]]/"),
    ] {
        let source = format!("export default {{ serverDir: {server_dir} }};");
        let (result, patterns) = entries("nitro.config.ts", &source, &[]);
        assert!(result.replace_entry_patterns, "{server_dir}");
        assert_eq!(
            patterns,
            [
                format!("{prefix}api/**/*.{ext}"),
                format!("{prefix}routes/**/*.{ext}"),
                format!("{prefix}middleware/**/*.{ext}"),
                format!("{prefix}plugins/**/*.{ext}"),
                format!("{prefix}modules/*.{ext}"),
                format!("{prefix}modules/*/index.{ext}"),
            ],
            "{server_dir}"
        );
    }
}

#[test]
fn server_dir_that_is_disabled_or_outside_the_package_scans_nothing() {
    for server_dir in ["false", r#""/outside""#, r#""../shared""#] {
        let source = format!("export default {{ serverDir: {server_dir} }};");
        let (result, patterns) = entries("nitro.config.ts", &source, &["server.ts"]);
        assert_eq!(patterns, ["server.ts"], "{server_dir}");
        assert!(result.replace_entry_patterns, "{server_dir}");

        let source = format!("export default {{ serverDir: {server_dir}, serverEntry: false }};");
        let (result, patterns) = entries("nitro.config.ts", &source, &["server.ts"]);
        assert!(patterns.is_empty(), "{server_dir}: {patterns:?}");
        assert!(!result.is_empty(), "the registry must apply the result");
    }
}

#[test]
fn server_entry_follows_the_directory_and_extension_order_of_nitro() {
    let detect = |server_dir: Option<&str>, files: &[&str]| {
        let dir = tempfile::tempdir().expect("create tempdir");
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
            std::fs::write(path, "").expect("write file");
        }
        detect_server_entry(dir.path(), server_dir, "")
    };
    let backend = Some("src/backend");
    for (server_dir, files, expected) in [
        (None, &["server.js", "server.ts"][..], Some("server.ts")),
        (
            None,
            &["server.js", "server.node.ts"],
            Some("server.node.ts"),
        ),
        (None, &["server.jsx"], Some("server.jsx")),
        (None, &["server.cjs", "server.cts"], None),
        (None, &["src/backend/server.ts"], None),
        (
            backend,
            &["server.ts", "src/backend/server.jsx"],
            Some("src/backend/server.jsx"),
        ),
        (backend, &["server.ts"], Some("server.ts")),
    ] {
        assert_eq!(detect(server_dir, files).as_deref(), expected, "{files:?}");
    }
}

#[test]
fn only_the_config_that_nitro_loads_counts() {
    let source = r#"{ "serverDir": "backend" }"#;
    let (_, patterns) = entries("nitro.config.json", source, &[]);
    assert!(patterns.iter().any(|p| p.starts_with("backend/plugins/")));

    let (result, _) = entries("nitro.config.json", source, &["nitro.config.ts"]);
    assert!(result.is_empty(), "nitro.config.ts has the higher priority");
}

#[test]
fn modules_that_the_config_names_are_entries() {
    let (result, patterns) = entries(
        "nitro.config.ts",
        r#"export default {
            serverEntry: { handler: "./src/entry.ts" },
            serverDir: false,
            experimental: { tasks: true },
            scanDirs: ["extra"],
            routesDir: "pages",
            handlers: [{ route: "/a", handler: "./handlers/a.ts" }],
            plugins: ["./setup.ts"],
            routes: { "/b": "./handlers/b.ts", "/c": { handler: "./handlers/c.ts" } },
            modules: ["nitro-package", "./local-module.ts"],
        };"#,
        &["server.ts"],
    );
    let ext = scan_extensions!();
    for expected in [
        "src/entry.ts",
        "handlers/a.ts",
        "handlers/b.ts",
        "handlers/c.ts",
        "setup.ts",
        "local-module.ts",
        &format!("extra/pages/**/*.{ext}"),
        &format!("extra/tasks/**/*.{ext}"),
    ] {
        assert!(
            patterns.iter().any(|p| p == expected),
            "{expected}: {patterns:?}"
        );
    }
    for unexpected in ["server.ts", "nitro-package"] {
        assert!(!patterns.iter().any(|p| p == unexpected), "{unexpected}");
    }
    assert!(result.replace_entry_patterns);
}

/// Whether a Nitro 3 config keeps the static scan directories.
#[test]
fn only_a_config_that_can_set_server_dir_keeps_the_defaults() {
    const MANIFEST: &str = r#"{ "devDependencies": { "nitro": "^3.0.0" } }"#;
    for (name, source, other_file, keeps) in [
        ("nitro.config.ts", "export default {};", None, false),
        (
            "nitro.config.ts",
            "import { defineConfig } from 'nitro'; export default defineConfig({ preset: 'node' });",
            None,
            false,
        ),
        ("nitro.config.json", "{}", None, false),
        (
            "nitro.config.ts",
            "export default {};",
            Some("vite.config.ts"),
            true,
        ),
        (
            "nitro.config.ts",
            "export default {};",
            Some(".config/nitro.ts"),
            true,
        ),
        (
            "nitro.config.ts",
            "export default {};",
            Some(".nitrorc"),
            true,
        ),
        (
            "nitro.config.ts",
            "export default { serverDir: process.env.DIR };",
            None,
            true,
        ),
        (
            "nitro.config.ts",
            "export default { ...shared };",
            None,
            true,
        ),
        (
            "nitro.config.ts",
            "export default { extends: './base' };",
            None,
            true,
        ),
        (
            "nitro.config.ts",
            "export default { $production: { serverDir: '.' } };",
            None,
            true,
        ),
        (
            "nitro.config.ts",
            "export default createConfig();",
            None,
            true,
        ),
    ] {
        let dir = tempfile::tempdir().expect("create tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonicalize tempdir");
        std::fs::write(root.join("package.json"), MANIFEST).expect("write manifest");
        if let Some(file) = other_file {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
            std::fs::write(path, "").expect("write file");
        }
        let result = NitroPlugin.resolve_fixture(&root.join(name), source, &root);
        assert_eq!(
            !result.replace_entry_patterns, keeps,
            "{source} {other_file:?}"
        );
    }
}
