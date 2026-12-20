//! Static plans and test execution for mutation testing.
#![cfg_attr(
    test,
    allow(clippy::expect_used, reason = "tests use expect for fixture setup")
)]

pub mod mutation;
pub mod mutation_authored_saved;
pub mod mutation_inspect;
pub mod mutation_tasks;
mod runtime;
pub mod type_aware;

use fallow_engine::programmatic::context as analysis_context;
pub use fallow_engine::programmatic::{AnalysisOptions, ProgrammaticError};
use fallow_engine::programmatic::{audit_base as audit_run, run};
pub use mutation::MutationVerifyTestsOptions;
pub use mutation::{
    AuthoredMutantSpec, MAX_AUTHORED_INPUT_BYTES, authored_patch_sha256, parse_authored_mutants,
};
pub use mutation::{MAX_CLAIMS_INPUT_BYTES, MutationClaimsOptions};
pub use mutation::{MAX_LAWS_INPUT_BYTES, MutationLawsOptions};
pub use mutation::{
    MutationProgress, MutationProgressSink, MutationReplayOptions, MutationRunOptions,
    MutationRunScope, apply_mutation_verdicts, validate_mutation_verdicts,
};
pub use runtime::*;
