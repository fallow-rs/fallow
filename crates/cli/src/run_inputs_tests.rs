//! The mapping of [`command_run_inputs`] from a parsed command line to the
//! fields of `RunInputs` that the run parity cases do not set: the
//! per-analysis production flags, `--only-analyses` and `--skip-analyses`, `--brief`, and the
//! config and setting flags.

use std::path::PathBuf;

use clap::Parser as _;
use fallow_config::{EnvSnapshot, PlannedAnalysis, RunInputs, SelectionInput};
use fallow_types::sourced::{Given, Origin};

use super::command_run_inputs;
use crate::cli_args::Cli;

fn inputs(argv: &[&str]) -> RunInputs {
    let cli = Cli::try_parse_from(argv).expect("argv parses");
    command_run_inputs(&cli, EnvSnapshot::none()).expect("the command loads a config")
}

const fn flag<T>(value: T, name: &'static str) -> Given<T> {
    Given {
        value,
        origin: Origin::Flag(name),
    }
}

/// The per-analysis production inputs as `[dead_code, health, duplication]`.
fn per_analysis(inputs: &RunInputs) -> [Option<Given<bool>>; 3] {
    [
        inputs.production_dead_code,
        inputs.production_health,
        inputs.production_duplication,
    ]
}

#[test]
fn each_per_analysis_production_flag_sets_its_own_analysis() {
    let cases = [
        (
            "--production-dead-code",
            [Some(flag(true, "--production-dead-code")), None, None],
        ),
        (
            "--production-health",
            [None, Some(flag(true, "--production-health")), None],
        ),
        (
            "--production-duplication",
            [None, None, Some(flag(true, "--production-duplication"))],
        ),
    ];
    for (name, expected) in cases {
        assert_eq!(
            per_analysis(&inputs(&["fallow", "audit", name])),
            expected,
            "audit {name}"
        );
        assert_eq!(
            per_analysis(&inputs(&["fallow", name])),
            expected,
            "bare {name}"
        );
    }
    assert_eq!(
        per_analysis(&inputs(&["fallow", "health", "--production"])),
        [None, None, None]
    );
}

fn lists(
    only: &[PlannedAnalysis],
    skip: &[PlannedAnalysis],
    origin: &'static str,
) -> SelectionInput {
    SelectionInput::Lists {
        only: only.to_vec(),
        skip: skip.to_vec(),
        origin: Origin::Flag(origin),
    }
}

#[test]
fn only_and_skip_select_the_analyses_of_the_bare_run_and_of_audit() {
    use PlannedAnalysis::{DeadCode, Duplication, Health};
    let cases: [(&[&str], SelectionInput); 6] = [
        (
            &["fallow", "--only-analyses", "duplication"],
            lists(&[Duplication], &[], "--only-analyses"),
        ),
        (
            &["fallow", "--skip-analyses", "health"],
            lists(&[], &[Health], "--skip-analyses"),
        ),
        (
            &["fallow", "--only-analyses", "architecture"],
            lists(&[DeadCode], &[], "--only-analyses"),
        ),
        (
            &["fallow", "audit", "--only-analyses", "health"],
            lists(&[Health], &[], "--only-analyses"),
        ),
        (
            &["fallow", "audit", "--skip-analyses", "duplication"],
            lists(&[], &[Duplication], "--skip-analyses"),
        ),
        (&["fallow", "audit"], lists(&[], &[], "--skip-analyses")),
    ];
    for (argv, expected) in cases {
        assert_eq!(inputs(argv).selection, expected, "{argv:?}");
    }
}

#[test]
fn the_audit_brief_names_every_analysis() {
    use PlannedAnalysis::{DeadCode, Duplication, Health};
    let every = lists(&[DeadCode, Duplication, Health], &[], "--brief");
    for argv in [
        ["fallow", "audit", "--brief"].as_slice(),
        &[
            "fallow",
            "audit",
            "--brief",
            "--skip-analyses",
            "duplication",
        ],
        &["fallow", "audit", "--walkthrough-guide"],
    ] {
        assert_eq!(inputs(argv).selection, every, "{argv:?}");
    }
}

