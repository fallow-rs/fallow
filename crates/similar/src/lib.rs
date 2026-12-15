//! Local similar-code companion client for Fallow.
#![warn(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        reason = "tests use expect to keep fixture setup concise"
    )
)]

type ProgrammaticResult<T> = Result<T, fallow_output::ProgrammaticError>;

/// Local advisory similar-code discovery and provider status.
pub mod similar_code;

pub use similar_code::runtime::{
    inspect_similar_code, parse_similar_code_candidate_snapshot, review_similar_code,
    run_similar_code, select_similar_code_candidate_snapshot,
};
