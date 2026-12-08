---
paths:
  - "**/*.rs"
  - "Cargo.toml"
  - ".clippy.toml"
---

# Rust code quality

Treat `Cargo.toml`, `.clippy.toml`, `.rustfmt.toml`, `_typos.toml`, `hk.pkl`,
and [`docs/development/quality-gates.md`](../../docs/development/quality-gates.md)
as the source of truth for lints, thresholds, formatting, build profiles, and
`cargo-fallow` boundary rules. Do not duplicate their values here.

## Lint suppressions
- Suppress a lint with `#[expect(lint, reason = "...")]`. The compiler warns when the lint does not fire, and CI rejects the warning.
- When a lint fires only on some targets, features, or platforms, use `#[cfg_attr(<cfg>, expect(lint, reason = "..."))]`.
- When no `cfg` separates the targets, put `#![allow(lint, reason = "...")]` at the top of the smallest module.

## Size assertions
Compile-time size assertions (`const _: () = assert!(...)` in `crates/types/src/extract.rs` and its `extract_*.rs` child modules) pin the graph structs so a field addition cannot silently bloat them. Read the assertions for the current sizes before changing those structs.

## Determinism and cross-platform paths
- Hash-table iteration (`FxHashMap` / `FxHashSet`) is not an output-ordering contract. Sort externally visible results when determinism is required.
- CI runs on Linux, macOS, and Windows. Tests that assert on file paths MUST normalize separators:
  - Use `.replace('\\', "/")` on any `to_string_lossy()` path before comparing with string literals containing `/`
  - Or use `Path::ends_with()` / `Path::components()` which are separator-agnostic
  - Never hardcode `"src\\foo.ts"` or `"src/foo.ts"` without normalizing first
- When tests need intentionally invalid identifiers, use clearly synthetic names (for example `nonexistent`, `invalid_zone`) so `typos` accepts them.

## Workflow security
- Keep `permissions: {}` as the deny-all baseline on GitHub Actions workflows and check workflow edits with `zizmor` (see [`.github/workflows/AGENTS.md`](../../.github/workflows/AGENTS.md) and [`docs/development/release-security.md`](../../docs/development/release-security.md)).
