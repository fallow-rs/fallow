# `schema`: Capability Manifest

Dumps fallow's complete capability manifest as machine-readable JSON (always JSON, regardless of `--format`). The single source of truth for agent introspection.

```bash
fallow schema
```

Run `fallow schema rules` for the registry alone. It matches the npm file `fallow/rule-registry.json`.

Top-level blocks:

- `manifest_version`: manifest shape discriminator (currently `"2"`).
- `commands` + `global_flags`: every CLI command and flag, derived live from the CLI definition. Each `global_flags` entry carries a nullable `command_support` object (`default` plus per-command `status`: `supported`, `supported_with_formats`, `ignored`, or `rejected`). Positional and bare-run-only root arguments set `command_support` to `null`.
- `rules` has one row per rule known to `fallow explain`. Use `id` for the report code and `rule_id` for its namespaced SARIF ID. If `only_rules` has a value, pass it to `--only-rules` or `--skip-rules` on the listed command. When `configurable` is true, set the severity with `rules.<id>`. The `rule_groups` object lists shortcuts for setting several rules at once. Use the exact `suppress_comment` when the row supports suppression. An unknown token produces a finding with a suggested code. The row also gives the default severity, fix support, license and documentation URL.
- `mcp_tools`: all MCP server tools with `kind` grouping (analysis/trace/impact/fix/introspection/runtime-coverage/composition), one-line description, `cli_command` nearest CLI fallback, `key_params` (curated subset; live MCP `list_tools` schemas are authoritative), `license` + `license_note` (the 5 runtime-coverage tools are `freemium`: a single local capture is free, continuous monitoring is paid), `read_only` (`false` also when the tool writes only a report or baseline file on request), and `modifies_source` (`true` only when the tool edits source files, such as `fix_apply`).
- `plugins`: built-in framework plugin count + names, derived live from the registry.
- `environment_variables`: every user-facing `FALLOW_*` variable (internal plumbing excluded).
- `output_formats`, `exit_codes`, `severity_levels`, `suppression_comments`.

## JSON schemas

Select a target to get the JSON schema for a configuration file, an external plugin or a rule pack.

```bash
fallow schema config > schema.json
fallow schema plugin > plugin-schema.json
fallow schema rule-pack > rule-pack-schema.json
```
