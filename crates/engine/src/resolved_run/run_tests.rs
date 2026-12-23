use crate::resolved_run::SessionAdjustmentsFlags;
use std::path::{Path, PathBuf};

use fallow_config::{
    AnalysisSelection, CommandKind, ConfigFallback, ConfigKey, EnvSnapshot, PlannedAnalysis,
    RunInputs, SelectionInput, SkipReason, Surface,
};
use fallow_types::rules::{Rule, RuleSurface};
use fallow_types::sourced::{Given, Origin, Source};

use super::resolve::{InputField, InputProblem, ResolveError, resolve_run};
use super::{AnalysisSlot, ResolvedRun, SessionAdjustments};
use crate::programmatic::ArchitectureSelection;
use crate::project_config::ProductionModes;

const ORIGIN: Origin = Origin::Flag("--test");

const fn given<T>(value: T) -> Given<T> {
    Given {
        value,
        origin: ORIGIN,
    }
}

fn project(config: Option<&str>) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    std::fs::create_dir(root.join(".git")).expect("git marker");
    std::fs::write(root.join("package.json"), r#"{"name":"app"}"#).expect("package.json");
    if let Some(config) = config {
        std::fs::write(root.join(".fallowrc.json"), config).expect("config");
    }
    (dir, root)
}

fn combined(root: &Path) -> RunInputs {
    let mut inputs = RunInputs::new(
        Surface::Cli,
        EnvSnapshot::none().with_cwd(root.to_path_buf()),
        CommandKind::Combined,
        SelectionInput::Lists {
            only: Vec::new(),
            skip: Vec::new(),
            origin: ORIGIN,
        },
    );
    inputs.threads = Some(given(2));
    inputs
}

fn resolve(inputs: &RunInputs) -> ResolvedRun {
    resolve_run(inputs).expect("the run resolves")
}

const SPLIT_CONFIG: &str = r#"{
  "production": { "deadCode": true, "health": true, "duplication": false },
  "duplication": { "enabled": true }
}"#;

#[test]
fn the_run_keeps_the_surface_the_command_and_the_root() {
    let (_dir, root) = project(None);
    let run = resolve(&combined(&root));
    assert_eq!(run.surface(), Surface::Cli);
    assert_eq!(run.command(), CommandKind::Combined);
    assert_eq!(run.root().value(), &root);
    assert_eq!(
        run.root().source(),
        &Source::Default {
            rule: "current-dir"
        }
    );
    assert_eq!(
        run.config_file().source(),
        &Source::Default { rule: "no-config" }
    );
}

#[test]
fn each_production_mode_gets_its_own_config() {
    let (_dir, root) = project(Some(SPLIT_CONFIG));
    let run = resolve(&combined(&root));
    assert_eq!(
        run.production_modes(),
        ProductionModes {
            dead_code: true,
            health: true,
            duplication: false,
        }
    );
    let runnable = |analysis| match run.analysis(analysis) {
        AnalysisSlot::Runs(runnable) => runnable,
        AnalysisSlot::Skipped { .. } => panic!("{analysis:?} runs"),
    };
    let dead_code = runnable(PlannedAnalysis::DeadCode);
    let duplication = runnable(PlannedAnalysis::Duplication);
    let health = runnable(PlannedAnalysis::Health);
    assert_eq!(dead_code.analysis(), PlannedAnalysis::DeadCode);
    assert!(dead_code.config().production());
    assert!(!duplication.config().production());
    assert!(dead_code.shares_files_with(health));
    assert!(!dead_code.shares_files_with(duplication));
    assert_eq!(
        run.config().production,
        fallow_config::ProductionConfig::PerAnalysis(fallow_config::PerAnalysisProductionConfig {
            dead_code: true,
            health: true,
            duplication: false,
            ignore: Vec::new(),
        }),
        "the run keeps the config before the production mode is flattened"
    );
    let session = dead_code.open_session();
    assert!(session.config().production());
    assert_eq!(
        session.config_path(),
        Some(root.join(".fallowrc.json").as_path())
    );
}

