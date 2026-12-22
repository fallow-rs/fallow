//! A tsconfig file that does not load and a re-export cycle each give one
//! warning for each run, with a cold cache, with a warm cache and without a
//! cache.
//!
//! A production run starts a second analysis that looks for test files that
//! import an export. The warnings of that analysis do not reach stderr.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::fallow_command;

const WARNING: &str = "tsconfig chain not fully loaded: ";
const GRAPH_HIT: &str = "Graph cache hit: skipping import resolution";

struct Project {
    root: tempfile::TempDir,
    cache: tempfile::TempDir,
}

/// The warnings of one run, and if the run used the stored graph.
struct Run {
    /// The error text of each tsconfig warning.
    warnings: Vec<String>,
    /// Each re-export cycle warning, from the word `Re-export`.
    cycles: Vec<String>,
    graph_hit: bool,
    /// The JSON report without the fields that differ between equal runs.
    report: serde_json::Value,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let project = Self {
            root: tempfile::tempdir().expect("temp project"),
            cache: tempfile::tempdir().expect("temp cache"),
        };
        project.write(
            "package.json",
            r#"{"name":"app","private":true,"main":"src/index.ts"}"#,
        );
        project.write("src/index.ts", "import { used } from './a';\nused();\n");
        project.write("src/a.ts", "export const used = () => 1;\n");
        for (path, content) in files {
            project.write(path, content);
        }
        project
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.root.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("project dir");
        std::fs::write(path, content).expect("write project file");
    }

    fn run(&self, args: &[&str]) -> Run {
        let output = fallow_command()
            .env("RUST_LOG", "debug")
            .env("NO_COLOR", "1")
            .env("FALLOW_CACHE_DIR", self.cache.path())
            .args(["dead-code", "--format", "json", "--root"])
            .arg(self.root.path())
            .args(args)
            .output()
            .expect("run fallow");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut report: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("JSON report");
        let fields = report.as_object_mut().expect("JSON object");
        fields.remove("elapsed_ms");
        fields.remove("_meta");
        Run {
            warnings: stderr
                .lines()
                .filter_map(|line| line.split_once(WARNING))
                .filter_map(|(_, text)| text.split_once(". Falling back"))
                .map(|(error, _)| error.to_string())
                .collect(),
            cycles: stderr
                .lines()
                .filter(|line| line.contains("WARN"))
                .filter_map(|line| {
                    line.find("Re-export")
                        .map(|start| line[start..].to_string())
                })
                .collect(),
            graph_hit: stderr.contains(GRAPH_HIT),
            report,
        }
    }
}

const BROKEN: &str = r#"{"extends":"./missing.json"}"#;
const BROKEN_ELSEWHERE: &str = r#"{"extends":"./different.json"}"#;
const VALID: &str = "{}";

