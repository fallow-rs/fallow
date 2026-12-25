#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::run_fallow_raw;
use std::fs;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::Command;

/// Create a unique temp dir for init tests.
fn init_temp_dir(suffix: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fallow-init-test-{}-{}",
        std::process::id(),
        suffix
    ));
    if dir.exists() {
        let _ = fs::remove_dir_all(&dir);
    }
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "init-test", "main": "index.ts"}"#,
    )
    .unwrap();
    dir
}

/// Clean up a temp dir after a test.
fn cleanup(dir: &std::path::Path) {
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
struct LefthookExecutionFixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    shell: PathBuf,
    restricted_bin: PathBuf,
    run_script: String,
}

#[cfg(unix)]
impl LefthookExecutionFixture {
    fn new() -> Self {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fs::write(root.join("package.json"), r#"{"name":"lefthook-test"}"#).unwrap();
        fs::write(root.join("lefthook.yml"), "pre-commit: {}\n").unwrap();

        let git = executable_on_path("git");
        let shell = executable_on_path("sh");
        let status = Command::new(&git)
            .args(["init", "-q"])
            .current_dir(&root)
            .env_clear()
            .status()
            .expect("initialize temporary Git repository");
        assert!(status.success());
        commit_empty(&git, &root);

        let output = run_fallow_raw(&[
            "--root",
            root.to_str().unwrap(),
            "setup",
            "hooks",
            "install",
            "--target",
            "git",
        ]);
        assert_eq!(
            output.code, 0,
            "hooks install should generate a Lefthook job, stderr: {}",
            output.stderr
        );

        let restricted_bin = root.join("restricted-bin");
        fs::create_dir(&restricted_bin).unwrap();
        symlink(git, restricted_bin.join("git")).unwrap();

        Self {
            run_script: lefthook_run_script(&output.stderr),
            _dir: dir,
            root,
            shell,
            restricted_bin,
        }
    }

    fn run(&self, environment: &[(&str, &Path)]) -> std::process::ExitStatus {
        let mut command = Command::new(&self.shell);
        command
            .args(["-c", &self.run_script])
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", &self.restricted_bin);
        for (name, value) in environment {
            command.env(name, value);
        }
        command.status().expect("execute generated Lefthook job")
    }
}

/// Give the fixture repository a HEAD commit. The hook skips the audit
/// before the first commit.
#[cfg(unix)]
fn commit_empty(git: &Path, root: &Path) {
    let status = Command::new(git)
        .args([
            "-c",
            "user.name=fallow-test",
            "-c",
            "user.email=fallow-test@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "initial",
        ])
        .current_dir(root)
        .env_clear()
        .status()
        .expect("commit in temporary Git repository");
    assert!(status.success());
}

#[cfg(unix)]
fn executable_on_path(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("test process must have PATH");
    std::env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| fs::canonicalize(candidate).ok())
        .unwrap_or_else(|| panic!("{name} must be available for the execution test"))
}

#[cfg(unix)]
fn lefthook_run_script(hint: &str) -> String {
    let yaml_start = hint
        .find("pre-commit:")
        .expect("generated hint must contain a Lefthook config");
    let doc = fallow_config::yaml::parse(&hint[yaml_start..])
        .expect("generated Lefthook hint must be valid YAML");
    doc.root()
        .get("pre-commit")
        .and_then(|n| n.get("commands"))
        .and_then(|n| n.get("fallow"))
        .and_then(|n| n.get("run"))
        .and_then(fallow_config::yaml::YamlNode::as_str)
        .expect("generated Lefthook command must contain a run script")
        .to_string()
}

#[cfg(unix)]
fn write_test_executable(path: &Path, shell: &Path, body: &str) {
    fs::create_dir_all(path.parent().expect("test executable has a parent")).unwrap();
    fallow_engine::stub_executable::write_stub_executable(
        path,
        &format!("#!{}\n{body}\n", shell.display()),
    );
}

