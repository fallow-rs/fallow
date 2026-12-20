//! `--retry-scope` and `mutation.retryScope`: the tests of the retry that
//! confirms a survivor (issue #5488).

use clap::Parser;
use fallow_config::MutationRetryScope;
use fallow_mutation_runner::mutation::RetryScope;
use fallow_output::MutationRetryScopeOutput;

use super::*;

#[derive(Parser)]
struct Command {
    #[command(flatten)]
    args: MutationArgs,
}

fn scope_of(flags: &[&str], configured: Option<MutationRetryScope>) -> RetryScope {
    let command = Command::try_parse_from(std::iter::once("mutation").chain(flags.iter().copied()))
        .expect("the flags parse");
    let config = MutationConfig {
        retry_scope: configured,
        ..MutationConfig::default()
    };
    run_options(&input(Path::new("/project"), command.args, config))
        .expect("run options")
        .retry_scope
}

#[test]
fn the_flag_wins_over_the_config_key_and_the_default_is_file() {
    assert_eq!(scope_of(&[], None), RetryScope::File);
    assert_eq!(
        scope_of(&[], Some(MutationRetryScope::Covering)),
        RetryScope::Covering
    );
    assert_eq!(
        scope_of(&["--retry-scope", "covering"], None),
        RetryScope::Covering
    );
    assert_eq!(
        scope_of(
            &["--retry-scope", "file"],
            Some(MutationRetryScope::Covering)
        ),
        RetryScope::File
    );
}

fn survivor_report() -> MutationReport {
    report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Survived)],
        Vec::new(),
    )
}

#[test]
fn the_default_report_has_no_retry_scope_field_and_no_note() {
    let report = survivor_report();
    let json = serde_json::to_value(&report).unwrap();
    assert!(json.get("retry_scope").is_none(), "{json}");
    assert!(!run_text(&report, &OPTIONS).contains("Retry scope"));
}

#[test]
fn a_narrow_report_names_the_scope_and_says_that_survivors_are_weaker_evidence() {
    let mut report = survivor_report();
    report.retry_scope = Some(MutationRetryScopeOutput::Covering);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["retry_scope"], "covering");
    let text = run_text(&report, &OPTIONS);
    assert!(
        text.contains(
            "Retry scope: covering. Each survivor ran again with its first-run tests only, so a test that reads a value that an earlier test cached can still detect it. Pass --retry-scope file to confirm.\n"
        ),
        "{text}"
    );
}