#[test]
fn a_skipped_analysis_has_its_config_key() {
    let (_dir, root) = project(Some(r#"{ "duplication": { "enabled": false } }"#));
    let run = resolve(&combined(&root));
    let AnalysisSlot::Skipped { reason } = run.analysis(PlannedAnalysis::Duplication) else {
        panic!("duplication is off");
    };
    assert_eq!(
        reason.value(),
        &AnalysisSelection::Skipped(SkipReason::Config(ConfigKey::DuplicationEnabled))
    );
    assert_eq!(
        reason.source(),
        &Source::ConfigFile {
            file: root.join(".fallowrc.json"),
            key: "duplication.enabled",
        }
    );
}

#[test]
fn a_session_adjustment_leaves_the_run_and_other_sessions_unchanged() {
    let (_dir, root) = project(None);
    let run = resolve(&combined(&root));
    let dead_code = runnable(&run, PlannedAnalysis::DeadCode);
    let session = dead_code.open_session_adjusted(SessionAdjustments {
        flags: SessionAdjustmentsFlags::SHOW_CASCADE.with(SessionAdjustmentsFlags::SHARED_STATE),
        ..Default::default()
    });
    assert!(session.config().show_cascade());
    assert!(!dead_code.config().show_cascade());
    let plain = dead_code.open_session();
    assert!(!plain.config().show_cascade());
    assert_ne!(
        session.config().cache_config_hash,
        plain.config().cache_config_hash
    );
    assert_eq!(session.config().production(), plain.config().production());
    assert_eq!(session.config().threads, plain.config().threads);
}

#[test]
fn the_view_names_each_decision_and_no_env_value() {
    let (_dir, root) = project(Some(SPLIT_CONFIG));
    let env = EnvSnapshot::from_pairs(
        &[
            ("FALLOW_PRODUCTION_DUPLICATION", "true"),
            ("FALLOW_CHANGED_SINCE", "secret-ref"),
        ],
        Some(&root),
    );
    let mut with_env = RunInputs::new(
        Surface::Cli,
        env,
        CommandKind::Combined,
        combined(&root).selection,
    );
    with_env.threads = Some(given(2));
    with_env.include_entry_exports = Some(given(true));
    let view = serde_json::to_value(resolve(&with_env).view(ArchitectureSelection::All))
        .expect("view serializes");
    assert_eq!(view["schema_version"], 1);
    assert_eq!(view["surface"], "cli");
    assert_eq!(view["command"], "combined");
    assert_eq!(
        view["analyses"]["duplication"]["production"]["source"],
        serde_json::json!({ "kind": "environment", "name": "FALLOW_PRODUCTION_DUPLICATION" })
    );
    assert_eq!(
        view["analyses"]["dead_code"]["production"]["source"]["key"],
        "production.deadCode"
    );
    assert_eq!(view["settings"]["threads"]["value"], 2);
    assert_eq!(
        view["settings"]["include_entry_exports"]["source"],
        serde_json::json!({ "kind": "given", "origin": { "kind": "flag", "name": "--test" } })
    );
    assert_eq!(view["settings"]["allow_remote_extends"]["value"], false);
    assert_eq!(view["settings"]["package_baselines"]["value"], true);
    assert_eq!(
        view["env"],
        serde_json::json!({
            "read": ["FALLOW_PRODUCTION_DUPLICATION"],
            "ignored": ["FALLOW_CHANGED_SINCE"],
        })
    );
    assert!(!view.to_string().contains("secret-ref"));
    assert_eq!(view["fell_back"], false);
}

#[test]
fn plugin_readiness_names_a_missing_plugin_file() {
    let (_dir, root) = project(Some(r#"{ "plugins": ["plugins/missing.json"] }"#));
    let mut inputs = combined(&root);
    inputs.config_fallback = ConfigFallback::Fail;
    let result = resolve_run(&inputs);
    let run = match result {
        Ok(run) => run,
        Err(ResolveError::ConfigInvalid { file, message }) => {
            panic!("{file:?}: {message}")
        }
        Err(err) => panic!("{err:?}"),
    };
    assert_eq!(run.plugin_readiness().len(), 1);
}

#[test]
fn input_errors_name_the_field() {
    let (_dir, root) = project(None);
    let mut inputs = combined(&root);
    inputs.threads = Some(given(0));
    assert!(matches!(
        resolve_run(&inputs),
        Err(ResolveError::Input {
            field: InputField::Threads,
            problem: InputProblem::Zero,
            ..
        })
    ));

    let mut inputs = combined(&root);
    inputs.threads = Some(given(crate::thread_pool::MAX_THREADS + 1));
    assert!(matches!(
        resolve_run(&inputs),
        Err(ResolveError::Input {
            field: InputField::Threads,
            problem: InputProblem::InvalidValue,
            ..
        })
    ));

    let inputs = RunInputs::new(
        Surface::Api,
        EnvSnapshot::none(),
        CommandKind::Combined,
        SelectionInput::Single(PlannedAnalysis::DeadCode),
    );
    assert!(matches!(
        resolve_run(&inputs),
        Err(ResolveError::Input {
            field: InputField::Root,
            problem: InputProblem::CwdUnavailable,
            ..
        })
    ));

    let mut inputs = combined(&root);
    inputs.root = Some(given(root.join("missing")));
    assert!(matches!(
        resolve_run(&inputs),
        Err(ResolveError::Input {
            field: InputField::Root,
            problem: InputProblem::Invalid,
            ..
        })
    ));

    let mut inputs = RunInputs::new(
        Surface::Api,
        EnvSnapshot::none(),
        CommandKind::Combined,
        SelectionInput::Single(PlannedAnalysis::DeadCode),
    );
    inputs.root = Some(given(root));
    inputs.config_path = Some(given(PathBuf::from("custom.json")));
    assert!(matches!(
        resolve_run(&inputs),
        Err(ResolveError::Input {
            field: InputField::ConfigPath,
            problem: InputProblem::CwdUnavailable,
            ..
        })
    ));
}

const MB: u64 = 1024 * 1024;

/// A combined CLI run of `root` with the variables of `pairs`.
fn combined_with_env(root: &Path, pairs: &[(&str, &str)]) -> RunInputs {
    let mut inputs = RunInputs::new(
        Surface::Cli,
        EnvSnapshot::from_pairs(pairs, Some(root)),
        CommandKind::Combined,
        combined(root).selection,
    );
    inputs.threads = Some(given(2));
    inputs
}

fn runnable(run: &ResolvedRun, analysis: PlannedAnalysis) -> super::Runnable<'_> {
    match run.analysis(analysis) {
        AnalysisSlot::Runs(runnable) => runnable,
        AnalysisSlot::Skipped { .. } => panic!("{analysis:?} runs"),
    }
}

/// The config that a dead-code session resolves for duplication, which runs
/// in another production mode.
fn own_duplication_config(run: &ResolvedRun) -> fallow_config::ResolvedConfig {
    let session = runnable(run, PlannedAnalysis::DeadCode).open_session();
    session
        .own_duplication_config()
        .expect("duplication has its own production mode")
        .clone()
}

#[test]
fn the_own_duplication_scope_keeps_the_given_settings() {
    let (_dir, root) = project(Some(SPLIT_CONFIG));
    let mut inputs = combined_with_env(&root, &[("FALLOW_MAX_FILE_SIZE", "5")]);
    inputs.max_file_size_mb = Some(given(1));
    inputs.cache_dir = Some(given(PathBuf::from("given-cache")));
    inputs.include_entry_exports = Some(given(true));
    let run = resolve(&inputs);
    let duplication = runnable(&run, PlannedAnalysis::Duplication);
    assert_eq!(duplication.config().max_file_size_bytes, Some(MB));
    let own = own_duplication_config(&run);
    assert!(!own.production());
    assert_eq!(own.max_file_size_bytes, Some(MB));
    assert_eq!(own.cache_dir, root.join("given-cache"));
    assert!(own.include_entry_exports());
    assert_eq!(own.cache_dir, duplication.config().cache_dir);
}

#[test]
fn the_own_duplication_scope_reads_the_environment() {
    let (_dir, root) = project(Some(SPLIT_CONFIG));
    let run = resolve(&combined_with_env(
        &root,
        &[
            ("FALLOW_MAX_FILE_SIZE", "5"),
            ("FALLOW_CACHE_MAX_SIZE", "33"),
        ],
    ));
    let own = own_duplication_config(&run);
    assert_eq!(own.max_file_size_bytes, Some(5 * MB));
    assert_eq!(own.cache_max_size_mb, Some(33));
}

/// A split production config with a package baseline.
const BASELINE_CONFIG: &str = r#"{
  "production": { "deadCode": true, "health": true, "duplication": false },
  "workspaces": { "changedSince": { "packages/web": "main" } }
}"#;

fn baselines(run: &ResolvedRun) -> Vec<String> {
    runnable(run, PlannedAnalysis::DeadCode)
        .config()
        .workspace_changed_since
        .keys()
        .cloned()
        .collect()
}

#[test]
fn a_given_package_baselines_wins_over_the_environment() {
    let web = vec!["packages/web".to_owned()];
    let (_dir, root) = project(Some(BASELINE_CONFIG));
    let off = [("FALLOW_PACKAGE_BASELINES", "off")];

    let run = resolve(&combined_with_env(&root, &off));
    assert!(!*run.settings().package_baselines.value());
    assert!(baselines(&run).is_empty(), "the variable clears the map");

    let mut inputs = combined_with_env(&root, &off);
    inputs.package_baselines = Some(given(true));
    let run = resolve(&inputs);
    assert!(*run.settings().package_baselines.value());
    assert_eq!(baselines(&run), web);
    assert_eq!(
        own_duplication_config(&run)
            .workspace_changed_since
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        web
    );

    let mut inputs = combined_with_env(&root, &[]);
    inputs.package_baselines = Some(given(false));
    let run = resolve(&inputs);
    assert!(baselines(&run).is_empty());
    assert!(
        own_duplication_config(&run)
            .workspace_changed_since
            .is_empty()
    );
}

#[test]
fn a_run_sees_a_checkout_created_after_a_failed_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let checkout = dunce::canonicalize(dir.path()).expect("canonical root");
    let root = checkout.join("app");
    std::fs::create_dir(&root).expect("app dir");
    std::fs::write(root.join("package.json"), r#"{"name":"app"}"#).expect("package.json");
    std::fs::write(checkout.join("CODEOWNERS"), "* @team\n").expect("CODEOWNERS");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"codeowners":"../CODEOWNERS"}"#,
    )
    .expect("config");

    resolve_run(&combined(&root)).expect_err("the path leaves the project");
    std::fs::create_dir(checkout.join(".git")).expect("git marker");
    resolve_run(&combined(&root)).expect("the path is inside the checkout");
}

