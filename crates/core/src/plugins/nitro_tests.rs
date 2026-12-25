use super::*;
use crate::plugins::CompiledPathRule;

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

/// A project on disk with a `nitro` 3 manifest that declares every builder.
fn builder_project(scripts: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let manifest = format!(
        r#"{{ "scripts": {scripts}, "dependencies": {{ "nitro": "^3.0.0" }}, "devDependencies":
        {{ "rolldown": "1", "rollup": "4", "@rspack/core": "1", "vite": "8" }} }}"#
    );
    project(&manifest, files)
}

fn project(manifest: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("create tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonicalize tempdir");
    for (name, source) in files.iter().chain([&("package.json", manifest)]) {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
        std::fs::write(path, source).expect("write file");
    }
    (dir, root)
}

fn credited(result: &PluginResult) -> Vec<&str> {
    result
        .package_referenced_dependencies
        .iter()
        .map(|(_, name)| name.as_str())
        .collect()
}

const EVERY_BUILDER: &[&str] = &["@rspack/core", "rolldown", "rollup"];
const NITRO_VITE_CONFIG: (&str, &str) =
    ("vite.config.ts", "export default { plugins: [nitro()] };");

#[test]
fn config_selects_the_credited_builder() {
    for (source, other_file, expected) in [
        ("export default {};", None, &["rolldown"][..]),
        (
            "import { defineConfig } from 'nitro'; export default defineConfig({ serverDir: '.' });",
            None,
            &["rolldown"],
        ),
        (
            "export default { builder: 'rolldown' };",
            None,
            &["rolldown"],
        ),
        ("export default { builder: 'rollup' };", None, &["rollup"]),
        (
            "export default { builder: 'rspack' };",
            None,
            &["@rspack/core"],
        ),
        ("export default { builder: 'vite' };", None, &[]),
        ("export default { builder: 'bun' };", None, &[]),
        ("export default { builder: false };", None, &[]),
        ("export default {};", Some(NITRO_VITE_CONFIG), &[]),
        (
            "export default {};",
            Some(("vite.config.ts", "export default {};")),
            &["rolldown"],
        ),
        (
            "export default { builder: 'rolldown' };",
            Some(NITRO_VITE_CONFIG),
            &["rolldown"],
        ),
        (
            "export default { builder: process.env.B };",
            None,
            EVERY_BUILDER,
        ),
        ("export default { ...shared };", None, EVERY_BUILDER),
        ("export default { extends: './base' };", None, EVERY_BUILDER),
        (
            "export default { builder: false, $production: { builder: 'rollup' } };",
            None,
            EVERY_BUILDER,
        ),
        ("export default {};", Some((".nitrorc", "")), EVERY_BUILDER),
        (
            "export default {};",
            Some((".config/nitro.ts", "")),
            EVERY_BUILDER,
        ),
        (
            "export default { builder: 'rollup' };",
            Some((".nitrorc", "")),
            &["rollup"],
        ),
    ] {
        let (_dir, root) = builder_project("{}", other_file.as_slice());
        let result = NitroPlugin.resolve_fixture(&root.join("nitro.config.ts"), source, &root);
        assert_eq!(credited(&result), expected, "{source} {other_file:?}");
    }
}

/// The package.json hook decides only when no config that the plugin reads
/// exists, so the two hooks never decide for the same app.
#[test]
fn package_json_selects_the_builder_without_a_read_config() {
    for (files, expected) in [
        (&[][..], &["rolldown"][..]),
        (&[NITRO_VITE_CONFIG], &[]),
        (&[(".nitrorc", "")], EVERY_BUILDER),
        (&[("nitro.config.yaml", "")], EVERY_BUILDER),
        (&[("nitro.config.ts", "")], &[]),
        (
            &[("nitro.config.json", "{}"), ("nitro.config.yaml", "")],
            &[],
        ),
    ] {
        let (_dir, root) = builder_project("{}", files);
        let pkg = project_read::package_json(&root, &root).expect("read manifest");
        let result = NitroPlugin.resolve_package_json(&pkg, &root);
        assert_eq!(credited(&result), expected, "{files:?}");
    }
}

