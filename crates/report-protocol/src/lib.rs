//! The language-neutral report contract of the fallow command-line tools.
//!
//! This crate holds the types that fallow reports share: the JSON error
//! document, the verdict of a gate, the map of gate verdicts, the common
//! [`ReportHeader`] of standard analysis JSON reports, stable FNV-1a 64
//! fingerprints, and the Phase 0 target [`Finding`], [`Location`], and
//! [`Action`] shapes (not yet emitted by existing v1 analyzer reports). A tool
//! that emits a fallow report depends on this crate, so two tools cannot write
//! a different shape for the same member.
//!
//! The crate depends on no other fallow crate and on no JavaScript type. The
//! `schema` feature derives `schemars::JsonSchema` for each type.
//!
//! The crate version follows the fallow release. The wire version is
//! [`REPORT_PROTOCOL_VERSION`].
//!
//! User documentation is on [`fallow report`](https://fallow.tools/docs/cli/report/).
#![warn(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        reason = "tests use expect to keep serialization assertions concise"
    )
)]

mod error_envelope;
pub mod exit_code;
mod finding;
mod fingerprint;
mod gate;
mod header;

pub use error_envelope::{ErrorOutput, InfoKind, InfoOutput, TypeAwareStatus};
pub use finding::{Action, AnalysisKind, Finding, Language, Location, Severity, TextEdit};
pub use fingerprint::{IdScheme, fnv1a64_hex, fnv1a64_parts, fnv1a64_parts_hex};
pub use gate::{
    GateAdjustment, GateAdjustmentReason, GateFile, GateFileReason, GateOutcome, GateOutcomes,
    GateStatus,
};
pub use header::ReportHeader;

/// The version of the wire contract that this crate describes.
///
/// A change that removes a member or changes the type of a member increments
/// this value. An additive optional member does not change it.
pub const REPORT_PROTOCOL_VERSION: u32 = 1;