#[test]
fn a_selection_error_does_not_fall_back() {
    let (_dir, root) = project(None);
    let mut inputs = combined(&root);
    inputs.config_fallback = ConfigFallback::DefaultsOnDiscoveredError;
    inputs.selection = SelectionInput::Lists {
        only: Vec::new(),
        skip: vec![
            PlannedAnalysis::DeadCode,
            PlannedAnalysis::Duplication,
            PlannedAnalysis::Health,
        ],
        origin: ORIGIN,
    };
    assert!(matches!(
        resolve_run(&inputs),
        Err(ResolveError::NothingSelected { .. })
    ));
}

#[test]
fn a_given_include_entry_exports_wins_over_a_workspace_false() {
    let (_dir, root) = project(Some(
        r#"{ "workspaces": { "settings": { "packages/a": { "includeEntryExports": false } } } }"#,
    ));
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"app","workspaces":["packages/*"]}"#,
    )
    .expect("root manifest");
    std::fs::create_dir_all(root.join("packages/a")).expect("workspace dir");
    std::fs::write(root.join("packages/a/package.json"), r#"{"name":"a"}"#)
        .expect("workspace manifest");
    let file = root.join("packages/a/index.ts");
    let include_for = |given_include: Option<bool>| {
        let mut inputs = combined(&root);
        inputs.include_entry_exports = given_include.map(given);
        let run = resolve(&inputs);
        let AnalysisSlot::Runs(dead_code) = run.analysis(PlannedAnalysis::DeadCode) else {
            panic!("dead code runs");
        };
        let config = dead_code.config();
        config
            .workspace_settings
            .bind(&root, dead_code.workspaces());
        config.include_entry_exports_for(&file)
    };
    assert!(!include_for(None));
    assert!(include_for(Some(true)));
}

