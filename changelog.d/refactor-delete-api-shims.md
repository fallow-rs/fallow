### Changed

- **Rust API in v4.** Import shared types and report builders from
  `fallow_engine`, `fallow_config`, `fallow_types`, `fallow_output` or
  `fallow_mutation_runner`. Replace these `fallow_api` items as follows.
  - For `run_doctor`, `run_doctor_with_cache_dir` and `DoctorOptions`, use
    `fallow doctor --format json`. Set `FALLOW_CACHE_DIR` to select the cache.
  - Use `fallow_lsp::editor` for `fallow_api::editor`.
  - Use `fallow_output::explain` for `fallow_api::explain` and its helpers,
    including `default_rule_severities` and `is_rule_severity_key` from
    `fallow_api::schemas`. Use `fallow_output::explain::examples` for
    `fallow_api::explain_examples`.
  - Use `fallow_mcp::schemas` for `fallow_api::schemas`.
  - Use `fallow_output::released_skills` for `fallow_api::released_skills`.
  - Replace `fallow_api::type_aware_setup` with `fallow_engine::type_aware_setup`
    for bundle and store operations. Use `fallow_engine::release_signature::RELEASE_KEYS`
    for signing keys. Use `fallow_type_aware::discover_companion` to check availability.
  - Import run helpers from `fallow_engine::programmatic::run` and audit base
    helpers from `fallow_engine::programmatic::audit_base`. Import
    `relative_key_path` from `fallow_engine::module_graph`.
  - Import decision, ownership and routing types from `fallow_output`.
