//! The strict helpers of the test harness: a signal exit, a missing JSON
//! array and an ambient analysis variable must not pass a test.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::process::Command;

use crate::common::{fallow_command, type_aware_sidecar_command};

/// How a command sets one environment variable.
#[derive(Debug, PartialEq, Eq)]
enum EnvState {
    /// The command does not name the variable, so the child inherits it.
    Inherited,
    /// The command removes the variable.
    Removed,
    /// The command sets the variable to this value.
    Set(String),
}

fn env_state(command: &Command, name: &str) -> EnvState {
    match command
        .get_envs()
        .find(|(key, _)| key.to_str() == Some(name))
    {
        None => EnvState::Inherited,
        Some((_, None)) => EnvState::Removed,
        Some((_, Some(value))) => EnvState::Set(value.to_string_lossy().into_owned()),
    }
}

#[test]
fn the_fallow_command_removes_the_ambient_diff_inputs() {
    let command = fallow_command();
    for name in ["FALLOW_DIFF_FILE", "FALLOW_DIFF_FILTER"] {
        assert_eq!(env_state(&command, name), EnvState::Removed, "{name}");
    }
}

#[test]
fn the_sidecar_command_scrubs_the_analysis_environment() {
    let command = type_aware_sidecar_command(&["dead-code"]);
    assert_eq!(env_state(&command, "FALLOW_COVERAGE"), EnvState::Removed);
    assert_eq!(
        env_state(&command, "FALLOW_CREDENTIAL_STORE"),
        EnvState::Set("none".to_owned())
    );
    assert!(matches!(
        env_state(&command, "FALLOW_TYPE_AWARE_BIN"),
        EnvState::Set(_)
    ));
}