/// The workspace discovery of the resolver matches the ignore globs. An
/// adjustment that writes only rule settings still opens a session after it.
#[test]
fn a_rule_adjustment_opens_a_session_after_the_workspace_discovery() {
    let (_dir, root) = project(Some(r#"{ "ignorePatterns": ["gen/**"] }"#));
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"app","workspaces":["packages/*"]}"#,
    )
    .expect("root manifest");
    std::fs::create_dir_all(root.join("packages/empty")).expect("workspace dir");
    let run = resolve(&combined(&root));
    let AnalysisSlot::Runs(dead_code) = run.analysis(PlannedAnalysis::DeadCode) else {
        panic!("dead code runs");
    };
    let session = dead_code.open_session_adjusted(SessionAdjustments {
        flags: SessionAdjustmentsFlags::SHOW_CASCADE,
        ..Default::default()
    });
    assert!(session.config().show_cascade());
    assert!(
        session
            .config()
            .ignore_patterns
            .same_globs(&dead_code.config().ignore_patterns)
    );
}

#[test]
fn api_type_aware_inputs_override_the_environment_and_config_independently() {
    use fallow_config::TypeAwareRequire;
    let (_dir, root) = project(Some(
        r#"{"typeAware":{"enabled":false,"projects":["config.json"],"require":"best-effort"}}"#,
    ));
    let mut inputs = RunInputs::new(
        Surface::Api,
        EnvSnapshot::from_pairs(
            &[
                ("FALLOW_TYPE_AWARE", "1"),
                ("FALLOW_TYPE_AWARE_PROJECTS", "env.json"),
                ("FALLOW_TYPE_AWARE_REQUIRE", "complete"),
            ],
            Some(&root),
        ),
        CommandKind::DeadCode,
        SelectionInput::Single(PlannedAnalysis::DeadCode),
    );
    let run = resolve(&inputs);
    let env = run.type_aware().unwrap();
    assert!(env.enabled.value());
    assert_eq!(env.projects.value(), &[PathBuf::from("env.json")]);
    assert_eq!(*env.require.value(), TypeAwareRequire::Complete);
    inputs.type_aware.enabled = Some(given(false));
    inputs.type_aware.projects = Some(given(vec![PathBuf::from("api.json")]));
    inputs.type_aware.require = Some(given(TypeAwareRequire::BestEffort));
    let run = resolve(&inputs);
    let api = run.type_aware().unwrap();
    assert!(!api.enabled.value());
    assert_eq!(api.projects.value(), &[PathBuf::from("api.json")]);
    assert_eq!(*api.require.value(), TypeAwareRequire::BestEffort);
}

