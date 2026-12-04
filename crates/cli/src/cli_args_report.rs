//! Value enums of the `fallow report` flags.

/// Reason why mutation testing did not run in a CI job, passed to
/// `fallow report --mutation-not-run`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum MutationNotRunArg {
    /// Skipped because the CI event can run fork code with base-repository
    /// secrets.
    EventRefused,
    /// Skipped because the merge request comes from a fork while the pipeline
    /// runs in the target project.
    ForkRefused,
    /// Skipped because the job had neither a pull request diff nor a base ref.
    NoChangeScope,
    /// Stopped by a signal before writing a report.
    Interrupted,
}
