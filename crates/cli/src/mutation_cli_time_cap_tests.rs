//! `--mutant-time-cap` and `mutation.mutantTimeCap`: the cap of the
//! measured test time of one mutant (issues #5501 and #5538).

use std::time::Duration;

use clap::Parser;
use fallow_api::mutation::MutantTimeCap;

use super::*;

#[derive(Parser)]
struct Command {
    #[command(flatten)]
    args: MutationArgs,
}

fn args_of(flags: &[&str]) -> MutationArgs {
    Command::try_parse_from(std::iter::once("mutation").chain(flags.iter().copied()))
        .expect("the flags parse")
        .args
}

fn cap_of(flags: &[&str], configured: Option<&str>) -> Result<MutantTimeCap, ProgrammaticError> {
    let args = args_of(flags);
    let config = MutationConfig {
        mutant_time_cap: configured.map(str::to_owned),
        ..MutationConfig::default()
    };
    run_options(&input(Path::new("/project"), args, config)).map(|options| options.mutant_time_cap)
}

#[test]
fn the_flag_wins_over_the_config_key_and_unset_is_the_default() {
    assert_eq!(cap_of(&[], None).unwrap(), MutantTimeCap::Default);
    assert_eq!(
        cap_of(&[], Some("90s")).unwrap(),
        MutantTimeCap::Limit(Duration::from_secs(90))
    );
    assert_eq!(
        cap_of(&["--mutant-time-cap", "10m"], Some("90s")).unwrap(),
        MutantTimeCap::Limit(Duration::from_secs(600))
    );
    assert_eq!(
        cap_of(&["--mutant-time-cap", "off"], Some("90s")).unwrap(),
        MutantTimeCap::Off
    );
    assert_eq!(cap_of(&[], Some("off")).unwrap(), MutantTimeCap::Off);
}

#[test]
fn a_value_that_is_no_duration_is_an_input_error() {
    let flag = cap_of(&["--mutant-time-cap", "soon"], None).unwrap_err();
    assert!(
        flag.message.contains("--mutant-time-cap `soon`"),
        "{}",
        flag.message
    );
    let key = cap_of(&[], Some("0s")).unwrap_err();
    assert!(
        key.message.contains("mutation.mutantTimeCap `0s`"),
        "{}",
        key.message
    );
}
