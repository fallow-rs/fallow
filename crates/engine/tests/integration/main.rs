//! `fallow-engine` integration tests, built as one test binary.
//!
//! A separate test binary per file links the engine once per file. One
//! binary links it once.
//! Add a new integration test as a module here, not as a new file in
//! `tests/`.

mod cache_model;
mod churn_cache_transparency;
mod churn_mailmap;
mod duplication_consistent_identifiers;
mod duplication_integration;
mod duplication_profile;
mod duplication_span;
mod duplication_stress_test;

mod absent_component_props;
mod audit_analysis_selection;
mod audit_attribution;
mod audit_config_patterns;
mod audit_config_section;
mod audit_own_config;
mod audit_production;
mod audit_source_diagnostics;
mod capability_parity;
mod code_config;
mod combined_duplication_enabled;
mod combined_production_overrides;
mod combined_source_diagnostics;
mod common;
mod config_baselines;
mod dead_code_baseline;
mod health_rerun_diagnostics;
mod programmatic_run;
mod run_diagnostics_isolation;
mod schema_conformance;
mod scope_parity;
mod trace_class_member;
mod trace_federation_sources;
mod trace_plugin_credits;
mod trace_search_visibility;
mod warm_parse_sequence;
