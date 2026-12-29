//! The config load contract of the CLI: the error text and the exit code of a
//! config that does not load, the `loaded config` line, the order of the env
//! overrides, the workspace diagnostics notice, the refusal of remote
//! `extends`, and the production mode of each analysis.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use fallow_config::FallowConfig;

use crate::common::{CommandOutput, fallow_bin, git, parse_json, scrub_analysis_env};

/// The commands that load the config through the main CLI loader.
const ANALYSIS_COMMANDS: &[&[&str]] = &[
    &[],
    &["dead-code"],
    &["duplication"],
    &["health"],
    &["audit", "--base", "HEAD"],
    &["project", "info"],
    &["flags"],
    &["security"],
];

/// The duplicated block of the production fixture. Production mode leaves
/// the story file out of the duplication analysis.
fn duplicated_block(name: &str) -> String {
    let mut block = format!("export function {name}(items: number[]): number {{\n");
    for i in 0..12 {
        writeln!(
            block,
            "  const v{i} = items.map((item) => item * {i} + items.length).filter((item) => item > {i}).reduce((acc, item) => acc + item, 0);"
        )
        .unwrap();
    }
    block.push_str("  return v0 + v11;\n}\n");
    block
}

/// A git project with one signal per analysis:
/// - dead code: an unused dev dependency, which production mode does not report;
/// - health: a complex test file, which production mode leaves out;
/// - duplication: a story file that copies a source file.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"config-load","main":"src/index.ts","devDependencies":{"left-pad":"1.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    let mut complex =
        String::from("export function complexTest(n: number): number {\n  let total = 0;\n");
    for i in 1..=25 {
        writeln!(complex, "  if (n > {i}) total++;").unwrap();
    }
    complex.push_str("  return total;\n}\n");
    std::fs::write(root.join("src/complex.test.ts"), complex).unwrap();
    std::fs::write(root.join("src/copy.ts"), duplicated_block("blockCopy")).unwrap();
    std::fs::write(
        root.join("src/copy.stories.ts"),
        duplicated_block("storyCopy"),
    )
    .unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(
        root,
        &["-c", "commit.gpgsign=false", "commit", "-m", "init", "-q"],
    );
    dir
}

fn canonical_root(dir: &tempfile::TempDir) -> PathBuf {
    dunce::canonicalize(dir.path()).expect("canonical root")
}

/// Run fallow in `root` with `args` and `envs`. The production variables of
/// the parent process do not reach the run.
fn run(root: &Path, args: &[&str], envs: &[(&str, &str)]) -> CommandOutput {
    let root_arg = root.to_str().expect("UTF-8 root");
    run_in(root, &with_args(args, &["--root", root_arg]), envs)
}

/// Run fallow in the directory `cwd` with `args` only.
fn run_in(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> CommandOutput {
    let mut cmd = Command::new(fallow_bin());
    cmd.env("RUST_LOG", "").env("NO_COLOR", "1");
    scrub_analysis_env(&mut cmd);
    for name in [
        "FALLOW_PRODUCTION",
        "FALLOW_PRODUCTION_DEAD_CODE",
        "FALLOW_PRODUCTION_HEALTH",
        "FALLOW_PRODUCTION_DUPLICATION",
        "FALLOW_MAX_FILE_SIZE",
        "FALLOW_CACHE_DIR",
        "FALLOW_CACHE_MAX_SIZE",
        "FALLOW_FORMAT",
        "FALLOW_QUIET",
    ] {
        cmd.env_remove(name);
    }
    cmd.envs(envs.iter().copied()).current_dir(cwd).args(args);
    let output = cmd.output().expect("run fallow");
    CommandOutput::from_process(output)
}

fn with_args<'a>(command: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
    command.iter().chain(extra).copied().collect()
}

fn json_error(message: &str) -> String {
    serde_json::json!({ "protocol_version": 1, "schema_version": 1, "type_aware": {"enabled":false, "version":null}, "error": true, "message": message, "exit_code": 2 }).to_string()
}

/// Each analysis command prints `message` once and exits 2: on stderr in
/// human mode, and as a JSON error object on stdout in JSON mode.
fn assert_config_error(root: &Path, extra: &[&str], message: &str) {
    for command in ANALYSIS_COMMANDS {
        let args = with_args(command, extra);
        let human = run(root, &args, &[]);
        assert_eq!(human.code, 2, "{args:?}: {}", human.stderr);
        assert_eq!(human.stdout, "", "{args:?}");
        assert_eq!(human.stderr, format!("Error: {message}\n"), "{args:?}");

        let json_args = with_args(&args, &["--format", "json"]);
        let json = run(root, &json_args, &[]);
        assert_eq!(json.code, 2, "{json_args:?}: {}", json.stderr);
        assert_eq!(
            json.stdout,
            format!("{}\n", json_error(message)),
            "{json_args:?}"
        );
        assert_eq!(json.stderr, "", "{json_args:?}");
    }

    let config = run(root, &with_args(&["config", "show"], extra), &[]);
    assert_eq!(config.code, 2, "config: {}", config.stderr);
    assert_eq!(
        config.stdout,
        format!("{}\n", json_error(message)),
        "config"
    );
    assert_eq!(config.stderr, "", "config");
}

