### Fixed

- **Programmatic analysis enforces the 256-thread ceiling before pool allocation.** `resolve_context`, `resolve_run`, and `configure_global_analysis_pool` reject thread counts above 256 before building a Rayon pool. The automatic `None` default stays bounded to `1..=256`.
- **MCP tool schemas match runtime parameter bounds and validation.** Published schemas advertise bounds for `threads`, cloud `period_days`, cloud `limit`, `similar_code`, `mutation.max_mutants`, `trace` clone `line`, and `code_execute.code`. Direct MCP and Code Mode reject empty `guard.files` and out-of-range `cloud-context` `threads` before dispatch. `code_execute` validates arguments before evaluation, and invalid `trace` clone targets return `FALLOW_INVALID_TRACE_OPTIONS`.