#[test]
fn the_config_and_setting_flags_reach_the_run_inputs() {
    let given = inputs(&[
        "fallow",
        "dead-code",
        "--root",
        "/project",
        "--config",
        "custom.json",
        "--allow-remote-extends",
        "--no-cache",
        "--max-file-size",
        "7",
        "--no-package-baselines",
        "--include-entry-exports",
    ]);
    assert_eq!(given.root, Some(flag(PathBuf::from("/project"), "--root")));
    assert_eq!(
        given.config_path,
        Some(flag(PathBuf::from("custom.json"), "--config"))
    );
    assert_eq!(
        given.allow_remote_extends,
        Some(flag(true, "--allow-remote-extends"))
    );
    assert_eq!(given.no_cache, Some(flag(true, "--no-cache")));
    assert_eq!(given.max_file_size_mb, Some(flag(7, "--max-file-size")));
    assert_eq!(
        given.package_baselines,
        Some(flag(false, "--no-package-baselines"))
    );
    assert_eq!(
        given.include_entry_exports,
        Some(flag(true, "--include-entry-exports"))
    );

    let default = inputs(&["fallow", "dead-code"]);
    assert_eq!(default.config_path, None);
    assert_eq!(default.allow_remote_extends, None);
    assert_eq!(default.no_cache, None);
    assert_eq!(default.max_file_size_mb, None);
    assert_eq!(default.package_baselines, None);
    assert_eq!(default.include_entry_exports, None);
}

#[test]
fn workspaces_resolves_the_run_of_list() {
    let workspaces = inputs(&["fallow", "project", "workspaces", "--no-production"]);
    assert_eq!(workspaces.command, fallow_config::CommandKind::List);
    assert_eq!(workspaces.production, Some(flag(false, "--no-production")));
}

/// `--include-entry-exports` reaches the resolved config of each analysis of
/// a bare run, not only the dead-code config: the resolver applies the given
/// settings to each mode entry.
#[test]
fn include_entry_exports_reaches_every_analysis_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("package.json"), "{}").expect("package.json");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"production": {"deadCode": false, "health": true, "duplication": true}}"#,
    )
    .expect("config");
    let root = dir.path().to_string_lossy().into_owned();
    let mut inputs = inputs(&["fallow", "--include-entry-exports", "--root", &root]);
    inputs.threads = Some(flag(1, "--threads"));
    let run = fallow_engine::resolved_run::resolve_run(&inputs).expect("run resolves");
    for analysis in [
        PlannedAnalysis::DeadCode,
        PlannedAnalysis::Duplication,
        PlannedAnalysis::Health,
    ] {
        let runnable = crate::cli_production::runnable(&run, analysis).expect("analysis runs");
        assert!(
            runnable.config().include_entry_exports(),
            "{analysis:?} config keeps the flag"
        );
    }
}

#[test]
fn a_fix_that_writes_edits_turns_the_cache_off() {
    for argv in [
        &["fallow", "fix", "--yes"][..],
        &["fallow", "fix", "--plan", "plan.json"][..],
        &["fallow", "fix"][..],
        &["fallow", "fix", "--yes", "src"][..],
    ] {
        assert_eq!(
            inputs(argv).no_cache,
            Some(flag(true, "--no-cache")),
            "{argv:?}"
        );
    }
    assert_eq!(inputs(&["fallow", "fix", "--dry-run"]).no_cache, None);
    assert_eq!(
        inputs(&["fallow", "fix", "--dry-run", "--no-cache"]).no_cache,
        Some(flag(true, "--no-cache"))
    );
}

/// The uploads that send files or findings of the dead-code production scope
/// read the global production flags, so `--production` drops test files from
/// what they upload.
const PRODUCTION_UPLOADS: [&str; 2] = ["upload-inventory", "upload-static-findings"];

#[test]
fn uploads_read_the_production_flags() {
    for upload in PRODUCTION_UPLOADS {
        let on = inputs(&["fallow", "coverage", upload, "--production"]);
        assert_eq!(on.command, fallow_config::CommandKind::CoverageUpload);
        assert_eq!(on.production, Some(flag(true, "--production")), "{upload}");
        let off = inputs(&["fallow", "--no-production", "coverage", upload]);
        assert_eq!(
            off.production,
            Some(flag(false, "--no-production")),
            "{upload}"
        );
    }
}

/// The production flag of an upload overrides the config in the resolved
/// dead-code config, which the upload analyzes.
#[test]
fn upload_production_flag_overrides_the_config() {
    for upload in PRODUCTION_UPLOADS {
        for (config, flag_arg, expected) in [
            (r#"{"production": false}"#, "--production", true),
            (r#"{"production": true}"#, "--no-production", false),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            std::fs::write(dir.path().join("package.json"), "{}").expect("package.json");
            std::fs::write(dir.path().join(".fallowrc.json"), config).expect("config");
            let root = dir.path().to_string_lossy().into_owned();
            let argv = ["fallow", flag_arg, "--root", &root, "coverage", upload];
            let mut inputs = inputs(&argv);
            inputs.threads = Some(flag(1, "--threads"));
            let run = fallow_engine::resolved_run::resolve_run(&inputs).expect("run resolves");
            let runnable = crate::cli_production::runnable(&run, PlannedAnalysis::DeadCode)
                .expect("dead code");
            assert_eq!(
                runnable.config().production(),
                expected,
                "{upload} {flag_arg}"
            );
        }
    }
}