#[test]
fn a_discovered_config_with_a_syntax_error_stops_each_command() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(root.join(".fallowrc.json"), "{ \"rules\": \n").unwrap();
    let message = FallowConfig::find_and_load(&root).expect_err("syntax error");
    assert_config_error(&root, &[], &message);
}

#[test]
fn an_explicit_config_that_does_not_load_names_its_path() {
    let dir = project();
    let root = canonical_root(&dir);
    let broken = root.join("broken.json");
    std::fs::write(&broken, r#"{ "production": "yes" }"#).unwrap();
    let missing = root.join("missing.json");
    for path in [&broken, &missing] {
        let cause = FallowConfig::load(path).expect_err("does not load");
        let message = format!("failed to load config '{}': {cause}", path.display());
        assert_config_error(&root, &["--config", path.to_str().unwrap()], &message);
    }

    // The CLI reads a separate value that starts with a dash as an option.
    let file = root.join("-v3.json");
    std::fs::write(&file, r#"{"rules":{"unused-exports":"warn"}}"#).unwrap();
    let command = "fallow migrate v4 --config ./-v3.json";
    let message = format!(
        "failed to load config '-v3.json': unknown rule 'unused-exports' in rules of {}. \
         Use 'unused-export'. Run `{command}` to preview, then `{command} --write`.",
        file.display()
    );
    assert_config_error(&root, &["--config=-v3.json"], &message);
}

#[test]
fn a_migration_command_names_the_project_of_the_run() {
    let dir = project();
    let root = canonical_root(&dir);
    let app = root.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(app.join("package.json"), "{}").unwrap();
    let old = r#"{"rules":{"unused-exports":"warn"}}"#;
    for (name, extra, options) in [
        (".fallowrc.json", &[][..], "--root app"),
        (
            "ci.json",
            &["--config", "app/ci.json"][..],
            "--root app --config ci.json",
        ),
    ] {
        std::fs::write(app.join(name), old).unwrap();
        let args = with_args(&["dead-code", "--root", "app"], extra);
        let failed = run_in(&root, &args, &[]);
        let command = format!("migrate v4 {options} --write");
        assert_eq!(failed.code, 2, "{}", failed.stderr);
        assert!(
            failed.stderr.contains(&format!("then `fallow {command}`.")),
            "{}",
            failed.stderr
        );
        let migrate: Vec<&str> = command.split(' ').collect();
        assert_eq!(run_in(&root, &migrate, &[]).code, 0, "{command}");
        let migrated = std::fs::read_to_string(app.join(name)).unwrap();
        assert!(migrated.contains("\"unused-export\""), "{migrated}");
    }
}

#[test]
fn an_invalid_plugin_file_stops_the_analysis_but_not_the_config_command() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::create_dir_all(root.join(".fallow/plugins")).unwrap();
    std::fs::write(
        root.join(".fallow/plugins/escape.json"),
        r#"{ "name": "escape", "entryPoints": ["../outside/**"] }"#,
    )
    .unwrap();
    for command in ANALYSIS_COMMANDS {
        let output = run(&root, command, &[]);
        assert_eq!(output.code, 2, "{command:?}: {}", output.stderr);
        assert!(
            output
                .stderr
                .starts_with("Error: invalid external plugin definition:\n  - "),
            "{command:?}: {}",
            output.stderr
        );
        assert_eq!(output.stderr.matches("Error: ").count(), 1, "{command:?}");
    }
    let config = run(&root, &["config", "show", "--quiet"], &[]);
    assert_eq!(config.code, 0, "config: {}", config.stderr);
}

fn loaded_config_lines(output: &CommandOutput) -> Vec<&str> {
    output
        .stderr
        .lines()
        .filter(|line| line.starts_with("loaded config: "))
        .collect()
}

#[test]
fn the_loaded_config_line_prints_once_in_human_mode_only() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(root.join(".fallowrc.json"), "{}").unwrap();
    let expected = format!("loaded config: {}", root.join(".fallowrc.json").display());

    for command in ANALYSIS_COMMANDS {
        let human = run(&root, command, &[]);
        assert!(
            human.code == 0 || human.code == 1,
            "{command:?}: {}",
            human.stderr
        );
        // `fallow project info` loads the config in quiet mode.
        let lines: &[&str] = if command == &["project", "info"] {
            &[]
        } else {
            &[expected.as_str()]
        };
        assert_eq!(loaded_config_lines(&human), lines, "{command:?}");

        let quiet = run(&root, &with_args(command, &["--quiet"]), &[]);
        assert_eq!(
            loaded_config_lines(&quiet),
            Vec::<&str>::new(),
            "{command:?}"
        );

        let json = run(&root, &with_args(command, &["--format", "json"]), &[]);
        assert_eq!(
            loaded_config_lines(&json),
            Vec::<&str>::new(),
            "{command:?}"
        );
    }

    let config = run(&root, &["config", "show"], &[]);
    assert_eq!(config.code, 0, "config: {}", config.stderr);
    assert_eq!(loaded_config_lines(&config), [expected.as_str()], "config");
    let config_quiet = run(&root, &["config", "show", "--quiet"], &[]);
    assert_eq!(loaded_config_lines(&config_quiet), Vec::<&str>::new());
}

