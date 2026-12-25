//! Module graph construction and import resolution for fallow.
//!
//! This crate builds the dependency graph from parsed modules, resolves import
//! specifiers to their targets, and tracks export usage through re-export chains.
//!
//! User documentation for module graph analysis is on [fallow.tools](https://fallow.tools/docs/explanations/dead-code/):
//!
//! - [Dead code findings explained](https://fallow.tools/docs/explanations/dead-code/)
//! - [Architecture boundaries](https://fallow.tools/docs/analysis/boundaries/)
//! - [Workspaces](https://fallow.tools/docs/configuration/workspaces/)

#![warn(missing_docs)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

pub mod cache;
mod crossed_paths;
pub mod graph;
pub mod installed_versions;
pub mod missed_probes;
mod outside_probes;
pub mod project;
pub mod read_trace;
pub mod resolve;