#[test]
fn init_creates_toml_with_flag() {
    let dir = init_temp_dir("toml");
    let output = run_fallow_raw(&["init", "--toml", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(
        output.code, 0,
        "init --toml should succeed, stderr: {}",
        output.stderr
    );
    assert!(
        dir.join("fallow.toml").exists(),
        "init --toml should create fallow.toml"
    );
    cleanup(&dir);
}

#[test]
fn init_toml_escapes_workspace_globs() {
    let dir = init_temp_dir("toml-escape");
    fs::write(
        dir.join("package.json"),
        r#"{"name": "init-test", "workspaces": ["packages/*", "apps/a\"b\\c"]}"#,
    )
    .unwrap();
    let output = run_fallow_raw(&["init", "--toml", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let content = fs::read_to_string(dir.join("fallow.toml")).unwrap();
    assert!(content.contains("[workspaces]"), "{content}");
    let parsed: toml::Value = toml::from_str(&content).unwrap();
    let patterns: Vec<&str> = parsed["workspaces"]["patterns"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(toml::Value::as_str)
        .collect();
    assert_eq!(patterns, ["packages/*", "apps/a\"b\\c"]);
    cleanup(&dir);
}

#[test]
fn init_exits_nonzero_if_config_exists() {
    let dir = init_temp_dir("exists");
    run_fallow_raw(&["init", "--root", dir.to_str().unwrap(), "--quiet"]);
    let output = run_fallow_raw(&["init", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_ne!(
        output.code, 0,
        "init should fail when config already exists"
    );
    cleanup(&dir);
}

/// After `init` writes the config, the user sees the command for the first
/// report. `--quiet` keeps that line out.
#[test]
fn init_names_the_first_report_as_next_step() {
    let dir = init_temp_dir("next-step");
    let output = run_fallow_raw(&["init", "--root", dir.to_str().unwrap()]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    // The test runs from another directory, so the command carries `--root`.
    assert!(
        output.stderr.contains("Next: run `fallow --root ")
            && output.stderr.contains("` for a first report"),
        "init must name the first report for its root, stderr: {}",
        output.stderr
    );
    cleanup(&dir);

    let dir = init_temp_dir("next-step-quiet");
    let output = run_fallow_raw(&["init", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        !output.stderr.contains("Next:"),
        "--quiet must drop the next step, stderr: {}",
        output.stderr
    );
    cleanup(&dir);
}

/// The bare-run setup hint on an unconfigured project offers the one-pass
/// agent setup, not the older `hooks install --target agent` command.
#[test]
fn bare_run_setup_hint_offers_agent_install_dry_run() {
    let dir = init_temp_dir("setup-hint");
    fs::write(
        dir.join("index.ts"),
        "import { used } from './helper';\nexport const main = used;\n",
    )
    .unwrap();
    fs::write(
        dir.join("helper.ts"),
        "export const used = 1;\nexport const unused = 2;\n",
    )
    .unwrap();
    let mut cmd = Command::new(crate::common::fallow_bin());
    crate::common::scrub_analysis_env(&mut cmd);
    for var in ["CI", "GITHUB_ACTIONS", "GITLAB_CI", "FALLOW_SUGGESTIONS"] {
        cmd.env_remove(var);
    }
    let output = cmd
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .args(["--root", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("`fallow setup agent install --dry-run` previews"),
        "the hint must offer the agent install dry run, stderr: {stderr}"
    );
    assert!(
        !stderr.contains("hooks install --target agent"),
        "the hint must not name the old gate command, stderr: {stderr}"
    );
    cleanup(&dir);
}

/// After `npx fallow`, a bare `fallow` is usually not on `PATH`, so the
/// setup hint names `npx fallow init`.
#[test]
fn bare_run_setup_hint_uses_npx_under_npm_exec() {
    let dir = init_temp_dir("setup-hint-npx");
    fs::write(
        dir.join("index.ts"),
        "import { used } from './helper';\nexport const main = used;\n",
    )
    .unwrap();
    fs::write(
        dir.join("helper.ts"),
        "export const used = 1;\nexport const unused = 2;\n",
    )
    .unwrap();
    let mut cmd = Command::new(crate::common::fallow_bin());
    crate::common::scrub_analysis_env(&mut cmd);
    for var in ["CI", "GITHUB_ACTIONS", "GITLAB_CI", "FALLOW_SUGGESTIONS"] {
        cmd.env_remove(var);
    }
    let output = cmd
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .env("npm_command", "exec")
        .args(["--root", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Setup: `npx fallow init` writes a config"),
        "the hint must name the npx form, stderr: {stderr}"
    );
    cleanup(&dir);
}

/// Issue #1794: without a local `node_modules/fallow/schema.json`, `fallow
/// init` writes the remote GitHub URL fallback.
#[test]
fn init_schema_falls_back_to_remote_without_local_schema() {
    let dir = init_temp_dir("schema-remote");
    let output = run_fallow_raw(&["init", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(
        output.code, 0,
        "init should succeed, stderr: {}",
        output.stderr
    );
    let config_path = dir.join(".fallowrc.json");
    let content = fs::read_to_string(&config_path).unwrap();
    assert!(
        content.contains(
            "\"$schema\": \"https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json\""
        ),
        "expected remote schema fallback without node_modules/fallow, got: {content}"
    );
    fallow_config::FallowConfig::load(&config_path)
        .unwrap_or_else(|e| panic!("init output must load as FallowConfig: {e:?}"));
    cleanup(&dir);
}

/// Issue #1794: with a local `node_modules/fallow/schema.json` present
/// (simulating an npm install of fallow), `fallow init` writes the local,
/// version-aligned schema path instead of the remote URL, and the resulting
/// config still loads through the real config loader.
#[test]
fn init_schema_prefers_local_when_node_modules_fallow_present() {
    let dir = init_temp_dir("schema-local");
    fs::create_dir_all(dir.join("node_modules/fallow")).unwrap();
    fs::write(dir.join("node_modules/fallow/schema.json"), "{}").unwrap();

    let output = run_fallow_raw(&["init", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(
        output.code, 0,
        "init should succeed, stderr: {}",
        output.stderr
    );
    let config_path = dir.join(".fallowrc.json");
    let content = fs::read_to_string(&config_path).unwrap();
    assert!(
        content.contains("\"$schema\": \"./node_modules/fallow/schema.json\""),
        "expected local schema path with node_modules/fallow present, got: {content}"
    );
    assert!(!content.contains("raw.githubusercontent.com"));

    fallow_config::FallowConfig::load(&config_path)
        .unwrap_or_else(|e| panic!("init output with local schema must load: {e:?}"));
    cleanup(&dir);
}

#[test]
fn hooks_namespace_installs_and_uninstalls_git_hook() {
    let dir = init_temp_dir("hooks-namespace-git");
    let git = crate::common::git_command(&dir)
        .arg("init")
        .arg("-q")
        .status()
        .expect("git init should run");
    assert!(git.success());

    let root = dir.to_str().unwrap();
    let install = crate::common::run_fallow_raw_with_clean_git(&[
        "--root", root, "setup", "hooks", "install", "--target", "git",
    ]);
    assert_eq!(
        install.code, 0,
        "hooks install --target git should succeed, stderr: {}",
        install.stderr
    );

    let hook_path = dir.join(".git/hooks/pre-commit");
    let hook = fs::read_to_string(&hook_path).unwrap();
    assert!(hook.contains("Generated by fallow setup hooks install --target git"));
    assert!(hook.contains("run_fallow audit --staged --quiet"));
    let uninstall = crate::common::run_fallow_raw_with_clean_git(&[
        "--root",
        root,
        "setup",
        "hooks",
        "uninstall",
        "--target",
        "git",
    ]);
    assert_eq!(
        uninstall.code, 0,
        "hooks uninstall --target git should succeed, stderr: {}",
        uninstall.stderr
    );
    assert!(!hook_path.exists());
    cleanup(&dir);
}

#[test]
fn hooks_namespace_agent_dry_run_uses_setup_hooks_engine() {
    let dir = init_temp_dir("hooks-namespace-agent");
    let output = run_fallow_raw(&[
        "--root",
        dir.to_str().unwrap(),
        "setup",
        "hooks",
        "install",
        "--target",
        "agent",
        "--agent",
        "claude",
        "--dry-run",
    ]);
    assert_eq!(
        output.code, 0,
        "hooks install --target agent should succeed, stderr: {}",
        output.stderr
    );
    assert!(
        output
            .stderr
            .contains("fallow setup hooks install --target agent (install) (dry run)"),
        "expected hooks namespace summary, stderr: {}",
        output.stderr
    );
    assert!(!dir.join(".claude").exists());
    cleanup(&dir);
}

#[test]
fn hooks_namespace_validation_respects_json_format() {
    let output = run_fallow_raw(&[
        "--format", "json", "setup", "hooks", "install", "--target", "git", "--agent", "claude",
    ]);
    assert_eq!(
        output.code, 2,
        "target mismatch should exit 2, stderr: {}",
        output.stderr
    );

    assert!(
        output.stderr.is_empty(),
        "json errors should not emit human stderr: {}",
        output.stderr
    );
    let json: serde_json::Value =
        serde_json::from_str(&output.stdout).expect("stdout should be structured JSON");
    assert_eq!(json["error"], true);
    assert!(
        json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("--agent, --user, --gitignore-claude, --strict, --no-strict, --local-only, and --no-local-only"),
        "unexpected error payload: {json}"
    );
}

#[cfg(unix)]
#[test]
fn lefthook_job_executes_project_local_fallow_outside_path() {
    let fixture = LefthookExecutionFixture::new();
    let local_fallow = fixture.root.join("node_modules/.bin/fallow");
    let args_file = fixture.root.join("fallow-args");
    write_test_executable(
        &local_fallow,
        &fixture.shell,
        r#"if [ "$1" = --version ]; then echo 'fallow 9.0.0'; exit 0; fi
printf '%s\n' "$@" > "$FALLOW_TEST_ARGS""#,
    );

    let lookup = Command::new(&fixture.shell)
        .args(["-c", "command -v fallow"])
        .current_dir(&fixture.root)
        .env_clear()
        .env("PATH", &fixture.restricted_bin)
        .status()
        .expect("probe restricted PATH");
    assert!(!lookup.success(), "fallow must not be available on PATH");

    assert!(fixture.run(&[("FALLOW_TEST_ARGS", &args_file)]).success());
    assert_eq!(
        fs::read_to_string(args_file).expect("project-local fallow must be invoked"),
        "audit\n--staged\n--quiet\n--gate-marker\npre-commit\n"
    );
}

#[cfg(unix)]
#[test]
fn lefthook_job_propagates_project_local_fallow_failure() {
    let fixture = LefthookExecutionFixture::new();
    write_test_executable(
        &fixture.root.join("node_modules/.bin/fallow"),
        &fixture.shell,
        "if [ \"$1\" = --version ]; then echo 'fallow 9.0.0'; exit 0; fi\nexit 23",
    );

    assert_eq!(fixture.run(&[]).code(), Some(23));
}

#[cfg(unix)]
#[test]
fn lefthook_job_prefers_the_project_local_fallow() {
    let fixture = LefthookExecutionFixture::new();
    let source_file = fixture.root.join("fallow-source");
    let args_file = fixture.root.join("fallow-args");

    write_test_executable(
        &fixture.root.join("node_modules/.bin/fallow"),
        &fixture.shell,
        "if [ \"$1\" = --version ]; then echo 'fallow 9.0.0'; exit 0; fi\nprintf '%s\\n' local > \"$FALLOW_TEST_SOURCE\"\nprintf '%s\\n' \"$@\" > \"$FALLOW_TEST_ARGS\"",
    );
    write_test_executable(
        &fixture.restricted_bin.join("fallow"),
        &fixture.shell,
        "if [ \"$1\" = --version ]; then echo 'fallow 9.0.0'; exit 0; fi\nprintf '%s\\n' path > \"$FALLOW_TEST_SOURCE\"",
    );

    assert!(
        fixture
            .run(&[
                ("FALLOW_TEST_ARGS", &args_file),
                ("FALLOW_TEST_SOURCE", &source_file),
            ])
            .success()
    );
    assert_eq!(fs::read_to_string(source_file).unwrap(), "local\n");
    assert_eq!(
        fs::read_to_string(args_file).unwrap(),
        "audit\n--staged\n--quiet\n--gate-marker\npre-commit\n"
    );
}

#[cfg(unix)]
#[test]
fn lefthook_job_uses_yarn_for_plug_and_play_dependency() {
    let fixture = LefthookExecutionFixture::new();
    let source_file = fixture.root.join("fallow-source");
    let args_file = fixture.root.join("fallow-args");
    write_test_executable(
        &fixture.restricted_bin.join("yarn"),
        &fixture.shell,
        r#"if [ "$1" = bin ] && [ "$2" = fallow ]; then
  printf '%s\n' /virtual/fallow
  exit 0
fi
if [ "$1" = exec ] && [ "$2" = fallow ]; then
  shift 2
  if [ "$1" = -- ] && [ "$2" = --version ]; then echo 'fallow 9.0.0'; exit 0; fi
  # Real yarn parses what follows the command name as its own flags and
  # forwards only what comes after the separator. Measured on yarn 1.22.22:
  # `yarn exec fallow audit --base HEAD` reaches the binary as `audit` alone,
  # so a stand-in that forwards everything would pass while the hook audits
  # the wrong base.
  if [ "$1" = -- ]; then
    shift
  else
    set --
  fi
  printf '%s\n' yarn > "$FALLOW_TEST_SOURCE"
  printf '%s\n' "$@" > "$FALLOW_TEST_ARGS"
  exit 0
fi
exit 1"#,
    );

    assert!(
        fixture
            .run(&[
                ("FALLOW_TEST_ARGS", &args_file),
                ("FALLOW_TEST_SOURCE", &source_file),
            ])
            .success()
    );
    assert_eq!(fs::read_to_string(source_file).unwrap(), "yarn\n");
    assert_eq!(
        fs::read_to_string(args_file).unwrap(),
        "audit\n--staged\n--quiet\n--gate-marker\npre-commit\n"
    );
}

#[cfg(unix)]
#[test]
fn lefthook_job_skips_yarn_without_fallow_binary() {
    let fixture = LefthookExecutionFixture::new();
    let source_file = fixture.root.join("fallow-source");
    write_test_executable(
        &fixture.restricted_bin.join("yarn"),
        &fixture.shell,
        r#"if [ "$1" = bin ] && [ "$2" = fallow ]; then
  exit 0
fi
if [ "$1" = exec ]; then
  printf '%s\n' invoked > "$FALLOW_TEST_SOURCE"
fi
exit 1"#,
    );

    assert!(
        fixture
            .run(&[("FALLOW_TEST_SOURCE", &source_file)])
            .success()
    );
    assert!(
        !source_file.exists(),
        "empty yarn bin output must not select yarn exec"
    );
}

#[cfg(unix)]
#[test]
fn lefthook_job_skips_failed_yarn_lookup_with_stdout() {
    let fixture = LefthookExecutionFixture::new();
    let source_file = fixture.root.join("fallow-source");
    write_test_executable(
        &fixture.restricted_bin.join("yarn"),
        &fixture.shell,
        r#"if [ "$1" = bin ] && [ "$2" = fallow ]; then
  printf '%s\n' "Usage Error: Couldn't find a binary named fallow"
  exit 1
fi
if [ "$1" = exec ]; then
  printf '%s\n' invoked > "$FALLOW_TEST_SOURCE"
fi
exit 1"#,
    );

    assert!(
        fixture
            .run(&[("FALLOW_TEST_SOURCE", &source_file)])
            .success()
    );
    assert!(
        !source_file.exists(),
        "failed yarn bin lookup must not select yarn exec"
    );
}

/// Installs the standalone Git pre-commit hook in a new repository and runs
/// it with `PATH` reduced to `git`, the way a Git client without
/// `node_modules/.bin` on `PATH` starts it.
#[cfg(unix)]
struct GitHookExecutionFixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    shell: PathBuf,
    restricted_bin: PathBuf,
}

#[cfg(unix)]
impl GitHookExecutionFixture {
    fn new() -> Self {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fs::write(root.join("package.json"), r#"{"name":"git-hook-test"}"#).unwrap();
        let git = executable_on_path("git");
        let shell = executable_on_path("sh");
        let status = Command::new(&git)
            .args(["init", "-q"])
            .current_dir(&root)
            .env_clear()
            .status()
            .expect("initialize temporary Git repository");
        assert!(status.success());
        commit_empty(&git, &root);

        let output = crate::common::run_fallow_raw_with_clean_git(&[
            "--root",
            root.to_str().unwrap(),
            "setup",
            "hooks",
            "install",
            "--target",
            "git",
        ]);
        assert_eq!(output.code, 0, "hooks install failed: {}", output.stderr);
        assert!(root.join(".git/hooks/pre-commit").is_file());

        let restricted_bin = root.join("restricted-bin");
        fs::create_dir(&restricted_bin).unwrap();
        symlink(git, restricted_bin.join("git")).unwrap();
        Self {
            _dir: dir,
            root,
            shell,
            restricted_bin,
        }
    }

    fn run(&self, environment: &[(&str, &Path)]) -> std::process::Output {
        let mut command = Command::new(&self.shell);
        command
            .arg(self.root.join(".git/hooks/pre-commit"))
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", &self.restricted_bin);
        for (name, value) in environment {
            command.env(name, value);
        }
        command.output().expect("execute generated Git hook")
    }
}

/// A Git client keeps its own `PATH`, so a project-local install is not on
/// it. Without the `node_modules/.bin` arm the hook exits 0 and every commit
/// passes without an audit.
#[cfg(unix)]
#[test]
fn git_hook_runs_project_local_fallow_outside_path() {
    let fixture = GitHookExecutionFixture::new();
    let args_file = fixture.root.join("fallow-args");
    write_test_executable(
        &fixture.root.join("node_modules/.bin/fallow"),
        &fixture.shell,
        "if [ \"$1\" = --version ]; then echo 'fallow 9.0.0'; exit 0; fi\nprintf '%s\\n' \"$@\" > \"$FALLOW_TEST_ARGS\"\nexit 1",
    );

    let output = fixture.run(&[("FALLOW_TEST_ARGS", &args_file)]);

    assert_eq!(
        output.status.code(),
        Some(1),
        "a failed audit must block the commit: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(args_file).expect("project-local fallow must be invoked"),
        "audit\n--staged\n--quiet\n--gate-marker\npre-commit\n"
    );
}

/// When no install resolves, the hook keeps the commit, but it names the
/// skip on stderr so that the missing audit is visible.
#[cfg(unix)]
#[test]
fn git_hook_names_the_skip_when_no_fallow_resolves() {
    let fixture = GitHookExecutionFixture::new();

    let output = fixture.run(&[]);

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fallow not found") && stderr.contains("skipping the pre-commit audit"),
        "the hook must name the skip: {stderr}"
    );
}

/// `npx --no-install` finds an install that the other arms do not see. The
/// hook selects it only when it prints a fallow version.
#[cfg(unix)]
#[test]
fn git_hook_uses_npx_only_for_a_working_install() {
    let fixture = GitHookExecutionFixture::new();
    let args_file = fixture.root.join("fallow-args");
    write_test_executable(
        &fixture.restricted_bin.join("npx"),
        &fixture.shell,
        r#"if [ "$1" = --no-install ] && [ "$2" = fallow ]; then
  shift 2
  if [ "$1" = --version ]; then echo 'fallow 9.0.0'; exit 0; fi
  printf '%s\n' "$@" > "$FALLOW_TEST_ARGS"
  exit 1
fi
exit 1"#,
    );

    let output = fixture.run(&[("FALLOW_TEST_ARGS", &args_file)]);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(&args_file).expect("npx fallow must be invoked"),
        "audit\n--staged\n--quiet\n--gate-marker\npre-commit\n"
    );

    write_test_executable(
        &fixture.restricted_bin.join("npx"),
        &fixture.shell,
        "echo 'npm ERR! could not determine executable to run'\nexit 1",
    );
    fs::remove_file(&args_file).unwrap();
    let output = fixture.run(&[("FALLOW_TEST_ARGS", &args_file)]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stderr).contains("fallow not found"));
}

/// pnpm often installs only a project-local launcher. When that launcher
/// cannot run and no other install works, the hook must block the commit and
/// name the launcher and its first error line, not skip the audit.
#[cfg(unix)]
#[test]
fn git_hook_blocks_when_the_only_launcher_cannot_run() {
    let fixture = GitHookExecutionFixture::new();
    write_test_executable(
        &fixture.root.join("node_modules/.bin/fallow"),
        &fixture.shell,
        "echo \"Error: Cannot find module '@fallow-cli/darwin-arm64'\" >&2\necho 'Require stack:' >&2\nexit 1",
    );

    let output = fixture.run(&[]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "./node_modules/.bin/fallow cannot print its fallow version (Error: Cannot find module '@fallow-cli/darwin-arm64')"
        ),
        "the hook must name the broken launcher: {stderr}"
    );
    assert!(!stderr.contains("Require stack"), "{stderr}");
}

/// A stale global shim on `PATH` must not hide a working local install. The
/// hook and the agent gate then select the same install.
#[cfg(unix)]
#[test]
fn git_hook_skips_a_path_launcher_that_cannot_run() {
    let fixture = GitHookExecutionFixture::new();
    let args_file = fixture.root.join("fallow-args");
    write_test_executable(
        &fixture.restricted_bin.join("fallow"),
        &fixture.shell,
        "echo \"Error: Cannot find module 'fallow'\" >&2\nexit 1",
    );
    write_test_executable(
        &fixture.root.join("node_modules/.bin/fallow"),
        &fixture.shell,
        "if [ \"$1\" = --version ]; then echo 'fallow 9.0.0'; exit 0; fi\nprintf '%s\\n' \"$@\" > \"$FALLOW_TEST_ARGS\"\nexit 0",
    );

    let output = fixture.run(&[("FALLOW_TEST_ARGS", &args_file)]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(&args_file).expect("the local install must run the audit"),
        "audit\n--staged\n--quiet\n--gate-marker\npre-commit\n"
    );
}

#[test]
fn init_and_recommend_label_bun_workspaces_and_disclose_seed_overrides_against_defaults() {
    let defaults = fallow_config::FallowConfig::default();
    assert_eq!(defaults.duplication.min_occurrences, 2);
    assert_eq!(
        defaults.rules.unused_dependencies,
        fallow_config::Severity::Error
    );

    // JSONC init on a Bun monorepo with Vitest.
    let json_dir = tempfile::tempdir().unwrap();
    let root = json_dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"bun-mono","private":true,"packageManager":"bun@1.3.1","workspaces":["packages/*"],"devDependencies":{"vitest":"^3"}}"#,
    )
    .unwrap();
    fs::write(root.join("bun.lock"), "{}").unwrap();
    fs::write(root.join("tsconfig.json"), "{}").unwrap();

    let init_json = run_fallow_raw(&["init", "--root", root.to_str().unwrap(), "--quiet"]);
    assert_eq!(init_json.code, 0, "stderr: {}", init_json.stderr);
    assert!(
        init_json
            .stderr
            .contains("Detected: TypeScript monorepo (bun)"),
        "init must label Bun monorepo as bun, stderr: {}",
        init_json.stderr
    );
    assert!(
        !init_json.stderr.contains("monorepo (npm)"),
        "init must not mislabel Bun monorepo as npm, stderr: {}",
        init_json.stderr
    );
    assert!(
        init_json
            .stderr
            .contains("duplication.minOccurrences = 3 (default: 2)"),
        "stderr: {}",
        init_json.stderr
    );
    assert!(
        init_json
            .stderr
            .contains("rules.unused-dependency = warn (default: error)"),
        "stderr: {}",
        init_json.stderr
    );
    let jsonc_path = root.join(".fallowrc.json");
    let jsonc = fs::read_to_string(&jsonc_path).unwrap();
    assert!(jsonc.contains("changed from default 2 to 3"), "{jsonc}");
    assert!(
        jsonc.contains("lowered from default \"error\" to \"warn\" because Vitest"),
        "{jsonc}"
    );
    let loaded_json = fallow_config::FallowConfig::load(&jsonc_path).unwrap();
    assert_eq!(loaded_json.duplication.min_occurrences, 3);
    assert_eq!(
        loaded_json.rules.unused_dependencies,
        fallow_config::Severity::Warn
    );

    // TOML init on the same shape.
    let toml_dir = tempfile::tempdir().unwrap();
    let toml_root = toml_dir.path();
    fs::write(
        toml_root.join("package.json"),
        r#"{"name":"bun-mono","private":true,"packageManager":"bun@1.3.1","workspaces":["packages/*"],"devDependencies":{"vitest":"^3"}}"#,
    )
    .unwrap();
    fs::write(toml_root.join("bun.lock"), "{}").unwrap();
    fs::write(toml_root.join("tsconfig.json"), "{}").unwrap();

    let init_toml = run_fallow_raw(&[
        "init",
        "--toml",
        "--root",
        toml_root.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(init_toml.code, 0, "stderr: {}", init_toml.stderr);
    assert!(
        init_toml
            .stderr
            .contains("Detected: TypeScript monorepo (bun)"),
        "stderr: {}",
        init_toml.stderr
    );
    assert!(
        init_toml
            .stderr
            .contains("duplication.minOccurrences = 3 (default: 2)"),
        "stderr: {}",
        init_toml.stderr
    );
    assert!(
        init_toml
            .stderr
            .contains("rules.unused-dependency = warn (default: error)"),
        "stderr: {}",
        init_toml.stderr
    );
    let toml_path = toml_root.join("fallow.toml");
    let toml_text = fs::read_to_string(&toml_path).unwrap();
    assert!(
        toml_text.contains("changed from default 2 to 3"),
        "{toml_text}"
    );
    assert!(
        toml_text.contains("lowered from default \"error\" to \"warn\" because Vitest"),
        "{toml_text}"
    );
    let loaded_toml = fallow_config::FallowConfig::load(&toml_path).unwrap();
    assert_eq!(loaded_toml.duplication.min_occurrences, 3);
    assert_eq!(
        loaded_toml.rules.unused_dependencies,
        fallow_config::Severity::Warn
    );

    // Settings-only pnpm-workspace.yaml is not labeled as a monorepo.
    let pnpm_dir = tempfile::tempdir().unwrap();
    let pnpm_root = pnpm_dir.path();
    fs::write(pnpm_root.join("package.json"), r#"{"name":"single-pkg"}"#).unwrap();
    fs::write(
        pnpm_root.join("pnpm-workspace.yaml"),
        "minimumReleaseAge: 1440\n",
    )
    .unwrap();
    let init_pnpm = run_fallow_raw(&["init", "--root", pnpm_root.to_str().unwrap(), "--quiet"]);
    assert_eq!(init_pnpm.code, 0, "stderr: {}", init_pnpm.stderr);
    assert!(
        !init_pnpm.stderr.contains("monorepo"),
        "settings-only pnpm-workspace.yaml must not claim monorepo: {}",
        init_pnpm.stderr
    );
    assert!(
        init_pnpm
            .stderr
            .contains("duplication.minOccurrences = 3 (default: 2)"),
        "stderr: {}",
        init_pnpm.stderr
    );
    assert!(
        !init_pnpm.stderr.contains("rules.unused-dependency"),
        "no test framework means unused-dependency stays default: {}",
        init_pnpm.stderr
    );
}

#[test]
fn init_rejects_unsupported_format_without_writing_files() {
    for format in ["json", "sarif"] {
        let dir = init_temp_dir(&format!("reject-format-{format}"));
        let output = run_fallow_raw(&[
            "init",
            "--root",
            dir.to_str().unwrap(),
            "--format",
            format,
            "--quiet",
        ]);
        assert_eq!(
            output.code, 2,
            "init --format {format} must exit 2, stdout={}, stderr={}",
            output.stdout, output.stderr
        );
        let combined = format!("{}\n{}", output.stdout, output.stderr);
        assert!(
            combined.contains("--format human"),
            "error must name the supported format for init --format {format}: {combined}"
        );
        assert!(
            !dir.join(".fallowrc.json").exists(),
            "init --format {format} must not write .fallowrc.json"
        );
        cleanup(&dir);
    }

    let dir = init_temp_dir("accept-format-human");
    let output = run_fallow_raw(&[
        "init",
        "--root",
        dir.to_str().unwrap(),
        "--format",
        "human",
        "--quiet",
    ]);
    assert_eq!(
        output.code, 0,
        "init --format human must succeed, stderr={}",
        output.stderr
    );
    assert!(dir.join(".fallowrc.json").exists());
    cleanup(&dir);
}

#[test]
fn init_grouped_short_format_overrides_env_and_env_alone_stays_human() {
    let dir = init_temp_dir("reject-grouped-short-format");
    let output = crate::common::run_fallow_raw_with_env(
        &["init", "--root", dir.to_str().unwrap(), "-qfjson"],
        &[("FALLOW_FORMAT", "human")],
    );
    assert_eq!(
        output.code, 2,
        "FALLOW_FORMAT=human fallow init -qfjson must exit 2, stdout={}, stderr={}",
        output.stdout, output.stderr
    );
    assert!(
        !dir.join(".fallowrc.json").exists(),
        "init -qfjson must not write .fallowrc.json"
    );
    cleanup(&dir);

    // Without an explicit --format flag, init ignores FALLOW_FORMAT and stays human-only.
    let env_dir = init_temp_dir("env-only-stays-human");
    let env_output = crate::common::run_fallow_raw_with_env(
        &["init", "--root", env_dir.to_str().unwrap(), "--quiet"],
        &[("FALLOW_FORMAT", "json")],
    );
    assert_eq!(
        env_output.code, 0,
        "FALLOW_FORMAT=json fallow init without explicit --format must stay human-only, stderr={}",
        env_output.stderr
    );
    assert!(env_dir.join(".fallowrc.json").exists());
    cleanup(&env_dir);
}
