//! CLI integration tests, built as one test binary.
//!
//! A separate test binary per file links the whole CLI once per file. One
//! binary links it once.
//! The drift harness runs separately. The signed sidecar suites live in fallow-coverage-runner.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

#[path = "../common/mod.rs"]
mod common;
#[path = "../common/http_stub.rs"]
#[cfg(feature = "connect")]
mod http_stub;
#[cfg(unix)]
mod linked_cwd_root_tests;

mod absent_component_listener_tests;
mod absent_component_prop_tests;
mod absent_component_slot_tests;
mod advisory_component_gate_tests;
mod agent_tests;
mod analysis_coverage_tests;
mod architecture_tests;
mod audit_analysis_selection_tests;
mod audit_base_identity_tests;
mod audit_base_rule_pack_tests;
mod audit_base_tsconfig_tests;
mod audit_cache_orphan_sweep_tests;
mod audit_cleared_complexity_tests;
mod audit_clone_added_tests;
mod audit_clone_containment_tests;
mod audit_clone_region_tests;
mod audit_complexity_attribution_tests;
mod audit_config_approval_tests;
mod audit_contract_deltas_tests;
mod audit_critical_entries_tests;
mod audit_derived_run_tests;
mod audit_diff_reader_tests;
mod audit_diff_risk_tests;
mod audit_fail_on_findings_tests;
mod audit_fail_on_weakening_tests;
mod audit_focus_components_tests;
mod audit_introduced_clone_rule_tests;
mod audit_introduced_outside_change_tests;
mod audit_merge_base_tests;
mod audit_moved_code_tests;
mod audit_orphaned_code_tests;
mod audit_own_config_effects_tests;
mod audit_policy_relaxed_tests;
mod audit_policy_witness_tests;
mod audit_pr_comment_attribution_tests;
mod audit_public_api_changed_tests;
mod audit_public_api_entry_point_tests;
mod audit_public_api_removed_tests;
mod audit_public_api_workspace_tests;
mod audit_quiet_tests;
mod audit_review_attribution_tests;
mod audit_scope_line_tests;
mod audit_second_base_tests;
mod audit_shallow_clone_tests;
mod audit_shared_cache_tests;
mod audit_snapshot_lookup_tests;
mod audit_source_diagnostics_tests;
mod audit_staged_tests;
mod audit_test_file_gate_tests;
mod audit_test_reach_tests;
mod audit_tests;
mod audit_unlisted_sites;
mod audit_unprovable_base_tests;
mod audit_workspace_link_tests;
mod audit_workspace_moves;
mod audit_worktree_cache_tests;
mod audit_worsened_tests;
mod banned_call_new_tests;
mod banned_dependencies_tests;
mod banned_import_allow_names_tests;
mod bare_run_resolve_tests;
#[cfg(unix)]
mod base_root_link_tests;
mod baseline_cache_dir_tests;
mod baseline_growth_tests;
mod baseline_install_state_tests;
mod baseline_load_error_tests;
mod baseline_prune_advice_tests;
mod baseline_scope_comparison_tests;
mod baselines_prune_tests;
mod baselines_prune_type_aware_tests;
mod baselines_prune_v4_tests;
mod boundary_preset_public_files_tests;
mod boundary_unknown_keys_tests;
mod bundled_plugin_tests;
mod cache_eviction_warning_tests;
mod cache_symlink_tests;
mod callee_every_site_tests;
mod cascade_tests;
mod caveat_surface_tests;
mod change_coupling_tests;
mod changed_since_added_files_tests;
mod changed_workspaces_tests;
mod check_tests;
mod ci_command_routing_tests;
mod ci_format_tests;
#[cfg(feature = "connect")]
mod ci_input_file_tests;
#[cfg(feature = "connect")]
mod ci_provider_auth_tests;
mod ci_template_tests;
mod circular_dependencies_allow_tests;
mod circular_dependency_edge_tests;
mod claude_code_hint_tests;
mod cli_output_contract_tests;
mod cli_small_defects_tests;
#[cfg(feature = "connect")]
mod cloud_login_key_type_tests;
#[cfg(target_os = "linux")]
#[cfg(feature = "connect")]
mod cloud_login_linux_keychain_tests;
mod code_config_tests;
mod codeowners_tests;
mod combined_coverage_tests;
mod combined_health_duplication_tests;
mod combined_pass_order_tests;
mod command_production_rule_tests;
mod complexity_gate_tests;
mod config_baselines_tests;
mod config_load_cli_tests;
mod config_pattern_parity_tests;
mod config_resolved_tests;
mod config_string_package_names_tests;
mod config_unknown_keys_tests;
mod constant_parameter_tests;
#[cfg(feature = "coverage")]
mod coverage_analyze_tests;
#[cfg(feature = "coverage")]
mod coverage_cloud_reads_tests;
#[cfg(feature = "coverage")]
mod coverage_setup_cloud_tests;
#[cfg(feature = "coverage")]
mod coverage_test_cost_tests;
#[cfg(feature = "coverage")]
mod coverage_upload_binding_tests;
#[cfg(feature = "coverage")]
mod coverage_upload_retry_tests;
mod dead_code_confidence_tests;
mod deep_nesting_tests;
mod dependency_filter_tests;
mod deprecated_export_tests;
mod deprecated_option_tests;
mod diff_filter_warning_tests;
mod doctor_tests;
mod duplicate_export_alias_tests;
mod duplication_enabled_tests;
mod duplication_near_output_tests;
mod duplication_range_suppression_tests;
mod duplication_sarif_parity_tests;
mod duplication_source_diagnostics_tests;
mod duplication_stale_suppression_tests;
mod duplication_test_profile_tests;
mod duplication_tests;
mod duplication_trace_forms_tests;
mod duplication_workspace_tests;
mod entry_point_field_tests;
mod entry_point_script_tests;
mod exit_code_tests;
mod export_assignment_forward_tests;
mod extensionless_bin_tests;
#[cfg(feature = "connect")]
mod feedback_tests;
mod file_lines_tests;
mod finding_id_filter_tests;
mod finding_id_tests;
mod fix_approval_tests;
mod fix_changed_config_tests;
mod fix_class_member_boundary_tests;
mod fix_export_list_import_tests;
mod fix_generated_file_tests;
mod fix_hidden_reader_tests;
mod fix_incomplete_analysis_hint_tests;
mod fix_journal_tests;
mod fix_multiline_reexport_tests;
mod fix_peer_dependency_guard_tests;
mod fix_production_test_importers_tests;
mod fix_program_meaning_tests;
mod fix_scope_flags_tests;
mod fix_shared_declaration_tests;
mod fix_snapshot_tests;
mod fix_statement_boundary_tests;
mod fix_sveltekit_virtual_module_tests;
mod fix_tests;
mod fix_unread_import_tests;
mod flags_tests;
mod gate_exit_code_matrix_tests;
mod gate_outcome_tests;
mod gate_severity_tests;
mod git_hook_location_tests;
mod github_format_tests;
mod global_option_support_tests;
mod group_by_footer_tests;
mod group_by_rules_tests;
mod grouping_fallback_tests;
mod guard_tests;
mod guardrail_gates_tests;
mod harness_tests;
mod health_baseline_tests;
mod health_coverage_gaps_override_tests;
mod health_crap_coverage_tests;
mod health_css_bound_class_tests;
mod health_css_finding_line_tests;
mod health_css_gate_tests;
mod health_css_rule_override_tests;
mod health_css_runtime_class_tests;
mod health_css_template_markup_tests;
mod health_cyclomatic_policy_tests;
mod health_decorator_metadata_tests;
mod health_diagnostic_tests;
mod health_function_rows_tests;
mod health_gate_scope_tests;
mod health_group_trend_tests;
mod health_mocked_seams_tests;
mod health_mutation_report_tests;
mod health_production_crap_tests;
mod health_score_baseline_summary_tests;
mod health_tests;
#[cfg(feature = "coverage")]
mod health_v8_private_method_tests;
mod health_web_server_app_tests;
mod hook_native_json_tests;
mod hooks_install_summary_tests;
mod human_summary_line_tests;
mod ignore_list_notes_tests;
mod impact_store_schema_tests;
mod inert_plugin_warning_tests;
mod init_tests;
mod inline_threshold_override_tests;
#[cfg(feature = "coverage")]
mod inspect_cloud_tests;
mod inspect_tests;
mod json_file_tests;
mod json_format_tests;
mod keep_export_tags_tests;
mod lean_json_tests;
#[cfg(feature = "coverage")]
mod license_refresh_tests;
mod line_free_baseline_tests;
mod list_affected_tests_tests;
mod list_entry_weight_base_tests;
mod list_tests;
mod list_workflow_paths_tests;
mod logging_tests;
mod low_signal_test_tests;
mod migrate_bridge_baseline_tests;
mod migrate_tests;
mod migrate_v4_gate_tests;
mod migrate_v4_hardening_tests;
#[path = "../../src/migrate/v4/parity_cli_tests.rs"]
mod migration_parity_tests;
mod unused_argument_key_tests;
mod unused_frozen_object_member_tests;
mod unused_return_key_tests;