#[test]
fn report_from_a_saved_file_loads_the_config_silently() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(root.join(".fallowrc.json"), "{}").unwrap();
    let saved = run(&root, &["dead-code", "--format", "json", "--quiet"], &[]);
    let saved_path = root.join("saved.json");
    std::fs::write(&saved_path, &saved.stdout).unwrap();
    let saved_path = saved_path.to_str().unwrap();
    for format in ["sarif", "markdown", "codeclimate"] {
        let output = run(
            &root,
            &["report", "--from", saved_path, "--format", format],
            &[],
        );
        assert_eq!(output.code, 0, "{format}: {}", output.stderr);
        assert_eq!(loaded_config_lines(&output), Vec::<&str>::new(), "{format}");
    }
}

/// `report --from` reads optional settings from the discovered config. A
/// discovered config that does not load gives the same report as no config,
/// with no stderr text and exit 0.
#[test]
fn report_from_a_saved_file_ignores_a_broken_discovered_config() {
    let dir = project();
    let root = canonical_root(&dir);
    let saved = run(&root, &["dead-code", "--format", "json", "--quiet"], &[]);
    let saved_path = root.join("saved.json");
    std::fs::write(&saved_path, &saved.stdout).unwrap();
    let saved_path = saved_path.to_str().unwrap();
    for format in ["sarif", "markdown", "codeclimate"] {
        let args = ["report", "--from", saved_path, "--format", format];
        let _ = std::fs::remove_file(root.join(".fallowrc.json"));
        let without_config = run(&root, &args, &[]);
        assert_eq!(
            without_config.code, 0,
            "{format}: {}",
            without_config.stderr
        );

        std::fs::write(root.join(".fallowrc.json"), "{ \"rules\": \n").unwrap();
        let broken = run(&root, &args, &[]);
        assert_eq!(broken.code, 0, "{format}: {}", broken.stderr);
        assert_eq!(broken.stderr, "", "{format}");
        assert_eq!(broken.stderr, without_config.stderr, "{format}");
        assert_eq!(broken.stdout, without_config.stdout, "{format}");
    }
}

/// `cache prune` reads `cache.dir` from the config. An explicit config
/// that does not load gives the default cache dir, so prune does not fail.
#[test]
fn audit_cache_prune_ignores_a_config_that_does_not_load() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(root.join("broken.json"), "{ \"rules\": \n").unwrap();
    let scan = tempfile::tempdir().expect("scan root");
    let scan_root = scan.path().to_str().unwrap();
    let envs = [
        ("TMPDIR", scan_root),
        ("TMP", scan_root),
        ("TEMP", scan_root),
    ];
    for config in ["broken.json", "missing.json"] {
        let output = run(
            &root,
            &[
                "config",
                "cache",
                "prune",
                "--dry-run",
                "--format",
                "json",
                "--config",
                config,
            ],
            &envs,
        );
        assert_eq!(output.code, 0, "{config}: {}", output.stderr);
        assert_eq!(output.stderr, "", "{config}");
        let json = parse_json(&output);
        assert_eq!(json["complete"], serde_json::json!(true), "{config}");
    }
}