/// Change a tsconfig file that the cache key does not cover from `before` to
/// `after`. A run with the cache then prints the warnings of a run without
/// one, and they name the `expected` file.
///
/// The first project finds the file through the `main` field of a package. The
/// second one has the file at the end of a long `extends` chain.
fn assert_change_reaches_the_warning(before: &str, after: &str, expected: Option<&str>) {
    let main_field = Project::new(&[
        ("tsconfig.json", r#"{"extends":"shared"}"#),
        (
            "node_modules/shared/package.json",
            r#"{"name":"shared","version":"1.0.0","main":"./base.json"}"#,
        ),
    ]);
    let long_chain = Project::new(&[("tsconfig.json", r#"{"extends":"./b1.json"}"#)]);
    for level in 1..20 {
        long_chain.write(
            &format!("b{level}.json"),
            &format!(r#"{{"extends":"./b{}.json"}}"#, level + 1),
        );
    }

    let mut failures = Vec::new();
    for (name, project, config) in [
        ("main field", main_field, "node_modules/shared/base.json"),
        ("long chain", long_chain, "b20.json"),
    ] {
        project.write(config, before);
        let cold = project.run(&[]).warnings;
        assert_eq!(project.run(&[]).warnings, cold, "{name}: unchanged project");

        project.write(config, after);
        let cached = project.run(&[]).warnings;
        let fresh = project.run(&["--no-cache"]).warnings;
        assert_eq!(fresh.len(), expected.iter().len(), "{name}: {fresh:?}");
        assert!(
            fresh
                .iter()
                .zip(expected)
                .all(|(warning, file)| warning.ends_with(file)),
            "{name}: {fresh:?}"
        );
        if cached != fresh {
            failures.push(format!(
                "{name}: {cached:?} with a cache, {fresh:?} without"
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

fn assert_one_warning_about(warnings: &[String], file: &str) {
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].ends_with(file), "{warnings:?}");
}

#[test]
fn a_production_run_repeats_each_tsconfig_warning_with_and_without_a_cache() {
    let project = Project::new(&[
        ("tsconfig.json", r#"{"extends":"./missing.json"}"#),
        ("lib/tsconfig.json", r#"{"extends":"./other.json"}"#),
        ("lib/b.ts", "export const b = 1;\nimport './c';\n"),
        ("lib/c.ts", "export const c = 1;\n"),
        (
            "src/a.ts",
            "import '../lib/b';\nexport const used = () => 1;\nexport const onlyTest = () => 2;\n",
        ),
        (
            "src/a.test.ts",
            "import { onlyTest } from './a';\nonlyTest();\n",
        ),
    ]);

    let cold = project.run(&["--production"]);
    let warm = project.run(&["--production"]);
    let fresh = project.run(&["--production", "--no-cache"]);

    assert!(!cold.graph_hit && warm.graph_hit);
    assert_eq!(cold.warnings.len(), 2, "{:?}", cold.warnings);
    assert!(cold.warnings[0].ends_with("other.json"));
    assert!(cold.warnings[1].ends_with("missing.json"));
    assert_eq!(warm.warnings, cold.warnings);
    assert_eq!(fresh.warnings, cold.warnings);
    assert_eq!(warm.report, cold.report);
    assert_eq!(fresh.report, cold.report);
}

#[test]
fn a_repaired_config_outside_the_cache_key_stops_the_warning() {
    assert_change_reaches_the_warning(BROKEN, VALID, None);
}

#[test]
fn a_changed_config_outside_the_cache_key_changes_the_warning() {
    assert_change_reaches_the_warning(BROKEN, BROKEN_ELSEWHERE, Some("different.json"));
}

#[test]
fn a_new_break_in_a_config_outside_the_cache_key_starts_the_warning() {
    assert_change_reaches_the_warning(VALID, BROKEN, Some("missing.json"));
}

/// The `main` field of an installed package can name a config that does not
/// exist. No install marker changes when a build step creates the file.
#[test]
fn a_created_config_of_an_installed_package_stops_the_warning() {
    const MAIN: &str = r#""main":"./base.json""#;
    const EXPORTS: &str = r#""exports":{".":"./base.json"}"#;
    for (extends, package, entry) in [
        ("shared", "shared", MAIN),
        ("shared", "shared", EXPORTS),
        ("@scope/shared", "@scope/shared", MAIN),
        ("#config", "shared", MAIN),
    ] {
        let project = Project::new(&[
            (
                "package.json",
                r##"{"name":"app","private":true,"main":"src/index.ts","imports":{"#config":"shared"}}"##,
            ),
            ("tsconfig.json", &format!(r#"{{"extends":"{extends}"}}"#)),
            (
                &format!("node_modules/{package}/package.json"),
                &format!(r#"{{"name":"{package}","version":"1.0.0",{entry}}}"#),
            ),
        ]);
        assert_one_warning_about(&project.run(&[]).warnings, extends);
        assert_one_warning_about(&project.run(&[]).warnings, extends);

        project.write(&format!("node_modules/{package}/base.json"), VALID);
        let warm = project.run(&[]);
        let fresh = project.run(&["--no-cache"]);
        assert!(fresh.warnings.is_empty(), "{extends}: {:?}", fresh.warnings);
        assert!(warm.warnings.is_empty(), "{extends}: {:?}", warm.warnings);
        assert_eq!(warm.report, fresh.report, "{extends}");
    }
}

/// A project without its dependencies keeps the cache. The install of the
/// package is a miss.
#[test]
fn a_config_of_a_package_that_is_not_installed_keeps_the_graph_cache() {
    let project = Project::new(&[("tsconfig.json", r#"{"extends":"shared"}"#)]);
    let cold = project.run(&[]);
    let warm = project.run(&[]);
    assert!(!cold.graph_hit && warm.graph_hit);
    assert_one_warning_about(&warm.warnings, "shared");

    project.write(
        "node_modules/shared/package.json",
        r#"{"name":"shared","version":"1.0.0","main":"./base.json"}"#,
    );
    project.write("node_modules/shared/base.json", VALID);
    let installed = project.run(&[]);
    assert!(!installed.graph_hit && installed.warnings.is_empty());
}

/// The key covers a parent that `extends` names by its path. The runs keep the
/// cache, and an edit to the parent is a miss.
#[test]
fn an_edit_of_a_covered_parent_changes_the_warning() {
    let project = Project::new(&[
        ("tsconfig.json", r#"{"extends":"./config/tsconfig.json"}"#),
        ("config/tsconfig.json", BROKEN),
    ]);
    let cold = project.run(&[]);
    let warm = project.run(&[]);
    assert!(warm.graph_hit, "the key covers each config");
    assert_eq!(warm.warnings, cold.warnings);

    project.write("config/tsconfig.json", BROKEN_ELSEWHERE);
    let edited = project.run(&[]);
    assert!(!edited.graph_hit);
    assert_one_warning_about(&edited.warnings, "different.json");
    project.write("config/tsconfig.json", VALID);
    let repaired = project.run(&[]);
    assert!(!repaired.graph_hit && repaired.warnings.is_empty());
}

#[test]
fn a_warm_run_repeats_each_re_export_cycle_warning() {
    let project = Project::new(&[
        (
            "src/a.ts",
            "export * from './b';\nexport * from './self';\nexport const used = () => 1;\n",
        ),
        ("src/b.ts", "export * from './a';\n"),
        (
            "src/self.ts",
            "export * from './self';\nexport const s = 1;\n",
        ),
    ]);
    let cold = project.run(&[]);
    let warm = project.run(&[]);
    let fresh = project.run(&["--no-cache"]);

    assert!(!cold.graph_hit && warm.graph_hit);
    let [first, second] = cold.cycles.as_slice() else {
        panic!("{:?}", cold.cycles);
    };
    assert_ne!(first.contains("cycle"), second.contains("cycle"));
    assert_eq!(warm.cycles, cold.cycles);
    assert_eq!(fresh.cycles, cold.cycles);
    assert_eq!(warm.report, cold.report);
    assert_eq!(fresh.report, cold.report);
}

/// On Unix `src/x\y.ts` and `src/x/y.ts` are two files. One cache key for both
/// makes each run a miss.
#[cfg(unix)]
#[test]
fn a_literal_backslash_in_a_file_name_keeps_the_graph_cache() {
    let project = Project::new(&[
        ("src/x/y.ts", "export const nested = 1;\n"),
        ("src/x\\y.ts", "export const literal = 2;\n"),
    ]);

    let cold = project.run(&[]);
    let warm = project.run(&[]);
    let fresh = project.run(&["--no-cache"]);
    assert!(!cold.graph_hit && warm.graph_hit);
    assert_eq!(warm.report, cold.report);
    assert_eq!(fresh.report, cold.report);
}
