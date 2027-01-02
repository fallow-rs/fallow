# Analyzer Authoring Guide

This guide is for contributors adding a new built-in finding, analyzer, or
framework-specific rule.

## Start With The Contract

Before choosing a crate or protocol surface, read
[`architecture-invariants.md`](architecture-invariants.md). It lists the
allowed dependency directions, IO boundaries, serialization boundaries, and
final ownership policy. New analyzer work should fit those boundaries or call
out the policy change before implementation.

Pick the public identity before writing detection code:

- `rule_id`: the stable output rule id, usually `fallow/<code>`.
- `code`: the stable issue code in JSON, SARIF, LSP diagnostics, and suppressions.
- `rules` key: the config key users set to `error`, `warn`, or `off`.
- suppression token: the token after `// fallow-ignore-next-line` or `// fallow-ignore-file`.
- filter flag: only when `fallow dead-code` needs a dedicated selector.
- result key: the `AnalysisResults` array that carries the finding in JSON, if any.
- count policy: whether that result key contributes to `total_findings()`.
- docs anchor: where `fallow explain` and output formats should point users.

Common contract facts live in `crates/types/src/finding_meta.rs`. Add the row
there first when the finding has a stable issue code, LSP diagnostic code,
filter flag, or suppression token. Keep prose and caveats in the surface that
owns them.

The generated contract surfaces are tracked in `scripts/contract-surfaces.mjs`.
Check that manifest before adding or renaming any schema, issue registry,
editor type, NAPI type, or agent-doc artifact. The manifest is also checked
against `.github/workflows/ci.yml` so the CI drift gate runs when a generated
surface changes.

## Optional Scaffold

To start from a checklist-only plan:

```bash
npm run scaffold:analyzer -- unused-example
```

The command writes `.plans/analyzers/unused-example.md` and does not edit Rust
source.

## Implementation Checklist

Use this as the default map for a new finding:

- `crates/types/src/rules.rs`: set the suppression token and scope on the rule.
- `crates/types/src/finding_meta.rs`: add shared code, aliases, labels, config key, filter flag, result key, count policy, MCP selector, suppression token, and LSP exposure.
- `crates/config/src/config/rules.rs`: add the rule severity field, aliases, defaults, and unknown-key suggestions.
- `crates/output/src/explain/mod.rs`: add the `RuleDef`, docs path, guide text, and aliases for `fallow explain`.
- Analyzer code: keep extraction, graph facts, and reporting changes in the narrowest crate that already owns that stage.
- Rule example: add a project in `crates/output/rule-examples/<rule>/`. `rule_example_tests` runs it in SARIF, JSON, Code Climate and compact output, and checks that each format reports each finding in the same file and on the same line. Set `"anchor": "file-level"` in `example.json` when the finding is on a whole file. Otherwise keep the code of the finding away from line 1, column 0, because a location that a format fills in for a missing span is there.
- Rule contract: add the rule to `contract` in `crates/engine/src/rule_matrix_tests.rs`. The tests run the rule example and check `overrides`, the findings gate, a saved baseline and a prune.
- Output formats: verify human, JSON, SARIF, Code Climate, compact, markdown, GitHub, and GitLab consumers when the finding is user visible.
- Total counts: if a new serialized `AnalysisResults` array contributes to `total_findings()`, add it to `TOTAL_FINDING_RESULT_KEYS` and set the metadata row's `counts_in_total`. If the array is advisory, keep `counts_in_total` false so schema consumers know not to gate PR summary surfaces on it.
- Actions: add suppress, fix, trace, or config actions when agents can act on the finding safely.
- LSP and MCP: prefer the shared metadata row for contract facts. Keep editor and agent guidance hand-written where nuance matters.
- Contract bundle: run `npm run generate:contracts` after changing schema, output, issue registry, CLI capability, TS type, NAPI type, agent-doc surfaces, or the contract surface manifest.
- Docs: update this guide or `docs/plugin-authoring.md` when the workflow changes.

## Detection Shape

Prefer the smallest fact that makes the finding correct:

- Single-file facts stay in extraction or the file-local analyzer.
- Cross-file facts should flow through the module graph or a dedicated analysis pass.
- Framework features should abstain when the framework is absent or the config cannot be resolved confidently.
- Opt-in or warning defaults are appropriate when the public API is open-ended or reflective.
- File-level suppressions fit findings where one source file represents a whole group. Line-level suppressions fit one declaration or usage.

Fallow does not copy file-local rule catalogs from ESLint or framework lint
plugins. Framework linters already own file-local style, formatting, naming,
and accessibility rules. A copy of these rules adds output noise and gives no
new project knowledge. Add a framework signal only when it uses cross-file
facts, or when project data such as graph reachability, render fan-in, churn,
or coverage ranks it. A linter can say that one value is unstable. Fallow can
say which unstable value sits in the most reused and most changed component.
Start such a signal as descriptive health output. Make it a CI gate only after
validation on a real-project corpus.

Do not add a new broad abstraction just to group fields by topic. A split is
worth it when it encodes lifecycle or optionality, for example when a plain
JavaScript module structurally cannot carry SFC-only facts.

## Fixture Matrix

Each new analyzer should add fixtures that state what behavior they prove. The
test name or fixture comment should make the proof obvious without reading the
implementation.

