use std::path::Path;

use fallow_config::{AuditConfig, BaselinesConfig};
use fallow_output::BaselineSource;

use super::*;

fn baselines(dead_code: Option<&str>) -> BaselinesConfig {
    BaselinesConfig {
        dead_code: dead_code.map(str::to_owned),
        health: None,
        dupes: None,
    }
}

fn audit(dead_code: Option<&str>) -> AuditConfig {
    AuditConfig {
        dead_code_baseline: dead_code.map(str::to_owned),
        ..AuditConfig::default()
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
    let keys = BaselineConfigKeys {
        baselines: &config,
        audit: None,
    };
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
    let keys = BaselineConfigKeys {
        baselines: &config,
        audit: None,
    };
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
    let keys = BaselineConfigKeys {
        baselines: &config,
        audit: None,
    };
    let effective =
        effective_baseline(root.path(), request(None, false), true, keys).expect("resolves");
    assert_eq!(effective, None);
}

#[test]
fn no_baseline_with_a_flag_is_an_error() {
    let root = tempfile::tempdir().expect("temp dir");
    let config = baselines(None);
    let keys = BaselineConfigKeys {
        baselines: &config,
        audit: None,
    };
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
    let keys = BaselineConfigKeys {
        baselines: &config,
        audit: None,
    };
    let effective =
        effective_baseline(root.path(), request(None, true), false, keys).expect("resolves");
    assert_eq!(effective, None);
}

#[test]
fn a_missing_config_file_names_the_key_and_the_save_command() {
    let root = tempfile::tempdir().expect("temp dir");
    let config = baselines(Some("missing.json"));
    let keys = BaselineConfigKeys {
        baselines: &config,
        audit: None,
    };
    let error = effective_baseline(root.path(), request(None, false), false, keys)
        .expect_err("missing file");
    assert!(
        error.starts_with("baselines.deadCode names missing.json"),
        "{error}"
    );
    assert!(
        error.contains("fallow dead-code --save-baseline missing.json"),
        "{error}"
    );
}

#[test]
fn audit_keys_count_only_when_the_command_reads_them() {
    let root = root_with_file("old.json");
    let config = baselines(None);
    let old = audit(Some("old.json"));
    let without = BaselineConfigKeys {
        baselines: &config,
        audit: None,
    };
    assert_eq!(
        effective_baseline(root.path(), request(None, false), false, without).expect("resolves"),
        None
    );
    let with = BaselineConfigKeys {
        baselines: &config,
        audit: Some(&old),
    };
    assert_eq!(
        effective_baseline(root.path(), request(None, false), false, with).expect("resolves"),
        Some(EffectiveBaseline {
            path: root.path().join("old.json"),
            source: BaselineSource::AuditConfig,
        })
    );
}

#[test]
fn the_baselines_section_wins_over_the_audit_keys() {
    let root = root_with_file("new.json");
    let config = baselines(Some("new.json"));
    let old = audit(Some("old.json"));
    let keys = BaselineConfigKeys {
        baselines: &config,
        audit: Some(&old),
    };
    let effective =
        effective_baseline(root.path(), request(None, false), false, keys).expect("resolves");
    assert_eq!(
        effective.map(|baseline| baseline.source),
        Some(BaselineSource::Config)
    );
    let warnings = conflicting_audit_keys(&config, &old);
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("fallow uses baselines.deadCode"),
        "{}",
        warnings[0]
    );
    assert!(conflicting_audit_keys(&config, &audit(Some("new.json"))).is_empty());
}
