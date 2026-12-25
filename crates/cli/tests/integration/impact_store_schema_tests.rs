//! An older binary must not rewrite an Impact store that a newer Fallow wrote.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::common::{CommandOutput, run_fallow_raw_with_env};

const FUTURE_SCHEMA: u32 = u32::MAX;

/// Isolated user config dirs for every platform the store path resolves on.
fn isolated_env(home: &Path) -> Vec<(&'static str, String)> {
    let utf8 = |path: &Path| path.to_str().expect("utf8 path").to_owned();
    vec![
        ("HOME", utf8(home)),
        ("USERPROFILE", utf8(home)),
        ("APPDATA", utf8(&home.join("AppData"))),
        ("XDG_CONFIG_HOME", utf8(&home.join(".config"))),
    ]
}

fn run_isolated(home: &Path, args: &[&str]) -> CommandOutput {
    let env = isolated_env(home);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    run_fallow_raw_with_env(args, &env)
}

/// The single per-project store file under the isolated config dir.
fn find_store(home: &Path) -> PathBuf {
    let bases = [
        home.join("Library").join("Application Support"),
        home.join(".config"),
        home.join("AppData"),
    ];
    let mut found = Vec::new();
    for base in bases {
        let Ok(entries) = std::fs::read_dir(base.join("fallow").join("impact")) else {
            continue;
        };
        found.extend(
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "json")),
        );
    }
    assert_eq!(found.len(), 1, "expected one store file, found {found:?}");
    found.remove(0)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read store")
}

#[test]
fn older_binary_leaves_a_newer_schema_store_unchanged() {
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::tempdir().expect("project tempdir");
    let root = project.path().to_str().expect("utf8 root");

    let enable = run_isolated(
        home.path(),
        &["project", "impact", "enable", "--root", root, "--quiet"],
    );
    assert_eq!(enable.code, 0, "seed enable failed: {}", enable.stderr);
    let store = find_store(home.path());

    let future = format!(
        r#"{{"schema_version":{FUTURE_SCHEMA},"enabled":false,"records":[],"future_field":{{"sentinel":"preserve"}}}}"#
    );
    std::fs::write(&store, &future).expect("seed future store");

    for args in [
        [
            "project", "impact", "disable", "--root", root, "--format", "json", "--quiet",
        ],
        [
            "project", "impact", "enable", "--root", root, "--format", "json", "--quiet",
        ],
    ] {
        let output = run_isolated(home.path(), &args);
        assert_eq!(
            output.code, 2,
            "{args:?} must refuse a newer store: {} {}",
            output.stdout, output.stderr
        );
        let text = format!("{}{}", output.stdout, output.stderr);
        assert!(
            text.contains(&format!("schema_version {FUTURE_SCHEMA}")),
            "{args:?} must name the store schema: {text}"
        );
        assert_eq!(
            read(&store),
            future,
            "{args:?} must leave the store unchanged"
        );
    }

    let decline = run_isolated(
        home.path(),
        &["init", "--decline", "--root", root, "--quiet"],
    );
    assert_eq!(decline.code, 2, "init --decline must refuse a newer store");
    assert_eq!(read(&store), future);

    let status = run_isolated(
        home.path(),
        &[
            "project", "impact", "--root", root, "--format", "json", "--quiet",
        ],
    );
    assert_eq!(status.code, 0, "reads stay available: {}", status.stderr);
    assert_eq!(read(&store), future);
}

/// After `npx fallow project impact enable`, the tip names `npx fallow init --hooks`,
/// because a bare `fallow` is usually not on `PATH`.
#[test]
fn impact_enable_tip_uses_npx_under_npm_exec() {
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::tempdir().expect("project tempdir");
    let root = project.path().to_str().expect("utf8 root");
    let mut env = isolated_env(home.path());
    env.push(("npm_command", "exec".to_owned()));
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();

    let output = run_fallow_raw_with_env(&["project", "impact", "enable", "--root", root], &env);

    assert_eq!(output.code, 0, "enable failed: {}", output.stderr);
    assert!(
        output.stdout.contains("Tip: run `npx fallow init --hooks`"),
        "the tip must name the npx form: {}",
        output.stdout
    );
}

/// The env vars whose presence marks a CI run. The record gate skips CI runs,
/// so a test of the record path must remove them.
const CI_ENV_VARS: [&str; 3] = ["CI", "GITHUB_ACTIONS", "GITLAB_CI"];

/// Record counts of the store after one `fallow audit` and one bare `fallow`
/// run on a committed git project at `root`: `(records, project_records)`.
fn record_counts_after_runs(home: &Path, root: &Path) -> (usize, usize) {
    record_counts_after_runs_with_config(home, root, None)
}