/// A config with a remote `extends` entry: no server listens on port 1, so
/// the fetch fails at once and offline.
#[cfg(feature = "connect")]
fn remote_extends_config(root: &Path) -> PathBuf {
    let config = root.join("remote.json");
    std::fs::write(&config, r#"{"extends":"https://127.0.0.1:1/fallow.json"}"#).unwrap();
    config
}

/// `report --from` loads the `--config` file with the trust policy of
/// `--allow-remote-extends`: without the flag the load refuses the remote
/// entry, with the flag it fetches it.
#[test]
#[cfg(feature = "connect")]
fn report_from_a_saved_file_fetches_remote_extends_only_with_the_flag() {
    let dir = project();
    let root = canonical_root(&dir);
    let saved = run(&root, &["dead-code", "--format", "json", "--quiet"], &[]);
    let saved_path = root.join("saved.json");
    std::fs::write(&saved_path, &saved.stdout).unwrap();
    let config = remote_extends_config(&root);
    let cause = FallowConfig::load(&config).expect_err("refused");
    let refused = format!(
        "Error: failed to load report config {}: {cause}\n",
        config.display()
    );
    assert!(
        cause.to_string().contains("is disabled by default"),
        "{cause}"
    );
    let args = [
        "report",
        "--from",
        saved_path.to_str().unwrap(),
        "--format",
        "sarif",
        "--config",
        config.to_str().unwrap(),
    ];
    let output = run(&root, &args, &[]);
    assert_eq!(output.code, 2, "{}", output.stderr);
    assert_eq!(output.stderr, refused);

    let output = run(&root, &with_args(&args, &["--allow-remote-extends"]), &[]);
    assert_eq!(output.code, 2, "{}", output.stderr);
    assert!(
        output.stderr.contains("Failed to fetch remote config"),
        "{}",
        output.stderr
    );
}

/// A package run has one copy of an inline plugin for each place that can
/// activate it. Each report shows the plugin one time.
#[test]
fn a_package_run_reports_an_inline_plugin_one_time() {
    let dir = tempfile::tempdir().unwrap();
    let root = canonical_root(&dir);
    let app = root.join("packages/app");
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("package.json"), r#"{"name":"app"}"#).unwrap();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"framework":[{"name":"routes","detection":{"type":"any","conditions":[
            {"type":"fileExists","pattern":"packages/app/a.json"},
            {"type":"fileExists","pattern":"b.json"}]},"entryPoints":["src/*.ts"]}]}"#,
    )
    .unwrap();

    // The first file activates one copy, and the second file the other copy.
    for file in ["a.json", "b.json"] {
        std::fs::write(app.join(file), "{}").unwrap();
        let plugins = parse_json(&run(&app, &["config", "plugins", "--format", "json"], &[]));
        assert_eq!(plugins["plugins"].as_array().unwrap().len(), 1, "{plugins}");
        assert_eq!(plugins["plugins"][0]["active"], true, "{plugins}");
        assert_eq!(plugins["plugins"][0]["active_in"], serde_json::json!(["."]));

        let doctor = run(&app, &["doctor", "--format", "json"], &[]).stdout;
        assert!(doctor.contains("(1 active of 1 configured)"), "{doctor}");
    }
    let active = parse_json(&run(
        &app,
        &["project", "info", "--plugins", "--format", "json"],
        &[],
    ));
    let names = active["plugins"].to_string();
    assert_eq!(names.matches("routes").count(), 1, "{active}");
    let shown = parse_json(&run(&app, &["config", "show"], &[]));
    assert_eq!(shown["framework"].as_array().unwrap().len(), 1, "{shown}");

    // A plugin file with the same name is another plugin.
    std::fs::create_dir_all(root.join(".fallow/plugins")).unwrap();
    std::fs::write(
        root.join(".fallow/plugins/routes.json"),
        r#"{"name":"routes","enablers":["absent"]}"#,
    )
    .unwrap();
    let plugins = parse_json(&run(&app, &["config", "plugins", "--format", "json"], &[]));
    assert_eq!(plugins["plugins"].as_array().unwrap().len(), 2, "{plugins}");
}

/// `plugin-check` reads the external plugins of the `--config` file.
#[test]
fn plugin_check_reads_the_explicit_config() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::create_dir_all(root.join("tools")).unwrap();
    std::fs::write(
        root.join("tools/entries.json"),
        r#"{"name":"ci-entries","entryPoints":["src/index.ts"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("custom.json"),
        r#"{"plugins":["tools/entries.json"]}"#,
    )
    .unwrap();
    let output = run(
        &root,
        &[
            "config",
            "plugins",
            "--format",
            "json",
            "--config",
            "custom.json",
        ],
        &[],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let names: Vec<String> = parse_json(&output)["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|plugin| plugin["name"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(names, ["ci-entries"]);
}

/// `plugin-check` loads the config with the trust policy of
/// `--allow-remote-extends`.
#[test]
#[cfg(feature = "connect")]
fn plugin_check_fetches_remote_extends_only_with_the_flag() {
    let dir = project();
    let root = canonical_root(&dir);
    let config = remote_extends_config(&root);
    let args = [
        "config",
        "plugins",
        "--format",
        "json",
        "--config",
        config.to_str().unwrap(),
    ];
    let refused = run(&root, &args, &[]);
    assert_eq!(refused.code, 2, "{}", refused.stderr);
    assert!(
        refused.stdout.contains("Remote config extends"),
        "{}",
        refused.stdout
    );
    let fetched = run(&root, &with_args(&args, &["--allow-remote-extends"]), &[]);
    assert_eq!(fetched.code, 2, "{}", fetched.stderr);
    assert!(
        fetched.stdout.contains("Failed to fetch remote config"),
        "{}",
        fetched.stdout
    );
}

/// The arguments of a dry-run `coverage upload-static-findings`.
#[cfg(feature = "coverage")]
const UPLOAD_DRY_RUN: &[&str] = &[
    "coverage",
    "upload-static-findings",
    "--dry-run",
    "--allow-dirty",
    "--project-id",
    "acme/app",
    "--git-sha",
    "0123456789abcdef0123456789abcdef01234567",
];

/// The test file contributes one function and is the only consumer of
/// `helper`. Excluding it changes the inventory and the unused export count.
#[test]
#[cfg(feature = "coverage")]
fn coverage_upload_counts_follow_production_overrides() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(
        root.join("src/helper.ts"),
        "export const helper = () => 1;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/complex.test.ts"),
        "import { helper } from './helper';\nexport function check() { return helper(); }\n",
    )
    .unwrap();
    for (command, label) in [
        ("upload-inventory", "functions:"),
        ("upload-static-findings", "findings:"),
    ] {
        let count = |flags: &[&str]| {
            let mut args = with_args(UPLOAD_DRY_RUN, flags);
            args[1] = command;
            let output = run(&root, &args, &[]);
            assert_eq!(output.code, 0, "{}", output.stderr);
            output
                .stdout
                .lines()
                .find_map(|line| line.trim().strip_prefix(label))
                .unwrap_or_else(|| panic!("{}", output.stdout))
                .trim()
                .parse::<usize>()
                .unwrap()
        };
        let config = root.join(".fallowrc.json");
        std::fs::write(&config, r#"{"production":false}"#).unwrap();
        let all = count(&[]);
        let production = count(&["--production"]);
        assert_ne!(all, production, "{command}");
        std::fs::write(&config, r#"{"production":true}"#).unwrap();
        assert_eq!(count(&[]), production, "{command}");
        assert_eq!(count(&["--no-production"]), all, "{command}");
    }
}

/// A coverage upload names an explicit config that does not load once, with
/// the cause of the parser.
#[test]
#[cfg(feature = "coverage")]
fn coverage_upload_names_a_broken_explicit_config_once() {
    let dir = project();
    let root = canonical_root(&dir);
    let broken = root.join("broken.json");
    std::fs::write(&broken, "{ \"rules\": \n").unwrap();
    let output = run(
        &root,
        &with_args(UPLOAD_DRY_RUN, &["--config", "broken.json"]),
        &[],
    );
    assert_ne!(output.code, 0, "{}", output.stdout);
    let cause = FallowConfig::load(&broken).expect_err("does not load");
    assert!(
        output
            .stderr
            .contains(&format!("error: config load failed: {cause}")),
        "{}",
        output.stderr
    );
    assert!(
        !output.stderr.contains("failed to load config"),
        "{}",
        output.stderr
    );
}

/// A coverage upload reads the project as the config file gives it. A rule
/// pack that does not exist does not stop the upload.
#[test]
#[cfg(feature = "coverage")]
fn coverage_upload_does_not_validate_the_config() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rulePacks":["./packs/missing.json"]}"#,
    )
    .unwrap();
    let output = run(&root, UPLOAD_DRY_RUN, &[]);
    assert_eq!(output.code, 0, "{}", output.stderr);
}

