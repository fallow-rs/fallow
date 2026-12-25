//! Shared types for fallow.
//!
//! This crate contains type definitions and lightweight serialization and path
//! helpers shared across multiple fallow crates (core, CLI, LSP). It has no
//! analysis logic.
//!
//! User documentation for fallow is on [fallow.tools](https://fallow.tools/docs/).

#![warn(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

mod ancestor_index;
/// Typed audit cache-key inputs.
pub mod audit_cache;
/// Why a persisted cache was refused, shared by the extraction cache, the
/// graph cache, the perf table, and `fallow doctor`.
pub mod cache_rejection;
/// Classification of the source file of a package manager catalog finding.
pub mod catalog_source;
/// Shared churn output contracts.
pub mod churn;
/// Cross-surface strings for the cloud runtime-coverage path, shared by the
/// CLI's cloud `coverage` commands and the MCP cloud tools.
pub mod cloud;
/// One row per analysis subcommand: its JSON kinds and the surfaces that must
/// know about it. Drift tests across the workspace read this table.
pub mod command_surfaces;
/// Per-construct complexity increments behind the complexity scores.
pub mod complexity_contribution;
/// The config file names that discovery reads and the near-miss names.
pub mod config_file_names;
/// A per-thread scope that keeps the diagnostics of a second analysis out
/// of the report.
pub mod diagnostic_scope;
/// File discovery types: discovered files, file IDs, and entry points.
pub mod discover;
/// Display forms of project strings for text output and shell commands.
pub mod display_text;
/// Shared duplicate-code output contracts.
pub mod duplication;
/// JSON-output envelope and utility types: `SchemaVersion`, `ToolVersion`,
/// `ElapsedMs`, `AuditIntroduced`, plus the shared `Meta`, `BaselineDeltas`,
/// `BaselineMatch`, `RegressionResult`, `EntryPoints`, and `CheckSummary`
/// shapes referenced by every per-command envelope. The structs are always
/// compiled (the JSON emission layer constructs them at runtime); the
/// `schemars::JsonSchema` derive is gated per-struct on the `schema` feature.
pub mod envelope;
/// Where a fact sits on each JSON envelope shape, shared by the surfaces that
/// read a saved envelope back rather than holding the run's typed state.
pub mod envelope_sites;
/// Module extraction types: exports, imports, re-exports, and member info.
pub mod extract;
mod extract_namespace_member_uses;
pub mod finding_filter_set;
/// Shared rule contract metadata used by CLI, LSP, MCP, and suppression
/// helpers.
pub mod finding_meta;
pub mod flag_retirement;
mod flag_set;
/// Guard output contracts for pre-edit architecture-rule lookup.
pub mod guard;
pub mod host_capabilities;
/// Stable finding identity: the shared FNV-1a 64 hash and dead-code
/// `finding_id` values.
pub mod identity;
/// Inline health threshold override comments.
pub mod inline_threshold;
/// Streaming buffered JSON writer and compact serializer shared by report output.
pub mod json_writer;
/// Levenshtein distance and closest-match policy for typo suggestions.
pub mod levenshtein;
/// Machine-readable manifest of the fallow MCP server's tools, shared by
/// `fallow schema` and the telemetry tool-name allowlist; kept in sync with
/// the live tool router by a drift test in `crates/mcp`.
pub mod mcp_manifest;
/// The mode of the mutant type check of `fallow mutation`, shared by the
/// config, the run options and the report.
pub mod mutation_typecheck;
/// JSON-output augmentation types: `FindingAction` enum + variants.
/// Schema-side counterpart of the augmentations the JSON layer adds to each
/// dead-code finding. The structs are always compiled (typed dead-code
/// wrappers in [`output_dead_code`] consume them at runtime); the
/// `schemars::JsonSchema` derive is gated per-struct on the `schema`
/// feature.
pub mod output;
/// Typed envelope wrappers for the simple 1:1 dead-code findings
/// (`UnusedFile`, `PrivateTypeLeak`, `UnresolvedImport`, `CircularDependency`,
/// `BoundaryViolation`). Each wrapper flattens the bare finding via
/// `#[serde(flatten)]` and creates a typed `actions` array at construction.
/// The `introduced` field defaults to `None`. The audit pass inserts it into the
/// JSON output. Each wrapper derives `schemars::JsonSchema` only with `schema`.
pub mod output_dead_code;
/// Shared output-format selector used by CLI, config, output, and API layers.
pub mod output_format;
/// Per-action types attached to health findings, hotspots, refactoring
/// targets, and coverage-gap entries. Separated from the generic
/// `FindingAction` tree in the `output` module so the health-specific
/// variants live in a dedicated module. The structs are always compiled
/// (the JSON emission layer constructs them through typed wrappers such as
/// [`output_health::UntestedFileAction`]); the `schemars::JsonSchema`
/// derive is gated per-struct on the `schema` feature.
pub mod output_health;
pub use ancestor_index::AncestorIndex;
mod path_cmp;
pub use path_cmp::cmp_paths;
mod path_prefix;
pub use path_prefix::strip_path_prefix;
/// Cross-platform path classification helpers.
pub mod path_util;
/// The `--performance` span tree and the process-level clock.
pub mod pipeline_spans;
mod report_sort;
pub use report_sort::sort_rows;
/// Analysis result types: unused files, exports, dependencies, and members.
pub mod results;
pub mod rules;
/// The `Next:` step of a `client-server-leak` candidate, shared by the CLI
/// and the LSP hover.
pub mod security_next_step;
/// The line-free input of the stable id of a security finding.
pub mod security_rules;
/// Security sink names shared by the extractor and the sink catalogue.
pub mod security_sinks;
pub mod security_stable_id;
/// Shared TypeScript semantic identity, provenance, API surface, impact, and
/// public-signature coupling contracts.
pub mod semantic;
/// Custom serde serializers for cross-platform path output.
pub mod serde_path;
/// Transient source-extraction contracts for provider-backed similar-code analysis.
pub mod similar_code;
/// Shared source-file freshness metadata used by cache invalidation.
pub mod source_fingerprint;
/// Values with the cause of their value: the input layer, the scope, and the
/// flag, variable, config key or default that gave the value.
pub mod sourced;
/// Inline suppression comment types and rule definitions.
pub mod suppress;
/// Agent task-to-command matrix rows shared by `fallow schema`, the
/// `init --agents` template, the agent hook block, root `--help`, and the
/// `fallow://task-matrix` MCP resource. Data only; the CLI owns rendering.
pub mod task_matrix;
/// The telemetry kill switches, shared by the CLI and the MCP server.
pub mod telemetry_opt_out;
/// Trace output contracts shared by core, engine, CLI, API, and MCP.
pub mod trace;
/// Symbol-level trace-chain output contracts.
pub mod trace_chain;
/// Stack-trace frame resolution output contracts (`fallow trace error`).
pub mod trace_error;
/// Per-specifier dependency usage contracts (`fallow trace --dependency`).
pub mod trace_usage;
/// The error text for an option that a report does not use.
pub mod unused_option;
/// Workspace and source-discovery diagnostic data types
/// (`WorkspaceDiagnostic`, `WorkspaceDiagnosticKind`). Re-exported by
/// `fallow-config` for back-compat; embedded directly by `fallow-output` so
/// `workspace_diagnostics[]` keeps its typed JSON schema. The
/// `schemars::JsonSchema` derive is gated on the `schema` feature.
pub mod workspace;

/// The `tracing` target of a warning that repeats a fact the JSON envelope
/// carries, or that describes the quality of the analysis inputs.
///
/// `--quiet`, `--ci` and `FALLOW_QUIET` hide this target on stderr. An explicit
/// `RUST_LOG` shows it again. Config-load warnings, such as an unknown
/// key under `workspaces`, do not use this target, so they stay visible in a quiet run.
pub const ANALYSIS_DIAGNOSTIC_LOG_TARGET: &str = "fallow::analysis_diagnostic";

/// Optional architecture shared-state facts and inventory.
pub mod shared_state;

/// The v4 config and baseline upgrade is available before config validation.
pub const MIGRATE_V4_HINT: &str =
    "Run `fallow migrate v4` to preview, then `fallow migrate v4 --write`.";
