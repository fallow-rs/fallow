### Changed

- **Fallow now parses with Oxc `0.164` and converts coverage with `oxc_coverage_*` `0.25.0`.**
  The minimum Rust version of the Fallow crates moves from `1.97` to `1.98`.
  The extraction, graph, and duplication cache versions bump so cached entries rebuild under the new parser.
  V8 coverage conversion now respects range ignore pragmas and enclosing ignore pragmas on private class methods, matching upstream `oxc_coverage_instrument`.

### Fixed

- **`fallow coverage upload-inventory` now names functions behind TypeScript type wrappers.**
  A function wrapped in `as`, `satisfies`, `!`, `<T>`, or a type instantiation now takes its binding, property, or assignment name instead of `(anonymous_N)`.
  This aligns TypeScript wrapper naming with `oxc-coverage-instrument` `0.24.0` and later so beacon runtime data joins the CLI function inventory.
