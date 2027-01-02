//! Local similar-code companion client for Fallow.
#![warn(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        reason = "tests use expect to keep fixture setup concise"
    )
)]

#[cfg(all(feature = "test-provider-key", not(debug_assertions)))]
compile_error!(
    "feature `test-provider-key` must never be enabled in release builds; it swaps the similar-code adapter verification key for a deterministic test keypair"
);

type ProgrammaticResult<T> = Result<T, fallow_output::ProgrammaticError>;

/// Local advisory similar-code discovery and provider status.
pub mod similar_code;

pub use similar_code::runtime::{
    MAX_CANDIDATE_INPUT_BYTES, SimilarCodeInspectInput, inspect_similar_code,
    inspect_similar_code_input, parse_similar_code_candidate_snapshot, read_bounded_candidate_file,
    review_similar_code, run_similar_code, select_similar_code_candidate_snapshot,
    similar_code_with_preloaded_diff,
};
