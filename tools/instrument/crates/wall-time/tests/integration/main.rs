//! Behavior tests for the `fallow_wall_time` public API: wall-time sampling
//! and both entry points.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

mod ast_api;
mod common;
mod semantic_facts;
mod wall_time;
