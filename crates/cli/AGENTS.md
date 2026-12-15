# CLI Agent Guide

Use this file when editing `crates/cli/**`.

## Ownership

- `main.rs`: thin binary delegator to the reusable CLI library.
- `lib.rs`: run entry point, startup and pre-dispatch checks, and multicall command surface.
- `cli_args.rs`: clap definition (`Cli`, `Command`, and the subcommand argument enums).
- `dispatch.rs`: `dispatch_subcommand` and the per-command `dispatch_*` functions.
- `check/`: dead-code command filters, severity handling, workspace filtering, and baseline routing.
- `audit.rs`: changed-code audit orchestration and base snapshot comparison.
- `report/`: user-visible and machine-readable output formats.
- `fix/`: mutation logic for auto-fixes.
- `health/`, `duplication.rs`, `ext_dispatch.rs`: CLI adapters for engine runs and extensions.
- `crates/coverage-runner/`: coverage commands and the runtime coverage provider.
- `crates/engine/`: typed options and analysis runs in `programmatic`.
- `crates/type-aware/` owns the TypeScript companion client.
- `crates/similar/` owns the similar-code companion client.
- `crates/output/`: shared report and serialization contracts.

## Rules

- Keep analysis logic out of the CLI when it belongs in `crates/engine`,
  `crates/type-aware`, `crates/similar`, `crates/core`, `crates/graph`, or `crates/extract`.
- JSON output is an integration contract. Preserve existing fields unless the schema version and downstream consumers move together.
- Every finding emitted to users should keep a useful `actions` array where that finding family supports actions.
- Error output must stay structured when `--format json` is active.
- Paths in reports should remain project-relative unless a protocol or editor surface explicitly requires absolute paths.
- Use deterministic ordering for any new output list, map projection, or snapshot-covered text.

## Validation

- CLI output change: run the targeted CLI tests and update snapshots deliberately.
- JSON or schema change: regenerate and verify `docs/output-schema.json`, VS Code generated types, LSP, MCP, GitHub Action, and GitLab consumers.
- Action or CI format change: run the matching shell test suite under `action/tests` or `ci/tests`.