/// Assert the credit of an app with `scripts`, and with `config` as its
/// `nitro.config.ts`.
fn assert_script_credit(
    scripts: &str,
    config: Option<&str>,
    files: &[(&str, &str)],
    expected: &[&str],
) {
    let (_dir, root) = builder_project(scripts, files);
    let result = if let Some(source) = config {
        NitroPlugin.resolve_fixture(&root.join("nitro.config.ts"), source, &root)
    } else {
        let pkg = project_read::package_json(&root, &root).expect("read manifest");
        NitroPlugin.resolve_package_json(&pkg, &root)
    };
    assert_eq!(credited(&result), expected, "{scripts} {files:?}");
}

#[test]
fn scripts_select_the_builder_of_each_command() {
    let config = Some("export default { builder: 'rspack' };");
    for (scripts, config, files, expected) in [
        (
            r#"{ "build": "NITRO_BUILDER=rollup nitro build", "preview": "nitro preview" }"#,
            None,
            &[][..],
            &["rollup"][..],
        ),
        (
            r#"{ "build": "cross-env NITRO_BUILDER='rollup' nitro build" }"#,
            None,
            &[],
            &["rollup"],
        ),
        (
            r#"{ "build": "export NITRO_BUILDER=rollup && nitro build" }"#,
            None,
            &[],
            &["rollup"],
        ),
        (
            r#"{ "build": "NITRO_BUILDER=false nitro build" }"#,
            None,
            &[],
            &[],
        ),
        (
            r#"{ "build": "NITRO_BUILDER=$BUILDER nitro build" }"#,
            None,
            &[],
            EVERY_BUILDER,
        ),
        (
            r#"{ "dev": "nitro dev", "build": "NITRO_BUILDER=rollup nitro build" }"#,
            None,
            &[],
            &["rolldown", "rollup"],
        ),
        (
            r#"{ "build": "NITRO_BUILDER=rollup nitro build" }"#,
            config,
            &[],
            &["@rspack/core"],
        ),
        (
            r#"{ "build": "npx nitro build --builder rollup" }"#,
            config,
            &[],
            &["rollup"],
        ),
        (
            r#"{ "build": "nitro build --builder=rollup" }"#,
            None,
            &[],
            &["rollup"],
        ),
        (
            r#"{ "build": "nitro build" }"#,
            None,
            &[NITRO_VITE_CONFIG],
            &[],
        ),
        (
            r#"{ "dev": "nitro dev", "build": "nitro build" }"#,
            None,
            &[NITRO_VITE_CONFIG],
            &["rolldown"],
        ),
    ] {
        assert_script_credit(scripts, config, files, expected);
    }
}