/// A coverage upload validates the globs of the external plugins, because
/// those globs reach the disk.
#[test]
#[cfg(feature = "coverage")]
fn coverage_upload_refuses_a_plugin_with_an_invalid_glob() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::create_dir_all(root.join(".fallow/plugins")).unwrap();
    std::fs::write(
        root.join(".fallow/plugins/escape.json"),
        r#"{"name":"escape","detection":{"type":"fileExists","pattern":"../outside/f*"}}"#,
    )
    .unwrap();
    let output = run(&root, UPLOAD_DRY_RUN, &[]);
    assert_ne!(output.code, 0, "{}{}", output.stdout, output.stderr);
    assert!(
        output.stderr.contains("invalid external plugin definition"),
        "{}",
        output.stderr
    );
}

/// `plugin-check` does not evaluate the detection of a plugin that fails
/// validation, so a pattern above the root does not probe the disk there.
#[test]
fn plugin_check_does_not_evaluate_an_invalid_detection() {
    let dir = project();
    let root = canonical_root(&dir);
    let outside = root.parent().unwrap().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("found.txt"), "").unwrap();
    std::fs::create_dir_all(root.join(".fallow/plugins")).unwrap();
    std::fs::write(
        root.join(".fallow/plugins/escape.json"),
        r#"{"name":"escape","detection":{"type":"fileExists","pattern":"../outside/f*"}}"#,
    )
    .unwrap();
    let output = run(&root, &["config", "plugins", "--format", "json"], &[]);
    assert_eq!(output.code, 0, "{}{}", output.stdout, output.stderr);
    let plugins = parse_json(&output)["plugins"].clone();
    assert_eq!(plugins[0]["name"], "escape", "{plugins}");
    assert_eq!(plugins[0]["active"], false, "{plugins}");
}

/// `fallow security` rejects an unsupported `--format` before it loads the
/// config, so the format error shows also when the config is invalid.
#[test]
fn security_reports_an_unsupported_format_before_a_config_error() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rulePacks":["./packs/missing.json"]}"#,
    )
    .unwrap();
    let cases: [(&[&str], &str); 2] = [
        (
            &["security", "--format", "compact"],
            "Error: fallow security supports --format human, json, sarif, codeclimate, github-annotations, github-summary, pr-comment-github, or pr-comment-gitlab only.\n",
        ),
        (
            &["security", "blind-spots", "--format", "sarif"],
            "Error: fallow security blind-spots supports --format human or json only.\n",
        ),
    ];
    for (args, expected) in cases {
        let output = run(&root, args, &[]);
        assert_eq!(output.code, 2, "{args:?}: {}", output.stderr);
        assert_eq!(output.stderr, expected, "{args:?}");
    }
}

fn workspace_notices(output: &CommandOutput) -> usize {
    output
        .stderr
        .lines()
        .filter(|line| {
            line.starts_with("fallow: ")
                && line
                    .ends_with("workspace discovery diagnostics. Run `fallow project workspaces`.")
        })
        .count()
}

