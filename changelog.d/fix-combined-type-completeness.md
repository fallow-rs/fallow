### Fixed

- **Combined MCP and Node calls run type-aware coupling for health and enforce the completeness policy.**
  Combined programmatic runs that include health now query the semantic
  companion for type coupling when type-aware analysis is enabled. They record
  `_meta.health.type_aware`. Under `require: "complete"`, they publish
  `gate_outcomes.type-aware-require` and exit 1 or 2 on incomplete or failed
  evidence (`report_only` keeps gate failures advisory). The CLI combined
  report also reads the resolved health policy for `type-aware-require`.
