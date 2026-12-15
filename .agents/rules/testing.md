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
- Run `cargo insta review` to accept/reject snapshot changes

## Unit tests
- Prefer separate `tests.rs` files included via `mod tests;` over inline `#[cfg(test)]` blocks
- Use focused helper functions (e.g., `tokenize(code)`) to minimize boilerplate

## Cross-platform paths
- Normalize `\\` to `/` before string comparison (see code-quality.md)
- Use `Path::ends_with()` / `Path::components()` for separator-agnostic checks
- Never hardcode OS-specific separators in assertions

## New fixture checklist
When adding a test fixture:
1. Create `tests/fixtures/{name}/` with `package.json` (at minimum)
2. Add `tsconfig.json` if TypeScript resolution is involved
3. Keep fixtures minimal: only the files needed to reproduce the scenario
4. Add a test in the relevant crate's integration test module

## Performance tests
- Criterion benchmarks in `benches/`
- `bench.yml` holds every CodSpeed job: the Rust shards and the release CLI on
  pinned public projects under CPU simulation, and the same CLI corpus and the
  type-aware companion under walltime on a CodSpeed macro runner. It runs
  nightly on main, on the release push, and on pull requests with the
  `ci:perf` label. The `ci:walltime` label runs the walltime jobs once for a
  pull request
