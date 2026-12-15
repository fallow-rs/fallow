### Breaking

- Rust callers of `fallow_engine::programmatic` must select options with
  named flags. Use the `flags` field of `ArchitectureOptions` with
  `ArchitectureFlags`, `CombinedOptions` with `CombinedFlags`,
  `ComplexityOptions` with `ComplexityFlags`, and `ProjectInfoOptions` with
  `ProjectInfoFlags`. Use `CombinedFlags::ALL_DOMAINS` for the default set of
  analyses. `ComplexitySectionOptions` and `DerivedComplexityOptions` are
  flag sets. Use `with` to select a section and `contains` to test it.
- In `fallow_engine::programmatic`, replace `plan.share_health` with
  `plan.contains(CombinedPlan::SHARE_HEALTH)`. Read the sections of
  `ComplexityRunOptions` from `sections`. For example, use
  `run.sections.contains(DerivedComplexityOptions::HOTSPOTS)`.
- In `fallow_engine::health`, set `HealthGateOptions.flags` with
  `HealthGateFlags`, `HealthRunOptionsInput.flags` with
  `HealthRunOptionsInputFlags`, and `HealthExecutionOptions.flags` with
  `HealthExecutionFlags`. The engine selects the sections of
  `HealthSectionOptions` internally. Use `derive_complexity_sections` for
  programmatic requests. Read `DerivedHealthSections` with `contains`.
- Set `fallow_engine::resolved_run::SessionAdjustments.flags` with
  `SessionAdjustmentsFlags`.
- Use `fallow_config::ResolvedConfig.runtime` with `ResolvedConfigFlags`.
  Read `production`, `no_cache`, `quiet`, `auto_imports`, `include_entry_exports`,
  `show_cascade` and `fail_on_parse_error` with methods of the same name.
  For `call_facts_requested`, `feature_flags_requested`,
  `security_facts_requested` and `semantic_refinable_capped`, use
  `runtime.contains` with the corresponding upper-case flag.
- In `fallow_types::extract::ModuleInfo`, use `module_flags` with
  `ModuleFlags` for CommonJS exports, Angular template URLs, parse failures,
  nesting limits and global declarations. To read a flag, call the method
  with the former field name, such as `has_cjs_exports()`.

The CLI flags and JSON fields stay the same.