/// A glob of the `workspaces` field that matches two directories without a
/// `package.json` gives a workspace discovery diagnostic. Each config load of
/// the main CLI loader prints the notice in human mode. The bare run,
/// `dead-code`, `duplication`, `health` and `audit` resolve their run once, so they
/// print the notice once.
#[test]
fn the_workspace_diagnostics_notice_prints_once_per_config_load() {
    let dir = project();
    let root = canonical_root(&dir);
    for package in ["pkgs/aaa", "pkgs/bbb"] {
        std::fs::create_dir_all(root.join(package)).unwrap();
        std::fs::write(root.join(package).join("readme.txt"), "no manifest\n").unwrap();
    }
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"config-load","main":"src/index.ts","workspaces":["pkgs/*"]}"#,
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(
        &root,
        &["-c", "commit.gpgsign=false", "commit", "-m", "pkgs", "-q"],
    );
    let commands: [(&[&str], usize); 8] = [
        (&[], 1),
        (&["dead-code"], 1),
        (&["duplication"], 1),
        (&["health"], 1),
        (&["audit", "--base", "HEAD"], 1),
        // `fallow project info` loads the config in quiet mode and prints its own
        // diagnostics block.
        (&["project", "info"], 0),
        (&["flags"], 1),
        (&["security"], 1),
    ];
    for (command, notices) in commands {
        let human = run(&root, command, &[]);
        assert!(
            human.code == 0 || human.code == 1,
            "{command:?}: {}",
            human.stderr
        );
        assert_eq!(
            workspace_notices(&human),
            notices,
            "{command:?}: {}",
            human.stderr
        );
        let quiet = run(&root, &with_args(command, &["--quiet"]), &[]);
        assert_eq!(workspace_notices(&quiet), 0, "{command:?}");
    }
}

/// The lines of the workspace discovery notice, singular or plural.
fn discovery_notice_lines(output: &CommandOutput) -> Vec<&str> {
    output
        .stderr
        .lines()
        .filter(|line| line.contains("workspace discovery diagnostic"))
        .collect()
}

/// The notice counts only the diagnostics of workspace discovery. A
/// `package.json` that no `workspaces` glob matches is an undeclared
/// workspace: `fallow project workspaces` lists it, but the notice does not count it.
#[test]
fn the_workspace_discovery_notice_leaves_out_undeclared_workspaces() {
    let dir = project();
    let root = canonical_root(&dir);
    for package in ["packages/a", "tools/x"] {
        std::fs::create_dir_all(root.join(package)).unwrap();
        let name = package.replace('/', "-");
        std::fs::write(
            root.join(package).join("package.json"),
            format!(r#"{{"name":"{name}"}}"#),
        )
        .unwrap();
    }
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"config-load","main":"src/index.ts","workspaces":["packages/*"]}"#,
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(
        &root,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "packages",
            "-q",
        ],
    );
    let commands: [&[&str]; 5] = [
        &[],
        &["dead-code"],
        &["duplication"],
        &["health"],
        &["audit", "--base", "HEAD"],
    ];
    for command in commands {
        let human = run(&root, command, &[]);
        assert!(
            human.code == 0 || human.code == 1,
            "{command:?}: {}",
            human.stderr
        );
        assert_eq!(
            discovery_notice_lines(&human),
            Vec::<&str>::new(),
            "{command:?}"
        );
    }

    std::fs::create_dir_all(root.join("packages/nopkg")).unwrap();
    std::fs::write(root.join("packages/nopkg/readme.txt"), "no manifest\n").unwrap();
    // A commit keeps the audit free of changed files, so it loads the config
    // one time.
    git(&root, &["add", "."]);
    git(
        &root,
        &["-c", "commit.gpgsign=false", "commit", "-m", "nopkg", "-q"],
    );
    for command in commands {
        let human = run(&root, command, &[]);
        assert_eq!(
            discovery_notice_lines(&human),
            ["fallow: 1 workspace discovery diagnostic. Run `fallow project workspaces`."],
            "{command:?}"
        );
    }
}

/// A flag usage error prints before the config loads: the run prints the
/// error and no `loaded config` line. For `dead-code` and `duplication`, the flag
/// error also wins over a config that fails validation. The bare run needs
/// the valid config for its plan, so it stops on the config error first.
#[test]
fn a_flag_usage_error_prints_before_the_config_loads() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(root.join(".fallowrc.json"), "{}").unwrap();
    let growth = "Error: --baseline-base needs --fail-on-baseline-growth.";
    let cases: [(&[&str], &str); 5] = [
        (
            &[
                "dead-code",
                "--trace",
                "src/index.ts:foo",
                "--format",
                "compact",
            ],
            "Error: focused trace and impact queries support human and JSON output",
        ),
        (&["dead-code", "--baseline-base", "main"], growth),
        (&["duplication", "--baseline-base", "main"], growth),
        (
            &["--only-analyses", "duplication", "--baseline-base", "main"],
            growth,
        ),
        (
            &[
                "health",
                "--coverage-root",
                "rel/path",
                "--coverage",
                "cov.json",
            ],
            "Error: ",
        ),
    ];
    let assert_usage_errors = |cases: &[(&[&str], &str)]| {
        for (args, error) in cases {
            let human = run(&root, args, &[]);
            assert_eq!(human.code, 2, "{args:?}: {}", human.stderr);
            assert!(
                human.stderr.starts_with(error),
                "{args:?}: {}",
                human.stderr
            );
            assert_eq!(human.stderr.matches("Error: ").count(), 1, "{args:?}");
            assert_eq!(loaded_config_lines(&human), Vec::<&str>::new(), "{args:?}");
        }
    };
    assert_usage_errors(&cases);

    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"plugins":["plugins/escape.json"]}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("plugins")).unwrap();
    std::fs::write(
        root.join("plugins/escape.json"),
        r#"{ "name": "escape", "entryPoints": ["../outside/**"] }"#,
    )
    .unwrap();
    assert_usage_errors(&cases[..3]);
}

