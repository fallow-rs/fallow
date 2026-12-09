### Added

- **Proof producer rules now report forged proof types with `noProofForging`.** fallow reports each site outside `allowedFiles` that makes a value of a proof type without the check: `x as T`, `<T>x`, `let x!: T`, `declare const x: T`, `declare function f(): T`, and `declare module` of a proof module. A function declaration without a body counts like `declare function`. Only a type position that makes a value of the type counts, so `keyof T` and `T["key"]` do not. The proof types are the exports of the modules in `allowedFiles` and the entries of the new `proofTypes` field. A `gdp-proof-producer` rule also protects `@gdp-ts/core` `Proof` and `Named`. fallow resolves each type through imports, re-export chains (also type-only ones), type aliases and `import("...")` types. A type parameter that shadows a proof type does not count. `noProofForging` defaults to `true` on `gdp-proof-producer` and `false` on `proof-producer`. ([#6069](https://github.com/fallow-rs/fallow/issues/6069))

### Fixed

- **`noExportedProvers` now reports `export default defineProof(...)` and provers of a factory that the same module declares.** It no longer reports a `let` binding, because code can assign it again. ([#6069](https://github.com/fallow-rs/fallow/issues/6069))