| Fixture kind | What it proves |
| --- | --- |
| Positive minimal | The finding appears for the smallest real shape. |
| Negative abstain | The analyzer stays silent when the framework, config, or semantic precondition is missing. |
| False-positive guard | A common nearby pattern does not report. |
| Suppression | The intended line-level or file-level suppression is consumed. |
| Filter and severity | The rule key, CLI filter, and severity gate select the finding correctly. |
| Output contract | JSON actions, SARIF rule id, compact text, and human docs links stay stable. |
| Framework regression | A distilled real-world pattern from a supported framework keeps working. |

Recommended fixture row format for docs, tests, or review notes:

| Analyzer | Fixture | Proof |
| --- | --- | --- |
| `unused-store-member` | `tests/fixtures/pinia-*` | Reports unused Pinia members while reachable store modules stay live. |
| `unused-namespace-member` | `tests/fixtures/unused-namespace-members`, `tests/fixtures/namespace-issue-types` | Reports unread namespace members while qualified reads, nested chains, escapes, body references, merges, declaration files and augmentations stay silent. |
| `unused-protected-class-member` | `tests/fixtures/unused-protected-class-members` | Reports unread `protected` members while `this` and `super` reads in the class or a subclass, a base-class call of an override, a public API class, a suppression and the default `off` rule stay silent. |
| `namespace-escape` | `tests/fixtures/namespace-escapes` | Reports each namespace binding that the code uses as a whole value (a cast, an assignment, a call argument, a spread, a computed read, `Object.keys`, a re-export, a named import of `export * as`) with the count of exports that it hides, while a binding read by name, a binding that hides no export, a line suppression and the default `off` rule stay silent. |
| `test-only-export` | `tests/fixtures/test-only-exports` | Reports values and, with `testOnlyExports.includeTypes`, types that only test, story, fixture and test-helper files use, with the test importers and the colocation flag, while a production use, a package entry, an unused-file importer, a kept tag, `@expected-unused`, a line suppression, production mode and the default `off` rule stay silent. |
| `write-outside-transaction` | `crates/extract/src/tests/js_ts/outer_client_writes.rs`, `tests/fixtures/write-outside-transaction` | Reports each supported Prisma and Drizzle write shape. Each abstain reason has a source that differs from a reported shape in one way. The fixture proves that a test file, a line suppression and the severity `off` stay silent. |
| `low-signal-test` | `tests/fixtures/low-signal-tests` | Reports `empty-test-body`, `smoke`, `discarded-test-result`, `no-production-reach`, `mock-call-mirror`, `real-timer-wait`, `wall-clock-perf`, `duplicate-table-case`, and opt-in `unguarded-assertion-loop` findings in test files with `title_path`, `test_id`, `test_id_exact` and `table_row`, while `lowSignalTests.keep`, `lowSignalTests.categories`, line suppressions, production mode, and an `off` rule stay silent. A project that does not set the rule gets only `empty-test-body`, `discarded-test-result` and `duplicate-table-case`. |
| `missing-unique-constraint` | `crates/cli/tests/integration/missing_unique_constraint_tests.rs` | Reports a Prisma and a Drizzle create after a read without a matching constraint, while a constraint, a partial index in a SQL migration, a line suppression and a rule set to `off` keep it silent. |
| `absent-component-slot` | `crates/core/tests/integration_test/absent_component_slots.rs` | One control project reports the slot `footer`. Each template that fills the slot, hides a caller, or renders the component by name has a variant that stays silent. |
| `absent-component-listener` | `crates/core/tests/integration_test/absent_component_listeners.rs` | One control project reports the event `reset`. Each caller that listens to the event, can hide a listener, or sits in a component that can clone it has a variant that stays silent. |
| `unused-load-data-key` | `tests/fixtures/sveltekit-*`, `tests/fixtures/react-router-loader-data`, `tests/fixtures/remix-loader-data`, `tests/fixtures/route-loader-data-no-dep` | Reports unused SvelteKit, React Router, and Remix loader data keys while keeping visible data reads live. |
| `invalid-client-export` | `tests/fixtures/invalid-client-export-no-next` | Abstains outside Next.js. |
| `constant-parameter` | `crates/core/src/analyze/constant_parameter_tests.rs` | One control project reports both reasons. Each abstain reason has a variant of that project that records exactly that reason, so the test fails when the condition is removed. |
| `security-sinks` | `tests/fixtures/security-*` | Checks severity and evidence scope independently for each sink rule. |

Keep synthetic fixtures small, but include at least one distilled framework
regression when the rule depends on framework conventions.

## Regeneration

After touching schema, generated types, config schemas, plugin schemas, rule-pack
schemas, issue registry metadata, CLI capability metadata, NAPI types, or
agent-facing docs, run:

```bash
npm run generate:contracts
```

Before opening a PR, run:

```bash
npm run generate:contracts:check
```

The check command fails on drift without rewriting committed files. It verifies
the full generated contract bundle: config/plugin/rule-pack schemas, output
schema, npm `schema.json`, npm `capabilities.json`, npm `rule-registry.json`,
TS output contracts, NAPI types, agent-facing docs, and CI path-filter coverage
for every generated path listed in `scripts/contract-surfaces.mjs`.

For a faster CI path-filter check while editing generated surfaces, run:

```bash
npm run check:contract-surfaces
```

If this fails, either add the new generated path to the manifest or add the
manifested path to the `.github/workflows/ci.yml` filter that runs the contract
drift gate. Do not rely on the checklist alone.

When changing workspace crate dependencies, also run:

```bash
cargo fallow boundaries --fail-on-issues
```

This catches the clearest architecture back-edges, such as foundation crates
depending on protocol adapters or `fallow-output` starting analysis.
