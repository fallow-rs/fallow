//! Audit comparisons, finding keys and base snapshots.

pub(crate) mod audit_complexity;
/// Stable per-finding keys and audit ledgers that compare head results against
/// a base snapshot, plus helpers that annotate output JSON with
/// introduced-vs-pre-existing attribution.
pub mod audit_keys;
pub(crate) mod audit_moved;
pub mod audit_run;