const EMITS_V4_ENVELOPE: bool = true;

mod entry_patterns_unmatched_tests;
mod missing_unique_constraint_tests;
mod monorepo_report_paths_tests;
mod mutation_cause_tests;
mod mutation_explicit_diff_tests;
#[cfg(feature = "mutation")]
mod mutation_extension_tests;
mod mutation_laws_cli_tests;
mod mutation_runner_check_tests;
mod mutation_skipped_tests;
#[cfg(unix)]
mod mutation_test_run_tests;
mod mutation_tests;
mod non_gating_ci_level_tests;
mod nx_run_commands_tests;
mod output_file_failure_tests;
mod output_file_tests;
mod override_files_unmatched_tests;
mod override_rule_ineffective_tests;
mod package_baselines_tests;
mod package_cycle_tests;
mod package_imports_tests;
mod parse_error_gate_tests;
mod peer_dependency_credit_tests;
mod permutation;
mod platform;
mod plugin_check_workspace_tests;
mod plugin_diagnostic_tests;
mod production_ignore_tests;
mod production_override_tests;
mod production_perf_tests;
mod production_support_entries_tests;
mod production_workspace_tests;
mod public_package_candidate_tests;
mod quiet_stderr_tests;
#[cfg(feature = "connect")]
mod reconcile_review_tests;
mod regression_flag_scope_tests;
mod release_publish_list;
mod report_from_levels_tests;
mod report_mutation_tests;
mod report_parity_tests;
mod report_protocol_tests;
mod request_outcome_tests;
mod requested_rule_off_tests;
mod review_envelope_gate_tests;
mod rule_example_tests;
mod rule_pack_gdp_tests;
mod rule_pack_tests;
mod rule_selection_tests;
mod run_notice_tests;
mod sarif_run_category_tests;
mod saved_file_read_tests;
mod scale_and_threads_tests;
mod schema_conformance;
mod schema_tests;
mod scope_path_tests;
mod script_config_alias_tests;
mod search_visibility_tests;
mod security_cache_tests;
mod security_env_read_location_tests;
mod security_gate_tests;
mod security_group_id_tests;
mod security_override_tests;
mod security_stable_id_tests;
mod security_workflow_tests;
mod setup_link_order_tests;
mod sfc_callee_line_tests;
mod shallow_directory_tests;
#[cfg(feature = "coverage")]
mod sidecar_discovery_spawn_tests;
mod signal_tests;
mod signature_backing_trace_tests;
mod similar_code_cli_tests;
mod similar_code_review_runtime_tests;
mod snapshot_tests;
mod special_file_read_tests;
mod stable_ci_fingerprint_tests;
mod stale_threshold_override_gate_tests;
mod stdout_pipe_tests;
mod summary_mark_tests;
mod suppressions_tests;
#[cfg(feature = "connect")]
mod telemetry_record_tests;
#[cfg(feature = "connect")]
mod telemetry_tests;
mod test_only_export_tests;
mod test_only_file_tests;
mod text_output_control_characters_tests;
mod trace_caveat_tests;
mod trace_chain_tests;
mod trace_dependency_tests;
mod trace_dependency_usage_tests;
mod trace_error_tests;
mod trace_federation_tests;
mod trace_path_tests;
mod trace_plugin_credit_tests;
mod trace_sfc_default_tests;
mod trace_tooling_credit_tests;
mod tsconfig_warning_tests;
mod type_aware_backend_tests;
mod type_aware_constant_parameter_tests;
mod type_aware_coupling_tests;
mod type_aware_default_export_tests;
mod type_aware_degradation_tests;
mod type_aware_env_tests;
mod type_aware_runtime_reference_tests;
mod type_aware_scope_tests;
mod type_aware_stale_suppression_tests;
mod type_aware_unresolved_types_note_tests;
mod type_only_nearer_manifest_tests;
mod typeorm_datasource_tests;
mod unconsumed_workspace_export_tests;
mod unresolved_gitignored_target_tests;
mod unused_export_config_hint_tests;
mod walk_ignore_precedence_tests;
mod watch_baseline_tests;
mod watch_workspace_diagnostics_tests;
mod workspace_config_patterns_tests;
mod workspace_exclusion_tests;
mod workspace_missing_entry_tests;
mod workspace_plugin_entry_tests;
mod workspace_settings_tests;
mod yaml_alias_budget_tests;

mod plugin_config_shapes_tests;
