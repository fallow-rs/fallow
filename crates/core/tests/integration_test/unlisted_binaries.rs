use super::common::{create_config, create_production_config, fixture_path};

fn reported(config: &fallow_config::ResolvedConfig) -> Vec<(String, Vec<(String, u32)>)> {
    let results = crate::run(config).expect("analysis should succeed");
    results
        .unlisted_binaries
        .iter()
        .map(|finding| {
            let sites = finding
                .binary
                .used_in
                .iter()
                .map(|site| {
                    let path = site
                        .path
                        .strip_prefix(&config.root)
                        .unwrap_or(&site.path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    (path, site.line)
                })
                .collect();
            (finding.binary.binary_name.clone(), sites)
        })
        .collect()
}

fn sites(entries: &[(&str, u32)]) -> Vec<(String, u32)> {
    entries
        .iter()
        .map(|(path, line)| ((*path).to_string(), *line))
        .collect()
}

#[test]
fn reports_binaries_that_no_package_provides() {
    let mut config = create_config(fixture_path("unlisted-binaries"));
    config.ignore_binaries = fallow_config::IgnoreDependencyMatcher::compile(&["custom-*".into()]);

    assert_eq!(
        reported(&config),
        vec![
            (
                "gnome-extensions".to_string(),
                sites(&[("package.json", 7)])
            ),
            ("hyprctl".to_string(), sites(&[("src/index.ts", 3)])),
            ("loop-tool".to_string(), sites(&[("package.json", 15)])),
            ("nub-exec-tool".to_string(), sites(&[("package.json", 17)])),
            ("subshell-tool".to_string(), sites(&[("package.json", 16)])),
            ("tailscale".to_string(), sites(&[("src/index.ts", 4)])),
        ]
    );
}

#[test]
fn ignore_binaries_entries_and_the_rule_severity_apply() {
    let config = create_config(fixture_path("unlisted-binaries"));
    let names: Vec<String> = reported(&config)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert!(names.contains(&"custom-ignored".to_string()), "{names:?}");

    let mut off = create_config(fixture_path("unlisted-binaries"));
    off.rules.unlisted_binaries = fallow_config::Severity::Off;
    assert!(reported(&off).is_empty());
}

/// A root with `node_modules`, a `run-root` script whose binary nothing
/// provides, and a `docs` project with its own `package.json` and
/// `yarn.lock` whose `build` script runs `docusaurus`.
fn write_nested_project(root: &std::path::Path, docs_installed: bool) {
    let write = |path: &str, content: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };
    write(
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"],"scripts":{"run-root":"hyprctl reload"}}"#,
    );
    write("node_modules/.keep", "");
    write("packages/app/package.json", r#"{"name":"app"}"#);
    write(
        "docs/package.json",
        r#"{"name":"docs","private":true,"scripts":{"build":"docusaurus build"},"dependencies":{"@docusaurus/core":"3.10.0"}}"#,
    );
    write("docs/yarn.lock", "# yarn lockfile v1\n");
    if docs_installed {
        write("docs/node_modules/.keep", "");
    }
}

/// The root install does not link the binaries of a nested project with its
/// own lockfile, so the check cannot judge `docusaurus` before that project
/// is installed (issue #5625).
#[test]
fn skips_the_scripts_of_an_uninstalled_nested_project() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_nested_project(dir.path(), false);
    let names: Vec<String> = reported(&create_config(dir.path().to_path_buf()))
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, vec!["hyprctl".to_string()]);
}

#[test]
fn checks_the_scripts_of_an_installed_nested_project() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_nested_project(dir.path(), true);
    let names: Vec<String> = reported(&create_config(dir.path().to_path_buf()))
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, vec!["docusaurus".to_string(), "hyprctl".to_string()]);
}

/// The root install links the binaries of a declared member, so a stray
/// lockfile in the member does not stop the check.
#[test]
fn checks_a_declared_member_with_a_stray_lockfile() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_nested_project(dir.path(), false);
    std::fs::write(
        dir.path().join("packages/app/package.json"),
        r#"{"name":"app","scripts":{"cli":"tailscale up"}}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("packages/app/package-lock.json"), "{}").unwrap();
    let names: Vec<String> = reported(&create_config(dir.path().to_path_buf()))
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, vec!["hyprctl".to_string(), "tailscale".to_string()]);
}

/// `start-server-and-test` runs a script when an argument has its name, and a
/// command in all other cases. Each package has its own script names.
fn write_server_test_project(root: &std::path::Path) {
    let write = |path: &str, content: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };
    write("node_modules/.keep", "");
    write(
        "package.json",
        r#"{
  "name": "root",
  "private": true,
  "main": "src/index.js",
  "workspaces": ["packages/*"],
  "scripts": {
    "dev": "vite",
    "test:e2e": "cypress run",
    "test": "start-server-and-test dev http://localhost:3000 test:e2e",
    "servers": "server-test dev 3000 test:e2e 4000 missing-tool",
    "smoke": "start-server-and-test dev 8080",
    "smoke:get": "start-server-and-test dev http-get:8080",
    "web:cd": "cd packages/web && start-server-and-test serve 3000 cd-tool",
    "web:filter": "pnpm --filter web exec start-server-and-test serve 3000 filter-tool",
    "web:all": "pnpm -r exec start-server-and-test serve 3000 all-tool",
    "tool": "hyprctl reload",
    "tool:now": "npm run tool -- --now"
  },
  "devDependencies": { "cypress": "1.0.0", "start-server-and-test": "1.0.0", "vite": "1.0.0" }
}
"#,
    );
    write(
        "packages/web/package.json",
        r#"{
  "name": "web",
  "scripts": {
    "serve": "vite",
    "ci": "start-server-and-test serve 3000 test:e2e"
  }
}
"#,
    );
    write(
        "src/index.js",
        "import { execSync } from \"node:child_process\";\nexecSync(\"start-server-and-test dev 3000 test:e2e\");\n",
    );
}

#[test]
fn script_names_of_a_server_test_are_not_binaries() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_server_test_project(dir.path());
    assert_eq!(
        reported(&create_config(dir.path().to_path_buf())),
        vec![
            ("all-tool".to_string(), sites(&[("package.json", 15)])),
            ("cd-tool".to_string(), sites(&[("package.json", 13)])),
            ("filter-tool".to_string(), sites(&[("package.json", 14)])),
            ("hyprctl".to_string(), sites(&[("package.json", 16)])),
            ("missing-tool".to_string(), sites(&[("package.json", 10)])),
            // The package `web` has no script with this name.
            (
                "test:e2e".to_string(),
                sites(&[("packages/web/package.json", 5)])
            ),
        ]
    );
    // A production run skips the scripts, but it still knows their names.
    assert!(reported(&create_production_config(dir.path().to_path_buf())).is_empty());
}
