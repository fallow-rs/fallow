//! `fallow-api` integration tests, built as one test binary.
//!
//! A separate test binary per file links the whole analyzer once per file.
//! One binary links it once. Add a new integration test as a module here, not as a new file in
//! `tests/`.

mod common;

mod absent_component_props;

mod audit_analysis_selection;
mod audit_attribution;
mod audit_config_patterns;
mod audit_config_section;
mod audit_own_config;
mod audit_production;
mod capability_parity;
mod combined_duplicates_enabled;
mod combined_production_overrides;
mod config_baselines;
mod config_load_errors;
mod config_type_aware;
mod dead_code_baseline;
mod editor_type_aware_scope_order;
mod health_rerun_diagnostics;
mod mutation_explicit_diff;
mod programmatic_run;
mod run_diagnostics_isolation;
mod run_error_codes;
mod schema_conformance;
mod scope_parity;
mod trace_class_member;
mod trace_federation_sources;
mod trace_plugin_credits;
mod trace_search_visibility;
mod warm_parse_sequence;
