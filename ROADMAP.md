# Fallow Roadmap

> This roadmap covers planned work. The maintainers review it from time to time. It was last reviewed for release 3.54.0. For shipped capabilities, see the [changelog](CHANGELOG.md), the [releases](https://github.com/fallow-rs/fallow/releases) and the [documentation](https://fallow.tools/docs/).

---

## Recently shipped

Large capabilities from releases 3.32.0 to 3.54.0. The [changelog](CHANGELOG.md) has the full list.

- **Mutation testing** -- `fallow mutation` reports the code changes that no test detects. It supports resume, CI runs, replay and an HTML export. See [mutation testing](docs/mutation-testing.md).
- **Architecture checks** -- `fallow architecture` reports import cycles and boundary violations. The MCP server runs architecture checks through the `analyze` tool. `architecture --shared-state` gives an inventory of shared state. See [shared-state inventory](docs/shared-state-inventory.md).
- **Type-aware companion** -- `fallow setup type-aware setup` installs the optional companion for each install method. The companion adds checker evidence to the syntactic analysis. See [type-aware analysis](docs/type-aware-analysis.md).
- **Audit gates** -- `fallow audit` can fail on a new clone group (`introduced-clone-group`) and on counted `warn` findings (`--fail-on-findings`). The `baselines` config section holds dead-code, health and duplication baselines.
- **New rules** -- `constant-parameter` reports a parameter that each call passes in one way. `namespace-escape` reports namespace imports that hide exports from the unused-export check.
- **Explain and feedback** -- `fallow explain` prints a tested code example for each rule. `fallow feedback` files a report as a GitHub issue, from the CLI or from MCP.
- **Saved reports** -- `--json-file` writes the JSON report next to the human output. `fallow report --from` renders a saved report again.
- **Editor and agent surfaces** -- the VS Code and Grok Build (formerly Cursor) extension shows one status bar item. The MCP server supports the tasks and skills extensions and has a Rust route.

---

## Next

Concrete work scoped to the next one or two minor releases.

### Richer MCP responses

The `inspect` tool (`kind: "target"`) already combines re-export chains, importers, duplicate siblings, and optional recent churn into one evidence bundle. The remaining work is to include the same context in broader MCP analysis responses that currently require a separate inspection call.

### Coverage sidecar ergonomics

Coverage setup works end to end, and sidecar discovery now handles Yarn PnP and global installs. Installation still requires users to trust a download. Planned improvements include reproducible sidecar pinning, simpler framework recipe generation, and clearer failure messages when the sidecar cannot attach.

### Post-fix formatter integration

`fallow fix` leaves the project formatter to clean up whitespace after removals. Invoke the project's configured formatter automatically when running in-place.

---

## Vision

Broader bets, still being scoped.

### Agent-driven cleanup loop

Safe removals (unused exports, enum members, dependencies) are already auto-fixable, and `fallow fix` checks each edit before it writes. Deleting files, consolidating duplicates, and restructuring modules still need review. The proposal is to use structured MCP output so an agent can suggest these changes, a human can approve the PR, and fallow can check for regressions.

### Health score calibration and adoption

Shipped today: `fallow health` provides a 0-100 score, an A-F letter grade,
badge output, saved vital-sign snapshots, and trend comparisons.
`--complexity-breakdown` shows the contributions to the complexity of a
function, and the `baselines.health` config key holds a health baseline.
Planned work focuses on calibration against a broad real-world corpus and
multi-signal explainability: showing how each signal contributes to the score
and grade.
Teams should be able to choose thresholds that fit their projects.

---

## Ongoing

Continuous work across releases.

- **Incremental analysis** -- finer-grained caching for faster watch mode and CI on large monorepos
- **Plugin ecosystem** -- more framework coverage, better external plugin authoring, community-contributed plugins
- **Health intelligence** -- structured fix suggestions, HTML report cards, richer regression diffing
- **Agent integration** -- expanded MCP coverage, new editor surfaces beyond VS Code, Grok Build and Zed

---

## Known limitations

Acknowledged gaps. Fixes land opportunistically.

- **Syntactic by default** -- the fast Rust-native path does not require
  TypeScript. The optional `--type-aware` companion adds bounded checker
  evidence for exact symbol use, API leaks, targeted tests, and public type
  coupling. It does not replace compiler diagnostics or general typed linting.
- **Config parsing ceiling** -- AST-based extraction handles static configs. Computed values and conditionals are out of reach without JS eval.
- **Svelte export false negatives** -- props (`export let`) can't be distinguished from utility exports without Svelte compiler semantics.
- **NestJS/DI class members** -- abstract methods consumed via DI are not tracked syntactically. `--type-aware` keeps a member that implements an abstract member or an interface of a dependency. Without it, use `unused-class-member = "off"` for DI-heavy projects.

---

[Open an issue](https://github.com/fallow-rs/fallow/issues) to request a feature or report a bug. PRs welcome: check the [contributing guide](CONTRIBUTING.md) and the [open issues](https://github.com/fallow-rs/fallow/issues).