/// [`record_counts_after_runs`] on a project with `config` as its
/// `.fallowrc.json`.
fn record_counts_after_runs_with_config(
    home: &Path,
    root: &Path,
    config: Option<&str>,
) -> (usize, usize) {
    record_counts_after_runs_with_audit_args(home, root, config, &[])
}

/// [`record_counts_after_runs_with_config`] with `audit_args` added to the
/// `fallow audit` command line.
fn record_counts_after_runs_with_audit_args(
    home: &Path,
    root: &Path,
    config: Option<&str>,
    audit_args: &[&str],
) -> (usize, usize) {
    record_counts_after_runs_with_args(home, root, config, audit_args, &[])
}

/// [`record_counts_after_runs_with_audit_args`] with `bare_args` added to the
/// bare `fallow` command line.
fn record_counts_after_runs_with_args(
    home: &Path,
    root: &Path,
    config: Option<&str>,
    audit_args: &[&str],
    bare_args: &[&str],
) -> (usize, usize) {
    std::fs::create_dir_all(root.join("src")).expect("create src");
    if let Some(config) = config {
        std::fs::write(root.join(".fallowrc.json"), config).expect("write config");
    }
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"impact-temp-root","main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(root.join("src/index.ts"), "export const used = 1;\n").expect("write index");
    super::common::git(root, &["init", "-q", "-b", "main"]);
    super::common::commit_all(root, "init");
    let root = root.to_str().expect("utf8 root");

    let enable = run_isolated(
        home,
        &["project", "impact", "enable", "--root", root, "--quiet"],
    );
    assert_eq!(enable.code, 0, "enable failed: {}", enable.stderr);

    let mut audit = vec![
        "audit", "--root", root, "--base", "HEAD", "--format", "json", "--quiet",
    ];
    audit.extend_from_slice(audit_args);
    let mut bare = vec!["--root", root, "--format", "json", "--quiet"];
    bare.extend_from_slice(bare_args);
    for args in [audit, bare] {
        run_recording(home, &args);
    }

    let store = read_store_json(home);
    let count = |field: &str| store[field].as_array().map_or(0, Vec::len);
    (count("records"), count("project_records"))
}