#[test]
fn a_command_can_ignore_the_configured_builder() {
    let config = Some("export default { builder: 'rolldown' };");
    for (scripts, config, files, expected) in [
        // `nitro serve` and `nitro start` run the sources without a builder.
        (r#"{ "start": "nitro serve" }"#, None, &[][..], &[][..]),
        (r#"{ "start": "nitro start --dev" }"#, config, &[], &[]),
        // The `nitro()` plugin replaces the `builder` option.
        (
            r#"{ "dev": "vite", "build": "vite build --mode production" }"#,
            config,
            &[NITRO_VITE_CONFIG],
            &[],
        ),
        (
            r#"{ "dev": "pnpm vite dev", "build": "nitro build" }"#,
            config,
            &[NITRO_VITE_CONFIG],
            &["rolldown"],
        ),
        (
            r#"{ "build": "vite build" }"#,
            config,
            &[("vite.config.ts", "export default {};")],
            &["rolldown"],
        ),
        // `nitro dev` has no `--builder` flag. `nitro deploy` has it.
        (
            r#"{ "dev": "nitro dev --builder rollup" }"#,
            None,
            &[],
            &["rolldown"],
        ),
        (
            r#"{ "deploy": "nitro deploy --builder rollup -- --builder rspack" }"#,
            None,
            &[],
            &["rollup"],
        ),
    ] {
        assert_script_credit(scripts, config, files, expected);
    }
}

/// An assignment before a command applies to that command only.
#[test]
fn only_an_exported_variable_applies_to_later_commands() {
    for (script, expected) in [
        (
            "NITRO_BUILDER=rollup nitro build && nitro build",
            &["rolldown", "rollup"][..],
        ),
        ("NITRO_BUILDER=rollup && nitro build", &["rolldown"]),
        (
            "export NITRO_BUILDER=rollup && NITRO_BUILDER=rspack nitro build && nitro build",
            &["@rspack/core", "rollup"],
        ),
        ("set NITRO_BUILDER=rollup&& nitro build", &["rollup"]),
        (
            "export NITRO_BUILDER=rollup && npm run build:app",
            &["rollup"],
        ),
    ] {
        let scripts = format!(r#"{{ "build": "{script}" }}"#);
        assert_script_credit(&scripts, None, &[], expected);
    }
}

/// A script in the root manifest can run an app in another directory. The
/// config of that directory selects the builder.
#[test]
fn a_directory_argument_selects_the_app() {
    const RSPACK: (&str, &str) = (
        "packages/app/nitro.config.ts",
        "export default { builder: 'rspack' };",
    );
    const VITE: (&str, &str) = (
        "packages/app/vite.config.ts",
        "export default { plugins: [nitro()] };",
    );
    for (script, files, expected) in [
        ("nitro build --dir packages/app", &[RSPACK][..], &[][..]),
        ("nitro build --dir=./packages/app/", &[RSPACK], &[]),
        (
            "nitro build --preset node packages/app > log",
            &[RSPACK],
            &[],
        ),
        ("vite build packages/app", &[VITE], &[]),
        // `--dir` wins over the positional argument.
        ("nitro build . --dir packages/app", &[RSPACK], &[]),
        ("nitro build --preset node > log", &[RSPACK], &["rolldown"]),
        ("nitro build --dir $APP", &[RSPACK], &["rolldown"]),
        (
            "nitro build --dir packages/app && nitro build",
            &[RSPACK],
            &["rolldown"],
        ),
        // No config exists in the directory, so no config hook runs for it.
        ("nitro build --dir packages/app", &[], &["rolldown"]),
        (
            "nitro build packages/app --builder rollup",
            &[],
            &["rollup"],
        ),
    ] {
        let scripts = format!(r#"{{ "build": "{script}" }}"#);
        let (_dir, root) = builder_project(&scripts, files);
        let pkg = project_read::package_json(&root, &root).expect("read manifest");
        let result = NitroPlugin.resolve_package_json(&pkg, &root);
        assert_eq!(credited(&result), expected, "{script} {files:?}");
    }
}

/// The candidates that an entry rule of `result` keeps alive.
fn matched<'a>(result: &PluginResult, candidates: &[&'a str]) -> Vec<&'a str> {
    let rules: Vec<_> = result
        .entry_patterns
        .iter()
        .map(|rule| CompiledPathRule::for_entry_rule(rule, "test").expect("valid pattern"))
        .collect();
    candidates
        .iter()
        .filter(|path| rules.iter().any(|rule| rule.matches(path)))
        .copied()
        .collect()
}

#[test]
fn nitro_two_scans_the_source_directory_and_imports_utilities() {
    const FILES: &[&str] = &[
        "plugins/a.ts",
        "plugins/a.test.ts",
        "tasks/a.ts",
        "modules/a/b/c.ts",
        "utils/deep/a.ts",
        "services/a.ts",
        "services/draft.ts",
        "services/deep/a.ts",
        "src/plugins/a.ts",
        "src/extra/plugins/a.ts",
        "extra/plugins/a.ts",
        "extra/services/a.ts",
    ];
    for (nitro, options, expected) in [
        (
            "nitropack",
            "",
            &[
                "plugins/a.ts",
                "plugins/a.test.ts",
                "modules/a/b/c.ts",
                "utils/deep/a.ts",
            ][..],
        ),
        (
            "nitropack",
            "imports: false, experimental: { tasks: true }, ignore: ['**/*.test.ts']",
            &["plugins/a.ts", "tasks/a.ts", "modules/a/b/c.ts"],
        ),
        (
            "nitropack",
            "srcDir: 'src', scanDirs: ['extra'], imports: { dirs: ['services'] }",
            &[
                "services/a.ts",
                "services/draft.ts",
                "src/plugins/a.ts",
                "src/extra/plugins/a.ts",
            ],
        ),
        (
            "nitropack",
            "ignore: ['plugins', 'modules'],
             imports: { dirs: ['services', '!services/draft.ts', '!utils/deep'] }",
            &["services/a.ts"],
        ),
        (
            "nitropack",
            "srcDir: 'src', imports: { dirs: ['services'], dirsScanOptions: { cwd: 'extra' } }",
            &["src/plugins/a.ts", "extra/services/a.ts"],
        ),
        ("nitro", "imports: { dirs: ['services'] }", &[]),
    ] {
        let manifest = format!(r#"{{ "dependencies": {{ "{nitro}": "*" }} }}"#);
        let (_dir, root) = project(&manifest, &[]);
        let source = format!("export default defineNitroConfig({{ {options} }});");
        let result = NitroPlugin.resolve_fixture(&root.join("nitro.config.ts"), &source, &root);
        assert_eq!(matched(&result, FILES), expected, "{nitro}: {options}");
    }
}

/// `nitro build apps/web` runs in the package above, unless the app is a
/// package with its own scripts.
#[test]
fn an_import_directory_starts_at_the_package_that_runs_the_app() {
    const FILES: &[&str] = &["services/a.ts", "apps/web/services/a.ts"];
    let manifest = r#"{ "dependencies": { "nitropack": "^2" } }"#;
    for (files, expected) in [
        (&[][..], &["services/a.ts"][..]),
        (
            &[("apps/web/package.json", manifest)],
            &["apps/web/services/a.ts"],
        ),
    ] {
        let (_dir, root) = project(manifest, files);
        let result = NitroPlugin.resolve_fixture(
            &root.join("apps/web/nitro.config.ts"),
            "export default defineNitroConfig({ imports: { dirs: ['services'] } });",
            &root,
        );
        assert_eq!(matched(&result, FILES), expected, "{files:?}");
    }
}

#[test]
fn nitro_two_without_a_config_scans_the_apps_that_the_scripts_run() {
    const FILES: &[&str] = &[
        "plugins/a.ts",
        "utils/a.ts",
        "other/a.ts",
        "apps/web/plugins/a.ts",
    ];
    let package: &[&str] = &["plugins/a.ts", "utils/a.ts"];
    let web: &[&str] = &["apps/web/plugins/a.ts"];
    for (script, files, expected) in [
        ("nitropack build", &[][..], package),
        ("npx nitro dev --port 3000", &[], package),
        ("nitro prepare", &[], package),
        ("nitro build apps/web", &[], web),
        ("cd apps/web && nitro build", &[], web),
        ("echo nitro build", &[], &[]),
        ("tsc", &[], &[]),
        ("nitro build", &[("nitro.config.ts", "")], &[]),
    ] {
        let manifest = format!(
            r#"{{ "scripts": {{ "build": "{script}" }}, "devDependencies": {{ "nitropack": "^2" }} }}"#
        );
        let (_dir, root) = project(&manifest, files);
        let pkg = PackageJson::parse(&manifest).expect("parse manifest");
        let result = NitroPlugin.resolve_package_json(&pkg, &root);
        assert_eq!(matched(&result, FILES), expected, "{script}");
    }
}
