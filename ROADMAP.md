# Fallow Roadmap

> This roadmap covers planned work. The maintainers review it from time to time. For shipped capabilities, see the [changelog](CHANGELOG.md), the [releases](https://github.com/fallow-rs/fallow/releases), and the [documentation](https://fallow.tools/docs/).

---

## Out of scope and deferred

Maintainers keep the open-source scope focused so core JS and TS analysis stays fast and accurate.

- **Swift frontend (cut)**: The Swift frontend is cut from open-source `fallow`.
- **Polyglot frontends and kernel extraction (deferred)**: Python, Go, Java, Kotlin, and Elixir frontends and polyglot kernel extraction are deferred. Maintainers will revisit them only if paying pilots request a language after P0 ships. Cross-language liveness uses lightweight contract-consumer credits instead.
- **General lint rules and CI sharding (out of scope)**: Exhaustive-switch, wrapper, and comment lint rules are out of scope for open-source `fallow`. Performance, cost, and security-bug lints are out of scope. A CI-sharding optimizer is out of scope.
- **Health score calibration (deferred)**: Corpus-wide health score calibration stays deferred.

---

## Known limitations

Acknowledged gaps. Fixes land opportunistically.

- **Syntactic by default**: The fast Rust-native path does not require TypeScript. The optional `--type-aware` companion adds bounded checker evidence for exact symbol use, API leaks, targeted tests, and public type coupling. It does not replace compiler diagnostics or general typed linting.
- **Config parsing ceiling**: AST-based extraction handles static configs. Computed values and conditionals are out of reach without JS evaluation.
- **Svelte export false negatives**: Fallow cannot distinguish props (`export let`) from utility exports without Svelte compiler semantics.
- **NestJS and DI class members**: Syntactic analysis does not track abstract methods that dependency injection consumes. `--type-aware` keeps a member that implements an abstract member or an interface of a dependency. Without it, set `unused-class-member` to `"off"` in DI-heavy projects.

---

[Open an issue](https://github.com/fallow-rs/fallow/issues) to request a feature or report a bug. PRs are welcome: check the [contributing guide](CONTRIBUTING.md) and the [open issues](https://github.com/fallow-rs/fallow/issues).