/// Run fallow with `args` outside CI, with the isolated config dirs of `home`,
/// so that the record gate can write the Impact store.
fn run_recording(home: &Path, args: &[&str]) {
    let mut cmd = std::process::Command::new(super::common::fallow_bin());
    cmd.env("RUST_LOG", "").env("NO_COLOR", "1");
    super::common::scrub_analysis_env(&mut cmd);
    for name in CI_ENV_VARS {
        cmd.env_remove(name);
    }
    for (key, value) in isolated_env(home) {
        cmd.env(key, value);
    }
    let output = cmd.args(args).output().expect("run fallow");
    assert!(
        output.status.code().is_some_and(|code| code < 2),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn read_store_json(home: &Path) -> serde_json::Value {
    serde_json::from_str(&read(&find_store(home))).expect("store json")
}

/// A project in the system temp folder is a test fixture or a throwaway clone.
/// A run there must not add a record to the user's Impact store (#4555).
#[test]
fn runs_in_temp_folder_record_no_impact() {
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::tempdir().expect("project tempdir");

    assert_eq!(
        record_counts_after_runs(home.path(), project.path()),
        (0, 0)
    );
}

/// Control for the test above: the same runs outside the temp folder record.
#[test]
fn runs_outside_temp_folder_record_impact() {
    let target_tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let temp = std::env::temp_dir();
    let canonical = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if canonical(target_tmp).starts_with(canonical(&temp))
        || (cfg!(unix) && canonical(target_tmp).starts_with(canonical(Path::new("/tmp"))))
    {
        // The gate skips every project in this target folder, so the control
        // has nothing to prove here.
        return;
    }
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::Builder::new()
        .prefix("impact-record-")
        .tempdir_in(target_tmp)
        .expect("project dir in target tmp");

    assert_eq!(
        record_counts_after_runs(home.path(), project.path()),
        (1, 1)
    );
}

/// `duplication.enabled: false` turns the duplication analysis off in both
/// commands. That is no narrowing of one run, so both runs still record.
#[test]
fn runs_with_duplication_off_in_the_config_record_impact() {
    let target_tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let temp = std::env::temp_dir();
    let canonical = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if canonical(target_tmp).starts_with(canonical(&temp))
        || (cfg!(unix) && canonical(target_tmp).starts_with(canonical(Path::new("/tmp"))))
    {
        // The gate skips every project in this target folder.
        return;
    }
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::Builder::new()
        .prefix("impact-no-duplication-")
        .tempdir_in(target_tmp)
        .expect("project dir in target tmp");

    assert_eq!(
        record_counts_after_runs_with_config(
            home.path(),
            project.path(),
            Some(r#"{"duplication": {"enabled": false}}"#),
        ),
        (1, 1)
    );
}

/// A project dir in the cargo target folder, or `None` when that folder is in
/// the temp folder. The record gate skips every project in the temp folder,
/// so a test of a record has nothing to prove there.
fn project_outside_temp_folder(prefix: &str) -> Option<tempfile::TempDir> {
    let target_tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let canonical = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if canonical(target_tmp).starts_with(canonical(&std::env::temp_dir()))
        || (cfg!(unix) && canonical(target_tmp).starts_with(canonical(Path::new("/tmp"))))
    {
        return None;
    }
    Some(
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(target_tmp)
            .expect("project dir in target tmp"),
    )
}

/// `audit.duplication: false` skips duplication in the audit only. The bare run
/// ignores the `audit` keys and runs duplication, so only the bare run has a
/// full selection.
#[test]
fn audit_duplication_false_records_the_bare_run_only() {
    let Some(project) = project_outside_temp_folder("impact-audit-duplication-off-") else {
        return;
    };
    let home = tempfile::tempdir().expect("home tempdir");

    assert_eq!(
        record_counts_after_runs_with_config(
            home.path(),
            project.path(),
            Some(r#"{"audit": {"duplication": false}}"#),
        ),
        (0, 1)
    );
}

/// `--skip-analyses architecture` narrows the dead-code findings, so the audit records
/// nothing.
#[test]
fn audit_skip_architecture_records_no_audit_run() {
    let Some(project) = project_outside_temp_folder("impact-skip-architecture-") else {
        return;
    };
    let home = tempfile::tempdir().expect("home tempdir");

    assert_eq!(
        record_counts_after_runs_with_audit_args(
            home.path(),
            project.path(),
            None,
            &["--skip-analyses", "architecture"],
        ),
        (0, 1)
    );
}

/// With `duplication.enabled: false`, the project has no duplication analysis.
/// `--skip-analyses duplication` then narrows nothing, so the audit still records.
#[test]
fn audit_skip_duplication_records_when_duplication_is_off_in_the_config() {
    let Some(project) = project_outside_temp_folder("impact-skip-duplication-off-") else {
        return;
    };
    let home = tempfile::tempdir().expect("home tempdir");

    assert_eq!(
        record_counts_after_runs_with_audit_args(
            home.path(),
            project.path(),
            Some(r#"{"duplication": {"enabled": false}}"#),
            &["--skip-analyses", "duplication"],
        ),
        (1, 1)
    );
}

/// With `duplication.enabled: false`, `--skip-analyses duplication` narrows nothing in either
/// command, so both runs record.
#[test]
fn skip_duplication_records_both_runs_when_duplication_is_off_in_the_config() {
    let Some(project) = project_outside_temp_folder("impact-both-skip-duplication-off-") else {
        return;
    };
    let home = tempfile::tempdir().expect("home tempdir");

    assert_eq!(
        record_counts_after_runs_with_args(
            home.path(),
            project.path(),
            Some(r#"{"duplication": {"enabled": false}}"#),
            &["--skip-analyses", "duplication"],
            &["--skip-analyses", "duplication"],
        ),
        (1, 1)
    );
}

/// `--only-analyses dead-code,architecture,health` selects the same analyses as `--skip-analyses duplication`, so
/// both runs record when `duplication.enabled` is false.
#[test]
fn all_enabled_analyses_record_both_runs_when_duplication_is_off_in_the_config() {
    let Some(project) = project_outside_temp_folder("impact-both-only-duplication-off-") else {
        return;
    };
    let home = tempfile::tempdir().expect("home tempdir");

    assert_eq!(
        record_counts_after_runs_with_args(
            home.path(),
            project.path(),
            Some(r#"{"duplication": {"enabled": false}}"#),
            &["--only-analyses", "dead-code,architecture,health"],
            &["--only-analyses", "dead-code,architecture,health"],
        ),
        (1, 1)
    );
}

/// When the project has duplication on, `--skip-analyses duplication` narrows the run, so
/// neither run records.
#[test]
fn skip_duplication_records_no_run_when_duplication_is_on() {
    let Some(project) = project_outside_temp_folder("impact-both-skip-duplication-on-") else {
        return;
    };
    let home = tempfile::tempdir().expect("home tempdir");

    assert_eq!(
        record_counts_after_runs_with_args(
            home.path(),
            project.path(),
            None,
            &["--skip-analyses", "duplication"],
            &["--skip-analyses", "duplication"],
        ),
        (0, 0)
    );
}

/// A function body long enough to form a clone group when two files hold it.
fn cloned_function(name: &str) -> String {
    let mut source = format!("export function {name}(items: number[]) {{\n  const out = [];\n");
    for step in 0..12 {
        writeln!(
            source,
            "  out.push(items.map((item) => item * {step}).filter((value) => value > {step}));"
        )
        .expect("write to String");
    }
    source.push_str("  return out;\n}\n");
    source
}

const DUPLICATION_OFF: &str = r#"{"duplication": {"enabled": false}}"#;

/// Write a committed project with one clone group (`src/first.ts` and
/// `src/second.ts`) to `dir` and turn Impact on in a fresh home.
fn clone_project(dir: &Path, config: Option<&str>) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home tempdir");
    std::fs::create_dir_all(dir.join("src")).expect("create src");
    if let Some(config) = config {
        std::fs::write(dir.join(".fallowrc.json"), config).expect("write config");
    }
    std::fs::write(
        dir.join("package.json"),
        r#"{"name":"impact-seeded-clones","main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(
        dir.join("src/index.ts"),
        "import { first } from './first';\nimport { second } from './second';\nexport const used = [first, second];\n",
    )
    .expect("write index");
    std::fs::write(dir.join("src/first.ts"), cloned_function("first")).expect("write first");
    std::fs::write(dir.join("src/second.ts"), cloned_function("second")).expect("write second");
    super::common::git(dir, &["init", "-q", "-b", "main"]);
    super::common::commit_all(dir, "init");
    let root = dir.to_str().expect("utf8 root");
    let enable = run_isolated(
        home.path(),
        &["project", "impact", "enable", "--root", root, "--quiet"],
    );
    assert_eq!(enable.code, 0, "enable failed: {}", enable.stderr);
    home
}

/// Run bare `fallow` on `project` with `extra` args, then read the store.
fn bare_run(home: &Path, project: &Path, extra: &[&str]) -> serde_json::Value {
    let root = project.to_str().expect("utf8 root");
    let bare = ["--root", root, "--format", "json", "--quiet"];
    run_recording(home, &[&bare[..], extra].concat());
    read_store_json(home)
}

/// The clone groups in the clone frontier of every worktree of `store`.
fn clone_groups(store: &serde_json::Value) -> usize {
    store["clone_frontier"].as_object().map_or(0, |worktrees| {
        worktrees
            .values()
            .filter_map(serde_json::Value::as_object)
            .map(serde_json::Map::len)
            .sum()
    })
}

fn record_count(store: &serde_json::Value, field: &str) -> usize {
    store[field].as_array().map_or(0, Vec::len)
}

fn resolved_kinds(store: &serde_json::Value) -> Vec<String> {
    store["recent_resolved"]
        .as_array()
        .expect("recent_resolved")
        .iter()
        .filter_map(|event| event["kind"].as_str().map(ToOwned::to_owned))
        .collect()
}

/// Assert that the bare run stored the clone group and credited nothing.
fn assert_seeded(store: &serde_json::Value) {
    assert_eq!(record_count(store, "project_records"), 1, "{store:#}");
    assert_eq!(clone_groups(store), 1, "{store:#}");
    assert_eq!(store["resolved_total"], 0, "{store:#}");
}

/// Assert that a record without duplication credited no clone group and kept
/// the stored clone group.
fn assert_clone_frontier_kept(store: &serde_json::Value) {
    assert_eq!(store["resolved_total"], 0, "{store:#}");
    assert!(resolved_kinds(store).is_empty(), "{store:#}");
    assert_eq!(clone_groups(store), 1, "{store:#}");
}

/// With `duplication.enabled: false`, a run with `--only-analyses dead-code,architecture,duplication,health`
/// still runs duplication and fills the clone frontier. A later `--skip-analyses duplication`
/// record does not run duplication, so it credits no clone group as resolved
/// and keeps the stored clone frontier.
#[test]
fn skip_duplication_record_keeps_clones_that_an_earlier_run_stored() {
    let Some(project) = project_outside_temp_folder("impact-skip-duplication-seeded-clones-")
    else {
        return;
    };
    let home = clone_project(project.path(), Some(DUPLICATION_OFF));
    let seeded = bare_run(
        home.path(),
        project.path(),
        &[
            "--only-analyses",
            "dead-code,architecture,duplication,health",
        ],
    );
    assert_seeded(&seeded);

    let store = bare_run(
        home.path(),
        project.path(),
        &["--skip-analyses", "duplication"],
    );
    assert_eq!(record_count(&store, "project_records"), 2, "{store:#}");
    assert_clone_frontier_kept(&store);
}

/// A bare run stores the clone group. After `duplication.enabled: false`, an
/// audit record of the clone files does not run duplication, so it credits no
/// clone group as resolved.
#[test]
fn audit_with_duplication_off_keeps_clones_that_a_bare_run_stored() {
    let Some(project) = project_outside_temp_folder("impact-audit-duplication-off-clones-") else {
        return;
    };
    let home = clone_project(project.path(), None);
    let dir = project.path();
    assert_seeded(&bare_run(home.path(), dir, &[]));

    std::fs::write(dir.join(".fallowrc.json"), DUPLICATION_OFF).expect("write config");
    for name in ["first", "second"] {
        let path = dir.join(format!("src/{name}.ts"));
        let source = format!("{}export const {name}Edited = 1;\n", cloned_function(name));
        std::fs::write(path, source).expect("edit clone file");
    }
    let root = dir.to_str().expect("utf8 root");
    run_recording(
        home.path(),
        &[
            "audit", "--root", root, "--base", "HEAD", "--format", "json", "--quiet",
        ],
    );
    let store = read_store_json(home.path());
    assert_eq!(record_count(&store, "records"), 1, "{store:#}");
    assert_clone_frontier_kept(&store);
}

/// A bare run stores the clone group. After `duplication.enabled: false`, the
/// next bare run does not run duplication, so it credits no clone group.
#[test]
fn bare_run_with_duplication_off_keeps_clones_that_an_earlier_run_stored() {
    let Some(project) = project_outside_temp_folder("impact-bare-duplication-off-clones-") else {
        return;
    };
    let home = clone_project(project.path(), None);
    let dir = project.path();
    assert_seeded(&bare_run(home.path(), dir, &[]));

    std::fs::write(dir.join(".fallowrc.json"), DUPLICATION_OFF).expect("write config");
    let store = bare_run(home.path(), dir, &[]);
    assert_eq!(record_count(&store, "project_records"), 2, "{store:#}");
    assert_clone_frontier_kept(&store);
}

/// Control: with duplication on, the removal of one clone file resolves the
/// clone group.
#[test]
fn bare_run_credits_a_clone_group_that_the_user_removed() {
    let Some(project) = project_outside_temp_folder("impact-bare-clone-removed-") else {
        return;
    };
    let home = clone_project(project.path(), None);
    let dir = project.path();
    assert_seeded(&bare_run(home.path(), dir, &[]));

    std::fs::remove_file(dir.join("src/second.ts")).expect("remove second");
    std::fs::write(
        dir.join("src/index.ts"),
        "import { first } from './first';\nexport const used = [first];\n",
    )
    .expect("write index");
    let store = bare_run(home.path(), dir, &[]);
    assert_eq!(record_count(&store, "project_records"), 2, "{store:#}");
    assert_eq!(store["resolved_total"], 1, "{store:#}");
    assert_eq!(resolved_kinds(&store), ["code-duplication"], "{store:#}");
    assert_eq!(clone_groups(&store), 0, "{store:#}");
}

/// A run with duplication off keeps the clone frontier. When the user turns
/// duplication on again and the clone is still there, the next run credits
/// nothing.
#[test]
fn bare_run_after_duplication_on_again_credits_no_clone_that_is_still_there() {
    let Some(project) = project_outside_temp_folder("impact-bare-duplication-on-again-") else {
        return;
    };
    let home = clone_project(project.path(), None);
    let dir = project.path();
    assert_seeded(&bare_run(home.path(), dir, &[]));

    let config = dir.join(".fallowrc.json");
    std::fs::write(&config, DUPLICATION_OFF).expect("write config");
    assert_clone_frontier_kept(&bare_run(home.path(), dir, &[]));

    std::fs::write(&config, r#"{"duplication": {"enabled": true}}"#).expect("write config");
    let store = bare_run(home.path(), dir, &[]);
    assert_eq!(record_count(&store, "project_records"), 3, "{store:#}");
    assert_clone_frontier_kept(&store);
}

/// The user removes every file of a stored clone group while duplication is
/// off. The group stays in the clone frontier, and the next run with
/// duplication on credits the removal.
#[test]
fn clone_removal_with_duplication_off_is_credited_when_duplication_is_on_again() {
    let Some(project) = project_outside_temp_folder("impact-clone-removed-while-off-") else {
        return;
    };
    let home = clone_project(project.path(), None);
    let dir = project.path();
    assert_seeded(&bare_run(home.path(), dir, &[]));

    let config = dir.join(".fallowrc.json");
    std::fs::write(&config, DUPLICATION_OFF).expect("write config");
    std::fs::remove_file(dir.join("src/first.ts")).expect("remove first");
    std::fs::remove_file(dir.join("src/second.ts")).expect("remove second");
    std::fs::write(dir.join("src/index.ts"), "export const used = [1];\n").expect("write index");
    assert_clone_frontier_kept(&bare_run(home.path(), dir, &[]));

    std::fs::write(&config, r#"{"duplication": {"enabled": true}}"#).expect("write config");
    let store = bare_run(home.path(), dir, &[]);
    assert_eq!(store["resolved_total"], 1, "{store:#}");
    assert_eq!(resolved_kinds(&store), ["code-duplication"], "{store:#}");
    assert_eq!(clone_groups(&store), 0, "{store:#}");
}

/// `fallow project impact status` prints a short human view: the tracking state, the
/// record count, the store file and the store key. The full report stays on bare
/// `fallow project impact`.
#[test]
fn impact_status_human_output_is_a_short_view() {
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::tempdir().expect("project tempdir");
    std::fs::write(project.path().join("package.json"), r#"{"name":"status"}"#)
        .expect("write package.json");
    let root = project.path().to_str().expect("utf8 root");

    let off = run_isolated(
        home.path(),
        &["project", "impact", "status", "--root", root],
    );
    assert_eq!(off.code, 0, "status failed: {}", off.stderr);
    let enable = run_isolated(
        home.path(),
        &["project", "impact", "enable", "--root", root, "--quiet"],
    );
    assert_eq!(enable.code, 0, "enable failed: {}", enable.stderr);
    let on = run_isolated(
        home.path(),
        &["project", "impact", "status", "--root", root],
    );
    assert_eq!(on.code, 0, "status failed: {}", on.stderr);

    let store_line = |stdout: &str| {
        stdout
            .lines()
            .map(|line| {
                if line.starts_with("  Store file: ") {
                    "  Store file: <store>".to_owned()
                } else if line.starts_with("  Store key: ") {
                    "  Store key: <key>".to_owned()
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    insta::assert_snapshot!("impact_status_human_off", store_line(&off.stdout));
    insta::assert_snapshot!("impact_status_human_on", store_line(&on.stdout));
    assert!(
        !on.stdout.contains("CONTAINED AT COMMIT") && !on.stdout.contains("FALLOW IMPACT\n"),
        "status must not print the full report: {}",
        on.stdout
    );
}

/// The config folder bases that the store path can resolve to.
fn config_bases(home: &Path) -> [PathBuf; 3] {
    [
        home.join("Library").join("Application Support"),
        home.join(".config"),
        home.join("AppData"),
    ]
}

#[test]
fn impact_changes_exit_2_when_the_store_folder_is_a_file() {
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::tempdir().expect("project tempdir");
    let root = project.path().to_str().expect("utf8 root");
    for base in config_bases(home.path()) {
        std::fs::create_dir_all(base.join("fallow")).expect("config dir");
        std::fs::write(base.join("fallow").join("impact"), b"").expect("blocker file");
    }
    for args in [
        ["project", "impact", "disable", "--root", root].as_slice(),
        ["project", "impact", "enable", "--root", root].as_slice(),
        ["init", "--decline", "--root", root].as_slice(),
    ] {
        let output = run_isolated(home.path(), args);
        assert_eq!(
            output.code, 2,
            "{args:?} must fail when the store cannot be saved: {} {}",
            output.stdout, output.stderr
        );
        for word in ["disabled", "enabled", "hints"] {
            assert!(
                !output.stdout.contains(word),
                "{args:?} must not print success: {}",
                output.stdout
            );
        }
    }
}

#[test]
fn impact_default_exits_2_when_the_config_folder_is_a_file() {
    let home = tempfile::tempdir().expect("home tempdir");
    for base in config_bases(home.path()) {
        std::fs::create_dir_all(&base).expect("config base");
        std::fs::write(base.join("fallow"), b"").expect("blocker file");
    }
    let output = run_isolated(home.path(), &["project", "impact", "default", "on"]);
    assert_eq!(
        output.code, 2,
        "impact default must fail when the setting cannot be saved: {} {}",
        output.stdout, output.stderr
    );
    assert!(
        !output.stdout.contains("default"),
        "impact default must not print success: {}",
        output.stdout
    );
}

#[test]
fn reset_history_is_not_imported_again() {
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::tempdir().expect("project tempdir");
    let root = project.path().to_str().expect("utf8 root");
    let legacy_path = project.path().join(".fallow").join("impact.json");
    std::fs::create_dir_all(legacy_path.parent().unwrap()).expect("legacy dir");
    let legacy = r#"{"schema_version":3,"enabled":true,"explicit_decision":true,"records":[{"timestamp":"t0","version":"2.0.0","verdict":"warn","gate":false,"counts":{"total_findings":1,"dead_code":1,"complexity":0,"duplication":0}}],"containment":[]}"#;
    std::fs::write(&legacy_path, legacy).expect("legacy store");
    let record_count = || {
        let output = run_isolated(
            home.path(),
            &[
                "project", "impact", "--root", root, "--format", "json", "--quiet",
            ],
        );
        assert_eq!(output.code, 0, "impact report failed: {}", output.stderr);
        let value: serde_json::Value = serde_json::from_str(&output.stdout).expect("json");
        value["record_count"].as_u64().expect("record_count")
    };

    assert_eq!(record_count(), 1, "the legacy history is shown");
    let decline = run_isolated(
        home.path(),
        &["init", "--decline", "--root", root, "--quiet"],
    );
    assert_eq!(decline.code, 0, "init --decline failed: {}", decline.stderr);
    let reset = run_isolated(
        home.path(),
        &["project", "impact", "reset", "--root", root, "--quiet"],
    );
    assert_eq!(reset.code, 0, "impact reset failed: {}", reset.stderr);
    assert_eq!(record_count(), 0, "a reset stays reset");
    assert_eq!(read(&legacy_path), legacy, "the legacy file is unchanged");
}

#[cfg(unix)]
#[test]
fn impact_disable_exits_2_when_the_store_folder_is_read_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::tempdir().expect("project tempdir");
    let root = project.path().to_str().expect("utf8 root");
    let enable = run_isolated(
        home.path(),
        &["project", "impact", "enable", "--root", root, "--quiet"],
    );
    assert_eq!(enable.code, 0, "seed enable failed: {}", enable.stderr);
    let store = find_store(home.path());
    let dir = store.parent().expect("store folder").to_path_buf();
    let mode = |bits| std::fs::Permissions::from_mode(bits);
    std::fs::set_permissions(&dir, mode(0o555)).expect("read-only folder");
    let probe = dir.join("probe");
    if std::fs::write(&probe, b"").is_ok() {
        // The root user can write a read-only folder, so the input does not apply.
        let _ = std::fs::remove_file(&probe);
        std::fs::set_permissions(&dir, mode(0o755)).expect("restore folder");
        return;
    }
    let before = read(&store);
    let output = run_isolated(
        home.path(),
        &["project", "impact", "disable", "--root", root],
    );
    std::fs::set_permissions(&dir, mode(0o755)).expect("restore folder");
    assert_eq!(
        output.code, 2,
        "disable must fail when the store cannot be written: {} {}",
        output.stdout, output.stderr
    );
    assert!(
        output.stderr.contains("could not write"),
        "the error names the failed write: {}",
        output.stderr
    );
    assert!(!output.stdout.contains("disabled"), "{}", output.stdout);
    assert_eq!(read(&store), before, "the store is unchanged");
}

fn run_isolated_json(home: &Path, args: &[&str]) -> serde_json::Value {
    let output = run_isolated(home, args);
    assert_eq!(output.code, 0, "{args:?} stderr: {}", output.stderr);
    serde_json::from_str(&output.stdout).expect("valid json output")
}

#[test]
fn impact_mutations_emit_json_with_quiet_and_reject_unsupported_formats_before_writing() {
    let home = tempfile::tempdir().expect("home tempdir");
    let project = tempfile::tempdir().expect("project tempdir");
    let root = project.path().to_str().expect("utf8 root");

    let rejected_enable = run_isolated(
        home.path(),
        &[
            "project", "impact", "enable", "--root", root, "--format", "sarif", "--quiet",
        ],
    );
    assert_eq!(
        rejected_enable.code, 2,
        "stderr: {}",
        rejected_enable.stderr
    );
    let status_json = run_isolated_json(
        home.path(),
        &[
            "project", "impact", "status", "--root", root, "--format", "json", "--quiet",
        ],
    );
    assert_eq!(
        status_json["enabled"], false,
        "unsupported format must not mutate state: {status_json}"
    );

    let enable_json = run_isolated_json(
        home.path(),
        &[
            "project", "impact", "enable", "--root", root, "--format", "json", "--quiet",
        ],
    );
    assert_eq!(enable_json["action"], "enable");
    assert_eq!(enable_json["enabled"], true);
    assert_eq!(enable_json["changed"], true);

    let store = find_store(home.path());
    let before_reset = read(&store);
    let rejected_reset = run_isolated(
        home.path(),
        &[
            "project", "impact", "reset", "--all", "--root", root, "--format", "sarif",
        ],
    );
    assert_eq!(rejected_reset.code, 2, "stderr: {}", rejected_reset.stderr);
    assert_eq!(read(&store), before_reset);

    let mut env = isolated_env(home.path());
    env.push(("FALLOW_FORMAT", "sarif".to_owned()));
    let env_refs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let env_rejected = run_fallow_raw_with_env(
        &["project", "impact", "reset", "--all", "--root", root],
        &env_refs,
    );
    assert_eq!(env_rejected.code, 2, "stderr: {}", env_rejected.stderr);
    assert_eq!(read(&store), before_reset);

    let disable_json = run_isolated_json(
        home.path(),
        &[
            "project", "impact", "disable", "--root", root, "--format", "json", "--quiet",
        ],
    );
    assert_eq!(disable_json["action"], "disable");
    assert_eq!(disable_json["enabled"], false);
    assert_eq!(disable_json["changed"], true);

    let default_json = run_isolated_json(
        home.path(),
        &[
            "project", "impact", "default", "on", "--root", root, "--format", "json", "--quiet",
        ],
    );
    assert_eq!(default_json["action"], "default");
    assert_eq!(default_json["default"], "on");
    assert_eq!(default_json["enabled"], true);

    let reset_json = run_isolated_json(
        home.path(),
        &[
            "project", "impact", "reset", "--root", root, "--format", "json", "--quiet",
        ],
    );
    assert_eq!(reset_json["kind"], "impact");
    assert_eq!(reset_json["schema_version"], 1);
    assert!(reset_json["protocol_version"].is_u64());
    assert_eq!(reset_json["action"], "reset");
    assert_eq!(reset_json["scope"], "project");
    assert_eq!(reset_json["removed"], true);
}

#[test]
fn impact_enable_and_disable_changed_reflects_global_default() {
    let home = tempfile::tempdir().expect("home tempdir");
    let project_disable = tempfile::tempdir().expect("project_disable tempdir");
    let project_enable_with_default_on =
        tempfile::tempdir().expect("project_enable_with_default_on tempdir");
    let project_enable_with_default_off =
        tempfile::tempdir().expect("project_enable_with_default_off tempdir");

    let root_disable = project_disable.path().to_str().expect("utf8 root");
    let root_on = project_enable_with_default_on
        .path()
        .to_str()
        .expect("utf8 root");
    let root_off = project_enable_with_default_off
        .path()
        .to_str()
        .expect("utf8 root");

    let default_on = run_isolated(
        home.path(),
        &["project", "impact", "default", "on", "-qfjson"],
    );
    assert_eq!(default_on.code, 0, "stderr: {}", default_on.stderr);

    // With default on, disabling a fresh project flips effective status from enabled to disabled.
    let first_disable = run_isolated(
        home.path(),
        &[
            "project",
            "impact",
            "disable",
            "--root",
            root_disable,
            "-qfjson",
        ],
    );
    assert_eq!(first_disable.code, 0, "stderr: {}", first_disable.stderr);
    let disable_json: serde_json::Value =
        serde_json::from_str(&first_disable.stdout).expect("disable json");
    assert_eq!(disable_json["kind"], "impact");
    assert_eq!(disable_json["schema_version"], 1);
    assert!(disable_json["protocol_version"].is_u64());
    assert_eq!(disable_json["action"], "disable");
    assert_eq!(disable_json["enabled"], false);
    assert_eq!(disable_json["changed"], true, "{disable_json}");

    // A second disable leaves effective status unchanged.
    let second_disable = run_isolated(
        home.path(),
        &[
            "project",
            "impact",
            "disable",
            "--root",
            root_disable,
            "-qfjson",
        ],
    );
    assert_eq!(second_disable.code, 0, "stderr: {}", second_disable.stderr);
    let second_disable_json: serde_json::Value =
        serde_json::from_str(&second_disable.stdout).expect("second disable json");
    assert_eq!(
        second_disable_json["changed"], false,
        "{second_disable_json}"
    );

    // With default on, enabling a fresh project does not flip effective status (already enabled).
    let enable_under_default_on = run_isolated(
        home.path(),
        &["project", "impact", "enable", "--root", root_on, "-qfjson"],
    );
    assert_eq!(
        enable_under_default_on.code, 0,
        "stderr: {}",
        enable_under_default_on.stderr
    );
    let enable_on_json: serde_json::Value =
        serde_json::from_str(&enable_under_default_on.stdout).expect("enable json");
    assert_eq!(enable_on_json["enabled"], true);
    assert_eq!(enable_on_json["changed"], false, "{enable_on_json}");

    // With default off, enabling a fresh project flips effective status from disabled to enabled.
    let default_off = run_isolated(
        home.path(),
        &["project", "impact", "default", "off", "-qfjson"],
    );
    assert_eq!(default_off.code, 0, "stderr: {}", default_off.stderr);
    let enable_under_default_off = run_isolated(
        home.path(),
        &["project", "impact", "enable", "--root", root_off, "-qfjson"],
    );
    assert_eq!(
        enable_under_default_off.code, 0,
        "stderr: {}",
        enable_under_default_off.stderr
    );
    let enable_off_json: serde_json::Value =
        serde_json::from_str(&enable_under_default_off.stdout).expect("enable json");
    assert_eq!(enable_off_json["enabled"], true);
    assert_eq!(enable_off_json["changed"], true, "{enable_off_json}");

    let second_enable = run_isolated(
        home.path(),
        &["project", "impact", "enable", "--root", root_off, "-qfjson"],
    );
    assert_eq!(second_enable.code, 0, "stderr: {}", second_enable.stderr);
    let second_enable_json: serde_json::Value =
        serde_json::from_str(&second_enable.stdout).expect("second enable json");
    assert_eq!(second_enable_json["changed"], false, "{second_enable_json}");
}