/// An audit that selects no sub-analysis stops when the run resolves, before
/// the `loaded config` line, so the error is the only line.
#[test]
fn an_audit_with_an_empty_selection_prints_only_the_error() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"audit":{"deadCode":false,"health":false,"duplication":false}}"#,
    )
    .unwrap();
    let human = run(&root, &["audit", "--base", "HEAD"], &[]);
    assert_eq!(human.code, 2, "{}", human.stderr);
    assert_eq!(
        human.stderr,
        "Error: this audit selects no sub-analysis: --skip-analyses, the audit.deadCode, audit.health and audit.duplication config keys, and duplication.enabled leave nothing to run\n"
    );
}

/// Whether the dead-code run of `root` skips `src/huge.ts` for its size.
fn skips_the_large_file(root: &Path, extra: &[&str], envs: &[(&str, &str)]) -> bool {
    let args = with_args(
        &["dead-code", "--format", "json", "--quiet", "--no-cache"],
        extra,
    );
    let output = run(root, &args, envs);
    assert!(
        output.code == 0 || output.code == 1,
        "{args:?}: {}",
        output.stderr
    );
    parse_json(&output)["workspace_diagnostics"]
        .as_array()
        .expect("workspace diagnostics")
        .iter()
        .any(|diagnostic| {
            diagnostic["kind"] == "skipped-large-file" && diagnostic["path"] == "src/huge.ts"
        })
}

#[test]
fn the_max_file_size_flag_wins_over_the_env_variable() {
    let dir = project();
    let root = canonical_root(&dir);
    std::fs::write(root.join("src/huge.ts"), "// filler\n".repeat(150_000)).unwrap();
    assert!(!skips_the_large_file(&root, &[], &[]));
    assert!(skips_the_large_file(
        &root,
        &[],
        &[("FALLOW_MAX_FILE_SIZE", " 1 ")]
    ));
    assert!(!skips_the_large_file(
        &root,
        &["--max-file-size", "10"],
        &[("FALLOW_MAX_FILE_SIZE", "1")]
    ));
    assert!(skips_the_large_file(
        &root,
        &["--max-file-size", "1"],
        &[("FALLOW_MAX_FILE_SIZE", "10")]
    ));
    assert!(!skips_the_large_file(
        &root,
        &["--max-file-size", "0"],
        &[("FALLOW_MAX_FILE_SIZE", "1")]
    ));
    assert!(!skips_the_large_file(
        &root,
        &[],
        &[("FALLOW_MAX_FILE_SIZE", "one")]
    ));
}

