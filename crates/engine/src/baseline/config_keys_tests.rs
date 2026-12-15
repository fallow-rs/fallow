use std::path::Path;

use fallow_config::BaselinesConfig;
use fallow_output::BaselineSource;

use super::*;

fn baselines(dead_code: Option<&str>) -> BaselinesConfig {
    BaselinesConfig {
        dead_code: dead_code.map(str::to_owned),
        health: None,
        duplication: None,
    }
}

fn request(flag: Option<&Path>, skip_config: bool) -> BaselineRequest<'_> {
    BaselineRequest {
        kind: BaselineKind::DeadCode,
        flag_name: "--baseline",
        flag,
        skip_config,
    }
}

fn root_with_file(name: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join(name), "{}").expect("write baseline");
    dir
}

#[test]
fn the_flag_wins_over_the_config() {
    let root = root_with_file("config.json");
    let config = baselines(Some("config.json"));
    let keys = BaselineConfigKeys { baselines: &config };
    let flag = Path::new("flag.json");
    let effective =
        effective_baseline(root.path(), request(Some(flag), false), false, keys).expect("resolves");
    assert_eq!(
        effective,
        Some(EffectiveBaseline {
            path: flag.to_path_buf(),
            source: BaselineSource::Flag,
        })
    );
}

#[test]
fn the_config_key_resolves_against_the_root() {
    let root = root_with_file("config.json");
    let config = baselines(Some("config.json"));
    let keys = BaselineConfigKeys { baselines: &config };
    let effective =
        effective_baseline(root.path(), request(None, false), false, keys).expect("resolves");
    assert_eq!(
        effective,
        Some(EffectiveBaseline {
            path: root.path().join("config.json"),
            source: BaselineSource::Config,
        })
    );
}

#[test]
fn no_baseline_turns_the_config_key_off() {
    let root = root_with_file("config.json");
    let config = baselines(Some("config.json"));
    let keys = BaselineConfigKeys { baselines: &config };
    let effective =
        effective_baseline(root.path(), request(None, false), true, keys).expect("resolves");
    assert_eq!(effective, None);
}

#[test]
fn no_baseline_with_a_flag_is_an_error() {
    let root = tempfile::tempdir().expect("temp dir");
    let config = baselines(None);
    let keys = BaselineConfigKeys { baselines: &config };
    let error = effective_baseline(
        root.path(),
        request(Some(Path::new("b.json")), false),
        true,
        keys,
    )
    .expect_err("conflict");
    assert!(error.contains("--no-baseline and --baseline"), "{error}");
}

#[test]
fn a_saving_run_reads_no_config_baseline() {
    let root = tempfile::tempdir().expect("temp dir");
    let config = baselines(Some("missing.json"));
    let keys = BaselineConfigKeys { baselines: &config };
    let effective =
        effective_baseline(root.path(), request(None, true), false, keys).expect("resolves");
    assert_eq!(effective, None);
}

#[test]
fn a_missing_config_file_names_the_key_and_the_save_command() {
    let root = tempfile::tempdir().expect("temp dir");
    let config = baselines(Some("missing.json"));
    let keys = BaselineConfigKeys { baselines: &config };
    let error = effective_baseline(root.path(), request(None, false), false, keys)
        .expect_err("missing file");
    assert!(
        error.starts_with("baselines.dead_code names missing.json"),
        "{error}"
    );
    assert!(
        error.contains("fallow dead-code --save-baseline missing.json"),
        "{error}"
    );
}
