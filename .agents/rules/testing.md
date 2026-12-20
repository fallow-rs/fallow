---
paths:
  - "**/tests/**"
  - "**/*_test.rs"
  - "**/tests.rs"
  - "tests/fixtures/**"
---

# Testing conventions

## Integration tests
- Inspect the affected crate's `Cargo.toml` and existing test entrypoints before adding a suite; hubs, feature-gated binaries, and allowlisted standalone suites all exist.
- `fallow-cli`, `fallow-type-aware`, `fallow-mcp`, `fallow-engine` and `fallow-multicall` compile integration tests into `crates/<crate>/tests/integration/main.rs`. Add new suites there as modules.
- `scripts/repository-policy.test.mjs` rejects new standalone test binaries in those hubs unless `Cargo.toml` declares a non-empty `required-features` list. Existing exceptions stay on its allowlist.
- Helper utilities in `common.rs`: `fixture_path(name)` resolves `tests/fixtures/{name}/`, `create_config(root)` builds a minimal `ResolvedConfig`
- Test fixtures at workspace root `tests/fixtures/`: each fixture is a minimal but complete project with `package.json`, `tsconfig.json`, and source files
- Exercise the owning production API or CLI and assert on its structured output. Test-only helpers may build inputs, but must not duplicate the implementation under test.

## Snapshot tests (insta)
- CLI output snapshots in `crates/cli/tests/integration/snapshot_tests.rs` with snapshots stored in `crates/cli/tests/integration/snapshots/*.snap`
- Redact dynamic values before snapshotting: versions (`env!("CARGO_PKG_VERSION")`), elapsed time, absolute paths
- Use `insta::assert_snapshot!("descriptive_name", value)` with a unique, descriptive name
- Read every snapshot diff before you accept it. `cargo insta review` needs a terminal; use `cargo insta accept` in a non-interactive process

## Unit tests
- Prefer separate `tests.rs` files included via `mod tests;` over inline `#[cfg(test)]` blocks
- Use focused helper functions (e.g., `tokenize(code)`) to minimize boilerplate

## Owners of related rules
- Path separators in assertions: [code quality](code-quality.md).
- Fixtures: [test guide](../../tests/AGENTS.md).
- Which test to keep: "Test evidence" in [quality gates](../../docs/development/quality-gates.md).
- Benchmarks: [CI placement](../../docs/development/ci-placement.md) and [benchmarking](../../docs/benchmarking.md).
