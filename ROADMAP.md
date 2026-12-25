# Fallow Roadmap

> This roadmap covers planned work. The maintainers review it from time to time. It was last reviewed for release 4.0.1. For shipped capabilities, see the [changelog](CHANGELOG.md), the [releases](https://github.com/fallow-rs/fallow/releases), and the [documentation](https://fallow.tools/docs/).

---

## Shipped in v4.0.1

Release 4.0.1 ships the v4 platform across CLI, editor, and programmatic surfaces. The [changelog](CHANGELOG.md) has the full list.

- **v4 architecture**: Protocol version 1 JSON reports, a unified rule registry, precision-calibrated rule defaults, exact-by-default duplication, and a dedicated `fallow architecture` command.
- **Streaming output**: Incremental result output for large runs and long-running pipelines.
- **Type-aware completeness gates**: The optional `--type-aware` companion adds bounded checker evidence and completeness gates. See [type-aware analysis](docs/type-aware-analysis.md).
- **Mutation testing**: `fallow mutation` reports code changes that no test detects, with resume, CI runs, replay, and HTML export. See [mutation testing](docs/mutation-testing.md).
- **Security analysis**: `fallow security` reports reachable security findings with source evidence across four default categories, plus opt-in candidate rules. See [security corpus](docs/security-corpus.md).
- **180+ built-in plugins**: Framework and tooling plugins cover modern JS and TS stacks out of the box.
- **Editor and programmatic surfaces**: Native support spans MCP, LSP, VS Code, Zed, and NAPI bindings.

---

## Next (P0)

Top priorities scoped for the next releases.

### Realistic monorepo benchmark corpus and performance gate

Build a realistic monorepo benchmark corpus that exercises `node_modules`, workspaces, framework plugins, `--production`, and token-cache pressure. Add a performance cliff regression gate to catch slowdowns before they ship. See [benchmarking](docs/benchmarking.md).

### Persistent MCP cache, in-process inspect, and off-thread LSP reads

Keep a persistent session cache in `fallow-mcp` and run `inspect` in-process. This removes repeated subprocess spawns and cold `ts.Program` reloads. Move LSP `codeLens` disk reads off the main thread so editor responses stay fast.

### Single-pass and changed-scope defaults

Configure single-pass analysis and changed-scope gating by default in `fallow init`, hooks, and skills. Add a `fallow doctor` warning when project scripts or CI workflows invoke `fallow` repeatedly in sequence.

### Graph-decidable test-integrity rules (`preview`)

Add preview rules that detect weak tests from the module graph and AST:

- Empty test bodies such as `() => {}`.
- Tests with zero assertions.
- Discarded test results.
- Tests that reach zero production modules.

The loop-without-non-empty-guard rule stays opt-in under `preview`.

---

## Planned (P1)

Work planned after the P0 priorities ship.

- **Test-only reachability and private workspace exports**: Report code that is reachable only from tests, and report unconsumed exports in private workspace `package.json#exports` maps.
- **Drifted-clone ranking and test-harness duplication profile**: Rank diverged copies of a helper above exact clones. Add a report-only, non-gating duplication profile for test harnesses.
- **Test cost vs protection report**: Join CI test durations, the static test-reach graph, and mutation kills to show where test time buys real protection.
- **Lightweight OpenAPI and contract-consumer credits**: Scan non-JS client files for generated operation calls to credit backend contracts. This requires no non-JS language parser and no polyglot kernel.
- **Polyglot Phase 0 protocol types**: Define `REPORT_PROTOCOL_VERSION` and shared finding types in `fallow-report-protocol`.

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
