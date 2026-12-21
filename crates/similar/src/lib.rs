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
    MAX_CANDIDATE_INPUT_BYTES, SimilarCodeInspectInput, inspect_similar_code,
    inspect_similar_code_input, parse_similar_code_candidate_snapshot, read_bounded_candidate_file,
    review_similar_code, run_similar_code, select_similar_code_candidate_snapshot,
    similar_code_with_preloaded_diff,
};
