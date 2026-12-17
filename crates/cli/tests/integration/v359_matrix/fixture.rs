//! Exercise the real dispatch paths with two workspaces and a change to only one.
use super::inputs::{CLONE, mutation_inputs};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::{
    CommandOutput, commit_all, copy_fixture, execute_command, fallow_command, fixture_path, git,
    git_capture,
};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

pub(super) struct Fixture {
    pub(super) project: TempDir,
    pub(super) home: TempDir,
}

pub(super) fn command(root: &Path, home: &Path, line: &str) -> Command {
    let mut cmd = fallow_command();
    cmd.current_dir(root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("FALLOW_CREDENTIAL_STORE", "file")
        .env("FALLOW_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("CI", "true")
        .env("GITHUB_REPOSITORY", "sample/app")
        .env("TMPDIR", home)
        .args(line.split_ascii_whitespace().skip(1));
    // Keep instrumented children from writing default profiles into the project snapshot.
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    if cfg!(windows) {
        windows_environment(&mut cmd, home);
    }
    cmd
}

/// Give a child on Windows the system and per-user folders that it needs.
fn windows_environment(cmd: &mut Command, home: &Path) {
    // Without `SystemRoot`, Winsock fails to load (os error 10106) and Node
    // aborts at start because its random number source fails.
    for name in ["SystemRoot", "SystemDrive", "windir", "ComSpec", "PATHEXT"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    // Fallow reads the user config folder from `APPDATA` and the companion
    // store from `LOCALAPPDATA`. Point both, and the temp folder, at the home.
    cmd.env("APPDATA", home.join("AppData").join("Roaming"))
        .env("LOCALAPPDATA", home.join("AppData").join("Local"))
        .env("TEMP", home)
        .env("TMP", home);
}

pub(super) fn run(root: &Path, line: &str) -> CommandOutput {
    let home = tempdir().unwrap();
    execute_command(command(root, home.path(), line))
}

pub(super) fn write(root: &Path, file: &str, data: impl AsRef<[u8]>) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

impl Fixture {
    pub(super) fn new() -> Self {
        let project = copy_fixture("workspace-cross-imports");
        let root = project.path();
        git(root, &["init", "-b", "main"]);
        write(
            root,
            ".gitignore",
            ".fallow/\n.fallowrc.json\nchange.diff\nwalkthrough.json\n",
        );
        write(root, "tsconfig.json", "{}");
        write(root, "knip.json", "{}");
        write(
            root,
            "stack.txt",
            "Error: test\n    at main (packages/core/src/index.ts:1:1)\n",
        );
        write(root, "license.txt", "fixture");
        write(
            root,
            "packages/core/src/helpers.test.ts",
            "import { internalUsed } from './helpers'; import moment from 'moment'; console.log(moment(), internalUsed());\n",
        );
        write(
            root,
            "packages/web/src/app.test.ts",
            "import {coreHelper} from '@myorg/core'; coreHelper();\n",
        );
        for file in [
            "packages/core/src/clones.ts",
            "packages/web/src/other.ts",
            "packages/web/src/clones.stories.ts",
        ] {
            write(root, file, CLONE);
        }
        fs::copy(
            fixture_path("rule-packs").join("packs/team-policy.jsonc"),
            root.join("team-policy.jsonc"),
        )
        .unwrap();
        write(
            root,
            "review.json",
            r#"{"body":"<!-- fallow-review -->","comments":[]}"#,
        );
        let decision = json!({
            "schema": fallow_output::PR_DECISION_SCHEMA,
            "title": "Fallow", "conclusion": "success", "gates": [], "annotations": [],
            "details": {"summary_markdown":"OK"}
        });
        write(root, "decision.json", decision.to_string());
        write(
            root,
            "dist/mark.js.map",
            r#"{"version":3,"sources":["src/mark.mjs"],"sourcesContent":["export const same = (value) => value;"],"names":[],"mappings":"AAAA"}"#,
        );
        super::inputs::workspace_inputs(root);
        mutation_inputs(root);
        let baseline = run(
            root,
            "fallow dead-code --save-baseline baseline.json --format json",
        );
        assert!(matches!(baseline.code, 0 | 1), "{}", baseline.stderr);
        write(root, "saved.json", baseline.stdout);
        write(
            root,
            "security.json",
            run(root, "fallow security --format json").stdout,
        );
        write(root, "verdicts.json", "[]");
        commit_all(root, "baseline");
        git(root, &["switch", "-c", "feature"]);
        write(
            root,
            "packages/core/src/changed.ts",
            "export const changed = 1;\n",
        );
        commit_all(root, "change core");
        let patch = git_capture(root, &["diff", "main", "HEAD"]);
        write(root, "change.diff", format!("{patch}\n"));
        Self {
            project,
            home: tempdir().unwrap(),
        }
    }

    pub(super) fn prepare(&self, mode: &str, line: &str) {
        let mut config = json!({"boundaries":{"zones":[{"name":"core","patterns":["packages/core/src/**"]}],"rules":[]}});
        if line.contains("type-aware") || mode.contains("--symbol-impact") {
            let enabling = line.contains(" --type-aware ")
                && (mode.contains("--only-analyses")
                    || mode.contains("--skip-analyses")
                    || mode.starts_with("inspect --file"));
            config["typeAware"] = json!({"enabled":!enabling});
        }
        if line.contains("--no-production") {
            config["production"] = json!(true);
        }
        if line.contains("--no-package-baselines") {
            config["workspaces"] =
                json!({"changedSince":{"packages/core":"HEAD","packages/web":"HEAD"}});
        }
        if mode.starts_with("baselines prune --check") {
            config["baselines"] = json!({"duplication":"dup.json"});
        }
        if mode.starts_with("dupes --trace") {
            config["duplicates"] = json!({"ignoreDefaults":false});
        }
        if matches!(
            mode,
            "mutation claims" | "mutation laws" | "mutation verify-tests"
        ) {
            config["mutation"] = json!({"runner":"node-test"});
        }
        let root = self.project.path();
        if root.join("src/ratio.mjs").exists() {
            config["entry"] = json!(["src/ratio.mjs", "test/*.test.mjs"]);
            config["mutation"] = json!({"runner":"node-test"});
        }
        write(root, ".fallowrc.json", config.to_string());
        if mode.starts_with("audit --walkthrough-file") {
            let guide = run(
                root,
                "fallow audit --walkthrough-guide --base main --format json",
            );
            assert_eq!(guide.code, 0, "{}", guide.stdout);
            let graph = crate::common::parse_json(&guide);
            let hash = graph["graph_snapshot_hash"].as_str().unwrap();
            write(
                root,
                "walkthrough.json",
                json!({"graph_snapshot_hash":hash,"judgments":[]}).to_string(),
            );
        }
    }

    fn isolated_command(&self, line: &str) -> Command {
        let root = self.project.path();
        let home = self.home.path().join("user");
        let cache = root.join(".fallow");
        for dir in [&home, &cache] {
            if dir.exists() {
                fs::remove_dir_all(dir).unwrap();
            }
            fs::create_dir(dir).unwrap();
        }
        let mut cmd = command(root, &home, line);
        if line.contains("--symbol-impact")
            || line.starts_with("fallow dead-code --trace ")
            || line.starts_with("fallow inspect --file ")
            || line.contains("--only-analyses")
            || line.contains("--skip-analyses")
        {
            crate::common::configure_type_aware_sidecar(&mut cmd);
        }
        cmd
    }

    pub(super) fn invoke(&self, line: &str, endpoint: Option<&str>) -> CommandOutput {
        let mut cmd = self.isolated_command(line);
        if let Some(endpoint) = endpoint {
            if line.starts_with("fallow ci ") {
                cmd.env("GH_TOKEN", "fixture")
                    .env("FALLOW_BOT_LOGIN", "bot")
                    .args(["--api-url", endpoint]);
            } else if line.starts_with("fallow coverage ") {
                cmd.env("FALLOW_API_KEY", "fallow_live_test")
                    .args(["--api-endpoint", endpoint]);
            } else {
                cmd.env("FALLOW_API_URL", endpoint);
            }
        }
        execute_command(cmd)
    }

    pub(super) fn accepted(&self, mode: &str, line: &str, endpoint: Option<&str>) -> CommandOutput {
        let output = self.invoke(line, endpoint);
        // No real license, signed release bundle or model is installed in this home.
        let offline = match mode {
            "license activate" => Some((3, "the token looks truncated")),
            "license refresh" => Some((7, "no license found")),
            "license status" => Some((3, r#""state":"missing""#)),
            // Setup has no bundle for Windows and stops before it reads the archive.
            "type-aware setup" if cfg!(windows) => Some((3, "has no bundle for Windows")),
            "type-aware setup" => Some((2, "cannot read missing.tar.gz")),
            "similar-code" => Some((3, "Similar-code companion")),
            _ => None,
        };
        let ok = if let Some((code, diagnostic)) = offline {
            output.code == code && output.stdout.contains(diagnostic)
        } else {
            matches!(output.code, 0 | 1)
        };
        assert!(
            ok,
            "{line}: exit {} {} {}",
            output.code, output.stdout, output.stderr
        );
        output
    }

    pub(super) fn assert_equivalent(&self, mode: &str, before: &str, after: &str) -> String {
        let root = self.project.path();
        let files = snapshot(root);
        // Watch has no natural exit. Stop each process after its first complete frame.
        if mode == "watch" {
            let frame = |line: &str| {
                let (report, stderr) = crate::watch_workspace_diagnostics_tests::read_frame(
                    self.isolated_command(line),
                );
                assert!(files == snapshot(root), "{line} changed project files");
                (comparable(&report.to_string()), stderr)
            };
            let (original, stderr) = frame(before);
            assert_eq!(original, frame(after).0, "{before} -> {after}");
            return stderr;
        }
        let service = local_service(mode);
        let endpoint = service.as_ref().map(|(endpoint, _)| endpoint.as_str());
        let original = self.accepted(mode, before, endpoint);
        assert!(files == snapshot(root), "{before} changed project files");
        let migrated = self.accepted(mode, after, endpoint);
        if let Some((_, server)) = service {
            server.join().unwrap();
        }
        assert!(files == snapshot(root), "{after} changed project files");
        assert_eq!(original.code, migrated.code, "{before} -> {after}");
        assert_eq!(
            comparable(&original.stdout),
            comparable(&migrated.stdout),
            "{before} -> {after}"
        );
        original.stderr
    }
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if !path.ends_with(".git") && !path.ends_with(".fallow") {
                files.extend(snapshot(&path));
            }
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files
}

fn comparable(stdout: &str) -> String {
    fn normalize(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                // Nested reports also measure duration and assign a fresh run ID.
                fields.remove("elapsed_ms");
                fields.remove("analysis_run_id");
                fields.values_mut().for_each(normalize);
            }
            Value::Array(values) => values.iter_mut().for_each(normalize),
            _ => {}
        }
    }
    let Ok(mut value) = serde_json::from_str::<Value>(stdout) else {
        return stdout.to_owned();
    };
    // The real TypeScript sidecar times each phase independently, even on
    // identical file inspections. All semantic evidence stays in the comparison.
    if let Some(Value::Object(meta)) =
        value.pointer_mut("/evidence/dead_code/data/_meta/type_aware")
    {
        meta.remove("phase_timings_ms");
    }
    normalize(&mut value);
    value.to_string()
}

#[cfg(not(feature = "coverage"))]
fn local_service(_: &str) -> Option<(String, std::thread::JoinHandle<()>)> {
    None
}

#[cfg(feature = "coverage")]
fn local_service(mode: &str) -> Option<(String, std::thread::JoinHandle<()>)> {
    use crate::inspect_cloud_tests::{DEVICE_START, serve};
    let responses = match mode {
        "coverage analyze" => vec![crate::coverage_analyze_tests::cloud_body()],
        "coverage review-packet" => vec![crate::coverage_cloud_reads_tests::REVIEW_PACKET_BODY],
        "coverage deployment-changes" => vec![
            r#"{"comparable":true,"head":{"sha":"abc1234"},"functions":[],"meta":{"cursor":null,"hasMore":false,"totalCount":0}}"#,
        ],
        "cloud login" => vec![DEVICE_START, crate::cloud_login_key_type_tests::LIVE_TOKEN],
        "ci post-pr-comment" => vec!["[]"],
        "ci post-review" | "ci reconcile-review" => vec![
            "[]",
            r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}}}"#,
        ],
        _ => return None,
    };
    let (endpoint, _, server) = serve(
        responses
            .repeat(2)
            .into_iter()
            .map(|body| (200, body.to_owned()))
            .collect(),
    );
    Some((endpoint, server))
}
