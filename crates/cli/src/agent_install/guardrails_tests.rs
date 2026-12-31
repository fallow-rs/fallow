use super::*;
use crate::agent_install::tests::ctx;

fn read(root: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(root.join(NEW_CONFIG_FILE)).expect("config");
    serde_json::from_str(&text).expect("JSON config")
}

fn run(root: &Path, request: Request, existing: bool) -> StepReport {
    install(&ctx(root, Mode::Install), request, existing).expect("row")
}

#[test]
fn a_new_setup_creates_a_config_that_loads_with_both_gates_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut preview = ctx(dir.path(), Mode::Install);
    preview.flags.insert(CtxFlags::DRY_RUN);
    let row = install(&preview, Request::NewSetup, false).expect("row");
    assert_eq!(row.status, StepStatus::Written);
    assert!(!dir.path().join(NEW_CONFIG_FILE).exists());

    assert_eq!(
        run(dir.path(), Request::NewSetup, false).status,
        StepStatus::Written
    );
    let settings = Settings::read(dir.path()).expect("the written config loads");
    assert!(settings.growth_on());
    assert_eq!(settings.weakening_kinds(), WeakeningKind::AGENT_SETUP);
    assert_eq!(
        run(dir.path(), Request::NewSetup, true).status,
        StepStatus::Unchanged
    );
}

#[test]
fn an_existing_setup_changes_only_on_request() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(NEW_CONFIG_FILE),
        "{\n  // keep\n  \"minimumVersion\": \"3.0.0\",\n  \"audit\": { \"failOnWeakening\": [\"test-weakened\"] }\n}\n",
    )
    .unwrap();
    let row = run(dir.path(), Request::NewSetup, true);
    assert_eq!(row.reason, Some(Reason::ExistingSetup));

    let row = run(dir.path(), Request::Always, true);
    assert_eq!(row.status, StepStatus::Written);
    let text = std::fs::read_to_string(dir.path().join(NEW_CONFIG_FILE)).unwrap();
    assert!(text.contains("// keep"), "{text}");
    let settings = Settings::read(dir.path()).expect("loads");
    assert!(settings.growth_on());
    // The team chose this list, so the step keeps it.
    assert_eq!(settings.weakening_kinds(), [WeakeningKind::TestWeakened]);
    assert_eq!(settings.minimum_version, Some(minimum_version()));
}

#[test]
fn a_config_with_a_package_parent_names_the_audit_that_fails_once() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("node_modules/@acme/config");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("package.json"),
        r#"{ "name": "@acme/config", "main": "fallow.json" }"#,
    )
    .unwrap();
    std::fs::write(package.join("fallow.json"), "{}").unwrap();
    std::fs::write(
        dir.path().join(NEW_CONFIG_FILE),
        r#"{ "extends": "npm:@acme/config" }"#,
    )
    .unwrap();
    let row = run(dir.path(), Request::NewSetup, false);
    assert_eq!(row.status, StepStatus::Written);
    let detail = row.detail.expect("detail");
    assert!(detail.contains("extends npm:@acme/config"), "{detail}");
}

#[test]
fn an_explicit_off_value_stays_without_the_flag() {
    let dir = tempfile::tempdir().unwrap();
    let off = r#"{ "audit": { "failOnBaselineGrowth": false, "failOnWeakening": false } }"#;
    std::fs::write(dir.path().join(NEW_CONFIG_FILE), off).unwrap();
    assert_eq!(
        run(dir.path(), Request::NewSetup, false).status,
        StepStatus::Unchanged
    );
    run(dir.path(), Request::Always, true);
    assert_eq!(read(dir.path())["audit"]["failOnBaselineGrowth"], true);
    assert!(
        status(dir.path())
            .iter()
            .all(|gate| gate.state == AgentGateState::On)
    );
}

#[test]
fn a_config_that_fallow_cannot_edit_is_a_skip_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("node_modules/fallow")).unwrap();
    std::fs::write(
        dir.path().join("node_modules/fallow/package.json"),
        r#"{ "version": "3.9.0" }"#,
    )
    .unwrap();
    let row = run(dir.path(), Request::Always, false);
    assert_eq!(row.reason, Some(Reason::FallowTooOld));

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("fallow.config.ts"), "export default {};\n").unwrap();
    let row = run(dir.path(), Request::NewSetup, false);
    assert_eq!(row.reason, Some(Reason::ConfigNotEditable));
    assert!(
        status(dir.path())
            .iter()
            .all(|gate| gate.state == AgentGateState::Unknown)
    );
}