/// A config link in a project below a git checkout `home`, with no git
/// checkout of its own: `home/code/project/.fallowrc.json` links to
/// `home/code/outside.json`, and git does not track the link.
#[cfg(unix)]
fn project_below_a_home_checkout() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let home = dunce::canonicalize(dir.path()).unwrap().join("home");
    let project = home.join("code/project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("package.json"), r#"{"name":"linked-config"}"#).unwrap();
    std::fs::write(project.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    std::fs::write(home.join("code/outside.json"), "{}").unwrap();
    std::os::unix::fs::symlink("../outside.json", project.join(".fallowrc.json")).unwrap();
    git(&home, &["init", "-q"]);
    (dir, home, project)
}

#[cfg(unix)]
#[test]
fn a_config_link_in_a_checkout_at_the_home_directory_is_refused() {
    let (dir, home, project) = project_below_a_home_checkout();
    let home_text = home.to_str().unwrap();
    let refused = run(&project, &["dead-code", "--quiet"], &[("HOME", home_text)]);
    assert_eq!(refused.code, 2, "{}", refused.stderr);
    assert!(
        refused.stderr.contains("symbolic link"),
        "{}",
        refused.stderr
    );

    // The same checkout below another home directory holds the project.
    let other_home = dunce::canonicalize(dir.path()).unwrap().join("other-home");
    std::fs::create_dir(&other_home).unwrap();
    let loaded = run(
        &project,
        &["dead-code", "--quiet"],
        &[("HOME", other_home.to_str().unwrap())],
    );
    assert!(
        !loaded.stderr.contains("symbolic link"),
        "{}",
        loaded.stderr
    );
    assert_ne!(loaded.code, 2, "{}", loaded.stderr);
}

#[test]
fn issue_6708_automatic_plugins_use_the_config_directory() {
    let top = crate::common::fixture_path("config-ancestor-plugins");
    let app = top.join("packages/app");
    for (root, expected) in [
        (&top, "packages/app/local-only.ts"),
        (&app, "local-only.ts"),
    ] {
        let inventory = crate::common::run_fallow_in_root(
            "config plugins",
            root,
            &["--format", "json", "--quiet"],
        );
        let plugins = parse_json(&inventory);
        assert_eq!(plugins["plugins"].as_array().unwrap().len(), 1);
        assert_eq!(plugins["plugins"][0]["name"], "demo-loader");
        let output = crate::common::run_fallow_in_root(
            "dead-code",
            root,
            &[
                "--format",
                "json",
                "--quiet",
                "--explain",
                "--no-cache",
                "--report-only",
            ],
        );
        assert_eq!(
            output
                .stderr
                .matches("No run with this config loads")
                .count(),
            usize::from(root == &app)
        );
        if root == &app {
            assert!(
                output
                    .stderr
                    .contains("packages/app/fallow-plugin-local.json")
            );
            assert!(
                output
                    .stderr
                    .contains("packages/app/.fallow/plugins/old.json")
            );
        }
        let report = parse_json(&output);
        let unused: Vec<_> = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["rule"] == "unused-file")
            .map(|finding| &finding["location"]["path"])
            .collect();
        assert_eq!(unused, [expected], "{report}");
        let warnings: Vec<_> = report["workspace_diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["kind"] == "plugin-files-ignored")
            .collect();
        assert_eq!(warnings.len(), usize::from(root == &app), "{report}");
        if let Some(warning) = warnings.first() {
            assert_eq!(
                warning["files"],
                serde_json::json!([
                    "packages/app/.fallow/plugins/old.json",
                    "packages/app/fallow-plugin-local.json"
                ])
            );
        }
    }
}

#[test]
fn issue_6708_config_paths_select_the_same_files_from_both_roots() {
    use crate::common::run_fallow_in_root;
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path();
    let app = top.join("packages/app");
    std::fs::create_dir_all(app.join("src/generated")).unwrap();
    std::fs::create_dir(top.join(".git")).unwrap();
    std::fs::write(
        app.join("package.json"),
        r#"{"name":"app","main":"index.ts"}"#,
    )
    .unwrap();
    std::fs::write(app.join("index.ts"), "export {};").unwrap();
    std::fs::write(app.join("src/generated/a.ts"), "export const a = 1;").unwrap();
    let config = top.join(".fallowrc.json");
    for (glob, count) in [
        ("packages/app/src/generated/**", 0),
        ("/packages/app/src/generated/**", 0),
        ("src/generated/**", 1),
    ] {
        std::fs::write(
            &config,
            serde_json::json!({"ignorePatterns":[glob]}).to_string(),
        )
        .unwrap();
        for root in [top, &app] {
            for explicit in [false, true] {
                let mut args = vec![
                    "--format",
                    "json",
                    "--quiet",
                    "--explain",
                    "--no-cache",
                    "--report-only",
                ];
                if explicit {
                    args.extend(["--config", config.to_str().unwrap()]);
                }
                let output = run_fallow_in_root("dead-code", root, &args);
                assert_eq!(
                    parse_json(&output)["summary"]["unused_files"],
                    count,
                    "{glob} {root:?}"
                );
                assert_eq!(
                    output.stderr.contains("dropped glob \"src/generated/**\""),
                    root == app && count == 1,
                    "{}",
                    output.stderr
                );
            }
        }
    }
    let shared = top.join("presets/shared.json");
    std::fs::create_dir(top.join("presets")).unwrap();
    std::fs::write(&shared, r#"{"ignorePatterns":["src/generated/**"]}"#).unwrap();
    let output = run_fallow_in_root(
        "dead-code",
        &app,
        &[
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--report-only",
            "--config",
            shared.to_str().unwrap(),
        ],
    );
    assert_eq!(parse_json(&output)["summary"]["unused_files"], 0);
}

#[test]
fn issue_6708_fix_writes_rules_that_work_from_either_root() {
    use crate::common::{apply_fix_plan, run_fallow_in_root};
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path();
    let app = top.join("packages/app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::create_dir(top.join(".git")).unwrap();
    std::fs::write(top.join(".fallowrc.json"), "{}").unwrap();
    std::fs::write(
        app.join("package.json"),
        r#"{"name":"app","main":"index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        app.join("index.ts"),
        "import { x } from './a'; import { x as y } from './b'; console.log(x,y);",
    )
    .unwrap();
    for file in ["a.ts", "b.ts"] {
        std::fs::write(app.join(file), "export const x = 1;").unwrap();
    }
    let args = ["--format", "json", "--quiet"];
    let result = apply_fix_plan(&app, &args);
    let output = parse_json(&result);
    assert_eq!(output["fixes"][0]["config_above_root"], true, "{output}");
    let file = std::fs::read_to_string(top.join(".fallowrc.json")).unwrap();
    assert!(
        file.contains("packages/app/a.ts") && file.contains("packages/app/b.ts"),
        "{file}"
    );
    for root in [top, &app] {
        let after = run_fallow_in_root("dead-code", root, &args);
        assert_eq!(parse_json(&after)["summary"]["duplicate_exports"], 0);
    }
}