/// The run resolves with a type-aware value that it cannot use, and returns
/// the error only to a reader of the type-aware settings. Duplication and the
/// language server read no type-aware variable.
#[test]
fn an_unknown_type_aware_value_fails_only_the_type_aware_reader() {
    let (_dir, root) = project(Some(r#"{ "typeAware": { "enabled": true } }"#));
    let env = EnvSnapshot::from_pairs(&[("FALLOW_TYPE_AWARE", "maybe")], Some(&root));
    let inputs = RunInputs::new(
        Surface::Cli,
        env.clone(),
        CommandKind::DeadCode,
        SelectionInput::Single(PlannedAnalysis::DeadCode),
    );
    let run = resolve(&inputs);
    assert!(matches!(
        run.type_aware(),
        Err(ResolveError::Input {
            field: InputField::Env(fallow_config::EnvVar::TypeAware),
            problem: InputProblem::InvalidValue,
            ..
        })
    ));
    for (surface, command, analysis) in [
        (Surface::Lsp, CommandKind::Editor, PlannedAnalysis::DeadCode),
        (
            Surface::Cli,
            CommandKind::Duplication,
            PlannedAnalysis::Duplication,
        ),
        (
            Surface::Mcp,
            CommandKind::Duplication,
            PlannedAnalysis::Duplication,
        ),
        (
            Surface::Node,
            CommandKind::Duplication,
            PlannedAnalysis::Duplication,
        ),
    ] {
        let inputs = RunInputs::new(
            surface,
            env.clone(),
            command,
            SelectionInput::Single(analysis),
        );
        let run = resolve(&inputs);
        let settings = run.type_aware().expect("settings");
        assert!(
            run.env_ignored()
                .contains(&fallow_config::EnvVar::TypeAware)
        );
        assert!(settings.enabled.value());
        assert!(matches!(
            settings.enabled.source(),
            Source::ConfigFile {
                key: "typeAware.enabled",
                ..
            }
        ));
    }
}

/// Whether `files` lists the source file `name` under `src/`.
fn lists_source(files: &[fallow_types::discover::DiscoveredFile], root: &Path, name: &str) -> bool {
    let path = root.join("src").join(name);
    files.iter().any(|file| file.path == path)
}

fn project_with_two_sources(config: Option<&str>) -> (tempfile::TempDir, PathBuf) {
    let (dir, root) = project(config);
    std::fs::create_dir(root.join("src")).expect("src");
    std::fs::write(root.join("src/kept.ts"), "export const kept = 1;\n").expect("kept.ts");
    std::fs::write(root.join("src/gone.ts"), "export const gone = 1;\n").expect("gone.ts");
    (dir, root)
}

#[test]
fn a_session_in_the_same_production_mode_takes_over_the_walk() {
    let (_dir, root) = project_with_two_sources(None);
    let run = resolve(&combined(&root));
    let walked = runnable(&run, PlannedAnalysis::Duplication).walk_files();
    assert!(lists_source(walked.files(), &root, "gone.ts"));
    std::fs::remove_file(root.join("src/gone.ts")).expect("remove gone.ts");

    let session = runnable(&run, PlannedAnalysis::DeadCode).open_session_adjusted_with_walk(
        SessionAdjustments {
            flags: SessionAdjustmentsFlags::SHOW_CASCADE,
            ..Default::default()
        },
        walked,
    );

    assert!(
        lists_source(session.files(), &root, "gone.ts"),
        "the session uses the earlier walk, so it does not walk the files again"
    );
    assert!(lists_source(session.files(), &root, "kept.ts"));
}

#[test]
fn a_session_in_another_production_mode_walks_the_files_itself() {
    let (_dir, root) = project_with_two_sources(Some(SPLIT_CONFIG));
    let run = resolve(&combined(&root));
    let walked = runnable(&run, PlannedAnalysis::Duplication).walk_files();
    std::fs::remove_file(root.join("src/gone.ts")).expect("remove gone.ts");

    let session = runnable(&run, PlannedAnalysis::DeadCode).open_session_adjusted_with_walk(
        SessionAdjustments {
            flags: SessionAdjustmentsFlags::SHOW_CASCADE,
            ..Default::default()
        },
        walked,
    );

    assert!(!lists_source(session.files(), &root, "gone.ts"));
    assert!(lists_source(session.files(), &root, "kept.ts"));
}

#[test]
fn a_session_rejects_a_walk_from_another_run_in_the_same_mode() {
    let (_dir, root) = project_with_two_sources(None);
    let run = resolve(&combined(&root));
    let walked = runnable(&run, PlannedAnalysis::Duplication).walk_files();
    std::fs::remove_file(root.join("src/gone.ts")).expect("remove gone.ts");
    let other = resolve(&combined(&root));
    let session = runnable(&other, PlannedAnalysis::DeadCode)
        .open_session_adjusted_with_walk(SessionAdjustments::default(), walked);
    assert!(!lists_source(session.files(), &root, "gone.ts"));
    assert!(lists_source(session.files(), &root, "kept.ts"));
}

#[test]
fn a_production_session_with_replaced_rule_packs_rewalks_with_isolated_exclusions() {
    let (_dir, root) = project_with_two_sources(Some(r#"{ "production": true }"#));
    std::fs::write(root.join("src/app.test.ts"), "export const t = 1;\n").expect("app.test.ts");
    std::fs::write(
        root.join("pack.json"),
        r#"{
          "version": 1,
          "name": "check",
          "rules": [
            {
              "id": "no-foo",
              "kind": "banned-import",
              "specifiers": ["foo"],
              "files": ["src/**/*.test.ts"],
              "message": "Avoid foo."
            }
          ]
        }"#,
    )
    .expect("pack.json");
    let packs =
        fallow_config::load_rule_packs(&root, &["pack.json".to_owned()]).expect("load pack");

    let run = resolve(&combined(&root));
    let dead_code = runnable(&run, PlannedAnalysis::DeadCode);
    let walked = dead_code.walk_files();
    let session = dead_code.open_session_adjusted_with_walk(
        SessionAdjustments {
            rule_packs: Some((packs, vec![PathBuf::from("pack.json")])),
            ..Default::default()
        },
        walked,
    );

    let mut adjusted_excluded = Vec::new();
    session
        .config()
        .production_excluded_files
        .for_each(|path| adjusted_excluded.push(path.to_path_buf()));
    assert_eq!(adjusted_excluded, vec![root.join("src/app.test.ts")]);

    let mut base_excluded = Vec::new();
    dead_code
        .config()
        .production_excluded_files
        .for_each(|path| base_excluded.push(path.to_path_buf()));
    assert!(
        base_excluded.is_empty(),
        "replacing rule_packs must not overwrite the shared base config record"
    );
}

/// One run whose view must agree with the analysis config.
struct SeverityCase {
    command: CommandKind,
    /// The `production` value of the config, and the dead-code mode it gives.
    production: (&'static str, bool),
    type_aware: bool,
    /// Whether the config has the settings of the boundary, policy and
    /// file-length rules.
    configured: bool,
}

/// The rules that report nothing in the run of `case`.
fn idle_rules(case: &SeverityCase) -> Vec<&'static str> {
    let mut idle = if case.command == CommandKind::Audit {
        vec!["code-duplication", "untested-file", "untested-export"]
    } else {
        vec![
            "weakened-test",
            "added-suppression",
            "test-only-branch",
            "diverged-clone-sibling",
            "added-dependency",
            "introduced-clone-group",
            "css-token-drift",
            "css-duplicate-block",
            "css-selector-complexity",
            "css-dead-surface",
            "css-broken-reference",
        ]
    };
    if case.production.1 {
        idle.extend([
            "test-only-dependency",
            "unused-dev-dependency",
            "unused-optional-dependency",
        ]);
    } else {
        idle.push("type-only-dependency");
    }
    if !case.configured {
        idle.extend([
            "boundary-violation",
            "boundary-call-violation",
            "boundary-coverage",
            "policy-violation",
            "long-file",
        ]);
    }
    idle
}

fn assert_view_has_the_severities_of_the_analysis_config(case: &SeverityCase) {
    let SeverityCase {
        command,
        production: (production, dead_code_production),
        type_aware,
        configured,
    } = *case;
    let settings = if configured {
        r#""boundaries":{"zones":[{"name":"a","patterns":["src/**"]}],"coverage":{"requireAllFiles":true},"calls":{"forbidden":[{"from":"a","callee":"eval"}]}},"bannedDependencies":["left-pad"],"health":{"maxFileLines":9},"#
    } else {
        ""
    };
    let (_dir, root) = project(Some(&format!(
        r#"{{{settings}"production":{production},"typeAware":{{"enabled":{type_aware}}}}}"#
    )));
    let mut inputs = combined(&root);
    inputs.command = command;
    let run = resolve(&inputs);
    let mut config = run
        .entry(dead_code_production)
        .expect("the dead-code analysis has a config")
        .config
        .clone();
    config.apply_type_aware_rule_defaults(false);
    let levels = serde_json::to_value(&config.rules).expect("the rules serialize");
    let mut expected = levels.as_object().expect("the rules are an object").clone();
    expected.remove("feature-flag");
    for rule in idle_rules(case) {
        expected.insert(rule.to_owned(), serde_json::json!("off"));
    }

    // The config omits each security rule that it does not set.
    let shown: serde_json::Map<String, serde_json::Value> = run
        .view(ArchitectureSelection::All)
        .rules
        .into_iter()
        .filter(|(code, _)| {
            Rule::from_code(code)
                .is_none_or(|rule| rule.descriptor().surface() != Some(RuleSurface::Security))
        })
        .map(|(code, decision)| (code.to_owned(), serde_json::json!(decision.severity)))
        .collect();
    assert_eq!(
        shown, expected,
        "{command:?} production={production} type_aware={type_aware} configured={configured}"
    );
}

/// The view compared with the config that the dead-code analysis reads, for
/// each rule. A rule that a run changes in another place fails here, and so
/// does a key of `rules` without an entry in the view.
#[test]
fn the_view_gives_each_rule_the_severity_of_the_analysis_config() {
    for production in [
        ("false", false),
        ("true", true),
        (r#"{"deadCode":true,"health":false}"#, true),
        (r#"{"deadCode":false,"health":true}"#, false),
    ] {
        for (command, type_aware, configured) in [
            (CommandKind::Combined, false, false),
            (CommandKind::Combined, true, false),
            (CommandKind::Combined, true, true),
            (CommandKind::Audit, false, true),
            (CommandKind::Audit, true, true),
        ] {
            assert_view_has_the_severities_of_the_analysis_config(&SeverityCase {
                command,
                production,
                type_aware,
                configured,
            });
        }
    }
}
